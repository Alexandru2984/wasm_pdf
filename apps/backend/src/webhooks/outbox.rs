use axum::http::StatusCode;
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction, query, query_as, query_scalar};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{MAX_ATTEMPTS, WebhookService, destination::DestinationError, signature};

#[derive(Clone, Copy)]
pub(crate) enum StorageEvent {
    Saved,
    Deleted,
}

impl StorageEvent {
    fn name(self) -> &'static str {
        match self {
            Self::Saved => "pdf.saved",
            Self::Deleted => "pdf.deleted",
        }
    }
}

/// The storage state transition and its notification share a durable transaction.
pub(crate) async fn enqueue_storage(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    object: Uuid,
    event: StorageEvent,
) -> Result<(), sqlx::Error> {
    if let Some(subscription) =
        query_scalar("SELECT id FROM webhook_subscriptions WHERE user_id = $1 FOR KEY SHARE")
            .bind(user)
            .fetch_optional(&mut **tx)
            .await?
    {
        insert_event(tx, subscription, event.name(), Some(object), None).await?;
    }
    Ok(())
}

async fn insert_event(
    tx: &mut Transaction<'_, Postgres>,
    subscription: Uuid,
    event_type: &str,
    object_id: Option<Uuid>,
    request_key: Option<Uuid>,
) -> Result<Option<Uuid>, sqlx::Error> {
    let id = Uuid::new_v4();
    let created = OffsetDateTime::now_utc();
    let payload = serde_json::json!({
        "version": 1,
        "id": id,
        "type": event_type,
        "created_at": created.format(&time::format_description::well_known::Rfc3339).expect("UTC timestamp"),
        "object_id": object_id,
    }).to_string();
    query_scalar("INSERT INTO webhook_deliveries (id, subscription_id, event_type, object_id, request_key, payload, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING RETURNING id")
        .bind(id).bind(subscription).bind(event_type).bind(object_id).bind(request_key).bind(payload).bind(created)
        .fetch_optional(&mut **tx).await
}

#[derive(Clone, FromRow, Serialize)]
pub(super) struct Subscription {
    pub id: Uuid,
    pub target_url: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(skip)]
    pub creation_key: Uuid,
}

#[derive(FromRow, Serialize)]
pub(super) struct Delivery {
    id: Uuid,
    event_type: String,
    status: String,
    attempts: i32,
    last_status: Option<i32>,
    last_error: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    available_at: OffsetDateTime,
}

