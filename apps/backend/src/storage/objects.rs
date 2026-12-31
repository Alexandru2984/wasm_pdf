use std::{collections::BTreeSet, time::Duration};

use aws_sdk_s3::{
    presigning::PresigningConfig,
    primitives::ByteStream,
    types::{CompletedMultipartUpload, CompletedPart, ServerSideEncryption},
};
use axum::body::Bytes;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use md5::Md5;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, query, query_as, query_scalar};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{DOWNLOAD_SECONDS, MAX_ACCOUNT_BYTES, MAX_OBJECTS, PART_BYTES, StorageService};
use crate::webhooks::{StorageEvent, enqueue_storage};

#[derive(FromRow, Serialize)]
pub(super) struct StoredObject {
    pub id: Uuid,
    pub filename: String,
    pub size_bytes: i64,
    pub sha256: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn content_md5(bytes: &[u8]) -> String {
    STANDARD.encode(Md5::digest(bytes))
}

fn key(id: Uuid) -> String {
    format!("history/{id}")
}

fn disposition(filename: &str) -> String {
    let encoded = url::form_urlencoded::byte_serialize(filename.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
        .replace('*', "%2A");
    format!("attachment; filename=\"document.pdf\"; filename*=UTF-8''{encoded}")
}

impl StorageService {
    pub(super) async fn enabled(&self, user: Uuid) -> Result<bool, sqlx::Error> {
        Ok(
            query_scalar("SELECT enabled FROM storage_preferences WHERE user_id = $1")
                .bind(user)
                .fetch_optional(self.database.pool())
                .await?
                .unwrap_or(false),
        )
    }

    pub(super) async fn set_enabled(&self, user: Uuid, enabled: bool) -> Result<(), sqlx::Error> {
        let mut tx = self.database.pool().begin().await?;
        query("INSERT INTO storage_preferences (user_id, enabled) VALUES ($1, $2) ON CONFLICT (user_id) DO UPDATE SET enabled = EXCLUDED.enabled")
            .bind(user).bind(enabled).execute(&mut *tx).await?;
        if !enabled {
            // In-flight uploads retain their lease until they finish or time out.
            query("UPDATE storage_objects SET state = 'deleting' WHERE owner_id = $1 AND state <> 'deleting'")
                .bind(user).execute(&mut *tx).await?;
        }
        tx.commit().await
    }

    pub(super) async fn list(&self, user: Uuid) -> Result<Vec<StoredObject>, sqlx::Error> {
        query_as("SELECT id, filename, size_bytes, sha256, created_at, expires_at FROM storage_objects WHERE owner_id = $1 AND state = 'ready' AND expires_at > now() ORDER BY created_at DESC LIMIT 50")
            .bind(user).fetch_all(self.database.pool()).await
    }

    pub(super) async fn reserve(
        &self,
        user: Uuid,
        filename: &str,
        size: i64,
        sha: &str,
    ) -> Result<Option<StoredObject>, sqlx::Error> {
        let mut tx = self.database.pool().begin().await?;
        let enabled: Option<bool> =
            query_scalar("SELECT enabled FROM storage_preferences WHERE user_id = $1 FOR UPDATE")
                .bind(user)
                .fetch_optional(&mut *tx)
                .await?;
        if enabled != Some(true) {
            return Ok(None);
        }
        let (count, occupied_bytes): (i64, i64) = query_as("SELECT count(*), coalesce(sum(size_bytes), 0)::bigint FROM storage_objects WHERE owner_id = $1")
            .bind(user).fetch_one(&mut *tx).await?;
        if count >= MAX_OBJECTS || occupied_bytes + size > MAX_ACCOUNT_BYTES {
            return Ok(None);
        }
        let record = query_as("INSERT INTO storage_objects (id, owner_id, filename, size_bytes, sha256, state, expires_at, cleanup_after) VALUES ($1, $2, $3, $4, $5, 'uploading', now() + $6 * interval '1 day', now() + interval '15 minutes') RETURNING id, filename, size_bytes, sha256, created_at, expires_at")
            .bind(Uuid::new_v4()).bind(user).bind(filename).bind(size).bind(sha).bind(self.retention_days)
            .fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(Some(record))
    }

    pub(super) async fn upload(&self, record: &StoredObject, bytes: Bytes) -> anyhow::Result<()> {
        let object_key = key(record.id);
        let encryption = (self.provider == "Amazon S3").then_some(ServerSideEncryption::Aes256);
        if bytes.len() <= PART_BYTES {
            self.client
                .put_object()
                .bucket(&self.bucket)
                .key(&object_key)
                .content_type("application/pdf")
                .content_disposition(disposition(&record.filename))
                .cache_control("private, no-store")
                .metadata("sha256", &record.sha256)
                .set_server_side_encryption(encryption)
                .content_md5(content_md5(&bytes))
                .if_none_match("*")
                .body(ByteStream::from(bytes))
                .send()
                .await?;
        } else {
            let created = self
                .client
                .create_multipart_upload()
                .bucket(&self.bucket)
                .key(&object_key)
                .content_type("application/pdf")
                .content_disposition(disposition(&record.filename))
                .cache_control("private, no-store")
                .metadata("sha256", &record.sha256)
                .set_server_side_encryption(encryption)
                .send()
                .await?;
            let upload_id = created
                .upload_id()
                .ok_or_else(|| anyhow::anyhow!("missing multipart upload ID"))?;
            query("UPDATE storage_objects SET upload_id = $2 WHERE id = $1")
                .bind(record.id)
                .bind(upload_id)
                .execute(self.database.pool())
                .await?;
            let mut parts = Vec::new();
            for (index, start) in (0..bytes.len()).step_by(PART_BYTES).enumerate() {
                let part = bytes.slice(start..(start + PART_BYTES).min(bytes.len()));
                let number = i32::try_from(index + 1)?;
                let result = self
                    .client
                    .upload_part()
                    .bucket(&self.bucket)
                    .key(&object_key)
                    .upload_id(upload_id)
                    .part_number(number)
                    .content_md5(content_md5(&part))
                    .body(ByteStream::from(part))
                    .send()
                    .await?;
                let etag = result
                    .e_tag()
                    .ok_or_else(|| anyhow::anyhow!("missing multipart ETag"))?;
                parts.push(
                    CompletedPart::builder()
                        .part_number(number)
                        .e_tag(etag)
                        .build(),
                );
            }
            self.client
                .complete_multipart_upload()
                .bucket(&self.bucket)
                .key(&object_key)
                .upload_id(upload_id)
                .if_none_match("*")
                .multipart_upload(
                    CompletedMultipartUpload::builder()
                        .set_parts(Some(parts))
                        .build(),
                )
                .send()
                .await?;
        }
        let head = self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(&object_key)
            .send()
            .await?;
        anyhow::ensure!(
            head.content_length() == Some(record.size_bytes)
                && head.metadata().and_then(|m| m.get("sha256")) == Some(&record.sha256),
            "stored object metadata differs"
        );
        Ok(())
    }

    pub(super) async fn finish(&self, id: Uuid) -> Result<bool, sqlx::Error> {
        let mut tx = self.database.pool().begin().await?;
        let owner: Option<Uuid> = query_scalar("UPDATE storage_objects SET state = 'ready', ready_at = now(), upload_id = NULL, cleanup_after = now() WHERE id = $1 AND state = 'uploading' AND owner_id IS NOT NULL AND expires_at > now() RETURNING owner_id")
            .bind(id).fetch_optional(&mut *tx).await?;
        if let Some(user) = owner {
            enqueue_storage(&mut tx, user, id, StorageEvent::Saved).await?;
        }
        tx.commit().await?;
        Ok(owner.is_some())
    }

    pub(super) async fn schedule_delete(&self, id: Uuid) -> Result<(), sqlx::Error> {
        query("UPDATE storage_objects SET state = 'deleting', cleanup_after = now() WHERE id = $1")
            .bind(id)
            .execute(self.database.pool())
            .await?;
        Ok(())
    }

    /// Return bytes only for a currently available, owned history object.
    /// Parsing remains in the browser worker. Verify the stored size and hash
    /// before making the document available for local indexing.
    pub(crate) async fn read_for_index(
        &self,
        user: Uuid,
        id: Uuid,
    ) -> anyhow::Result<Option<(Bytes, String)>> {
        let source: Option<(i64, String)> = query_as("SELECT o.size_bytes, o.sha256 FROM storage_objects o JOIN storage_preferences p ON p.user_id = o.owner_id WHERE o.id = $1 AND o.owner_id = $2 AND p.enabled AND o.state = 'ready' AND o.expires_at > now()")
            .bind(id).bind(user).fetch_optional(self.database.pool()).await?;
        let Some((size, checksum)) = source else {
            return Ok(None);
        };
        let expected = usize::try_from(size)?;
        anyhow::ensure!(
            expected <= super::MAX_FILE_BYTES,
            "invalid stored object size"
        );
        let mut response = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key(id))
            .send()
            .await?;
        anyhow::ensure!(
            response.content_length() == Some(size),
            "stored object size differs"
        );
        let mut bytes = Vec::with_capacity(expected);
        while let Some(chunk) = response.body.next().await {
            let chunk = chunk?;
            anyhow::ensure!(
                chunk.len() <= expected - bytes.len(),
                "stored object exceeds expected size"
            );
            bytes.extend_from_slice(&chunk);
        }
        anyhow::ensure!(
            bytes.len() == expected && sha256(&bytes) == checksum,
            "stored object checksum differs"
        );
        Ok(Some((Bytes::from(bytes), checksum)))
    }

    pub(super) async fn download_url(
        &self,
        user: Uuid,
        id: Uuid,
    ) -> anyhow::Result<Option<String>> {
        let exists: bool = query_scalar("SELECT EXISTS (SELECT 1 FROM storage_objects WHERE id = $1 AND owner_id = $2 AND state = 'ready' AND expires_at > now())")
            .bind(id).bind(user).fetch_one(self.database.pool()).await?;
        if !exists {
            return Ok(None);
        }
        let request = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key(id))
            .presigned(PresigningConfig::expires_in(Duration::from_secs(
                DOWNLOAD_SECONDS,
            ))?)
            .await?;
        Ok(Some(request.uri().to_string()))
    }

