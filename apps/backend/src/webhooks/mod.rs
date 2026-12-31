mod destination;
mod http;
mod outbox;

pub(crate) use http::router;
pub(crate) use outbox::{StorageEvent, enqueue_storage};

use std::{sync::Arc, time::Duration};

use anyhow::{Context, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use crate::{
    Config, Database, Environment, Metrics,
    config::{nonempty_env, parse_bool, required_secret},
};
use destination::Destinations;

const MAX_ATTEMPTS: i32 = 6;

#[derive(Clone)]
pub struct WebhookService {
    database: Database,
    destinations: Destinations,
    signing_key: Arc<[u8]>,
    metrics: Metrics,
}

impl WebhookService {
    /// Enable delivery for operator-approved origins and a dedicated signing key.
    ///
    /// # Errors
    /// Returns an error if configuration is invalid or the active signing key changed.
    pub async fn from_env(
        database: Database,
        config: &Config,
        metrics: Metrics,
    ) -> anyhow::Result<Option<Self>> {
        if !parse_bool("WEBHOOKS_ENABLED", false)? {
            return Ok(None);
        }
        let destinations = Destinations::from_config(
            &nonempty_env("WEBHOOK_ALLOWED_ORIGINS", "")?,
            config.environment == Environment::Test,
        )?;
        let key = required_secret("WEBHOOK_SIGNING_KEY")?;
        if key.len() < 32
            || key == config.auth.jwt_secret
            || key == config.email.token_secret
            || (config.environment == Environment::Production && key.contains("replace-with"))
        {
            bail!("WEBHOOK_SIGNING_KEY must be a distinct secret of at least 32 bytes");
        }
        let fingerprint = sign(key.as_bytes(), b"pdf-editor-webhook-key-binding-v1")?;
        let mut tx = database.pool().begin().await?;
        sqlx::query(
            "INSERT INTO webhook_key_binding (fingerprint) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(fingerprint.as_slice())
        .execute(&mut *tx)
        .await?;
        let bound: Vec<u8> = sqlx::query_scalar(
            "SELECT fingerprint FROM webhook_key_binding WHERE singleton FOR UPDATE",
        )
        .fetch_one(&mut *tx)
        .await?;
        if bound != fingerprint {
            let updated = sqlx::query("UPDATE webhook_key_binding SET fingerprint = $1 WHERE singleton AND NOT EXISTS (SELECT 1 FROM webhook_subscriptions)")
                .bind(fingerprint.as_slice()).execute(&mut *tx).await?;
            if updated.rows_affected() != 1 {
                bail!(
                    "webhook signing key changed; remove existing subscriptions before rotating the master key"
                );
            }
        }
        tx.commit().await?;
        Ok(Some(Self {
            database,
            destinations,
            signing_key: Arc::from(key.into_bytes()),
            metrics,
        }))
    }

    pub fn spawn_dispatcher(&self) -> JoinHandle<()> {
        let service = self.clone();
        tokio::spawn(async move {
            // Dropping the JoinSet cancels every in-flight worker on shutdown.
            let mut workers = JoinSet::new();
            for _ in 0..4 {
                let worker = service.clone();
                workers.spawn(async move {
                    loop {
                        match worker.dispatch_one().await {
                            Ok(true) => {}
                            Ok(false) => tokio::time::sleep(Duration::from_secs(1)).await,
                            Err(_) => {
                                tracing::warn!("webhook_dispatch_failed");
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                        }
                    }
                });
            }
            // Expired events and exhausted claims are visible as dead letters.
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        if service.expire_deliveries().await.is_err() {
                            tracing::warn!("webhook_expiration_failed");
                        }
                    }
                    result = workers.join_next() => {
                        tracing::error!(worker_failed = result.is_some_and(|result| result.is_err()), "webhook_worker_stopped");
                        return;
                    }
                }
            }
        })
    }

    fn subscription_key(&self, id: Uuid) -> anyhow::Result<[u8; 32]> {
        derive_key(&self.signing_key, id)
    }

    fn secret(&self, id: Uuid) -> anyhow::Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(self.subscription_key(id)?))
    }
}

fn sign(key: &[u8], message: &[u8]) -> anyhow::Result<[u8; 32]> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).context("invalid webhook signing key")?;
    mac.update(message);
    Ok(mac.finalize().into_bytes().into())
}

fn derive_key(master: &[u8], id: Uuid) -> anyhow::Result<[u8; 32]> {
    let mut message = b"pdf-editor-webhook-subscription-v1\0".to_vec();
    message.extend_from_slice(id.as_bytes());
    sign(master, &message)
}

fn signature(key: &[u8], id: Uuid, timestamp: i64, payload: &str) -> anyhow::Result<String> {
    let mut message = format!("{timestamp}.{id}.").into_bytes();
    message.extend_from_slice(payload.as_bytes());
    Ok(format!("v1={}", hex::encode(sign(key, &message)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_binds_exact_body_timestamp_and_event_id() {
        let id = Uuid::nil();
        let key = [42; 32];
        let signed = signature(&key, id, 100, "{\"event\":1}").unwrap();
        assert_eq!(
            signed,
            "v1=11dfb2199a34cef7dabf07cf282a7960acb15186f3844154d3d42a4c0d0660d0"
        );
        assert_ne!(signed, signature(&key, id, 101, "{\"event\":1}").unwrap());
        assert_ne!(
            signed,
            signature(&key, Uuid::from_u128(1), 100, "{\"event\":1}").unwrap()
        );
        assert_ne!(signed, signature(&key, id, 100, "{\"event\":2}").unwrap());
        assert_ne!(
            derive_key(&key, id).unwrap(),
            derive_key(&key, Uuid::from_u128(1)).unwrap()
        );
    }
}
