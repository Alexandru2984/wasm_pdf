use serde::Serialize;
use sqlx::{FromRow, query, query_as, query_scalar};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    MAX_ACCOUNT_INDEX_BYTES, MAX_DOCUMENTS, MAX_SOURCES, RagError, RagService,
    chunks::{PageText, search_terms, split_pages},
};

#[derive(FromRow, Serialize)]
pub(super) struct Document {
    id: Uuid,
    filename: String,
    size_bytes: i64,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    indexed_at: Option<OffsetDateTime>,
    page_count: Option<i32>,
    chunk_count: Option<i32>,
    text_bytes: Option<i64>,
}

#[derive(Clone, FromRow, Serialize)]
pub(super) struct Source {
    pub id: Uuid,
    pub document_id: Uuid,
    pub filename: String,
    pub page_number: i32,
    pub excerpt: String,
}

#[derive(Serialize)]
pub(super) struct Indexed {
    pub document_id: Uuid,
    pub page_count: i32,
    pub chunk_count: i32,
    pub text_bytes: i64,
}

impl RagService {
    pub(super) async fn documents(&self, user: Uuid) -> Result<Vec<Document>, RagError> {
        query_as("SELECT o.id, o.filename, o.size_bytes, o.expires_at, d.indexed_at, d.page_count, d.chunk_count, d.text_bytes FROM storage_objects o JOIN storage_preferences p ON p.user_id = o.owner_id LEFT JOIN rag_documents d ON d.object_id = o.id AND d.owner_id = o.owner_id WHERE o.owner_id = $1 AND p.enabled AND o.state = 'ready' AND o.expires_at > now() ORDER BY o.created_at DESC LIMIT 50")
            .bind(user).fetch_all(self.database.pool()).await.map_err(RagError::database)
    }

    pub(super) async fn index(
        &self,
        user: Uuid,
        object: Uuid,
        checksum: &str,
        pages: &[PageText],
    ) -> Result<Indexed, RagError> {
        let chunks = split_pages(pages).map_err(RagError::Chunks)?;
        let text_bytes = i64::try_from(
            chunks
                .iter()
                .map(|chunk| chunk.excerpt.len())
                .sum::<usize>(),
        )
        .map_err(|_| RagError::Invalid)?;
        let page_count = i32::try_from(pages.len()).map_err(|_| RagError::Invalid)?;
        let chunk_count = i32::try_from(chunks.len()).map_err(|_| RagError::Invalid)?;
        let mut tx = self
            .database
            .pool()
            .begin()
            .await
            .map_err(RagError::database)?;
        let active: Option<Uuid> = query_scalar("SELECT id FROM users WHERE id = $1 AND status = 'active' AND email_verified_at IS NOT NULL FOR KEY SHARE")
            .bind(user).fetch_optional(&mut *tx).await.map_err(RagError::database)?;
        if active.is_none() {
            return Err(RagError::Missing);
        }
        // Share the account lock with history opt-out and serialize re-indexing and quota checks.
        let enabled: Option<bool> =
            query_scalar("SELECT enabled FROM storage_preferences WHERE user_id = $1 FOR UPDATE")
                .bind(user)
                .fetch_optional(&mut *tx)
                .await
                .map_err(RagError::database)?;
        if enabled != Some(true) {
            return Err(RagError::Missing);
        }
        let source: Option<String> = query_scalar("SELECT sha256 FROM storage_objects WHERE id = $1 AND owner_id = $2 AND state = 'ready' AND expires_at > now() FOR UPDATE")
            .bind(object).bind(user).fetch_optional(&mut *tx).await.map_err(RagError::database)?;
        let Some(source) = source else {
            return Err(RagError::Missing);
        };
        if source != checksum {
            return Err(RagError::Changed);
        }
        let (count, occupied): (i64,i64) = query_as("SELECT count(*), coalesce(sum(text_bytes), 0)::bigint FROM rag_documents WHERE owner_id = $1 AND object_id <> $2")
            .bind(user).bind(object).fetch_one(&mut *tx).await.map_err(RagError::database)?;
        if count >= MAX_DOCUMENTS || occupied + text_bytes > MAX_ACCOUNT_INDEX_BYTES {
            return Err(RagError::Quota);
        }
        // Re-indexing is atomic and generates new chunk IDs. Old previews can no longer be sent.
        query("DELETE FROM rag_documents WHERE object_id = $1")
            .bind(object)
            .execute(&mut *tx)
            .await
            .map_err(RagError::database)?;
        query("INSERT INTO rag_documents (object_id, owner_id, source_sha256, page_count, chunk_count, text_bytes) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(object).bind(user).bind(checksum).bind(page_count).bind(chunk_count).bind(text_bytes).execute(&mut *tx).await.map_err(RagError::database)?;
        let mut ids = Vec::with_capacity(chunks.len());
        let mut numbers = Vec::with_capacity(chunks.len());
        let mut positions = Vec::with_capacity(chunks.len());
        let mut excerpts = Vec::with_capacity(chunks.len());
        let mut search = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            ids.push(Uuid::new_v4());
            numbers.push(chunk.page_number);
            positions.push(chunk.position);
            excerpts.push(chunk.excerpt);
            search.push(chunk.search_text);
        }
        query("INSERT INTO rag_chunks (id, object_id, page_number, chunk_number, excerpt, search_vector) SELECT id, $1, page, position, excerpt, to_tsvector('simple'::regconfig, search_text) FROM unnest($2::uuid[], $3::integer[], $4::integer[], $5::text[], $6::text[]) AS data(id, page, position, excerpt, search_text)")
            .bind(object).bind(&ids).bind(&numbers).bind(&positions).bind(&excerpts).bind(&search).execute(&mut *tx).await.map_err(RagError::database)?;
        tx.commit().await.map_err(RagError::database)?;
        Ok(Indexed {
            document_id: object,
            page_count,
            chunk_count,
            text_bytes,
        })
    }

