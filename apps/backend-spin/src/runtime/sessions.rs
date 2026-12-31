//! Session lifecycle adapter. Every database mutation runs as one atomic,
//! invoker-privileged `PostgreSQL` function shared with Axum.

use backend_core::{
    INTERNAL_ERROR, UNAUTHORIZED, forwarded_ip,
    identity::{MeResponse, PublicUser},
    rate_limit::RateLimitCategory,
    sessions::{
        CSRF_HEADER, INVALID_CSRF, LIST_SESSIONS, LOGOUT_SESSION, NOT_FOUND, REFRESH_LOOKUP,
        REVOKE_OTHERS, REVOKE_SESSION, ROTATE_SESSION, RevokeOutcome, SELF_REVOKE,
        SessionListResponse, SessionSummary, UPDATE_PROFILE, UpdateProfileRequest, csrf_matches,
        csrf_token, removal_cookie, session_cookie, session_from_cookies, token_hash, truncate,
        validate_display_name,
    },
};
use spin_sdk::{
    http::{IncomingRequest, Response},
    pg4::{DbValue, Decode, ParameterValue, RowSet},
};
use uuid::Uuid;

use super::{
    AUTH_UNAVAILABLE, RequestInfo, SESSION_PREFIX, active_profile, actor_params, bearer, claims,
    database, enforce_rate, error, json, log_failure, public_user, read_json, session_issuer,
    session_policy,
};

type HttpResult<T> = Result<T, Response>;

fn db_result<T>(info: &RequestInfo, result: anyhow::Result<T>) -> HttpResult<T> {
    result.map_err(|_| {
        log_failure(&info.id, "session_database_failed");
        error(500, INTERNAL_ERROR)
    })
}

fn query(statement: &str, params: &[ParameterValue]) -> anyhow::Result<RowSet> {
    database()?
        .query(statement, params)
        .map_err(|_| anyhow::anyhow!("session query failed"))
}

fn optional_text(value: Option<&str>) -> ParameterValue {
    value.map_or(ParameterValue::DbNull, |value| {
        ParameterValue::Str(value.to_owned())
    })
}

fn uuid_param(value: Uuid) -> ParameterValue {
    ParameterValue::Uuid(value.to_string())
}

fn audit_params(info: &RequestInfo) -> [ParameterValue; 3] {
    [
        uuid_param(Uuid::new_v4()),
        optional_text(info.header("x-forwarded-for").and_then(forwarded_ip)),
        optional_text(info.header("user-agent").map(|value| truncate(value, 512))),
    ]
}

fn session_credentials(
    info: &RequestInfo,
    category: RateLimitCategory,
) -> HttpResult<(Vec<u8>, Vec<u8>)> {
    let token = session_from_cookies(
        info.headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
            .filter_map(|(_, value)| std::str::from_utf8(value).ok()),
    )
    .ok_or_else(|| error(401, UNAUTHORIZED))?;
    enforce_rate(info, category, &token)?;
    let csrf = info
        .header(CSRF_HEADER)
        .and_then(csrf_token)
        .ok_or_else(|| error(403, INVALID_CSRF))?;
    Ok((token_hash(&token), token_hash(csrf)))
}

fn validate_bool(info: &RequestInfo, rows: &RowSet) -> HttpResult<bool> {
    match rows.rows.first().map(Vec::as_slice) {
        Some([DbValue::Boolean(value)]) => Ok(*value),
        _ => db_result(info, Err(anyhow::anyhow!("unexpected session result"))),
    }
}

struct RefreshRecord {
    old_id: Uuid,
    csrf_hash: Vec<u8>,
    user: PublicUser,
    status: String,
    version: i32,
}

fn refresh_record(row: &[DbValue]) -> anyhow::Result<RefreshRecord> {
    let [
        DbValue::Uuid(old_id),
        csrf,
        DbValue::Uuid(id),
        email,
        verified,
        name,
        mfa,
        status,
        version,
    ] = row
    else {
        anyhow::bail!("unexpected refresh row");
    };
    Ok(RefreshRecord {
        old_id: Uuid::parse_str(old_id)?,
        csrf_hash: Vec::<u8>::decode(csrf)?,
        user: PublicUser {
            id: Uuid::parse_str(id)?,
            email: String::decode(email)?,
            email_verified: bool::decode(verified)?,
            display_name: String::decode(name)?,
            mfa_required: bool::decode(mfa)?,
        },
        status: String::decode(status)?,
        version: i32::decode(version)?,
    })
}