#[derive(FromRow)]
struct DeliveryAttempt {
    id: Uuid,
    subscription_id: Uuid,
    claim_id: Uuid,
    target_url: String,
    payload: String,
    attempts: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Sent(i32),
    Retry(&'static str, Option<i32>, Option<i64>),
    Dead(&'static str, Option<i32>),
}

impl WebhookService {
    pub(super) async fn subscription(
        &self,
        user: Uuid,
    ) -> Result<Option<Subscription>, sqlx::Error> {
        query_as("SELECT id, target_url, created_at, creation_key FROM webhook_subscriptions WHERE user_id = $1")
            .bind(user).fetch_optional(self.database.pool()).await
    }

    pub(super) async fn create(
        &self,
        user: Uuid,
        url: &str,
        key: Uuid,
    ) -> Result<Option<Subscription>, sqlx::Error> {
        let inserted = query_as::<_, Subscription>("INSERT INTO webhook_subscriptions (id, user_id, target_url, creation_key) VALUES ($1, $2, $3, $4) ON CONFLICT (user_id) DO NOTHING RETURNING id, target_url, created_at, creation_key")
            .bind(Uuid::new_v4()).bind(user).bind(url).bind(key).fetch_optional(self.database.pool()).await?;
        if inserted.is_some() {
            return Ok(inserted);
        }
        Ok(self
            .subscription(user)
            .await?
            .filter(|existing| existing.creation_key == key && existing.target_url == url))
    }

    pub(super) async fn delete(&self, user: Uuid, subscription: Uuid) -> Result<bool, sqlx::Error> {
        Ok(
            query("DELETE FROM webhook_subscriptions WHERE user_id = $1 AND id = $2")
                .bind(user)
                .bind(subscription)
                .execute(self.database.pool())
                .await?
                .rows_affected()
                == 1,
        )
    }

    pub(super) async fn deliveries(&self, user: Uuid) -> Result<Vec<Delivery>, sqlx::Error> {
        query_as("SELECT d.id, d.event_type, d.status, d.attempts, d.last_status, d.last_error, d.created_at, d.available_at FROM webhook_deliveries d JOIN webhook_subscriptions s ON s.id = d.subscription_id WHERE s.user_id = $1 ORDER BY d.created_at DESC LIMIT 50")
            .bind(user).fetch_all(self.database.pool()).await
    }

    pub(super) async fn queue_test(
        &self,
        user: Uuid,
        subscription: Uuid,
        key: Uuid,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let mut tx = self.database.pool().begin().await?;
        let exists: Option<Uuid> = query_scalar(
            "SELECT id FROM webhook_subscriptions WHERE user_id = $1 AND id = $2 FOR KEY SHARE",
        )
        .bind(user)
        .bind(subscription)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(id) = exists else { return Ok(None) };
        let event = match insert_event(&mut tx, id, "webhook.test", None, Some(key)).await? {
            Some(event) => event,
            None => query_scalar(
                "SELECT id FROM webhook_deliveries WHERE subscription_id = $1 AND request_key = $2",
            )
            .bind(id)
            .bind(key)
            .fetch_one(&mut *tx)
            .await?,
        };
        tx.commit().await?;
        Ok(Some(event))
    }

    pub(super) async fn expire_deliveries(&self) -> Result<(), sqlx::Error> {
        let expired = query("WITH expired AS (SELECT id FROM webhook_deliveries WHERE (status = 'queued' OR (status = 'processing' AND lease_until <= now())) AND (attempts >= $1 OR created_at <= now() - interval '24 hours') ORDER BY created_at FOR UPDATE SKIP LOCKED LIMIT 500) UPDATE webhook_deliveries d SET status = 'dead', claim_id = NULL, lease_until = NULL, last_error = 'expired', finished_at = now() FROM expired WHERE d.id = expired.id")
            .bind(MAX_ATTEMPTS).execute(self.database.pool()).await?.rows_affected();
        self.metrics.observe_webhook_delivery("dead", expired);
        Ok(())
    }

    async fn claim(&self) -> Result<Option<DeliveryAttempt>, sqlx::Error> {
        query_as("WITH candidate AS (SELECT d.id FROM webhook_deliveries d JOIN webhook_subscriptions s ON s.id = d.subscription_id JOIN users u ON u.id = s.user_id WHERE u.status = 'active' AND u.email_verified_at IS NOT NULL AND d.created_at > now() - interval '24 hours' AND d.attempts < $1 AND ((d.status = 'queued' AND d.available_at <= now()) OR (d.status = 'processing' AND d.lease_until <= now())) ORDER BY d.available_at, d.created_at FOR UPDATE OF d SKIP LOCKED LIMIT 1) UPDATE webhook_deliveries d SET status = 'processing', attempts = attempts + 1, claim_id = $2, lease_until = now() + interval '60 seconds' FROM candidate, webhook_subscriptions s WHERE d.id = candidate.id AND s.id = d.subscription_id RETURNING d.id, d.subscription_id, d.claim_id, d.payload, d.attempts, s.target_url")
            .bind(MAX_ATTEMPTS).bind(Uuid::new_v4()).fetch_optional(self.database.pool()).await
    }

    pub(super) async fn dispatch_one(&self) -> anyhow::Result<bool> {
        let Some(claim) = self.claim().await? else {
            return Ok(false);
        };
        let outcome = self.deliver(&claim).await?;
        let (status, error, http_status, delay) = match outcome {
            Outcome::Sent(code) => ("sent", None, Some(code), 0),
            Outcome::Retry(reason, code, retry_after) if claim.attempts < MAX_ATTEMPTS => (
                "queued",
                Some(reason),
                code,
                retry_delay(claim.attempts, retry_after),
            ),
            Outcome::Retry(reason, code, _) | Outcome::Dead(reason, code) => {
                ("dead", Some(reason), code, 0)
            }
        };
        let result = query("UPDATE webhook_deliveries SET status = $3, claim_id = NULL, lease_until = NULL, last_error = $4, last_status = $5, available_at = now() + $6 * interval '1 second', finished_at = CASE WHEN $3 IN ('sent','dead') THEN now() END WHERE id = $1 AND claim_id = $2 AND status = 'processing'")
            .bind(claim.id).bind(claim.claim_id).bind(status).bind(error).bind(http_status).bind(delay).execute(self.database.pool()).await?;
        if result.rows_affected() == 1 {
            self.metrics
                .observe_webhook_delivery(if status == "queued" { "retry" } else { status }, 1);
        }
        Ok(true)
    }

    async fn deliver(&self, claim: &DeliveryAttempt) -> anyhow::Result<Outcome> {
        let Ok(url) = self.destinations.validate(&claim.target_url) else {
            return Ok(Outcome::Dead("destination", None));
        };
        let client = match self.destinations.client(&url).await {
            Ok(client) => client,
            Err(DestinationError::Forbidden) => return Ok(Outcome::Dead("destination", None)),
            Err(DestinationError::Dns) => return Ok(Outcome::Retry("dns", None, None)),
            Err(DestinationError::Transport) => return Ok(Outcome::Retry("transport", None, None)),
        };
        // Revocation and lost claims are checked again after DNS resolution.
        let active: bool = query_scalar("SELECT EXISTS (SELECT 1 FROM webhook_deliveries d JOIN webhook_subscriptions s ON s.id = d.subscription_id JOIN users u ON u.id = s.user_id WHERE d.id = $1 AND d.claim_id = $2 AND d.status = 'processing' AND d.lease_until > now() AND u.status = 'active' AND u.email_verified_at IS NOT NULL)")
            .bind(claim.id).bind(claim.claim_id).fetch_one(self.database.pool()).await?;
        if !active {
            return Ok(Outcome::Dead("account", None));
        }
        let timestamp = OffsetDateTime::now_utc().unix_timestamp();
        let signed = signature(
            &self.subscription_key(claim.subscription_id)?,
            claim.id,
            timestamp,
            &claim.payload,
        )?;
        let response = client
            .post(url)
            .header("Content-Type", "application/json")
            .header("Webhook-Id", claim.id.to_string())
            .header("Idempotency-Key", claim.id.to_string())
            .header("Webhook-Timestamp", timestamp.to_string())
            .header("Webhook-Signature", signed)
            .body(claim.payload.clone())
            .send()
            .await;
        let Ok(response) = response else {
            return Ok(Outcome::Retry("transport", None, None));
        };
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok());
        Ok(classify(response.status(), retry_after))
    }
}

fn classify(status: StatusCode, retry_after: Option<i64>) -> Outcome {
    let code = i32::from(status.as_u16());
    if status.is_success() {
        Outcome::Sent(code)
    } else if status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429) {
        Outcome::Retry("http", Some(code), retry_after)
    } else {
        Outcome::Dead("http", Some(code))
    }
}

