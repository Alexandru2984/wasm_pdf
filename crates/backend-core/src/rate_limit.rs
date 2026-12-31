use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

pub const RATE_LIMIT_QUERY: &str = r"INSERT INTO rate_limit_buckets
       (scope_hash, category, window_start, request_count, expires_at)
       VALUES ($1, $2, to_timestamp($3::bigint), 1, to_timestamp($4::bigint))
       ON CONFLICT (scope_hash, category, window_start)
       DO UPDATE SET request_count = rate_limit_buckets.request_count + 1
       RETURNING request_count";

#[derive(Clone, Copy, Debug)]
pub enum RateLimitCategory {
    RegisterIp,
    RegisterIdentity,
    LoginIp,
    LoginIdentity,
    RefreshSession,
    LogoutSession,
    MfaCeremony,
    AccountMutation,
    RecoveryIp,
    RecoveryIdentity,
    RecoveryConfirm,
    TelemetryIp,
    StorageAccount,
    WebhookAccount,
    WebhookTest,
    AiAccount,
    AiGenerate,
    RagAccount,
    RagIndex,
    RagSearch,
}

impl RateLimitCategory {
    pub const fn policy(self) -> (&'static str, i32, i64) {
        match self {
            Self::RegisterIp => ("register_ip", 5, 3_600),
            Self::RegisterIdentity => ("register_identity", 3, 3_600),
            Self::LoginIp => ("login_ip", 30, 900),
            Self::LoginIdentity => ("login_identity", 10, 900),
            Self::RefreshSession => ("refresh_session", 60, 60),
            Self::LogoutSession => ("logout_session", 30, 60),
            Self::MfaCeremony => ("mfa_ceremony", 10, 300),
            Self::AccountMutation => ("account_mutation", 30, 300),
            Self::RecoveryIp => ("recovery_ip", 20, 3_600),
            Self::RecoveryIdentity => ("recovery_identity", 5, 3_600),
            Self::RecoveryConfirm => ("recovery_confirm", 10, 900),
            Self::RagAccount => ("rag_account", 120, 60),
            Self::RagIndex => ("rag_index", 20, 60),
            Self::RagSearch => ("rag_search", 30, 60),
            Self::AiAccount => ("ai_account", 120, 60),
            Self::AiGenerate => ("ai_generate", 12, 60),
            Self::WebhookAccount => ("webhook_account", 120, 60),
            Self::WebhookTest => ("webhook_test", 12, 60),
            Self::StorageAccount => ("storage_account", 120, 60),
            Self::TelemetryIp => ("telemetry_ip", 240, 60),
        }
    }
}

pub struct RateWindow {
    pub category: &'static str,
    pub limit: i32,
    pub start: i64,
    pub expires: i64,
    pub retry_after: u64,
}

impl RateWindow {
    pub fn new(category: RateLimitCategory, now: i64) -> Self {
        let (category, limit, seconds) = category.policy();
        let start = now.div_euclid(seconds) * seconds;
        Self {
            category,
            limit,
            start,
            expires: start + seconds * 2,
            retry_after: u64::try_from(start + seconds - now).unwrap_or(1).max(1),
        }
    }
}

/// HMAC-scoped rate bucket, identical across runtimes.
/// # Errors
/// Returns an error if the HMAC key cannot be initialized.
pub fn scope_hash(
    key: &[u8],
    category: &str,
    scope: &str,
) -> Result<Vec<u8>, hmac::digest::InvalidLength> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)?;
    mac.update(b"pdf-editor-rate-limit-v1\0");
    mac.update(category.as_bytes());
    mac.update(b"\0");
    mac.update(scope.as_bytes());
    Ok(mac.finalize().into_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_windows_and_scope_hashes_are_stable() {
        let window = RateWindow::new(RateLimitCategory::TelemetryIp, 119);
        assert_eq!((window.category, window.limit), ("telemetry_ip", 240));
        assert_eq!(
            (window.start, window.expires, window.retry_after),
            (60, 180, 1)
        );
        let key = b"fixture-secret";
        let a = scope_hash(key, window.category, "192.0.2.1").unwrap();
        assert_eq!(a, scope_hash(key, window.category, "192.0.2.1").unwrap());
        assert_ne!(a, scope_hash(key, "login_ip", "192.0.2.1").unwrap());
        assert_ne!(a, scope_hash(key, window.category, "192.0.2.2").unwrap());
    }
}