    pub(super) async fn delete(&self, user: Uuid, id: Uuid) -> anyhow::Result<Option<bool>> {
        let claimed = query_scalar::<_, Uuid>("UPDATE storage_objects SET state = 'deleting', cleanup_after = now() + interval '5 minutes' WHERE id = $1 AND owner_id = $2 AND state = 'ready' RETURNING id")
            .bind(id).bind(user).fetch_optional(self.database.pool()).await?;
        if claimed.is_none() {
            let pending: bool = query_scalar("SELECT EXISTS (SELECT 1 FROM storage_objects WHERE id = $1 AND owner_id = $2 AND state = 'deleting')")
                .bind(id).bind(user).fetch_one(self.database.pool()).await?;
            return Ok(pending.then_some(false));
        }
        Ok(Some(self.remove(id).await.is_ok()))
    }

    pub(super) async fn cleanup(&self) -> anyhow::Result<()> {
        for _ in 0..20 {
            let claimed = query_scalar::<_, Uuid>("UPDATE storage_objects SET state = 'deleting', cleanup_after = now() + interval '5 minutes' WHERE id = (SELECT id FROM storage_objects WHERE cleanup_after <= now() AND (state <> 'ready' OR expires_at <= now() OR owner_id IS NULL) ORDER BY cleanup_after FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING id")
                .fetch_optional(self.database.pool()).await?;
            let Some(id) = claimed else { break };
            if self.remove(id).await.is_err() {
                tracing::warn!("storage_object_delete_retry_pending");
            }
        }
        Ok(())
    }

