use std::time::Duration;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    middleware,
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use tower_http::timeout::TimeoutLayer;
use uuid::Uuid;

use super::{
    WebhookService,
    outbox::{Delivery, Subscription},
};
use crate::{
    AppState,
    auth::{AuthError, RateLimitCategory, bearer_token},
    http::{ApiError, no_store},
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/webhooks", get(settings).post(create))
        .route("/api/v1/webhooks/deliveries", get(deliveries))
        .route("/api/v1/webhooks/{id}", delete(remove))
        .route("/api/v1/webhooks/{id}/test", post(test))
        .layer(DefaultBodyLimit::max(4096))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(middleware::from_fn(no_store))
}

fn internal(_: impl std::fmt::Display) -> ApiError {
    tracing::warn!("webhook_request_failed");
    ApiError::Request(
        StatusCode::SERVICE_UNAVAILABLE,
        "Integrarea webhook este indisponibilă temporar.",
    )
}

fn missing() -> ApiError {
    ApiError::Request(StatusCode::NOT_FOUND, "Webhook-ul nu există.")
}

async fn authorize<'a>(
    state: &'a AppState,
    headers: &HeaderMap,
) -> Result<(&'a WebhookService, Uuid), ApiError> {
    let auth = state.auth.as_ref().ok_or(AuthError::Unavailable)?;
    let user = auth.me(bearer_token(headers)?).await?.user;
    if !user.email_verified {
        return Err(ApiError::Request(
            StatusCode::FORBIDDEN,
            "Confirmă adresa de email pentru integrarea webhook.",
        ));
    }
    let service = state.webhooks.as_ref().ok_or(ApiError::Request(
        StatusCode::NOT_FOUND,
        "Webhook-urile nu sunt activate pe acest server.",
    ))?;
    auth.enforce_rate_limit(RateLimitCategory::WebhookAccount, &user.id.to_string())
        .await?;
    Ok((service, user.id))
}

fn idempotency_key(headers: &HeaderMap) -> Result<Uuid, ApiError> {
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

#[derive(Serialize)]
struct Settings {
    allowed_origins: Vec<String>,
    subscription: Option<Subscription>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscribe {
    target_url: String,
}

#[derive(Serialize)]
struct Created {
    subscription: Subscription,
    signing_secret: String,
}

#[derive(Serialize)]
struct Queued {
    event_id: Uuid,
}

async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Settings>, ApiError> {
    let (service, user) = authorize(&state, &headers).await?;
    Ok(Json(Settings {
        allowed_origins: service.destinations.origins().iter().cloned().collect(),
        subscription: service.subscription(user).await.map_err(internal)?,
    }))
}

async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Subscribe>,
) -> Result<(StatusCode, Json<Created>), ApiError> {
    let (service, user) = authorize(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    let url = service
        .destinations
        .validate(&input.target_url)
        .map_err(|_| {
            ApiError::Request(
                StatusCode::BAD_REQUEST,
                "Destinația trebuie să fie un URL autorizat, fără credențiale, query sau fragment.",
            )
        })?;
    let subscription = service
        .create(user, url.as_str(), key)
        .await
        .map_err(internal)?
        .ok_or(ApiError::Request(
            StatusCode::CONFLICT,
            "Există deja un webhook. Dezactivează-l înainte de a crea altul.",
        ))?;
    let signing_secret = service.secret(subscription.id).map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        Json(Created {
            subscription,
            signing_secret,
        }),
    ))
}

async fn remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let (service, user) = authorize(&state, &headers).await?;
    if service.delete(user, id).await.map_err(internal)? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(missing())
    }
}

async fn deliveries(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Delivery>>, ApiError> {
    let (service, user) = authorize(&state, &headers).await?;
    Ok(Json(service.deliveries(user).await.map_err(internal)?))
}

async fn test(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Queued>), ApiError> {
    let (service, user) = authorize(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    state
        .auth
        .as_ref()
        .ok_or(AuthError::Unavailable)?
        .enforce_rate_limit(RateLimitCategory::WebhookTest, &user.to_string())
        .await?;
    let event_id = service
        .queue_test(user, id, key)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    Ok((StatusCode::ACCEPTED, Json(Queued { event_id })))
}
