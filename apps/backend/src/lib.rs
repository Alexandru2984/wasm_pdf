//! Native Axum API and platform-neutral service boundaries.

mod ai;
mod auth;
mod config;
mod database;
mod email;
mod http;
mod maintenance;
mod metrics;
mod observability;
mod rag;
mod storage;
mod webhooks;

use std::time::Instant;

pub use ai::AiService;
pub use auth::AuthService;
pub use config::{
    AuthConfig, Config, DatabaseConfig, EmailConfig, Environment, MaintenanceConfig,
    RuntimeDatabaseRole, SmtpTls,
};
pub use database::Database;
pub use email::EmailService;
pub use maintenance::MaintenanceService;
pub use metrics::Metrics;
pub use observability::init_tracing;
pub use rag::RagService;
pub use storage::StorageService;
pub use webhooks::WebhookService;

/// Shared, cheap-to-clone HTTP application state.
#[derive(Clone)]
pub struct AppState {
    pub metrics: Metrics,
    pub started_at: Instant,
    pub database: Option<Database>,
    pub auth: Option<AuthService>,
    pub storage: Option<StorageService>,
    pub webhooks: Option<WebhookService>,
    pub ai: Option<AiService>,
    pub rag: Option<RagService>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            metrics: Metrics::new(),
            started_at: Instant::now(),
            database: None,
            auth: None,
            storage: None,
            webhooks: None,
            ai: None,
            rag: None,
        }
    }

    pub fn with_database(database: Database) -> Self {
        Self {
            database: Some(database),
            ..Self::new()
        }
    }

    pub fn with_services(database: Database, auth: AuthService) -> Self {
        Self {
            database: Some(database),
            auth: Some(auth),
            ..Self::new()
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// Construct the complete HTTP router.
pub fn build_router(state: AppState) -> axum::Router {
    http::router(state)
}