    pub(super) async fn delete_index(&self, user: Uuid, object: Uuid) -> Result<bool, RagError> {
        let mut tx = self
            .database
            .pool()
            .begin()
            .await
            .map_err(RagError::database)?;
        let _: Option<bool> =
            query_scalar("SELECT enabled FROM storage_preferences WHERE user_id = $1 FOR UPDATE")
                .bind(user)
                .fetch_optional(&mut *tx)
                .await
                .map_err(RagError::database)?;
        let deleted = query("DELETE FROM rag_documents WHERE object_id = $1 AND owner_id = $2")
            .bind(object)
            .bind(user)
            .execute(&mut *tx)
            .await
            .map_err(RagError::database)?
            .rows_affected()
            == 1;
        tx.commit().await.map_err(RagError::database)?;
        Ok(deleted)
    }

    pub(super) async fn search(
        &self,
        user: Uuid,
        question: &str,
        documents: &[Uuid],
    ) -> Result<Vec<Source>, RagError> {
        if !documents.is_empty() {
            let count: i64 = query_scalar("SELECT count(*) FROM rag_documents d JOIN storage_objects o ON o.id = d.object_id JOIN storage_preferences p ON p.user_id = o.owner_id WHERE d.owner_id = $1 AND o.owner_id = $1 AND p.enabled AND o.state = 'ready' AND o.expires_at > now() AND d.object_id = ANY($2)")
                .bind(user).bind(documents).fetch_one(self.database.pool()).await.map_err(RagError::database)?;
            if usize::try_from(count).ok() != Some(documents.len()) {
                return Err(RagError::Missing);
            }
        }
        let terms = search_terms(question);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        query_as("SELECT c.id, o.id AS document_id, o.filename, c.page_number, c.excerpt FROM rag_chunks c JOIN rag_documents d ON d.object_id = c.object_id JOIN storage_objects o ON o.id = d.object_id JOIN storage_preferences p ON p.user_id = o.owner_id CROSS JOIN to_tsquery('simple'::regconfig, $2) AS q WHERE d.owner_id = $1 AND o.owner_id = $1 AND p.enabled AND o.state = 'ready' AND o.expires_at > now() AND (cardinality($3::uuid[]) = 0 OR o.id = ANY($3)) AND c.search_vector @@ q ORDER BY ts_rank_cd(c.search_vector, q, 32) DESC, o.id, c.page_number, c.chunk_number LIMIT $4")
            .bind(user).bind(terms).bind(documents).bind(i64::try_from(MAX_SOURCES).map_err(|_| RagError::Invalid)?).fetch_all(self.database.pool()).await.map_err(RagError::database)
    }

    pub(super) async fn chosen_sources(
        &self,
        user: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<Source>, RagError> {
        let rows: Vec<Source> = query_as("SELECT c.id, o.id AS document_id, o.filename, c.page_number, c.excerpt FROM rag_chunks c JOIN rag_documents d ON d.object_id = c.object_id JOIN storage_objects o ON o.id = d.object_id JOIN storage_preferences p ON p.user_id = o.owner_id WHERE d.owner_id = $1 AND o.owner_id = $1 AND p.enabled AND o.state = 'ready' AND o.expires_at > now() AND c.id = ANY($2)")
            .bind(user).bind(ids).fetch_all(self.database.pool()).await.map_err(RagError::database)?;
        if rows.len() != ids.len() {
            return Err(RagError::Missing);
        }
        ids.iter()
            .map(|id| {
                rows.iter()
                    .find(|row| row.id == *id)
                    .cloned()
                    .ok_or(RagError::Missing)
            })
            .collect()
    }
}
