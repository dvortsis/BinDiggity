//! Provider usage, the bandwidth cap and explicit provider tests (CFW-002, CFW-003, CFW-017).

use crate::api::{
    ApiError, ApiResult, AppState, ProviderDraft, decimal_id, draft_pool, invalid, json_ok,
};
use crate::automation::{apply_bandwidth, network_stopped, now, require_network};
use axum::extract::{Path, State, rejection::JsonRejection};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::{FileId, GroupId, ProviderEndpointId};
use bindiggity_engine::accounts::{self, BandwidthPolicy, UsagePolicyInput};
use bindiggity_engine::nntp::{ConnectionProbe, Pool, ThroughputLimits};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/provider-usage", get(usage))
        .route("/api/v1/provider-usage/{id}", put(set_allowance))
        .route("/api/v1/provider-usage/{id}/reset", post(reset_usage))
        .route("/api/v1/providers/test", post(test_draft))
        .route("/api/v1/providers/{id}/test", post(test_connection))
        .route(
            "/api/v1/providers/{id}/test-throughput",
            post(test_throughput),
        )
        .route("/api/v1/bandwidth", get(bandwidth).put(set_bandwidth))
}

fn endpoint_id(text: &str) -> Result<ProviderEndpointId, ApiError> {
    Ok(ProviderEndpointId(decimal_id(text)?))
}

async fn usage(State(s): State<Arc<AppState>>) -> ApiResult {
    let rows = s.accounts().list()?;
    let limits: serde_json::Map<_, _> = s
        .media_coordinator
        .pools()
        .iter()
        .map(|pool| {
            (
                pool.endpoint_id().to_string(),
                json!({"connection_limit":pool.connection_limit(),"connection_cap":pool.connection_cap()}),
            )
        })
        .collect();
    Ok(json_ok(json!({"providers":rows,"connections":limits})))
}

async fn set_allowance(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(input): Json<UsagePolicyInput>,
) -> ApiResult {
    s.accounts().set_policy(endpoint_id(&id)?, &input, now())?;
    s.jobs_runner.notify();
    usage(State(s)).await
}

async fn reset_usage(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    s.accounts().reset(endpoint_id(&id)?, now())?;
    s.jobs_runner.notify();
    usage(State(s)).await
}

async fn bandwidth(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!({
        "policy": accounts::bandwidth_policy(&s.catalog)?,
        "effective_bytes_per_sec": s.media_coordinator.governor().bandwidth(),
    })))
}

async fn set_bandwidth(
    State(s): State<Arc<AppState>>,
    Json(policy): Json<BandwidthPolicy>,
) -> ApiResult {
    accounts::set_bandwidth_policy(&s.catalog, policy, now())?;
    apply_bandwidth(&s)?;
    bandwidth(State(s)).await
}

fn pool(state: &AppState, id: ProviderEndpointId) -> Result<Arc<Pool>, ApiError> {
    require_network(state)?;
    state
        .media_coordinator
        .pool_for_endpoint(id)
        .ok_or(ApiError::Unavailable(
            "this provider is turned off, or its credentials are missing or locked",
        ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectionTestRequest {
    /// The group used for the listing step. Without it, a followed group is used.
    group_id: Option<GroupId>,
    /// The file whose first article is read for the body step. Without it that step is skipped.
    file_id: Option<FileId>,
}

/// Runs only when the user asks. Closing the request cancels it and frees its connection.
async fn test_connection(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ConnectionTestRequest>,
) -> ApiResult {
    let id = endpoint_id(&id)?;
    let pool = pool(&s, id)?;
    if let Some(file) = req.file_id {
        crate::api::require_retrieval(&s, file)?;
    }
    let samples = accounts::test_samples(&s.catalog, id, req.group_id, req.file_id, 1)?;
    let probe = ConnectionProbe {
        group: samples
            .group
            .as_ref()
            .map(|(name, group, epoch)| (name.as_str(), *group, *epoch)),
        message_id: req
            .file_id
            .and(samples.message_ids.first().map(String::as_str)),
    };
    let report = tokio::select! {
        report = pool.test_connection(probe) => report,
        () = network_stopped(&s) => {
            return Err(ApiError::Unavailable("the test stopped because network work was turned off"));
        }
    };
    let group = samples.group.map(|(name, ..)| name);
    Ok(json_ok(json!({"report":report,"group_name":group})))
}

/// Tries the provider form before it is saved. Nothing is stored, and no newsgroup is opened.
async fn test_draft(
    State(s): State<Arc<AppState>>,
    body: Result<Json<ProviderDraft>, JsonRejection>,
) -> ApiResult {
    // JSON extraction errors can quote input values, including credentials.
    let Ok(Json(draft)) = body else {
        return Err(invalid("invalid provider payload").into());
    };
    require_network(&s)?;
    let (pool, credentials) = draft_pool(&s, &draft)?;
    let report = tokio::select! {
        report = pool.test_connection(ConnectionProbe::default()) => report,
        () = network_stopped(&s) => {
            return Err(ApiError::Unavailable("the test stopped because network work was turned off"));
        }
    };
    Ok(json_ok(json!({"report":report,"credentials":credentials})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThroughputTestRequest {
    max_bytes: u64,
    max_seconds: u64,
    connections: usize,
    /// Read this file's articles. Without it, recent articles of `group_id` are read.
    file_id: Option<FileId>,
    group_id: Option<GroupId>,
    /// The user agreed to spend up to `max_bytes` on this account.
    #[serde(default)]
    confirmed: bool,
    /// Also agreed for an account that is kept for filling gaps.
    #[serde(default)]
    allow_fill: bool,
}

async fn test_throughput(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ThroughputTestRequest>,
) -> ApiResult {
    /// Enough articles for the largest test at a common article size.
    const SAMPLES: usize = 2000;
    if !req.confirmed {
        return Err(invalid("a throughput test needs confirmation").into());
    }
    let id = endpoint_id(&id)?;
    let pool = pool(&s, id)?;
    let is_fill = s
        .catalog
        .list_provider_endpoints()?
        .iter()
        .any(|p| p.endpoint_id == id && p.role == "fill");
    if is_fill && !req.allow_fill {
        return Err(invalid("a test on a fill account needs its own confirmation").into());
    }
    if let Some(file) = req.file_id {
        crate::api::require_retrieval(&s, file)?;
    }
    let samples = accounts::test_samples(&s.catalog, id, req.group_id, req.file_id, SAMPLES)?;
    if samples.message_ids.is_empty() {
        return Err(
            invalid("no known articles to read. Choose a file or crawl a group first").into(),
        );
    }
    let limits = ThroughputLimits {
        max_bytes: req.max_bytes,
        max_seconds: req.max_seconds,
        connections: req.connections,
    };
    let report = tokio::select! {
        report = pool.test_throughput(&samples.message_ids, limits) => report,
        () = network_stopped(&s) => {
            return Err(ApiError::Unavailable("the test stopped because network work was turned off"));
        }
    };
    match report {
        Ok(report) => Ok(json_ok(json!({"report":report}))),
        Err(err) => Err(invalid(err.to_string()).into()),
    }
}
