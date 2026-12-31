mod http;
mod objects;

pub(crate) use http::router;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, bail};
use aws_sdk_s3::{
    Client,
    config::{
        BehaviorVersion, Credentials, Region, RequestChecksumCalculation, timeout::TimeoutConfig,
    },
};
use tokio::{sync::Semaphore, task::JoinHandle};
use url::Url;

use crate::{
    Database, Environment, Metrics,
    config::{nonempty_env, parse_bool, parse_i64_range, required_secret},
};

const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
const MAX_ACCOUNT_BYTES: i64 = 128 * 1024 * 1024;
const MAX_OBJECTS: i64 = 50;
const PART_BYTES: usize = 8 * 1024 * 1024;
const DOWNLOAD_SECONDS: u64 = 60;

#[derive(Clone)]
pub struct StorageService {
    database: Database,
    client: Client,
    bucket: String,
    provider: &'static str,
    retention_days: i64,
    uploads: Arc<Semaphore>,
    metrics: Metrics,
}

impl StorageService {
    /// Configure an explicitly enabled, private and dedicated object bucket.
    ///
    /// # Errors
    /// Returns an error for invalid configuration or a changed bucket binding.
    pub async fn from_env(
        database: Database,
        environment: Environment,
        metrics: Metrics,
    ) -> anyhow::Result<Option<Self>> {
        if !parse_bool("STORAGE_ENABLED", false)? {
            let pending: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM storage_objects)")
                .fetch_one(database.pool())
                .await?;
            if pending {
                bail!("storage contains files; drain the history before disabling STORAGE_ENABLED");
            }
            return Ok(None);
        }
        let provider = match nonempty_env("STORAGE_PROVIDER", "r2")?.as_str() {
            "r2" => "Cloudflare R2",
            "s3" => "Amazon S3",
            _ => bail!("STORAGE_PROVIDER must be r2 or s3"),
        };
        let endpoint = Url::parse(&nonempty_env("STORAGE_ENDPOINT", "")?)
            .context("STORAGE_ENDPOINT must be an absolute URL")?;
        if endpoint.host().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || endpoint.path() != "/"
            || !(endpoint.scheme() == "https"
                || (environment == Environment::Test && endpoint.scheme() == "http"))
        {
            bail!("STORAGE_ENDPOINT must be an HTTPS origin (HTTP is allowed in tests)");
        }
        let bucket = nonempty_env("STORAGE_BUCKET", "")?;
        if !(3..=63).contains(&bucket.len())
            || !bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        {
            bail!("STORAGE_BUCKET must be a DNS-compatible bucket name");
        }
        let region = nonempty_env("STORAGE_REGION", "auto")?;
        let retention_days = parse_i64_range("STORAGE_RETENTION_DAYS", 7, 1, 30)?;
        let client = Client::from_conf(
            aws_sdk_s3::Config::builder()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new(region.clone()))
                .endpoint_url(endpoint.as_str())
                .force_path_style(true)
                .credentials_provider(Credentials::new(
                    required_secret("STORAGE_ACCESS_KEY_ID")?,
                    required_secret("STORAGE_SECRET_ACCESS_KEY")?,
                    None,
                    None,
                    "pdf-history",
                ))
                .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
                .timeout_config(
                    TimeoutConfig::builder()
                        .connect_timeout(Duration::from_secs(5))
                        .operation_timeout(Duration::from_secs(30))
                        .operation_attempt_timeout(Duration::from_secs(15))
                        .build(),
                )
                .build(),
        );

        // Deleting an unversioned key removes its contents, not a delete marker.
        if provider == "Amazon S3" {
            let versioning = client
                .get_bucket_versioning()
                .bucket(&bucket)
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("could not verify storage bucket versioning"))?;
            if versioning.status().is_some() {
                bail!("STORAGE_BUCKET must never have had versioning enabled");
            }
        }
        let location = format!("{provider}/{endpoint}/{region}/{bucket}");
        sqlx::query("INSERT INTO storage_binding (location) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(&location)
            .execute(database.pool())
            .await?;
        let bound: String =
            sqlx::query_scalar("SELECT location FROM storage_binding WHERE singleton")
                .fetch_one(database.pool())
                .await?;
        if location != bound {
            bail!(
                "storage bucket binding changed; drain and migrate storage before changing the bucket"
            );
        }
        Ok(Some(Self {
            database,
            client,
            bucket,
            provider,
            retention_days,
            uploads: Arc::new(Semaphore::new(4)),
            metrics,
        }))
    }

    pub fn spawn_cleanup(&self) -> JoinHandle<()> {
        let service = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if service.cleanup().await.is_err() {
                    tracing::warn!("storage_cleanup_failed");
                }
            }
        })
    }
}
