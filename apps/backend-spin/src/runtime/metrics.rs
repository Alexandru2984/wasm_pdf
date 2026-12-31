//! Spin creates a fresh WASI P2 instance for each request. Aggregate metrics
//! in the host's local `SQLite` store with atomic upserts and bounded label sets.

use std::{collections::BTreeMap, fmt};

use backend_core::{HTTP_BUCKETS, PDF_BUCKETS};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric, text::encode},
    metrics::{MetricType, counter::ConstCounter},
    registry::Registry,
};
use spin_sdk::sqlite::{Connection, Value};

const SCHEMA: &str = r"CREATE TABLE IF NOT EXISTS metric_buckets (
    family TEXT NOT NULL,
    first_label TEXT NOT NULL,
    second_label TEXT NOT NULL,
    status TEXT NOT NULL,
    bucket INTEGER NOT NULL,
    count INTEGER NOT NULL,
    duration_sum REAL NOT NULL,
    PRIMARY KEY (family, first_label, second_label, status, bucket)
) WITHOUT ROWID";

const UPSERT: &str = r"INSERT INTO metric_buckets
    (family, first_label, second_label, status, bucket, count, duration_sum)
    VALUES (?, ?, ?, ?, ?, 1, ?)
    ON CONFLICT(family, first_label, second_label, status, bucket)
    DO UPDATE SET count = count + 1, duration_sum = duration_sum + excluded.duration_sum";

fn database() -> anyhow::Result<Connection> {
    let db = Connection::open_default()?;
    db.execute(SCHEMA, &[])?;
    Ok(db)
}

pub(super) fn record(
    family: &str,
    first: &str,
    second: &str,
    status: &str,
    duration: f64,
) -> anyhow::Result<()> {
    let bounds = if family == "http" {
        &HTTP_BUCKETS
    } else {
        &PDF_BUCKETS
    };
    let bucket = bounds
        .iter()
        .position(|bound| duration <= *bound)
        .unwrap_or(bounds.len());
    database()?.execute(
        UPSERT,
        &[
            Value::Text(family.to_owned()),
            Value::Text(first.to_owned()),
            Value::Text(second.to_owned()),
            Value::Text(status.to_owned()),
            Value::Integer(i64::try_from(bucket)?),
            Value::Real(duration),
        ],
    )?;
    Ok(())
}

#[derive(Debug, Default)]
struct Histogram {
    count: u64,
    sum: f64,
    buckets: [u64; 11],
}

#[derive(Debug, Default)]
struct Series {
    counts: BTreeMap<(String, String, String), u64>,
    durations: BTreeMap<(String, String), Histogram>,
}

impl Series {
    fn collect(
        &mut self,
        first: &str,
        second: &str,
        status: &str,
        bucket: usize,
        count: u64,
        sum: f64,
    ) -> anyhow::Result<()> {
        let total = self
            .counts
            .entry((first.to_owned(), second.to_owned(), status.to_owned()))
            .or_default();
        *total += count;
        let histogram = self
            .durations
            .entry((first.to_owned(), second.to_owned()))
            .or_default();
        *histogram
            .buckets
            .get_mut(bucket)
            .ok_or_else(|| anyhow::anyhow!("invalid metric bucket"))? += count;
        histogram.count += count;
        histogram.sum += sum;
        Ok(())
    }

    fn encode_counts(
        &self,
        encoder: &mut DescriptorEncoder<'_>,
        name: &str,
        help: &str,
        http: bool,
    ) -> fmt::Result {
        let mut metric = encoder.encode_descriptor(name, help, None, MetricType::Counter)?;
        for ((first, second, status), count) in &self.counts {
            let labels = if http {
                vec![
                    ("method", first.as_str()),
                    ("route", second.as_str()),
                    ("status", status.as_str()),
                ]
            } else {
                vec![("operation", first.as_str()), ("status", status.as_str())]
            };
            ConstCounter::new(*count).encode(metric.encode_family(&labels)?)?;
        }
        Ok(())
    }

    fn encode_durations(
        &self,
        encoder: &mut DescriptorEncoder<'_>,
        name: &str,
        help: &str,
        http: bool,
    ) -> fmt::Result {
        let mut metric = encoder.encode_descriptor(name, help, None, MetricType::Histogram)?;
        let bounds = if http { &HTTP_BUCKETS } else { &PDF_BUCKETS };
        for ((first, second), histogram) in &self.durations {
            let labels = if http {
                vec![("method", first.as_str()), ("route", second.as_str())]
            } else {
                vec![("operation", first.as_str())]
            };
            let buckets = bounds
                .iter()
                .copied()
                .chain([f64::INFINITY])
                .zip(histogram.buckets)
                .collect::<Vec<_>>();
            metric
                .encode_family(&labels)?
                .encode_histogram::<Vec<(&str, &str)>>(
                    histogram.sum,
                    histogram.count,
                    &buckets,
                    None,
                )?;
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Snapshot {
    http: Series,
    pdf: Series,
}

impl Collector for Snapshot {
    fn encode(&self, mut encoder: DescriptorEncoder<'_>) -> fmt::Result {
        self.http.encode_counts(
            &mut encoder,
            "pdf_editor_http_requests",
            "Total HTTP requests handled by route, method and status",
            true,
        )?;
        self.http.encode_durations(
            &mut encoder,
            "pdf_editor_http_request_duration_seconds",
            "HTTP request latency in seconds",
            true,
        )?;
        self.pdf.encode_counts(
            &mut encoder,
            "pdf_editor_operations",
            "Client-side PDF operations by operation and outcome",
            false,
        )?;
        self.pdf.encode_durations(
            &mut encoder,
            "pdf_editor_operation_duration_seconds",
            "Client-side PDF operation processing time in seconds",
            false,
        )
    }
}

pub(super) fn scrape() -> anyhow::Result<String> {
    let rows = database()?.execute("SELECT family, first_label, second_label, status, bucket, count, duration_sum FROM metric_buckets", &[])?;
    let mut snapshot = Snapshot::default();
    for row in &rows.rows {
        let [
            Value::Text(family),
            Value::Text(first),
            Value::Text(second),
            Value::Text(status),
            Value::Integer(bucket),
            Value::Integer(count),
            Value::Real(sum),
        ] = row.values.as_slice()
        else {
            anyhow::bail!("unexpected metric record");
        };
        let series = match family.as_str() {
            "http" => &mut snapshot.http,
            "pdf" => &mut snapshot.pdf,
            _ => anyhow::bail!("unknown metric family"),
        };
        series.collect(
            first,
            second,
            status,
            usize::try_from(*bucket)?,
            u64::try_from(*count)?,
            *sum,
        )?;
    }
    let mut registry = Registry::default();
    registry.register_collector(Box::new(snapshot));
    let mut body = String::new();
    encode(&mut body, &registry)?;
    Ok(body)
}
