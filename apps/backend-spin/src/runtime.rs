mod metrics;

use std::{
    future::poll_fn,
    task::Poll,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use backend_core::{
    ErrorEnvelope, HTTP_TIMEOUT_SECONDS, HealthResponse, INTERNAL_ERROR, MAX_BODY_BYTES,
    OPENMETRICS_CONTENT_TYPE, RATE_LIMITED, UNAUTHORIZED, forwarded_ip,
    identity::{AccessTokenValidator, ME_QUERY, MeResponse, PublicUser, bearer_token},
    method_label,
    rate_limit::{RATE_LIMIT_QUERY, RateLimitCategory, RateWindow, scope_hash},
    request_id,
    telemetry::PdfOperationReport,
};
use futures_util::TryStreamExt;
use serde::Serialize;
use spin_sdk::{
    http::{IncomingRequest, Response},
    pg4::{Connection, DbValue, Decode, ParameterValue},
    variables,
};
use uuid::Uuid;

const LIVE: &str = "/health/live";
const READY: &str = "/health/ready";
const ME: &str = "/api/v1/auth/me";
const TELEMETRY: &str = "/api/v1/telemetry/pdf-operations";
const METRICS: &str = "/metrics";

struct RequestInfo {
    id: String,
    method: String,
    path: String,
    headers: Vec<(String, Vec<u8>)>,
}

impl RequestInfo {
    fn new(request: &IncomingRequest) -> Self {
        let path = request.path_with_query().unwrap_or_default();
        let headers = request.headers().entries();
        let id = request_id(header_value(&headers, "x-request-id"));
        Self {
            id,
            method: request.method().to_string(),
            path: path.split('?').next().unwrap_or_default().to_owned(),
            headers,
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        header_value(&self.headers, name)
    }

    fn route(&self) -> &str {
        match self.path.as_str() {
            LIVE | READY | ME | TELEMETRY | METRICS => &self.path,
            _ => "unmatched",
        }
    }
}

fn header_value<'a>(headers: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| std::str::from_utf8(value).ok())
}

pub(super) async fn handle(request: IncomingRequest) -> Response {
    let started = Instant::now();
    let info = RequestInfo::new(&request);
    let route = info.route();
    let method = method_label(&info.method);
    let deadline = started + Duration::from_secs(HTTP_TIMEOUT_SECONDS);
    let mut response = {
        use futures_util::{
            future::{Either, select},
            pin_mut,
        };
        let work = dispatch(&info, request);
        let timer = timeout_at(deadline);
        pin_mut!(work, timer);
        match select(work, timer).await {
            Either::Left((response, _)) => response,
            Either::Right(((), _)) => Response::new(408, ()),
        }
    };
    if info.path == ME {
        response.set_header("cache-control", "no-store, max-age=0");
        response.set_header("pragma", "no-cache");
    }
    if method == "HEAD" {
        response.body_mut().clear();
    }
    response.set_header("x-request-id", info.id.clone());
    response.set_header("x-robots-tag", "noindex, nofollow");
    let status = *response.status();
    let elapsed = started.elapsed().as_secs_f64();
    if metrics::record("http", method, route, &status.to_string(), elapsed).is_err() {
        log_failure(&info.id, "http_metrics_write_failed");
    }
    println!(
        "{}",
        serde_json::json!({
            "message": "http_request_completed", "request_id": info.id, "method": method,
            "route": route, "status": status, "duration_ms": elapsed * 1000.0
        })
    );
    response
}

async fn timeout_at(deadline: Instant) {
    use spin_executor::{CancelOnDropToken, push_waker_and_get_token};
    let mut timer: Option<CancelOnDropToken> = None;
    poll_fn(|context| {
        timer.take();
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Poll::Ready(());
        };
        let duration = u64::try_from(remaining.as_nanos()).unwrap_or(u64::MAX);
        let pollable = wasi::clocks::monotonic_clock::subscribe_duration(duration);
        timer = Some(push_waker_and_get_token(pollable, context.waker().clone()).into());
        Poll::Pending
    })
    .await;
}

