//! Shared request contracts and domain policies, independent of HTTP and database drivers.

pub mod identity;
pub mod rate_limit;
pub mod sessions;
pub mod telemetry;

use serde::Serialize;

pub const MAX_BODY_BYTES: usize = 1024 * 1024;
pub const HTTP_TIMEOUT_SECONDS: u64 = 30;
pub const OPENMETRICS_CONTENT_TYPE: &str =
    "application/openmetrics-text; version=1.0.0; charset=utf-8";
pub const HTTP_BUCKETS: [f64; 10] = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0];
pub const PDF_BUCKETS: [f64; 10] = [0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0];

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    status: &'static str,
    version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    uptime_seconds: Option<u64>,
}

impl HealthResponse {
    pub const fn live() -> Self {
        Self {
            status: "ok",
            version: env!("CARGO_PKG_VERSION"),
            uptime_seconds: None,
        }
    }

    pub const fn ready(database_ready: bool, uptime_seconds: u64) -> Self {
        Self {
            status: if database_ready { "ready" } else { "not_ready" },
            version: env!("CARGO_PKG_VERSION"),
            uptime_seconds: Some(uptime_seconds),
        }
    }
}

pub fn valid_request_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|byte| byte.is_ascii_graphic())
}

pub fn request_id(value: Option<&str>) -> String {
    value
        .filter(|value| valid_request_id(value))
        .map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned)
}

pub fn forwarded_ip(value: &str) -> Option<&str> {
    value
        .split(',')
        .next()
        .map(str::trim)
        .filter(|value| value.parse::<std::net::IpAddr>().is_ok())
}

/// HTTP methods that may appear in metric labels. An extension method has one
/// shared label so that a caller cannot allocate arbitrarily many series.
pub fn method_label(method: &str) -> &str {
    match method {
        "GET" | "POST" | "PUT" | "DELETE" | "PATCH" | "HEAD" | "OPTIONS" | "CONNECT" | "TRACE" => {
            method
        }
        _ => "OTHER",
    }
}

#[derive(Serialize)]
pub struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: &'static str,
}

impl ErrorEnvelope {
    pub const fn new(code: &'static str, message: &'static str) -> Self {
        Self {
            error: ErrorBody { code, message },
        }
    }
}

pub const UNAUTHORIZED: (&str, &str) = ("unauthorized", "Authentication is required.");
pub const INTERNAL_ERROR: (&str, &str) = ("internal_error", "The request could not be completed.");
pub const RATE_LIMITED: (&str, &str) = ("rate_limited", "Too many requests. Try again later.");