fn retry_delay(attempt: i32, retry_after: Option<i64>) -> i64 {
    let base = 5 * 2_i64.pow(u32::try_from(attempt.clamp(1, MAX_ATTEMPTS) - 1).unwrap_or_default());
    retry_after.unwrap_or_default().clamp(base, 3600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_policy_is_bounded_and_redirects_are_terminal() {
        assert_eq!(classify(StatusCode::NO_CONTENT, None), Outcome::Sent(204));
        assert_eq!(
            classify(StatusCode::TOO_MANY_REQUESTS, Some(99)),
            Outcome::Retry("http", Some(429), Some(99))
        );
        assert_eq!(
            classify(StatusCode::BAD_GATEWAY, None),
            Outcome::Retry("http", Some(502), None)
        );
        assert_eq!(
            classify(StatusCode::TEMPORARY_REDIRECT, None),
            Outcome::Dead("http", Some(307))
        );
        assert_eq!(
            classify(StatusCode::BAD_REQUEST, None),
            Outcome::Dead("http", Some(400))
        );
        assert_eq!(retry_delay(1, None), 5);
        assert_eq!(retry_delay(2, None), 10);
        assert_eq!(retry_delay(6, None), 160);
        assert_eq!(retry_delay(1, Some(i64::MAX)), 3600);
    }
}
