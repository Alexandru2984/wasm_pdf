use std::time::Duration;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    middleware,
    routing::{get, post},
};
use tower_http::timeout::TimeoutLayer;
use uuid::Uuid;

use super::{
    AiError, AiService, GenerateRequest, Settings,
    provider::{ProviderError, ProviderOutput},
};
use crate::{
    AppState,
    auth::{AuthError, RateLimitCategory, bearer_token},
    http::{ApiError, no_store},
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ai/settings", get(settings))
        .route("/api/v1/ai/generate", post(generate))
        .layer(DefaultBodyLimit::max(224 * 1024))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(50),
        ))
        .layer(middleware::from_fn(no_store))
}

async fn authorize<'a>(
    state: &'a AppState,
    headers: &HeaderMap,
) -> Result<(&'a AiService, Uuid), ApiError> {
    let auth = state.auth.as_ref().ok_or(AuthError::Unavailable)?;
    let user = auth.me(bearer_token(headers)?).await?.user;
    if !user.email_verified {
        return Err(ApiError::Request(
            StatusCode::FORBIDDEN,
            "Confirmă adresa de email pentru integrarea AI.",
        ));
    }
    let service = state.ai.as_ref().ok_or(ApiError::Request(
        StatusCode::NOT_FOUND,
        "Integrarea AI nu este activată pe acest server.",
    ))?;
    auth.enforce_rate_limit(RateLimitCategory::AiAccount, &user.id.to_string())
        .await?;
    Ok((service, user.id))
}

impl From<AiError> for ApiError {
    fn from(error: AiError) -> Self {
        let (status, message) = match error {
            AiError::Invalid => (
                StatusCode::BAD_REQUEST,
                "Verifică acordul pentru transfer, providerul, modelul și limitele de text.",
            ),
            AiError::Busy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Integrarea AI este ocupată. Încearcă mai târziu.",
            ),
            AiError::CircuitOpen => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Providerul AI este temporar indisponibil. Încearcă mai târziu.",
            ),
            AiError::Duplicate => (
                StatusCode::CONFLICT,
                "Cererea AI a fost deja rezervată. O cerere nouă necesită o nouă confirmare.",
            ),
            AiError::AccountLimit => (
                StatusCode::TOO_MANY_REQUESTS,
                "Limita zilnică AI a contului a fost atinsă.",
            ),
            AiError::GlobalLimit => (
                StatusCode::TOO_MANY_REQUESTS,
                "Bugetul zilnic comun al integrării AI a fost atins.",
            ),
            AiError::Unauthorized => (
                StatusCode::FORBIDDEN,
                "Contul nu poate utiliza integrarea AI.",
            ),
            AiError::Database => {
                tracing::warn!("ai_budget_database_failed");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Integrarea AI este indisponibilă temporar.",
                )
            }
            AiError::Provider(ProviderError::Timeout) => (
                StatusCode::GATEWAY_TIMEOUT,
                "Providerul AI nu a răspuns în timpul disponibil. Cererea rezervată poate fi facturată.",
            ),
            AiError::Provider(ProviderError::Unavailable) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Providerul AI este temporar indisponibil.",
            ),
            AiError::Provider(ProviderError::Rejected | ProviderError::InvalidResponse) => (
                StatusCode::BAD_GATEWAY,
                "Providerul AI nu a returnat un răspuns acceptat.",
            ),
        };
        Self::Request(status, message)
    }
}

async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Settings>, ApiError> {
    let (service, user) = authorize(&state, &headers).await?;
    Ok(Json(service.settings(user).await?))
}

async fn generate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<GenerateRequest>,
) -> Result<Json<ProviderOutput>, ApiError> {
    let (service, user) = authorize(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    state
        .auth
        .as_ref()
        .ok_or(AuthError::Unavailable)?
        .enforce_rate_limit(RateLimitCategory::AiGenerate, &user.to_string())
        .await?;
    Ok(Json(service.generate(user, key, &request).await?))
}

pub(crate) fn idempotency_key(headers: &HeaderMap) -> Result<Uuid, ApiError> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .filter(|id| !id.is_nil())
        .ok_or(ApiError::Request(
            StatusCode::BAD_REQUEST,
            "Idempotency-Key trebuie să fie un UUID nenul.",
        ))
}
