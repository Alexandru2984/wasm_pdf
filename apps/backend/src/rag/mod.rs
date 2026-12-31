mod answer;
mod chunks;
mod http;
mod index;

pub(crate) use http::router;

use std::sync::Arc;

use tokio::sync::Semaphore;

use crate::{AiService, Database, StorageService, ai::AiError, config::parse_bool};

const MAX_SOURCES: usize = 6;
const MAX_DOCUMENTS: i64 = 20;
const MAX_ACCOUNT_INDEX_BYTES: i64 = 2 * 1024 * 1024;
const MAX_QUESTION_BYTES: usize = 4096;

#[derive(Debug)]
enum RagError {
    Invalid,
    Missing,
    Changed,
    Quota,
    Chunks(chunks::ChunkError),
    Database,
    Storage,
    Busy,
    InvalidCitations,
    Ai(AiError),
}

impl RagError {
    fn database(_: sqlx::Error) -> Self {
        tracing::warn!("rag_database_request_failed");
        Self::Database
    }
}

#[derive(Clone)]
pub struct RagService {
    database: Database,
    storage: StorageService,
    ai: AiService,
    downloads: Arc<Semaphore>,
}

impl RagService {
    /// Enable private document retrieval only with configured storage and AI.
    ///
    /// # Errors
    /// Returns an error when the enabled service dependencies are missing.
    pub fn from_env(
        database: Database,
        storage: Option<&StorageService>,
        ai: Option<&AiService>,
    ) -> anyhow::Result<Option<Self>> {
        if !parse_bool("RAG_ENABLED", false)? {
            return Ok(None);
        }
        let storage = storage
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("RAG_ENABLED requires STORAGE_ENABLED"))?;
        let ai = ai
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("RAG_ENABLED requires AI_ENABLED"))?;
        Ok(Some(Self {
            database,
            storage,
            ai,
            downloads: Arc::new(Semaphore::new(2)),
        }))
    }
}
