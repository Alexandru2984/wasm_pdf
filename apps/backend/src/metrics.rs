use std::{fmt, sync::Arc};

use prometheus_client::encoding::{EncodeLabelSet, text::encode};
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::histogram::Histogram;
use prometheus_client::registry::Registry;

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct HttpRequestLabels {
    method: String,
    route: String,
    status: String,
}

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct HttpDurationLabels {
    method: String,
    route: String,
}

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct PdfOperationLabels {
    operation: String,
    status: String,
}

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct PdfDurationLabels {
    operation: String,
}

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct EmailDeliveryLabels {
    status: String,
}

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct MaintenanceLabels {
    category: String,
}

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct MaintenanceRunLabels {
    status: String,
}

#[derive(Clone, Debug, EncodeLabelSet, Eq, Hash, PartialEq)]
struct AiTokenLabels {
    direction: String,
}

/// Application metrics and their immutable `OpenMetrics` registry.
#[derive(Clone)]
pub struct Metrics {
    registry: Arc<Registry>,
    http_requests: Family<HttpRequestLabels, Counter>,
    http_duration: Family<HttpDurationLabels, Histogram>,
    pdf_operations: Family<PdfOperationLabels, Counter>,
    pdf_duration: Family<PdfDurationLabels, Histogram>,
    email_deliveries: Family<EmailDeliveryLabels, Counter>,
    maintenance_deletions: Family<MaintenanceLabels, Counter>,
    maintenance_runs: Family<MaintenanceRunLabels, Counter>,
    storage_deletions: Family<MaintenanceRunLabels, Counter>,
    webhook_deliveries: Family<MaintenanceRunLabels, Counter>,
    ai_requests: Family<PdfOperationLabels, Counter>,
    ai_duration: Family<PdfDurationLabels, Histogram>,
    ai_tokens: Family<AiTokenLabels, Counter>,
}

impl Metrics {
    pub fn new() -> Self {
        let http_requests = Family::<HttpRequestLabels, Counter>::default();
        let http_duration = Family::<HttpDurationLabels, Histogram>::new_with_constructor(|| {
            Histogram::new([0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0])
        });
        let pdf_operations = Family::<PdfOperationLabels, Counter>::default();
        let pdf_duration = Family::<PdfDurationLabels, Histogram>::new_with_constructor(|| {
            Histogram::new([0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0])
        });
        let email_deliveries = Family::<EmailDeliveryLabels, Counter>::default();
        let maintenance_deletions = Family::<MaintenanceLabels, Counter>::default();
        let maintenance_runs = Family::<MaintenanceRunLabels, Counter>::default();
        let storage_deletions = Family::<MaintenanceRunLabels, Counter>::default();
        let webhook_deliveries = Family::<MaintenanceRunLabels, Counter>::default();
        let ai_requests = Family::<PdfOperationLabels, Counter>::default();
        let ai_duration = Family::<PdfDurationLabels, Histogram>::new_with_constructor(|| {
            Histogram::new([0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 20.0, 40.0])
        });
        let ai_tokens = Family::<AiTokenLabels, Counter>::default();

        let mut registry = Registry::default();
        registry.register(
            "pdf_editor_http_requests",
            "Total HTTP requests handled by route, method and status",
            http_requests.clone(),
        );
        registry.register(
            "pdf_editor_http_request_duration_seconds",
            "HTTP request latency in seconds",
            http_duration.clone(),
        );
        registry.register(
            "pdf_editor_operations",
            "Client-side PDF operations by operation and outcome",
            pdf_operations.clone(),
        );
        registry.register(
            "pdf_editor_operation_duration_seconds",
            "Client-side PDF operation processing time in seconds",
            pdf_duration.clone(),
        );
        registry.register(
            "pdf_editor_email_deliveries",
            "Email outbox delivery attempts by bounded outcome",
            email_deliveries.clone(),
        );
        registry.register(
            "pdf_editor_maintenance_deletions",
            "Rows deleted by bounded data-retention category",
            maintenance_deletions.clone(),
        );
        registry.register(
            "pdf_editor_maintenance_runs",
            "Data-retention maintenance runs by bounded outcome",
            maintenance_runs.clone(),
        );

        registry.register(
            "pdf_editor_storage_deletions",
            "Private storage deletion attempts by bounded outcome",
            storage_deletions.clone(),
        );

        registry.register(
            "pdf_editor_webhook_deliveries",
            "Webhook delivery outcomes by bounded status",
            webhook_deliveries.clone(),
        );

        registry.register(
            "pdf_editor_ai_requests",
            "AI provider calls by bounded operation and outcome",
            ai_requests.clone(),
        );
        registry.register(
            "pdf_editor_ai_request_duration_seconds",
            "AI provider latency by operation",
            ai_duration.clone(),
        );
        registry.register(
            "pdf_editor_ai_tokens",
            "Provider-reported AI tokens by direction",
            ai_tokens.clone(),
        );

        Self {
            registry: Arc::new(registry),
            http_requests,
            http_duration,
            pdf_operations,
            pdf_duration,
            email_deliveries,
            maintenance_deletions,
            maintenance_runs,
            storage_deletions,
            webhook_deliveries,
            ai_requests,
            ai_duration,
            ai_tokens,
        }
    }

