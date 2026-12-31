use std::time::Duration;

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use tower_http::timeout::TimeoutLayer;
use uuid::Uuid;

use super::{
    DOWNLOAD_SECONDS, MAX_ACCOUNT_BYTES, MAX_FILE_BYTES, MAX_OBJECTS, StorageService,
    objects::{StoredObject, sha256},
};
use crate::{
    AppState,
    auth::{AuthError, RateLimitCategory, bearer_token},
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/storage/settings",
            get(settings).put(update_settings),
        )
        .route("/api/v1/storage/objects", get(list).post(upload))
        .route(
            "/api/v1/storage/objects/{id}",
            axum::routing::delete(delete),
        )
        .route("/api/v1/storage/objects/{id}/download", get(download))
        .layer(DefaultBodyLimit::max(1024))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(120),
        ))
        .layer(middleware::from_fn(no_store))
}

async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Debug)]
enum ApiError {
    Auth(AuthError),
    Request(StatusCode, &'static str),
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        Self::Auth(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Auth(error) => error.into_response(),
            Self::Request(status, message) => (
                status,
                Json(serde_json::json!({"error": {"message": message}})),
            )
                .into_response(),
        }
    }
}

fn unavailable() -> ApiError {
    ApiError::Request(
        StatusCode::SERVICE_UNAVAILABLE,
        "Istoricul privat este indisponibil temporar.",
    )
}

fn internal(_: impl std::fmt::Display) -> ApiError {
    tracing::warn!("storage_request_failed");
    unavailable()
}

fn invalid() -> ApiError {
    ApiError::Request(
        StatusCode::BAD_REQUEST,
        "PDF-ul sau metadatele sale sunt invalide.",
    )
}

fn missing() -> ApiError {
    ApiError::Request(StatusCode::NOT_FOUND, "Fișierul nu există sau a expirat.")
}

async fn authorize<'a>(
    state: &'a AppState,
    headers: &HeaderMap,
) -> Result<(&'a StorageService, Uuid), ApiError> {
    let auth = state.auth.as_ref().ok_or(AuthError::Unavailable)?;
    let user = auth.me(bearer_token(headers)?).await?.user;
    if !user.email_verified {
        return Err(ApiError::Request(
            StatusCode::FORBIDDEN,
            "Confirmă adresa de email pentru a utiliza istoricul privat.",
        ));
    }
    let storage = state.storage.as_ref().ok_or({
        ApiError::Request(
            StatusCode::NOT_FOUND,
            "Istoricul privat nu este activat pe acest server.",
        )
    })?;
    auth.enforce_rate_limit(RateLimitCategory::StorageAccount, &user.id.to_string())
        .await?;
    Ok((storage, user.id))
}

#[derive(Serialize)]
struct Settings {
    enabled: bool,
    provider: &'static str,
    retention_days: i64,
    max_file_bytes: usize,
    max_account_bytes: i64,
    max_objects: i64,
}

#[derive(Deserialize)]
struct Preference {
    enabled: bool,
}

async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Settings>, ApiError> {
    let (storage, user) = authorize(&state, &headers).await?;
    Ok(Json(Settings {
        enabled: storage.enabled(user).await.map_err(internal)?,
        provider: storage.provider,
        retention_days: storage.retention_days,
        max_file_bytes: MAX_FILE_BYTES,
        max_account_bytes: MAX_ACCOUNT_BYTES,
        max_objects: MAX_OBJECTS,
    }))
}

async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(preference): Json<Preference>,
) -> Result<StatusCode, ApiError> {
    let (storage, user) = authorize(&state, &headers).await?;
    storage
        .set_enabled(user, preference.enabled)
        .await
        .map_err(internal)?;
    Ok(if preference.enabled {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::ACCEPTED
    })
}

async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<StoredObject>>, ApiError> {
    let (storage, user) = authorize(&state, &headers).await?;
    Ok(Json(storage.list(user).await.map_err(internal)?))
}

fn filename(headers: &HeaderMap) -> Result<String, ApiError> {
    let encoded = headers
        .get("x-pdf-filename")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 340)
        .ok_or_else(invalid)?;
    let name = String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    if name.len() > 255
        || name.trim().is_empty()
        || !name.to_ascii_lowercase().ends_with(".pdf")
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '\u{202e}' | '\u{202d}'))
    {
        return Err(invalid());
    }
    Ok(name)
}

async fn upload(
    State(state): State<AppState>,
    request: Request,
) -> Result<(StatusCode, Json<StoredObject>), ApiError> {
    let (storage, user) = authorize(&state, request.headers()).await?;
    if !storage.enabled(user).await.map_err(internal)? {
        return Err(ApiError::Request(
            StatusCode::FORBIDDEN,
            "Activează istoricul privat înainte de salvare.",
        ));
    }
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        != Some("application/pdf")
    {
        return Err(invalid());
    }
    let name = filename(request.headers())?;
    let expected = request
        .headers()
        .get("x-pdf-sha256")
        .and_then(|v| v.to_str().ok())
        .filter(|v| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or_else(invalid)?
        .to_owned();
    let _permit = storage.uploads.try_acquire().map_err(|_| unavailable())?;
    let bytes = to_bytes(request.into_body(), MAX_FILE_BYTES)
        .await
        .map_err(|_| {
            ApiError::Request(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PDF-ul depășește limita de 32 MiB sau transferul a eșuat.",
            )
        })?;
    if !bytes.starts_with(b"%PDF-") || sha256(&bytes) != expected {
        return Err(invalid());
    }
    let size = i64::try_from(bytes.len()).map_err(|_| invalid())?;
    let record = storage
        .reserve(user, &name, size, &expected)
        .await
        .map_err(internal)?
        .ok_or(ApiError::Request(
            StatusCode::CONFLICT,
            "Istoricul este dezactivat sau limita contului a fost atinsă.",
        ))?;
    // The durable reservation and its lease survive cancellation or process crashes.
    storage.upload(&record, bytes).await.map_err(internal)?;
    if !storage.finish(record.id).await.map_err(internal)? {
        storage.schedule_delete(record.id).await.map_err(internal)?;
        return Err(ApiError::Request(
            StatusCode::CONFLICT,
            "Salvarea a fost anulată.",
        ));
    }
    Ok((StatusCode::CREATED, Json(record)))
}

async fn download(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (storage, user) = authorize(&state, &headers).await?;
    let url = storage
        .download_url(user, id)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    Ok(Json(
        serde_json::json!({"url": url, "expires_in": DOWNLOAD_SECONDS}),
    ))
}

async fn delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let (storage, user) = authorize(&state, &headers).await?;
    let removed = storage
        .delete(user, id)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    Ok(if removed {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::ACCEPTED
    })
}