pub(super) fn refresh(info: &RequestInfo) -> HttpResult<Response> {
    let (old_token, old_csrf) = session_credentials(info, RateLimitCategory::RefreshSession)?;
    let issuer = session_issuer().map_err(|_| error(503, AUTH_UNAVAILABLE))?;
    let result = db_result(
        info,
        query(REFRESH_LOOKUP, &[ParameterValue::Binary(old_token.clone())]),
    )?;
    let row = result
        .rows
        .first()
        .ok_or_else(|| error(401, UNAUTHORIZED))?;
    let current = db_result(info, refresh_record(row))?;
    if !csrf_matches(&current.csrf_hash, &old_csrf) {
        return Err(error(403, INVALID_CSRF));
    }
    if current.status != "active" {
        return Err(error(401, UNAUTHORIZED));
    }
    let user_id = current.user.id;
    let mut prepared = issuer.prepare(current.user, current.version).map_err(|_| {
        log_failure(&info.id, "session_issuance_failed");
        error(500, INTERNAL_ERROR)
    })?;
    let [audit_id, ip, agent] = audit_params(info);
    let result = db_result(
        info,
        query(
            ROTATE_SESSION,
            &[
                uuid_param(current.old_id),
                uuid_param(user_id),
                ParameterValue::Int32(current.version),
                ParameterValue::Binary(old_token),
                ParameterValue::Binary(old_csrf),
                uuid_param(prepared.bundle.session_id),
                ParameterValue::Binary(token_hash(&prepared.bundle.session_token)),
                ParameterValue::Binary(token_hash(&prepared.bundle.response.csrf_token)),
                ParameterValue::Int64(prepared.expires_at.unix_timestamp()),
                ParameterValue::Int64(prepared.idle_expires_at.unix_timestamp()),
                audit_id,
                ip,
                agent,
            ],
        ),
    )?;
    let row = result
        .rows
        .first()
        .ok_or_else(|| error(401, UNAUTHORIZED))?;
    prepared.bundle.response.user = db_result(info, public_user(row))?;
    let cookie = session_cookie(prepared.bundle.session_token, issuer.policy);
    let mut response = json(200, &prepared.bundle.response);
    response.set_header("set-cookie", cookie.encoded().to_string());
    Ok(response)
}

pub(super) fn logout(info: &RequestInfo) -> HttpResult<Response> {
    let (token, csrf) = session_credentials(info, RateLimitCategory::LogoutSession)?;
    let policy = session_policy().map_err(|_| error(503, AUTH_UNAVAILABLE))?;
    let [audit_id, ip, agent] = audit_params(info);
    let result = db_result(
        info,
        query(
            LOGOUT_SESSION,
            &[
                ParameterValue::Binary(token),
                ParameterValue::Binary(csrf),
                audit_id,
                ip,
                agent,
            ],
        ),
    )?;
    if !validate_bool(info, &result)? {
        return Err(error(403, INVALID_CSRF));
    }
    let mut cookie = removal_cookie(policy.cookie_secure);
    cookie.make_removal();
    let mut response = Response::new(204, ());
    response.set_header("set-cookie", cookie.encoded().to_string());
    Ok(response)
}

fn session_summary(row: &[DbValue]) -> anyhow::Result<SessionSummary> {
    let [
        DbValue::Uuid(id),
        current,
        agent,
        ip,
        created,
        seen,
        expires,
        idle,
    ] = row
    else {
        anyhow::bail!("unexpected session row");
    };
    Ok(SessionSummary::from_micros(
        Uuid::parse_str(id)?,
        bool::decode(current)?,
        Option::<String>::decode(agent)?,
        Option::<String>::decode(ip)?,
        [
            i64::decode(created)?,
            i64::decode(seen)?,
            i64::decode(expires)?,
            i64::decode(idle)?,
        ],
    )?)
}

