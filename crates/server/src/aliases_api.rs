//! Persistent manual group combining (aliases) across grouping levels.

use crate::api::{ApiResult, AppState, json_ok};
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/group-aliases", get(list))
        .route("/api/v1/group-aliases/combine", post(combine))
        .route("/api/v1/group-aliases/uncombine", post(uncombine))
}

#[derive(Deserialize)]
struct ListQuery {
    group_key: Option<String>,
}

async fn list(State(s): State<Arc<AppState>>, Query(query): Query<ListQuery>) -> ApiResult {
    let filter = query
        .group_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let (alias_generation, groups) = s.catalog.list_group_aliases(filter)?;
    Ok(json_ok(json!({
        "alias_generation": alias_generation,
        "groups": groups,
    })))
}

#[derive(Deserialize)]
struct CombineRequest {
    group_key: String,
    members: Vec<String>,
    #[serde(default)]
    canonical_key: Option<String>,
    #[serde(default)]
    display_label: Option<String>,
}

async fn combine(State(s): State<Arc<AppState>>, Json(req): Json<CombineRequest>) -> ApiResult {
    let (group, alias_generation) = s.catalog.combine_groups(
        req.group_key.trim(),
        &req.members,
        req.canonical_key.as_deref(),
        req.display_label.as_deref(),
    )?;
    s.events.publish(
        "catalog_updated",
        json!({ "reason": "group_aliases_updated", "alias_generation": alias_generation }),
    );
    Ok(json_ok(json!({
        "group": group,
        "alias_generation": alias_generation,
    })))
}

#[derive(Deserialize)]
struct UncombineRequest {
    group_key: String,
    #[serde(default)]
    member_key: Option<String>,
    #[serde(default)]
    canonical_key: Option<String>,
}

async fn uncombine(State(s): State<Arc<AppState>>, Json(req): Json<UncombineRequest>) -> ApiResult {
    let (removed, alias_generation) = s.catalog.uncombine_group(
        req.group_key.trim(),
        req.member_key.as_deref(),
        req.canonical_key.as_deref(),
    )?;
    if removed > 0 {
        s.events.publish(
            "catalog_updated",
            json!({ "reason": "group_aliases_updated", "alias_generation": alias_generation }),
        );
    }
    Ok(json_ok(json!({
        "removed": removed,
        "alias_generation": alias_generation,
    })))
}