    pub fn observe_http(&self, method: &str, route: &str, status: u16, duration_seconds: f64) {
        self.http_requests
            .get_or_create(&HttpRequestLabels {
                method: method.to_owned(),
                route: route.to_owned(),
                status: status.to_string(),
            })
            .inc();
        self.http_duration
            .get_or_create(&HttpDurationLabels {
                method: method.to_owned(),
                route: route.to_owned(),
            })
            .observe(duration_seconds);
    }

    pub fn observe_pdf_operation(&self, operation: &str, status: &str, duration_seconds: f64) {
        self.pdf_operations
            .get_or_create(&PdfOperationLabels {
                operation: operation.to_owned(),
                status: status.to_owned(),
            })
            .inc();
        self.pdf_duration
            .get_or_create(&PdfDurationLabels {
                operation: operation.to_owned(),
            })
            .observe(duration_seconds);
    }

    pub fn observe_email_delivery(&self, status: &str) {
        debug_assert!(matches!(status, "sent" | "retry" | "dead"));
        self.email_deliveries
            .get_or_create(&EmailDeliveryLabels {
                status: status.to_owned(),
            })
            .inc();
    }

    pub fn observe_maintenance_deletions(&self, category: &str, rows: u64) {
        debug_assert!(matches!(
            category,
            "sessions"
                | "webauthn_ceremonies"
                | "rate_limit_buckets"
                | "account_tokens"
                | "audit_events"
                | "webhook_deliveries"
                | "ai_requests"
                | "ai_daily_budget"
                | "rag_documents"
        ));
        self.maintenance_deletions
            .get_or_create(&MaintenanceLabels {
                category: category.to_owned(),
            })
            .inc_by(rows);
    }

    pub(crate) fn observe_ai_request(&self, operation: &str, status: &str, duration: f64) {
        debug_assert!(matches!(
            operation,
            "chat" | "summarize" | "rephrase" | "rag"
        ));
        debug_assert!(matches!(
            status,
            "complete"
                | "incomplete"
                | "refused"
                | "timeout"
                | "unavailable"
                | "rejected"
                | "invalid_response"
        ));
        self.ai_requests
            .get_or_create(&PdfOperationLabels {
                operation: operation.to_owned(),
                status: status.to_owned(),
            })
            .inc();
        self.ai_duration
            .get_or_create(&PdfDurationLabels {
                operation: operation.to_owned(),
            })
            .observe(duration);
    }

    pub(crate) fn observe_ai_tokens(&self, input: u32, output: u32) {
        for (direction, count) in [("input", input), ("output", output)] {
            self.ai_tokens
                .get_or_create(&AiTokenLabels {
                    direction: direction.to_owned(),
                })
                .inc_by(u64::from(count));
        }
    }

    pub(crate) fn observe_webhook_delivery(&self, status: &str, count: u64) {
        debug_assert!(matches!(status, "sent" | "retry" | "dead"));
        if count > 0 {
            self.webhook_deliveries
                .get_or_create(&MaintenanceRunLabels {
                    status: status.to_owned(),
                })
                .inc_by(count);
        }
    }

    pub(crate) fn observe_storage_deletion(&self, success: bool) {
        self.storage_deletions
            .get_or_create(&MaintenanceRunLabels {
                status: if success { "verified" } else { "retry" }.to_owned(),
            })
            .inc();
    }

    pub fn observe_maintenance_run(&self, status: &str) {
        debug_assert!(matches!(status, "success" | "skipped" | "error"));
        self.maintenance_runs
            .get_or_create(&MaintenanceRunLabels {
                status: status.to_owned(),
            })
            .inc();
    }

    /// Encode all metrics using the `OpenMetrics` text format.
    ///
    /// # Errors
    ///
    /// Returns an encoding error if a registered collector cannot be rendered.
    pub fn encode(&self) -> Result<String, fmt::Error> {
        let mut body = String::new();
        encode(&mut body, &self.registry)?;
        Ok(body)
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}