    async fn remove(&self, id: Uuid) -> anyhow::Result<()> {
        let result = self.remove_object(id).await;
        self.metrics.observe_storage_deletion(result.is_ok());
        result
    }

    async fn remove_object(&self, id: Uuid) -> anyhow::Result<()> {
        let object_key = key(id);
        let known_upload: Option<String> =
            query_scalar("SELECT upload_id FROM storage_objects WHERE id = $1")
                .bind(id)
                .fetch_one(self.database.pool())
                .await?;
        let mut upload_ids = BTreeSet::new();
        if let Some(upload) = known_upload {
            upload_ids.insert(upload);
        }
        // Listing also discovers a multipart upload whose creation response was lost.
        let pending = self
            .client
            .list_multipart_uploads()
            .bucket(&self.bucket)
            .prefix(&object_key)
            .send()
            .await?;
        for upload in pending.uploads() {
            if upload.key() == Some(object_key.as_str()) {
                let upload_id = upload
                    .upload_id()
                    .ok_or_else(|| anyhow::anyhow!("missing upload ID"))?;
                upload_ids.insert(upload_id.to_owned());
            }
        }
        for upload_id in upload_ids {
            let result = self
                .client
                .abort_multipart_upload()
                .bucket(&self.bucket)
                .key(&object_key)
                .upload_id(upload_id)
                .send()
                .await;
            if let Err(error) = result
                && !error.as_service_error().is_some_and(aws_sdk_s3::operation::abort_multipart_upload::AbortMultipartUploadError::is_no_such_upload)
            {
                return Err(error.into());
            }
        }
        anyhow::ensure!(
            !pending.is_truncated().unwrap_or(false),
            "multipart cleanup requires another pass"
        );
        // A successful abort can still leave parts in flight on some providers.
        if !pending.uploads().is_empty() {
            let remaining = self
                .client
                .list_multipart_uploads()
                .bucket(&self.bucket)
                .prefix(&object_key)
                .send()
                .await?;
            anyhow::ensure!(
                !remaining.is_truncated().unwrap_or(false)
                    && !remaining
                        .uploads()
                        .iter()
                        .any(|upload| upload.key() == Some(object_key.as_str())),
                "multipart deletion could not be verified"
            );
        }
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(&object_key)
            .send()
            .await?;
        match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(&object_key)
            .send()
            .await
        {
            Err(error)
                if error.as_service_error().is_some_and(
                    aws_sdk_s3::operation::head_object::HeadObjectError::is_not_found,
                ) => {}
            _ => anyhow::bail!("object deletion could not be verified"),
        }
        let mut tx = self.database.pool().begin().await?;
        let deleted: Option<(Option<Uuid>, bool)> = query_as("DELETE FROM storage_objects WHERE id = $1 AND state = 'deleting' RETURNING owner_id, ready_at IS NOT NULL")
            .bind(id).fetch_optional(&mut *tx).await?;
        if let Some((Some(user), true)) = deleted {
            enqueue_storage(&mut tx, user, id, StorageEvent::Deleted).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
