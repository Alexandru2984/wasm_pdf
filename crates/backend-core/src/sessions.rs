//! Shared opaque session credentials, JWT issuance, cookie policy and SQL contracts.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cookie::{Cookie, SameSite};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::identity::{AccessClaims, PublicUser};

pub const SESSION_COOKIE: &str = "pdf_editor_session";
pub const CSRF_HEADER: &str = "x-csrf-token";
pub const INVALID_CSRF: (&str, &str) = ("invalid_csrf", "The CSRF token is missing or invalid.");
pub const NOT_FOUND: (&str, &str) = ("not_found", "The requested resource does not exist.");
pub const SELF_REVOKE: &str = "Use the logout endpoint to revoke the current session.";
pub const INVALID_DISPLAY_NAME: &str = "Display name must contain between 2 and 80 characters.";

pub const REFRESH_LOOKUP: &str = r"SELECT s.id, s.csrf_token_hash, u.id, u.email,
        u.email_verified_at IS NOT NULL, u.display_name, u.mfa_required, u.status, u.token_version
    FROM sessions s JOIN users u ON u.id = s.user_id
    WHERE s.token_hash = $1 AND s.revoked_at IS NULL
      AND s.expires_at > now() AND s.idle_expires_at > now()";

pub const ROTATE_SESSION: &str = "SELECT * FROM public.auth_rotate_session($1,$2,$3,$4,$5,$6,$7,$8,to_timestamp($9::bigint),to_timestamp($10::bigint),$11,$12,$13)";
pub const LOGOUT_SESSION: &str = "SELECT public.auth_logout_session($1,$2,$3,$4,$5)";
pub const REVOKE_SESSION: &str = "SELECT public.auth_revoke_session($1,$2,$3,$4,$5,$6,$7)";
pub const REVOKE_OTHERS: &str = "SELECT public.auth_revoke_other_sessions($1,$2,$3,$4,$5,$6)";
pub const UPDATE_PROFILE: &str = "SELECT * FROM public.auth_update_profile($1,$2,$3,$4,$5,$6,$7)";

/// Result of a transaction attempting to revoke another session.
pub enum RevokeOutcome {
    Revoked,
    CurrentSession,
    Unauthorized,
    Missing,
}

impl RevokeOutcome {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "revoked" => Some(Self::Revoked),
            "current_session" => Some(Self::CurrentSession),
            "unauthorized" => Some(Self::Unauthorized),
            "missing" => Some(Self::Missing),
            _ => None,
        }
    }
}

/// Transport-neutral result: epoch microseconds preserve `PostgreSQL` precision
/// through Spin's typed integer interface and native `SQLx`.
pub const LIST_SESSIONS: &str = r"SELECT s.id, s.id = $1 AS current, s.user_agent,
       host(s.ip_address),
       (extract(epoch FROM s.created_at) * 1000000)::bigint,
       (extract(epoch FROM s.last_seen_at) * 1000000)::bigint,
       (extract(epoch FROM s.expires_at) * 1000000)::bigint,
       (extract(epoch FROM s.idle_expires_at) * 1000000)::bigint
    FROM sessions s
    WHERE s.user_id = $2 AND s.revoked_at IS NULL
      AND s.expires_at > now() AND s.idle_expires_at > now()
      AND EXISTS (
          SELECT 1 FROM sessions actor JOIN users u ON u.id = actor.user_id
          WHERE actor.id = $1 AND u.id = $2 AND u.token_version = $3 AND u.status = 'active'
            AND actor.revoked_at IS NULL AND actor.expires_at > now() AND actor.idle_expires_at > now()
      )
    ORDER BY current DESC, s.last_seen_at DESC, s.id";

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_in: i64,
    pub csrf_token: String,
    pub user: PublicUser,
}

pub struct SessionBundle {
    pub response: AuthResponse,
    pub session_token: String,
    pub session_id: Uuid,
}

pub struct PreparedSession {
    pub bundle: SessionBundle,
    pub expires_at: OffsetDateTime,
    pub idle_expires_at: OffsetDateTime,
}

#[derive(Clone, Copy)]
pub struct SessionPolicy {
    pub access_token_seconds: i64,
    pub session_days: i64,
    pub cookie_secure: bool,
}

