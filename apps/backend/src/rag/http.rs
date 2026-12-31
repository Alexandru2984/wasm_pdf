use std::{collections::BTreeSet, time::Duration};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use tower_http::timeout::TimeoutLayer;
use uuid::Uuid;

use super::{
    MAX_ACCOUNT_INDEX_BYTES, MAX_DOCUMENTS, MAX_QUESTION_BYTES, MAX_SOURCES, RagError, RagService,
    answer::{AnswerRequest, CitedAnswer},
    chunks::{ChunkError, MAX_PAGES, MAX_TEXT_BYTES, PageText},
    index::{Document, Indexed, Source},
};
use crate::{
    AppState,
    ai::{self, idempotency_key},
    auth::{AuthError, RateLimitCategory, bearer_token},
    http::{ApiError, no_store},
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/rag/settings", get(settings))
        .route("/api/v1/rag/documents", get(documents))
        .route("/api/v1/rag/documents/{id}/pdf", get(pdf))
        .route(
            "/api/v1/rag/documents/{id}/index",
            put(index).delete(delete_index),
        )
        .route("/api/v1/rag/search", post(search))
        .route("/api/v1/rag/answer", post(answer))
        .layer(DefaultBodyLimit::max(900 * 1024))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(50),
        ))
        .layer(middleware::from_fn(no_store))
}

impl From<RagError> for ApiError {
    fn from(error: RagError) -> Self {
        let (status, message) = match error {
            RagError::Invalid => (
                StatusCode::BAD_REQUEST,
                "Verifică acordul pentru indexare sau transfer, întrebarea și selecția.",
            ),
            RagError::Missing => (
                StatusCode::NOT_FOUND,
                "Documentul sau fragmentul nu este disponibil în cont.",
            ),
            RagError::Changed => (
                StatusCode::CONFLICT,
                "Amprenta PDF-ului nu coincide cu documentul salvat. Pregătește indexarea din nou.",
            ),
            RagError::Quota => (
                StatusCode::TOO_MANY_REQUESTS,
                "Limita indexului privat a fost atinsă. Poți elimina un index existent.",
            ),
            RagError::Chunks(ChunkError::Invalid) => (
                StatusCode::BAD_REQUEST,
                "Indexarea acceptă maximum 128 de pagini consecutive, numerotate de la 1.",
            ),
            RagError::Chunks(ChunkError::Empty) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PDF-ul nu conține text indexabil. Aplică OCR local și salvează rezultatul PDF căutabil.",
            ),
            RagError::Chunks(ChunkError::TooLarge) => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "Textul depășește limita indexului per document. Împarte PDF-ul în fragmente locale mai mici.",
            ),
            RagError::Database | RagError::Storage => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Indexul privat este temporar indisponibil.",
            ),
            RagError::Busy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Pregătirea documentelor este ocupată. Încearcă mai târziu.",
            ),
            RagError::InvalidCitations => {
                tracing::warn!("rag_provider_citations_invalid");
                (
                    StatusCode::BAD_GATEWAY,
                    "Providerul nu a returnat citări verificabile din fragmentele selectate.",
                )
            }
            RagError::Ai(error) => return error.into(),
        };
        Self::Request(status, message)
    }
}

async fn authorize<'a>(
    state: &'a AppState,
    headers: &HeaderMap,
) -> Result<(&'a RagService, Uuid), ApiError> {
    let auth = state.auth.as_ref().ok_or(AuthError::Unavailable)?;
    let user = auth.me(bearer_token(headers)?).await?.user;
    if !user.email_verified {
        return Err(ApiError::Request(
            StatusCode::FORBIDDEN,
            "Confirmă adresa de email pentru indexul privat.",
        ));
    }
    let rag = state.rag.as_ref().ok_or(ApiError::Request(
        StatusCode::NOT_FOUND,
        "Indexul privat RAG nu este activat pe acest server.",
    ))?;
    auth.enforce_rate_limit(RateLimitCategory::RagAccount, &user.id.to_string())
        .await?;
    Ok((rag, user.id))
}

