//! Shared Usenet settings. PUT and Tier A restore serialize on the claim lock.
use crate::api::{ApiResult, AppState, json_ok};
use axum::{Json, extract::State};
use bindiggity_engine::qol::{self, UsenetQolSettings};
use serde_json::json;
use std::sync::{Arc, atomic::Ordering};

pub(crate) async fn get(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!(*s.qol.read().unwrap())))
}

pub(crate) async fn put(
    State(s): State<Arc<AppState>>,
    Json(mut settings): Json<UsenetQolSettings>,
) -> ApiResult {
    let _claims = s.jobs_runner.lock_claims();
    if !settings.provider_routing.overrides.is_empty() {
        let valid: std::collections::HashSet<i64> = s
            .catalog
            .list_provider_endpoints()?
            .into_iter()
            .map(|p| p.endpoint_id.get())
            .collect();
        settings
            .provider_routing
            .overrides
            .retain(|id, _| valid.contains(id));
    }
    let saved = qol::save(&s.catalog, settings)?;
    let response = json_ok(json!(saved));
    install(&s, saved);
    Ok(response)
}

pub(crate) fn install(s: &AppState, settings: UsenetQolSettings) {
    let mut cached = s.qol.write().unwrap();
    if cached.provider_routing != settings.provider_routing {
        s.media_coordinator
            .refresh_routing(&settings.provider_routing);
    }
    if cached.propagation_delay != settings.propagation_delay {
        s.jobs_runner.set_propagation(&settings.propagation_delay);
    }
    if cached.propagation_delay != settings.propagation_delay
        || cached.disk_and_io != settings.disk_and_io
    {
        s.scan_now.store(true, Ordering::Release);
        s.jobs_runner.notify();
    }
    *cached = settings;
}