pub(super) fn list(info: &RequestInfo) -> HttpResult<Response> {
    let claims = claims(bearer(info)?)?;
    let result = db_result(info, query(LIST_SESSIONS, &actor_params(&claims)))?;
    if result.rows.is_empty() {
        return Err(error(401, UNAUTHORIZED));
    }
    let sessions = db_result(
        info,
        result
            .rows
            .iter()
            .map(|row| session_summary(row))
            .collect::<anyhow::Result<Vec<_>>>(),
    )?;
    Ok(json(200, &SessionListResponse { sessions }))
}

pub(super) fn revoke_one(info: &RequestInfo) -> HttpResult<Response> {
    let segment = info.path.strip_prefix(SESSION_PREFIX).unwrap_or_default();
    let target = percent_encoding::percent_decode_str(segment)
        .decode_utf8()
        .ok()
        .and_then(|value| Uuid::parse_str(&value).ok())
        .ok_or_else(|| super::text(400, "Invalid URL: Cannot parse session_id as UUID"))?;
    let token = bearer(info)?;
    enforce_rate(info, RateLimitCategory::LogoutSession, token)?;
    let claims = claims(token)?;
    let [sid, user, version] = actor_params(&claims);
    let [audit_id, ip, agent] = audit_params(info);
    let result = db_result(
        info,
        query(
            REVOKE_SESSION,
            &[sid, user, version, uuid_param(target), audit_id, ip, agent],
        ),
    )?;
    match result.rows.first().map(Vec::as_slice) {
        Some([DbValue::Str(outcome)]) => match RevokeOutcome::parse(outcome) {
            Some(RevokeOutcome::Revoked) => Ok(Response::new(204, ())),
            Some(RevokeOutcome::CurrentSession) => {
                Err(error(400, ("invalid_request", SELF_REVOKE)))
            }
            Some(RevokeOutcome::Unauthorized) => Err(error(401, UNAUTHORIZED)),
            Some(RevokeOutcome::Missing) => Err(error(404, NOT_FOUND)),
            None => db_result(info, Err(anyhow::anyhow!("unknown revocation outcome"))),
        },
        _ => db_result(info, Err(anyhow::anyhow!("unexpected revocation result"))),
    }
}

pub(super) fn revoke_others(info: &RequestInfo) -> HttpResult<Response> {
    let token = bearer(info)?;
    enforce_rate(info, RateLimitCategory::LogoutSession, token)?;
    let claims = claims(token)?;
    let [sid, user, version] = actor_params(&claims);
    let [audit_id, ip, agent] = audit_params(info);
    let result = db_result(
        info,
        query(REVOKE_OTHERS, &[sid, user, version, audit_id, ip, agent]),
    )?;
    if validate_bool(info, &result)? {
        Ok(Response::new(204, ()))
    } else {
        Err(error(401, UNAUTHORIZED))
    }
}

pub(super) async fn profile(info: &RequestInfo, request: IncomingRequest) -> HttpResult<Response> {
    let request: UpdateProfileRequest = read_json(info, request).await?;
    let token = bearer(info)?;
    enforce_rate(info, RateLimitCategory::AccountMutation, token)?;
    let claims = claims(token)?;
    let name = match validate_display_name(&request.display_name) {
        Ok(name) => name,
        Err(message) => {
            if db_result(info, active_profile(&claims))?.is_none() {
                return Err(error(401, UNAUTHORIZED));
            }
            return Err(error(400, ("invalid_request", message)));
        }
    };
    let [sid, user, version] = actor_params(&claims);
    let [audit_id, ip, agent] = audit_params(info);
    let result = db_result(
        info,
        query(
            UPDATE_PROFILE,
            &[
                sid,
                user,
                version,
                ParameterValue::Str(name.to_owned()),
                audit_id,
                ip,
                agent,
            ],
        ),
    )?;
    let row = result
        .rows
        .first()
        .ok_or_else(|| error(401, UNAUTHORIZED))?;
    let user = db_result(info, public_user(row))?;
    Ok(json(200, &MeResponse { user }))
}
