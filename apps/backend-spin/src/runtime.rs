mod metrics;
mod sessions;

use std::{
    future::poll_fn,
    task::Poll,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use backend_core::{
    ErrorEnvelope, HTTP_TIMEOUT_SECONDS, HealthResponse, INTERNAL_ERROR, MAX_BODY_BYTES,
    OPENMETRICS_CONTENT_TYPE, RATE_LIMITED, UNAUTHORIZED, forwarded_ip,
    identity::{
        AccessClaims, AccessTokenValidator, ME_QUERY, MeResponse, PublicUser, bearer_token,
    },
    method_label,
    rate_limit::{RATE_LIMIT_QUERY, RateLimitCategory, RateWindow, scope_hash},
    request_id,
    sessions::{SessionIssuer, SessionPolicy},
    telemetry::PdfOperationReport,
};
use futures_util::TryStreamExt;
use serde::{Serialize, de::DeserializeOwned};
use spin_sdk::{
    http::{IncomingRequest, Response},
    pg4::{Connection, DbValue, Decode, ParameterValue},
    variables,
};
use uuid::Uuid;

const LIVE: &str = "/health/live";
const READY: &str = "/health/ready";
const ME: &str = "/api/v1/auth/me";
const REFRESH: &str = "/api/v1/auth/refresh";
const LOGOUT: &str = "/api/v1/auth/logout";
const PROFILE: &str = "/api/v1/auth/profile";
const SESSION_LIST: &str = "/api/v1/auth/sessions";
const SESSION_ITEM: &str = "/api/v1/auth/sessions/{session_id}";
const REVOKE_OTHERS: &str = "/api/v1/auth/sessions/others/revoke";
const SESSION_PREFIX: &str = "/api/v1/auth/sessions/";
const AUTH_UNAVAILABLE: (&str, &str) = (
    "auth_unavailable",
    "Authentication is temporarily unavailable.",
);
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
            LIVE | READY | ME | REFRESH | LOGOUT | PROFILE | SESSION_LIST | REVOKE_OTHERS
            | TELEMETRY | METRICS => &self.path,
            path if path
                .strip_prefix(SESSION_PREFIX)
                .is_some_and(|segment| !segment.is_empty() && !segment.contains('/')) =>
            {
                SESSION_ITEM
            }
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
    if route.starts_with("/api/v1/auth/") {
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
        ("GET" | "HEAD", SESSION_LIST) => sessions::list(info).unwrap_or_else(|response| response),
        ("POST", REFRESH) => sessions::refresh(info).unwrap_or_else(|response| response),
        ("POST", LOGOUT) => sessions::logout(info).unwrap_or_else(|response| response),
        ("POST", REVOKE_OTHERS) => {
            sessions::revoke_others(info).unwrap_or_else(|response| response)
        }
        ("DELETE", SESSION_ITEM) => sessions::revoke_one(info).unwrap_or_else(|response| response),
        ("PUT", PROFILE) => sessions::profile(info, request)
            .await
            .unwrap_or_else(|response| response),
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
        (_, PROFILE) => Response::builder()
            .status(405)
            .header("allow", "PUT")
            .build(),
        (_, SESSION_ITEM) => Response::builder()
            .status(405)
            .header("allow", "DELETE")
            .build(),
        (_, TELEMETRY | REFRESH | LOGOUT | REVOKE_OTHERS) => Response::builder()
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
    let ready = ready && started.is_some() && session_issuer().is_ok();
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

fn auth_keys() -> anyhow::Result<(String, String, String)> {
    let secret = secret()?;
    let issuer = variables::get("jwt_issuer")
        .map_err(|_| anyhow::anyhow!("auth configuration unavailable"))?;
    let audience = variables::get("jwt_audience")
        .map_err(|_| anyhow::anyhow!("auth configuration unavailable"))?;
    anyhow::ensure!(
        !issuer.is_empty() && !audience.is_empty(),
        "invalid auth configuration"
    );
    Ok((secret, issuer, audience))
}

fn validator() -> anyhow::Result<AccessTokenValidator> {
    let (secret, issuer, audience) = auth_keys()?;
    Ok(AccessTokenValidator::new(
        secret.as_bytes(),
        &issuer,
        &audience,
    ))
}

fn session_policy() -> anyhow::Result<SessionPolicy> {
    let access = variables::get("access_token_seconds")?.parse::<i64>()?;
    let days = variables::get("session_days")?.parse::<i64>()?;
    let secure = match variables::get("cookie_secure")?
        .to_ascii_lowercase()
        .as_str()
    {
        "true" | "1" => true,
        "false" | "0" => false,
        _ => anyhow::bail!("invalid cookie configuration"),
    };
    SessionPolicy::new(access, days, secure)
        .ok_or_else(|| anyhow::anyhow!("invalid session configuration"))
}

fn session_issuer() -> anyhow::Result<SessionIssuer> {
    let (secret, issuer, audience) = auth_keys()?;
    Ok(SessionIssuer::new(
        secret.as_bytes(),
        &issuer,
        &audience,
        session_policy()?,
    ))
}

fn bearer(info: &RequestInfo) -> Result<&str, Response> {
    info.header("authorization")
        .and_then(bearer_token)
        .ok_or_else(|| error(401, UNAUTHORIZED))
}

fn claims(token: &str) -> Result<AccessClaims, Response> {
    let validator = validator().map_err(|_| error(503, AUTH_UNAVAILABLE))?;
    validator
        .decode(token)
        .map_err(|_| error(401, UNAUTHORIZED))
}

fn public_user(row: &[DbValue]) -> anyhow::Result<PublicUser> {
    let [DbValue::Uuid(id), email, verified, name, mfa] = row else {
        anyhow::bail!("unexpected identity row");
    };
    Ok(PublicUser {
        id: Uuid::parse_str(id)?,
        email: String::decode(email)?,
        email_verified: bool::decode(verified)?,
        display_name: String::decode(name)?,
        mfa_required: bool::decode(mfa)?,
    })
}

fn actor_params(claims: &AccessClaims) -> [ParameterValue; 3] {
    [
        ParameterValue::Uuid(claims.sid.to_string()),
        ParameterValue::Uuid(claims.sub.to_string()),
        ParameterValue::Int32(claims.ver),
    ]
}

fn active_profile(claims: &AccessClaims) -> anyhow::Result<Option<PublicUser>> {
    let result = database()?
        .query(ME_QUERY, &actor_params(claims))
        .map_err(|_| anyhow::anyhow!("session query failed"))?;
    result.rows.first().map(|row| public_user(row)).transpose()
}

fn me(info: &RequestInfo) -> Response {
    let claims = match bearer(info).and_then(claims) {
        Ok(claims) => claims,
        Err(response) => return response,
    };
    match active_profile(&claims) {
        Ok(Some(user)) => json(200, &MeResponse { user }),
        Ok(None) => error(401, UNAUTHORIZED),
        Err(_) => {
            log_failure(&info.id, "auth_database_failed");
            error(500, INTERNAL_ERROR)
        }
    }
}

fn rate_limit(category: RateLimitCategory, scope: &str) -> anyhow::Result<Option<u64>> {
    let window = RateWindow::new(category, i64::try_from(now_epoch())?);
    let key = secret()?;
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

async fn read_json<T: DeserializeOwned>(
    info: &RequestInfo,
    request: IncomingRequest,
) -> Result<T, Response> {
    if !info.header("content-type").is_some_and(json_content_type) {
        return Err(text(
            415,
            "Expected request with `Content-Type: application/json`",
        ));
    }
    if info
        .header("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .is_some_and(|length| length > MAX_BODY_BYTES)
    {
        return Err(Response::new(413, ()));
    }
    let mut stream = request.into_body_stream();
    let mut body = Vec::new();
    loop {
        match stream.try_next().await {
            Ok(Some(chunk)) if chunk.len() <= MAX_BODY_BYTES - body.len() => body.extend(chunk),
            Ok(Some(_)) => return Err(Response::new(413, ())),
            Ok(None) => break,
            Err(_) => return Err(Response::new(400, ())),
        }
    }
    serde_json::from_slice(&body).map_err(|error| {
        if error.is_data() {
            text(
                422,
                "Failed to deserialize the JSON body into the target type",
            )
        } else {
            text(400, "Failed to parse the request body as JSON")
        }
    })
}

fn enforce_rate(
    info: &RequestInfo,
    category: RateLimitCategory,
    scope: &str,
) -> Result<(), Response> {
    match rate_limit(category, scope) {
        Ok(Some(seconds)) => {
            let mut response = error(429, RATE_LIMITED);
            response.set_header("retry-after", seconds.to_string());
            Err(response)
        }
        Ok(None) => Ok(()),
        Err(_) => {
            log_failure(&info.id, "rate_limit_failed");
            Err(error(500, INTERNAL_ERROR))
        }
    }
}

async fn telemetry(info: &RequestInfo, request: IncomingRequest) -> Response {
    let report: PdfOperationReport = match read_json(info, request).await {
        Ok(report) => report,
        Err(response) => return response,
    };
    let scope = info
        .header("x-forwarded-for")
        .and_then(forwarded_ip)
        .unwrap_or("unknown");
    if let Err(response) = enforce_rate(info, RateLimitCategory::TelemetryIp, scope) {
        return response;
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