impl SessionPolicy {
    pub fn new(access_token_seconds: i64, session_days: i64, cookie_secure: bool) -> Option<Self> {
        ((60..=3600).contains(&access_token_seconds) && (1..=90).contains(&session_days)).then_some(
            Self {
                access_token_seconds,
                session_days,
                cookie_secure,
            },
        )
    }
}

#[derive(Clone)]
pub struct SessionIssuer {
    encoding_key: EncodingKey,
    issuer: String,
    audience: String,
    pub policy: SessionPolicy,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionIssueError {
    #[error("could not generate session credentials")]
    Entropy,
    #[error("could not sign access token")]
    Signing,
}

impl SessionIssuer {
    pub fn new(secret: &[u8], issuer: &str, audience: &str, policy: SessionPolicy) -> Self {
        #[cfg(target_os = "wasi")]
        crate::identity::wasi_crypto::install();
        Self {
            encoding_key: EncodingKey::from_secret(secret),
            issuer: issuer.to_owned(),
            audience: audience.to_owned(),
            policy,
        }
    }

    /// # Errors
    /// Returns an error when random credentials or the signed token cannot be generated.
    pub fn prepare(
        &self,
        user: PublicUser,
        token_version: i32,
    ) -> Result<PreparedSession, SessionIssueError> {
        let session_id = Uuid::new_v4();
        let session_token = random_token().map_err(|_| SessionIssueError::Entropy)?;
        let csrf_token = random_token().map_err(|_| SessionIssueError::Entropy)?;
        let now = OffsetDateTime::now_utc();
        let expires_at = now + Duration::days(self.policy.session_days);
        let idle_expires_at = now + Duration::days(7.min(self.policy.session_days));
        let claims = AccessClaims {
            sub: user.id,
            sid: session_id,
            ver: token_version,
            iss: self.issuer.clone(),
            aud: self.audience.clone(),
            iat: now.unix_timestamp(),
            exp: (now + Duration::seconds(self.policy.access_token_seconds)).unix_timestamp(),
            jti: Uuid::new_v4(),
        };
        let access_token = encode(&Header::new(Algorithm::HS256), &claims, &self.encoding_key)
            .map_err(|_| SessionIssueError::Signing)?;
        Ok(PreparedSession {
            bundle: SessionBundle {
                response: AuthResponse {
                    access_token,
                    token_type: "Bearer",
                    expires_in: self.policy.access_token_seconds,
                    csrf_token,
                    user,
                },
                session_token,
                session_id,
            },
            expires_at,
            idle_expires_at,
        })
    }
}

/// # Errors
/// Returns an error if the runtime cannot supply cryptographic randomness.
pub fn random_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

pub fn csrf_matches(stored_hash: &[u8], supplied_hash: &[u8]) -> bool {
    bool::from(stored_hash.ct_eq(supplied_hash))
}

pub fn csrf_token(value: &str) -> Option<&str> {
    (!value.is_empty() && value.len() <= 128).then_some(value)
}

fn cookie_builder(token: String, secure: bool) -> cookie::CookieBuilder<'static> {
    Cookie::build((SESSION_COOKIE, token))
        .path("/api/v1/auth")
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(secure)
}

pub fn session_cookie(token: String, policy: SessionPolicy) -> Cookie<'static> {
    cookie_builder(token, policy.cookie_secure)
        .max_age(Duration::days(policy.session_days))
        .build()
}

pub fn removal_cookie(secure: bool) -> Cookie<'static> {
    cookie_builder(String::new(), secure).build()
}

#[derive(Debug, Deserialize)]
pub struct UpdateProfileRequest {
    pub display_name: String,
}

/// # Errors
/// Returns the common validation message for invalid display names.
pub fn validate_display_name(value: &str) -> Result<&str, &'static str> {
    let trimmed = value.trim();
    if !(2..=80).contains(&trimmed.chars().count()) || trimmed.chars().any(char::is_control) {
        return Err(INVALID_DISPLAY_NAME);
    }
    Ok(trimmed)
}