async fn limit(state: &AppState, user: Uuid, category: RateLimitCategory) -> Result<(), ApiError> {
    state
        .auth
        .as_ref()
        .ok_or(AuthError::Unavailable)?
        .enforce_rate_limit(category, &user.to_string())
        .await?;
    Ok(())
}

#[derive(Serialize)]
struct Settings {
    ai: ai::Settings,
    max_pages: usize,
    max_text_bytes: usize,
    max_documents: i64,
    max_account_index_bytes: i64,
    max_sources: usize,
    max_question_bytes: usize,
}

async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Settings>, ApiError> {
    let (rag, user) = authorize(&state, &headers).await?;
    Ok(Json(Settings {
        ai: rag.ai.settings(user).await?,
        max_pages: MAX_PAGES,
        max_text_bytes: MAX_TEXT_BYTES,
        max_documents: MAX_DOCUMENTS,
        max_account_index_bytes: MAX_ACCOUNT_INDEX_BYTES,
        max_sources: MAX_SOURCES,
        max_question_bytes: MAX_QUESTION_BYTES,
    }))
}

async fn documents(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Document>>, ApiError> {
    let (rag, user) = authorize(&state, &headers).await?;
    Ok(Json(rag.documents(user).await?))
}

async fn pdf(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<(HeaderMap, Bytes), ApiError> {
    let (rag, user) = authorize(&state, &headers).await?;
    limit(&state, user, RateLimitCategory::RagIndex).await?;
    let _permit = rag.downloads.try_acquire().map_err(|_| RagError::Busy)?;
    let (bytes, checksum) = rag
        .storage
        .read_for_index(user, id)
        .await
        .map_err(|_| {
            tracing::warn!("rag_storage_read_failed");
            RagError::Storage
        })?
        .ok_or(RagError::Missing)?;
    let mut response_headers = HeaderMap::new();
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    response_headers.insert(
        "x-pdf-sha256",
        HeaderValue::from_str(&checksum).map_err(|_| RagError::Storage)?,
    );
    // Avoid buffering the private PDF to the reverse proxy's temporary disk.
    response_headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok((response_headers, bytes))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexRequest {
    consent: bool,
    sha256: String,
    pages: Vec<PageText>,
}

async fn index(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(request): Json<IndexRequest>,
) -> Result<Json<Indexed>, ApiError> {
    let (rag, user) = authorize(&state, &headers).await?;
    limit(&state, user, RateLimitCategory::RagIndex).await?;
    if !request.consent
        || request.sha256.len() != 64
        || !request
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(RagError::Invalid.into());
    }
    Ok(Json(
        rag.index(user, id, &request.sha256, &request.pages).await?,
    ))
}

async fn delete_index(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let (rag, user) = authorize(&state, &headers).await?;
    limit(&state, user, RateLimitCategory::RagIndex).await?;
    if rag.delete_index(user, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(RagError::Missing.into())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchRequest {
    question: String,
    document_ids: Vec<Uuid>,
}

fn valid_question(question: &str) -> bool {
    !question.trim().is_empty() && question.len() <= MAX_QUESTION_BYTES
}
fn valid_ids(ids: &[Uuid], max: usize) -> bool {
    ids.len() <= max
        && ids.iter().all(|id| !id.is_nil())
        && ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
}

async fn search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SearchRequest>,
) -> Result<Json<Vec<Source>>, ApiError> {
    let (rag, user) = authorize(&state, &headers).await?;
    limit(&state, user, RateLimitCategory::RagSearch).await?;
    if !valid_question(&request.question) || !valid_ids(&request.document_ids, 20) {
        return Err(RagError::Invalid.into());
    }
    Ok(Json(
        rag.search(user, &request.question, &request.document_ids)
            .await?,
    ))
}

async fn answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AnswerRequest>,
) -> Result<Json<CitedAnswer>, ApiError> {
    let (rag, user) = authorize(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    limit(&state, user, RateLimitCategory::AiGenerate).await?;
    if !request.consent
        || !valid_question(&request.question)
        || request.source_ids.is_empty()
        || !valid_ids(&request.source_ids, MAX_SOURCES)
    {
        return Err(RagError::Invalid.into());
    }
    Ok(Json(rag.answer(user, key, &request).await?))
}
