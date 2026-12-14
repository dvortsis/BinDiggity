//! Axum HTTP + SSE + RFC 9110 Range server & unified same-origin auth (Phase 1 Integrator).

pub mod api;
pub mod auth;
pub mod range;
pub mod sse;
pub mod worker;

pub use api::{AppState, build_router};
pub use auth::{AuthError, AuthManager, DeploymentMode, SessionInfo, random_256bit_hex};
pub use range::MediaRegistry;
pub use schmooze_engine::media::{MediaCoordinator, ThumbnailDecoder};
pub use sse::EventBus;
pub use worker::JobRunner;

pub fn health_status() -> schmooze_contracts::HealthResponse {
    schmooze_contracts::HealthResponse {
        status: "ok".to_string(),
        sqlite_version_number: schmooze_engine::catalog::containment::MIN_SQLITE_VERSION_NUMBER,
        sqlite_version_string: "phase1-server".to_string(),
        catalog_revision: 0,
    }
}