pub fn truncate(value: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[derive(Debug, Serialize)]
pub struct SessionSummary {
    pub id: Uuid,
    pub current: bool,
    pub user_agent: Option<String>,
    pub ip_address: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub idle_expires_at: OffsetDateTime,
}

impl SessionSummary {
    /// # Errors
    /// Returns an error if a database timestamp is outside the supported time range.
    pub fn from_micros(
        id: Uuid,
        current: bool,
        user_agent: Option<String>,
        ip_address: Option<String>,
        timestamps: [i64; 4],
    ) -> Result<Self, time::error::ComponentRange> {
        fn timestamp(micros: i64) -> Result<OffsetDateTime, time::error::ComponentRange> {
            OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1000)
        }
        let [created, seen, expires, idle] = timestamps;
        Ok(Self {
            id,
            current,
            user_agent,
            ip_address,
            created_at: timestamp(created)?,
            last_seen_at: timestamp(seen)?,
            expires_at: timestamp(expires)?,
            idle_expires_at: timestamp(idle)?,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct SessionListResponse {
    pub sessions: Vec<SessionSummary>,
}

/// Resolve the last session cookie, matching the native `CookieJar`'s handling
/// of repeated Cookie headers and percent-encoded cookie values.
pub fn session_from_cookies<'a>(headers: impl Iterator<Item = &'a str>) -> Option<String> {
    headers
        .flat_map(Cookie::split_parse_encoded)
        .filter_map(Result::ok)
        .filter(|cookie| cookie.name() == SESSION_COOKIE)
        .last()
        .map(|cookie| cookie.value().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::AccessTokenValidator;

    #[test]
    fn issued_session_uses_shared_jwt_and_cookie_policy() {
        let policy = SessionPolicy::new(600, 14, true).unwrap();
        let secret = b"fixture-session-secret-0123456789";
        let issuer = SessionIssuer::new(secret, "issuer", "audience", policy);
        let id = Uuid::new_v4();
        let user = PublicUser {
            id,
            email: "fixture@example.test".to_owned(),
            email_verified: false,
            display_name: "Fixture".to_owned(),
            mfa_required: false,
        };
        let prepared = issuer.prepare(user, 3).unwrap();
        let bundle = prepared.bundle;
        let claims = AccessTokenValidator::new(secret, "issuer", "audience")
            .decode(&bundle.response.access_token)
            .unwrap();
        assert_eq!(
            (claims.sub, claims.sid, claims.ver),
            (id, bundle.session_id, 3)
        );
        assert_eq!(claims.exp - claims.iat, 600);
        assert!(prepared.expires_at > prepared.idle_expires_at);
        assert_ne!(bundle.session_token, bundle.response.csrf_token);
        let cookie = session_cookie(bundle.session_token.clone(), policy);
        assert_eq!(cookie.name(), SESSION_COOKIE);
        assert_eq!(cookie.path(), Some("/api/v1/auth"));
        assert_eq!(cookie.secure(), Some(true));
        assert_eq!(cookie.http_only(), Some(true));
        assert_eq!(cookie.same_site(), Some(SameSite::Strict));
        assert_eq!(cookie.max_age(), Some(Duration::days(14)));
        let mut removed = removal_cookie(true);
        removed.make_removal();
        assert_eq!(removed.max_age(), Some(Duration::ZERO));
        assert_eq!(removed.value(), "");
        assert!(SessionPolicy::new(59, 14, true).is_none());
        assert!(SessionPolicy::new(600, 91, true).is_none());
    }

    #[test]
    fn repeated_cookies_and_csrf_follow_existing_contract() {
        assert_eq!(
            session_from_cookies(
                [
                    "pdf_editor_session=first; other=hello",
                    "pdf_editor_session=last%2Dtoken"
                ]
                .into_iter()
            ),
            Some("last-token".to_owned())
        );
        assert!(session_from_cookies(["irrelevant=token"].into_iter()).is_none());
        assert!(csrf_matches(&token_hash("csrf"), &token_hash("csrf")));
        assert!(!csrf_matches(&token_hash("csrf"), &token_hash("other")));
        assert!(csrf_token("").is_none());
        assert_eq!(validate_display_name("  Știință  "), Ok("Știință"));
    }
}
