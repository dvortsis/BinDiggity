//! Axum HTTP + SSE + RFC 9110 Range server & unified same-origin auth (Phase 1 Integrator).

pub fn health_status() -> schmooze_contracts::HealthResponse {
    schmooze_contracts::HealthResponse {
        status: "ok".to_string(),
        sqlite_version_number: schmooze_engine::catalog::containment::MIN_SQLITE_VERSION_NUMBER,
        sqlite_version_string: "phase0-skeleton".to_string(),
        catalog_revision: 0,
    }
}
