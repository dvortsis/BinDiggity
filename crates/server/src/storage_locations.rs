//! Only the native host can supply paths. HTTP clients receive one-shot choices.
use crate::api::{ApiError, ApiResult, AppState, json_ok, root};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{delete, get, post},
};
use bindiggity_contracts::ContractError;
use bindiggity_engine::storage::locations::{Preview, Role};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use uuid::Uuid;

pub trait StorageLocationService: Send + Sync {
    fn pick(&self, role: Role) -> std::io::Result<Option<PathBuf>>;
}
#[derive(Default)]
pub(crate) struct Locations {
    service: OnceLock<Arc<dyn StorageLocationService>>,
    picks: Mutex<BTreeMap<Role, (Uuid, Preview)>>,
}
impl AppState {
    pub fn attach_storage_locations(&self, service: Arc<dyn StorageLocationService>) {
        let _ = self.locations.service.set(service);
    }
}
fn service(s: &AppState) -> Result<Arc<dyn StorageLocationService>, ApiError> {
    s.locations
        .service
        .get()
        .cloned()
        .ok_or(ApiError::Unavailable(
            "Storage locations can only be changed in the Windows desktop app.",
        ))
}
pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/storage/locations", get(status))
        .route("/api/v1/storage/locations/pick", post(pick))
        .route("/api/v1/storage/locations/pending", post(pending))
        .route("/api/v1/storage/locations/pending/{role}", delete(cancel))
}
async fn status(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(root(&s)?.location_status(
        &s.catalog,
        s.locations.service.get().is_some(),
    )?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pick {
    role: Role,
}
async fn pick(State(s): State<Arc<AppState>>, Json(Pick { role }): Json<Pick>) -> ApiResult {
    let picker = service(&s)?;
    let root = root(&s)?;
    let Some(parent) = tokio::task::spawn_blocking(move || picker.pick(role))
        .await
        .map_err(|_| ApiError::Unavailable("Folder picker stopped"))?
        .map_err(|_| ApiError::Unavailable("Cannot open the folder picker"))?
    else {
        return Ok(json_ok(json!(null)));
    };
    let preview = root.preview_location(role, &parent).map_err(user_error)?;
    let token = Uuid::new_v4();
    let reply = json_ok(json!({"token":token.to_string(),"preview":preview}));
    s.locations
        .picks
        .lock()
        .map_err(|_| ApiError::Unavailable("Picker unavailable"))?
        .insert(role, (token, preview));
    Ok(reply)
}
fn user_error(e: ContractError) -> ApiError {
    ContractError::InvalidQuery(e.to_string()).into()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    role: Role,
    action: Option<String>,
    token: Option<String>,
    accept_different_volume: Option<bool>,
    accept_no_permissions: Option<bool>,
}
async fn pending(State(s): State<Arc<AppState>>, Json(req): Json<Request>) -> ApiResult {
    service(&s)?;
    let role = req.role;
    let choice = match (req.action.as_deref(), req.token) {
        (Some("reset_default"), None) => None,
        (None, Some(token))
            if req.accept_different_volume.is_some() && req.accept_no_permissions.is_some() =>
        {
            let (_, preview) = s
                .locations
                .picks
                .lock()
                .map_err(|_| ApiError::Unavailable("Picker unavailable"))?
                .remove(&role)
                .filter(|(id, _)| id.to_string() == token)
                .ok_or_else(|| ContractError::InvalidQuery("Choose the folder again.".into()))?;
            Some(preview)
        }
        _ => {
            return Err(
                ContractError::InvalidQuery("Choose a folder or reset to default.".into()).into(),
            );
        }
    };
    root(&s)?
        .request_location(
            &s.catalog,
            role,
            choice.as_ref(),
            req.accept_different_volume.unwrap_or_default(),
            req.accept_no_permissions.unwrap_or_default(),
        )
        .map_err(user_error)?;
    status(State(s)).await
}
async fn cancel(State(s): State<Arc<AppState>>, Path(role): Path<Role>) -> ApiResult {
    service(&s)?;
    root(&s)?.cancel_location(role)?;
    status(State(s)).await
}