async fn dispatch(info: &RequestInfo, request: IncomingRequest) -> Response {
    let route = info.route();
    match (info.method.as_str(), route) {
        ("GET" | "HEAD", LIVE) => json(200, &HealthResponse::live()),
        ("GET" | "HEAD", READY) => readiness(),
        ("GET" | "HEAD", ME) => me(info),
        ("GET" | "HEAD", METRICS) => metrics::scrape().map_or_else(
            |_| {
                log_failure(&info.id, "metrics_encoding_failed");
                Response::new(500, ())
            },
            |body| {
                Response::builder()
                    .status(200)
                    .header("content-type", OPENMETRICS_CONTENT_TYPE)
                    .body(body)
                    .build()
            },
        ),
        ("POST", TELEMETRY) => telemetry(info, request).await,
        (_, "unmatched") => Response::new(404, ()),
        (_, TELEMETRY) => Response::builder()
            .status(405)
            .header("allow", "POST")
            .build(),
        _ => Response::builder()
            .status(405)
            .header("allow", "GET,HEAD")
            .build(),
    }
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn readiness() -> Response {
    let ready = database()
        .and_then(|db| {
            db.query("SELECT 1", &[])
                .map_err(|_| anyhow::anyhow!("query failed"))
        })
        .is_ok();
    let started = variables::get("started_at_unix")
        .ok()
        .and_then(|value| value.parse::<u64>().ok());
    let ready = ready && started.is_some() && validator().is_ok();
    let uptime = now_epoch().saturating_sub(started.unwrap_or_else(now_epoch));
    json(
        if ready { 200 } else { 503 },
        &HealthResponse::ready(ready, uptime),
    )
}

fn database() -> anyhow::Result<Connection> {
    let address = variables::get("database_url")
        .map_err(|_| anyhow::anyhow!("database configuration unavailable"))?;
    Connection::open(&address).map_err(|_| anyhow::anyhow!("database connection failed"))
}

fn secret() -> anyhow::Result<String> {
    let secret = variables::get("jwt_secret")
        .map_err(|_| anyhow::anyhow!("auth configuration unavailable"))?;
    anyhow::ensure!(secret.len() >= 32, "invalid auth configuration");
    Ok(secret)
}

fn validator() -> anyhow::Result<AccessTokenValidator> {
    let secret = secret()?;
    let issuer = variables::get("jwt_issuer")
        .map_err(|_| anyhow::anyhow!("auth configuration unavailable"))?;
    let audience = variables::get("jwt_audience")
        .map_err(|_| anyhow::anyhow!("auth configuration unavailable"))?;
    anyhow::ensure!(
        !issuer.is_empty() && !audience.is_empty(),
        "invalid auth configuration"
    );
    Ok(AccessTokenValidator::new(
        secret.as_bytes(),
        &issuer,
        &audience,
    ))
}

fn me(info: &RequestInfo) -> Response {
    let Some(token) = info.header("authorization").and_then(bearer_token) else {
        return error(401, UNAUTHORIZED);
    };
    let Ok(validator) = validator() else {
        return error(
            503,
            (
                "auth_unavailable",
                "Authentication is temporarily unavailable.",
            ),
        );
    };
    let Ok(claims) = validator.decode(token) else {
        return error(401, UNAUTHORIZED);
    };
    let result = (|| {
        let result = database()?
            .query(
                ME_QUERY,
                &[
                    ParameterValue::Uuid(claims.sid.to_string()),
                    ParameterValue::Uuid(claims.sub.to_string()),
                    ParameterValue::Int32(claims.ver),
                ],
            )
            .map_err(|_| anyhow::anyhow!("session query failed"))?;
        let Some(row) = result.rows.first() else {
            return Ok::<_, anyhow::Error>(None);
        };
        let [DbValue::Uuid(id), email, verified, name, mfa] = row.as_slice() else {
            anyhow::bail!("unexpected identity row");
        };
        Ok(Some(MeResponse {
            user: PublicUser {
                id: Uuid::parse_str(id)?,
                email: String::decode(email)?,
                email_verified: bool::decode(verified)?,
                display_name: String::decode(name)?,
                mfa_required: bool::decode(mfa)?,
            },
        }))
    })();
    match result {
        Ok(Some(user)) => json(200, &user),
        Ok(None) => error(401, UNAUTHORIZED),
        Err(_) => {
            log_failure(&info.id, "auth_database_failed");
            error(500, INTERNAL_ERROR)
        }
    }
}

fn rate_limit(info: &RequestInfo) -> anyhow::Result<Option<u64>> {
    let window = RateWindow::new(RateLimitCategory::TelemetryIp, i64::try_from(now_epoch())?);
    let key = secret()?;
    let scope = info
        .header("x-forwarded-for")
        .and_then(forwarded_ip)
        .unwrap_or("unknown");
    let hash = scope_hash(key.as_bytes(), window.category, scope)?;
    let result = database()?
        .query(
            RATE_LIMIT_QUERY,
            &[
                ParameterValue::Binary(hash),
                ParameterValue::Str(window.category.to_owned()),
                ParameterValue::Int64(window.start),
                ParameterValue::Int64(window.expires),
            ],
        )
        .map_err(|_| anyhow::anyhow!("rate limit query failed"))?;
    let Some([DbValue::Int32(count)]) = result.rows.first().map(Vec::as_slice) else {
        anyhow::bail!("unexpected rate limit result");
    };
    Ok((*count > window.limit).then_some(window.retry_after))
}

async fn telemetry(info: &RequestInfo, request: IncomingRequest) -> Response {
    if !info.header("content-type").is_some_and(json_content_type) {
        return text(
            415,
            "Expected request with `Content-Type: application/json`",
        );
    }
    if info
        .header("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .is_some_and(|length| length > MAX_BODY_BYTES)
    {
        return Response::new(413, ());
    }
    let mut stream = request.into_body_stream();
    let mut body = Vec::new();
    loop {
        match stream.try_next().await {
            Ok(Some(chunk)) if chunk.len() <= MAX_BODY_BYTES - body.len() => body.extend(chunk),
            Ok(Some(_)) => return Response::new(413, ()),
            Ok(None) => break,
            Err(_) => return Response::new(400, ()),
        }
    }
    let report: PdfOperationReport = match serde_json::from_slice(&body) {
        Ok(report) => report,
        Err(error) if error.is_data() => {
            return text(
                422,
                "Failed to deserialize the JSON body into the target type",
            );
        }
        Err(_) => return text(400, "Failed to parse the request body as JSON"),
    };
    match rate_limit(info) {
        Ok(Some(seconds)) => {
            let mut response = error(429, RATE_LIMITED);
            response.set_header("retry-after", seconds.to_string());
            return response;
        }
        Ok(None) => {}
        Err(_) => {
            log_failure(&info.id, "rate_limit_failed");
            return error(500, INTERNAL_ERROR);
        }
    }
    if !report.valid_duration() {
        return Response::new(400, ());
    }
    if metrics::record(
        "pdf",
        report.operation.as_label(),
        "",
        report.status.as_label(),
        report.duration_seconds(),
    )
    .is_err()
    {
        log_failure(&info.id, "pdf_metrics_write_failed");
        return Response::new(503, ());
    }
    println!(
        "{}",
        serde_json::json!({
            "message": "pdf_operation_reported", "request_id": info.id, "operation": report.operation.as_label(),
            "status": report.status.as_label(), "duration_ms": report.duration_ms,
        })
    );
    Response::new(202, ())
}

fn json_content_type(content_type: &str) -> bool {
    content_type.parse::<mime::Mime>().is_ok_and(|value| {
        value.type_() == mime::APPLICATION
            && (value.subtype() == mime::JSON || value.suffix() == Some(mime::JSON))
    })
}

fn json(status: u16, value: &impl Serialize) -> Response {
    match serde_json::to_vec(value) {
        Ok(body) => Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(body)
            .build(),
        Err(_) => Response::new(500, ()),
    }
}

fn text(status: u16, body: &str) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(body)
        .build()
}

fn error(status: u16, (code, message): (&'static str, &'static str)) -> Response {
    json(status, &ErrorEnvelope::new(code, message))
}

fn log_failure(request_id: &str, message: &str) {
    eprintln!(
        "{}",
        serde_json::json!({"message": message, "request_id": request_id, "level": "ERROR"})
    );
}
