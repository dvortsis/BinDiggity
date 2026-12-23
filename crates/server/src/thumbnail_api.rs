//! Whether thumbnails of videos may be fetched while browsing (`MRC-016`).

use crate::api::{ApiResult, AppState, json_ok};
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use bindiggity_engine::media::{MAX_STILL_FETCH, ThumbnailPolicy};
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new().route(
        "/api/v1/settings/thumbnails",
        get(settings).post(save_settings),
    )
}

fn settings_view(s: &AppState, policy: ThumbnailPolicy) -> Value {
    json!({
        "policy": policy,
        "engine_available": s.media_coordinator.playback_engine().is_some(),
        "max_fetch_bytes": MAX_STILL_FETCH,
    })
}

async fn settings(State(s): State<Arc<AppState>>) -> ApiResult {
    let policy = ThumbnailPolicy::load(&s.catalog)?;
    Ok(json_ok(settings_view(&s, policy)))
}

async fn save_settings(
    State(s): State<Arc<AppState>>,
    Json(policy): Json<ThumbnailPolicy>,
) -> ApiResult {
    policy.save(&s.catalog)?;
    Ok(json_ok(settings_view(&s, policy)))
}
