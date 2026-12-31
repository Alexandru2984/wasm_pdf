use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlx::{query, query_scalar};
use time::OffsetDateTime;

use crate::Database;

use super::error::AuthError;

const CLEANUP_INTERVAL: u64 = 256;

pub use backend_core::rate_limit::RateLimitCategory;
use backend_core::rate_limit::{RATE_LIMIT_QUERY, RateWindow, scope_hash};

#[derive(Clone)]
pub struct RateLimiter {
    database: Database,
    key: Arc<[u8]>,
    cleanup_counter: Arc<AtomicU64>,
}

impl RateLimiter {
    pub fn new(database: Database, secret: &[u8]) -> Self {
        Self {
            database,
            key: Arc::from(secret),
            cleanup_counter: Arc::new(AtomicU64::new(0)),
        }
    }

    pub async fn enforce(&self, category: RateLimitCategory, scope: &str) -> Result<(), AuthError> {
        let window = RateWindow::new(category, OffsetDateTime::now_utc().unix_timestamp());
        let hash = scope_hash(&self.key, window.category, scope).map_err(AuthError::internal)?;
        let count = query_scalar::<_, i32>(RATE_LIMIT_QUERY)
            .bind(hash)
            .bind(window.category)
            .bind(window.start)
            .bind(window.expires)
            .fetch_one(self.database.pool())
            .await
            .map_err(AuthError::internal)?;

        self.maybe_cleanup().await;
        if count > window.limit {
            tracing::warn!(
                category = window.category,
                retry_after = window.retry_after,
                "auth_rate_limited"
            );
            return Err(AuthError::RateLimited {
                retry_after: window.retry_after,
            });
        }
        Ok(())
    }

    async fn maybe_cleanup(&self) {
        let count = self.cleanup_counter.fetch_add(1, Ordering::Relaxed);
        if !count.is_multiple_of(CLEANUP_INTERVAL) {
            return;
        }
        if let Err(error) = query(
            r"DELETE FROM rate_limit_buckets
               WHERE ctid IN (
                   SELECT ctid FROM rate_limit_buckets
                   WHERE expires_at < now() LIMIT 500
               )",
        )
        .execute(self.database.pool())
        .await
        {
            tracing::warn!(%error, "rate_limit_cleanup_failed");
        }
    }
}
