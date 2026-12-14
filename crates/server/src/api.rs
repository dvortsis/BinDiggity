//! Axum HTTP router and handlers enforcing unified same-origin auth, CSRF,
//! query execution, selection manifest snapshots, personal blocking, SSE, and Range streaming.

use crate::auth::{AuthError, AuthManager};
use crate::range::{MediaRegistry, serve_bytes_with_range, serve_media};
use crate::sse::{EventBus, stream_events, unauthorized_sse_response};
use crate::worker::{DownloadRequest, JobRunner};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use schmooze_contracts::{
    ContentType, ContractError, FileId, HealthResponse, JobId, ManifestId, MemberExpr, Projection,
    ProviderEndpointId, QueryAst, QueryPublicationMeta, SetId,
};
use schmooze_engine::catalog::{
    CatalogFileRow, CatalogReadRepository, ProviderDeleteOutcome, ProviderEndpointInput,
    ProviderEndpointRow, SqliteCatalog,
};
use schmooze_engine::jobs::coordinator::{Coordinator, EffectiveLimits, ResourceProfile};
use schmooze_engine::jobs::{JobKind, JobStore};
use schmooze_engine::media::{MediaCoordinator, ThumbnailDecoder};
use schmooze_engine::nntp::Pool;
use schmooze_engine::query::{QueryInputs, compile_with_inputs};
use schmooze_engine::storage::{
    PrivateRootManager, ProviderPoolBuildResult, build_provider_pools, remove_endpoint_credentials,
    set_endpoint_credentials,
};
use schmooze_engine::{archives, nzb, policies::PolicyEngine, storage::lifecycle};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, RwLock},
};

#[derive(Default)]
struct ProviderRuntimeState {
    ca_cert_file: Option<PathBuf>,
    credentials_file: Option<PathBuf>,
    credentials_locked: bool,
    endpoints_with_credentials: HashSet<ProviderEndpointId>,
}

pub struct AppState {
    pub catalog: Arc<SqliteCatalog>,
    pub auth: Arc<AuthManager>,
    pub events: Arc<EventBus>,
    pub media: Arc<MediaRegistry>,
    pub media_coordinator: Arc<MediaCoordinator>,
    pub jobs_runner: Arc<JobRunner>,
    policy_sync: std::sync::Mutex<()>,
    providers: RwLock<ProviderRuntimeState>,
}

impl AppState {
    pub fn new(
        catalog: Arc<SqliteCatalog>,
        auth: Arc<AuthManager>,
        events: Arc<EventBus>,
        media: Arc<MediaRegistry>,
    ) -> Result<Arc<Self>, ContractError> {
        // Reconcile any interrupted `running` jobs from an unclean shutdown fail-closed at startup.
        JobStore(&catalog).reconcile_interrupted_jobs()?;
        // Hydrate persisted personal blocks from `policy_rules` fail-closed at startup.
        let blocked = catalog.list_blocked_file_ids()?;
        auth.seed_blocked_files(blocked);
        let media_coordinator =
            MediaCoordinator::new(catalog.clone(), 64 * 1024 * 1024, 16 * 1024 * 1024);
        Ok(Arc::new_cyclic(|state| Self {
            jobs_runner: JobRunner::with_state(
                catalog.clone(),
                events.clone(),
                media_coordinator.clone(),
                state.clone(),
            ),
            catalog,
            auth,
            events,
            media,
            media_coordinator,
            policy_sync: Default::default(),
            providers: Default::default(),
        }))
    }

    pub fn attach_storage_and_pools(&self, root: Arc<PrivateRootManager>, pools: Vec<Arc<Pool>>) {
        self.media_coordinator.attach_storage_and_pools(root, pools);
        self.jobs_runner.notify();
    }

    pub fn attach_thumbnail_decoder(&self, decoder: Arc<dyn ThumbnailDecoder>) {
        self.media_coordinator.attach_thumbnail_decoder(decoder);
    }

    pub fn configure_provider_runtime(
        &self,
        ca_cert_file: Option<PathBuf>,
        provider_credentials_file: Option<PathBuf>,
    ) {
        let mut runtime = self
            .providers
            .write()
            .expect("provider runtime lock poisoned");
        runtime.ca_cert_file = ca_cert_file;
        runtime.credentials_file = provider_credentials_file;
    }

    pub fn reload_provider_pools(&self) -> Result<ProviderPoolBuildResult, ContractError> {
        let mut runtime = self.providers.write().map_err(|_| provider_lock_error())?;
        self.reload_provider_pools_locked(&mut runtime)
    }

    fn reload_provider_pools_locked(
        &self,
        runtime: &mut ProviderRuntimeState,
    ) -> Result<ProviderPoolBuildResult, ContractError> {
        let Some(root) = self.media_coordinator.storage_root() else {
            return Ok(ProviderPoolBuildResult {
                pools: vec![],
                credentials_locked: false,
                endpoints_with_credentials: HashSet::new(),
            });
        };
        let result = build_provider_pools(
            &self.catalog,
            &root,
            runtime.ca_cert_file.as_deref(),
            runtime.credentials_file.as_deref(),
        );
        match &result {
            Ok(built) => {
                // Both mounted and private credentials are attached and reported only
                // when their pinned host, port and TLS mode match the catalog row.
                runtime.credentials_locked = built.credentials_locked;
                runtime
                    .endpoints_with_credentials
                    .clone_from(&built.endpoints_with_credentials);
                self.media_coordinator.replace_pools(built.pools.clone());
            }
            Err(_) => {
                // An invalid trust configuration must not leave stale pools available to jobs.
                self.media_coordinator.replace_pools(vec![]);
                runtime.endpoints_with_credentials.clear();
                runtime.credentials_locked = true;
            }
        }
        self.jobs_runner.notify();
        result
    }

    pub fn start_job_runner(&self) -> tokio::task::JoinHandle<()> {
        self.jobs_runner.spawn()
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/auth/status", get(auth_status_handler))
        .route("/api/v1/auth/bootstrap", post(bootstrap_handler))
        .route("/api/v1/auth/login", post(login_handler))
        .route("/api/v1/auth/logout", post(logout_handler))
        .route("/api/v1/files/hidden", get(hidden_files_handler))
        .route("/api/v1/files/{id}/block", post(block_file_handler))
        .route("/api/v1/files/{id}/hide", post(hide_file_handler))
        .route("/api/v1/files/{id}/unhide", post(unhide_file_handler))
        .route("/api/v1/query", post(query_handler))
        .route("/api/v1/selections", post(create_selection_handler))
        .route("/api/v1/events", get(events_handler))
        .route("/api/v1/media/{id}", get(media_handler))
        .route("/api/v1/media/{id}/thumbnail", get(media_thumbnail_handler))
        .route(
            "/api/v1/downloads",
            get(downloads_list_handler).post(downloads_enqueue_handler),
        )
        .route("/api/v1/cache/stats", get(cache_stats_handler))
        .route("/api/v1/cache/purge", post(cache_purge_handler))
        .route("/api/v1/grouping/refresh", post(grouping_refresh_handler))
        .route("/api/v1/sets/merge", post(sets_merge_handler))
        .route("/api/v1/sets/{id}/members", get(set_members_handler))
        .route("/api/v1/sets/{id}/lock", post(set_lock_handler))
        .route(
            "/api/v1/sets/{id}/reject-member",
            post(set_reject_member_handler),
        )
        .route("/api/v1/sets/{id}/reorder", post(set_reorder_handler))
        .route("/api/v1/sets/{id}/split", post(set_split_handler))
        .route(
            "/api/v1/jobs",
            get(jobs_list_handler).post(jobs_enqueue_handler),
        )
        .route("/api/v1/jobs/{id}", get(job_get_handler))
        .route("/api/v1/jobs/{id}/pause", post(job_pause_handler))
        .route("/api/v1/jobs/{id}/resume", post(job_resume_handler))
        .route("/api/v1/jobs/{id}/cancel", post(job_cancel_handler))
        .merge(phase_five_router(state.clone()))
        .with_state(state)
}

fn phase_five_router(state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/v1/providers",
            get(providers_handler).post(create_provider),
        )
        .route(
            "/api/v1/providers/{id}",
            axum::routing::put(update_provider).delete(delete_provider),
        )
        .route("/api/v1/groups", get(groups_handler).post(create_group))
        .route("/api/v1/policies", get(policies).post(create_policy))
        .route("/api/v1/policies/{id}/toggle", post(toggle_policy))
        .route("/api/v1/policies/{id}/exceptions", post(policy_exception))
        .route("/api/v1/downloads/{id}", delete(delete_copy))
        .route("/api/v1/files/{id}/metadata", delete(purge_metadata))
        .route(
            "/api/v1/nzb/preview",
            post(preview_nzb).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route(
            "/api/v1/nzb/import",
            post(import_nzb).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/v1/nzb/export", post(export_nzb))
        .route(
            "/api/v1/jobs/{id}/supplemental-nzb",
            post(supplement_nzb).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/v1/archives/{id}/entries", get(archive_entries))
        .route("/api/v1/archives/{id}/inspect", post(inspect_archive))
        .route(
            "/api/v1/saved-searches",
            get(saved_searches).post(save_search),
        )
        .route("/api/v1/saved-searches/{id}", delete(delete_search))
        .route("/api/v1/bookmarks", get(bookmarks).post(save_bookmark))
        .route("/api/v1/bookmarks/{id}", delete(delete_bookmark))
        .route("/api/v1/virtual-scopes", get(scopes).post(save_scope))
        .route(
            "/api/v1/virtual-scopes/{id}/mark-reviewed",
            post(review_scope),
        )
        .route("/api/v1/storage/diagnostics", get(diagnostics))
        .route("/api/v1/storage/prune/plan", post(plan_prune))
        .route("/api/v1/storage/prune/execute", post(execute_prune))
        .route("/api/v1/storage/maintenance", post(maintenance))
        .route("/api/v1/backups", get(backups).post(create_backup))
        .route(
            "/api/v1/backups/restore-tier-a",
            post(restore_backup).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route(
            "/api/v1/settings/profile",
            get(profile).post(update_profile),
        )
        .route("/api/v1/automation/switches", get(switches))
        .route("/api/v1/automation/switches/{key}", post(update_switch))
        .route("/api/v1/providers/stats", get(provider_stats))
        .route("/api/v1/decision-evidence", get(decision_evidence))
        .route_layer(axum::middleware::from_fn_with_state(
            state,
            authenticate_request,
        ))
}

pub(crate) fn auth_error_response(err: AuthError) -> Response {
    (
        err.status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        json!({ "error": err.code, "message": err.message }).to_string(),
    )
        .into_response()
}

fn json_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        json!({ "error": code, "message": message.into() }).to_string(),
    )
        .into_response()
}

#[derive(Deserialize)]
struct BootstrapRequest {
    nonce: String,
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

#[derive(Serialize)]
struct AuthSessionResponse {
    csrf_token: String,
    cookie_name: &'static str,
}

#[derive(Deserialize)]
struct CreateSelectionRequest {
    action_kind: String,
    file_ids: Vec<FileId>,
}

async fn auth_status_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    match state.auth.auth_status(&headers) {
        Ok(status) => json_ok(json!(status)),
        Err(err) => auth_error_response(err),
    }
}

async fn health_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.validate_host_and_origin(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let Ok(rt) = state.catalog.runtime_info() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "catalog_unavailable",
            "unable to query catalog runtime info",
        );
    };
    let Ok(meta) = state.catalog.current_publication_meta() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "catalog_unavailable",
            "unable to query catalog revision",
        );
    };
    let body = HealthResponse {
        status: "ok".to_string(),
        sqlite_version_number: rt.version_number,
        sqlite_version_string: rt.version_string,
        catalog_revision: meta.catalog_revision,
    };
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(body),
    )
        .into_response()
}

async fn bootstrap_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<BootstrapRequest>,
) -> Response {
    let session = match state.auth.bootstrap_windows(&headers, &req.nonce) {
        Ok(s) => s,
        Err(err) => return auth_error_response(err),
    };
    let mut resp = (
        StatusCode::OK,
        Json(AuthSessionResponse {
            csrf_token: session.csrf_token,
            cookie_name: state.auth.cookie_name(),
        }),
    )
        .into_response();
    if let Ok(cookie) = HeaderValue::from_str(&state.auth.session_set_cookie_header(&session.token))
    {
        resp.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn login_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Response {
    let session = match state.auth.login_docker(&headers, &req.password).await {
        Ok(s) => s,
        Err(err) => return auth_error_response(err),
    };
    let mut resp = (
        StatusCode::OK,
        Json(AuthSessionResponse {
            csrf_token: session.csrf_token,
            cookie_name: state.auth.cookie_name(),
        }),
    )
        .into_response();
    if let Ok(cookie) = HeaderValue::from_str(&state.auth.session_set_cookie_header(&session.token))
    {
        resp.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn logout_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match state.auth.authenticate(&Method::POST, &headers) {
        Ok(s) => s,
        Err(err) => return auth_error_response(err),
    };
    state.auth.logout(&session.token);
    let mut resp = (StatusCode::OK, Json(json!({ "status": "logged_out" }))).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static(state.auth.clear_cookie_header()),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn block_file_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let Some(file_id) = FileId::new(raw_id) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_file_id",
            "invalid file id",
        );
    };
    let _guard = match state.policy_sync.lock() {
        Ok(guard) => guard,
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "block_failed",
                "policy sync lock poisoned",
            );
        }
    };
    let meta = match state.catalog.record_personal_block(file_id) {
        Ok(m) => m,
        Err(err) => return json_error(StatusCode::BAD_REQUEST, "block_failed", err.to_string()),
    };
    state.auth.block_file(file_id);
    state.media.evict(file_id);
    state.media_coordinator.purge_file(file_id);
    if let Err(err) = sync_policy_locked(&state) {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "block_failed",
            err.to_string(),
        );
    }
    let event_id = state.events.publish(
        "file_blocked",
        json!({
            "file_id": file_id,
            "policy_generation": meta.policy_generation,
        }),
    );
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(json!({
            "file_id": file_id,
            "policy_generation": meta.policy_generation,
            "event_id": event_id,
        })),
    )
        .into_response()
}

fn serialize_file_row(r: &CatalogFileRow) -> Value {
    json!({
        "file_id": r.file_id,
        "content_type": r.content_type,
        "display_filename": r.display_filename,
        "extension": r.extension,
        "normalized_sender": r.normalized_sender,
        "normalized_subject": r.normalized_subject,
        "post_date_utc": r.post_date_utc,
        "known_bytes": r.known_bytes,
        "completeness": r.completeness,
        "availability": r.availability,
    })
}

fn parse_cursor(raw: Option<&str>) -> Result<(u64, Option<(i64, i64)>), Response> {
    let Some(s) = raw.filter(|v| !v.is_empty()) else {
        return Ok((0, None));
    };
    let mut parts = s.split(':');
    let (Some(rev_s), Some(pol_s), Some(off_s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
            "invalid pagination cursor",
        ));
    };
    let (Ok(rev), Ok(pol), Ok(off)) = (
        rev_s.parse::<i64>(),
        pol_s.parse::<i64>(),
        off_s.parse::<u64>(),
    ) else {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
            "invalid pagination cursor",
        ));
    };
    Ok((off, Some((rev, pol))))
}

fn format_cursor(meta: &QueryPublicationMeta, raw_next: Option<String>) -> Option<String> {
    raw_next.map(|off| format!("{}:{}:{off}", meta.catalog_revision, meta.policy_generation))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum QueryPayload {
    WithInputs {
        ast: QueryAst,
        search_phrase: Option<String>,
        branch: Option<MemberExpr>,
        cursor: Option<String>,
    },
    Plain(QueryAst),
}

async fn query_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(payload): Json<QueryPayload>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let (ast, search_phrase, branch, cursor) = match payload {
        QueryPayload::WithInputs {
            ast,
            search_phrase,
            branch,
            cursor,
        } => (ast, search_phrase, branch, cursor),
        QueryPayload::Plain(ast) => (ast, None, None, None),
    };
    let (offset, expected_snapshot) = match parse_cursor(cursor.as_deref()) {
        Ok(parsed) => parsed,
        Err(resp) => return resp,
    };
    let denials = match PolicyEngine(&state.catalog).resolve_predicate_denied_files() {
        Ok(ids) => ids,
        Err(err) => return contract_err_response(err),
    };
    let inputs = QueryInputs {
        resolved_predicate_denials: Some(denials),
        search_phrase: search_phrase.as_deref(),
        branch: branch.as_ref(),
        unbounded: true,
        ..Default::default()
    };
    let compiled = match compile_with_inputs(&ast, &inputs) {
        Ok(c) => c,
        Err(err) => return json_error(StatusCode::BAD_REQUEST, "invalid_query", err.to_string()),
    };
    match ast.projection {
        Projection::Files => match state.catalog.execute_file_query_page_with_hierarchy(
            &compiled,
            offset,
            expected_snapshot,
            &ast.hierarchy_keys,
            64,
        ) {
            Ok(result) => {
                let page = result.page;
                let next_cursor = format_cursor(&page.meta, page.next_cursor);
                let hierarchy: Vec<Value> = result
                    .hierarchy
                    .into_iter()
                    .map(|(key, buckets)| json!({ "key": key, "buckets": buckets }))
                    .collect();
                let items: Vec<Value> = page.items.iter().map(serialize_file_row).collect();
                json_ok(json!({
                    "meta": page.meta,
                    "total_distinct": page.total_distinct,
                    "next_cursor": next_cursor,
                    "items": items,
                    "hierarchy": hierarchy,
                }))
            }
            Err(err) => contract_err_response(err),
        },
        Projection::Sets => {
            match state
                .catalog
                .execute_set_query_page_checked(&compiled, offset, expected_snapshot)
            {
                Ok(page) => {
                    let next_cursor = format_cursor(&page.meta, page.next_cursor);
                    let items: Vec<Value> = page
                        .items
                        .into_iter()
                        .map(|r| {
                            json!({
                                "set_id": r.set_id,
                                "title": r.title,
                                "content_type": r.content_type,
                                "set_tag": r.set_tag,
                                "total_authorized_count": r.total_authorized_count,
                                "eligible_count": r.eligible_count,
                                "matching_count": r.matching_count,
                            })
                        })
                        .collect();
                    json_ok(json!({
                        "meta": page.meta,
                        "total_distinct": page.total_distinct,
                        "next_cursor": next_cursor,
                        "items": items,
                        "hierarchy": [],
                    }))
                }
                Err(err) => contract_err_response(err),
            }
        }
    }
}

async fn create_selection_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateSelectionRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let (manifest_id, digest_hex, meta) = match state
        .catalog
        .create_selection_manifest(&req.action_kind, &req.file_ids)
    {
        Ok(res) => res,
        Err(err) => {
            return json_error(StatusCode::BAD_REQUEST, "selection_failed", err.to_string());
        }
    };
    (
        StatusCode::CREATED,
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(json!({
            "manifest_id": manifest_id.to_string(),
            "digest_hex": digest_hex,
            "meta": meta,
        })),
    )
        .into_response()
}

async fn events_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match state.auth.authenticate(&Method::GET, &headers) {
        Ok(s) => s,
        Err(err) => {
            return unauthorized_sse_response(
                err.status,
                json!({ "error": err.code, "message": err.message }).to_string(),
            );
        }
    };
    stream_events(
        state.auth.clone(),
        state.events.clone(),
        session.token,
        &headers,
    )
}

async fn media_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    let session = match state.auth.authenticate(&Method::GET, &headers) {
        Ok(s) => s,
        Err(err) => return auth_error_response(err),
    };
    let Some(file_id) = FileId::new(raw_id) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_file_id",
            "invalid file id",
        );
    };
    if !matches!(
        state.media.get(file_id),
        Some(crate::range::MediaEntry::Unavailable)
    ) && let Err(err) = require_retrieval(&state, file_id)
    {
        return media_error(err, false);
    }
    if state.media.get(file_id).is_some() {
        return serve_media(
            state.auth.clone(),
            state.media.clone(),
            session.token,
            file_id,
            &headers,
        );
    }
    if state.auth.is_file_blocked(file_id) {
        return blocked_file_response();
    }
    // The coordinator checks persisted blocks before and after retrieval, including cache hits.
    match state.media_coordinator.get_or_retrieve(file_id).await {
        Ok(_) if require_retrieval(&state, file_id).is_err() => blocked_file_response(),
        Ok(bytes) => serve_bytes_with_range(
            state.auth.clone(),
            session.token,
            file_id,
            bytes,
            None,
            &headers,
        ),
        Err(err) => media_error(err, false),
    }
}

fn blocked_file_response() -> Response {
    media_error(
        ContractError::Unauthorized("file is personally blocked".into()),
        false,
    )
}

fn media_error(err: ContractError, thumbnail: bool) -> Response {
    let (status, code) = match &err {
        ContractError::Unauthorized(_) => (StatusCode::FORBIDDEN, "forbidden"),
        ContractError::InvalidQuery(m) if thumbnail && !m.contains("no segments") => {
            (StatusCode::BAD_REQUEST, "invalid_thumbnail")
        }
        ContractError::InvalidQuery(_) => (StatusCode::NOT_FOUND, "media_not_found"),
        _ => (StatusCode::SERVICE_UNAVAILABLE, "media_unavailable"),
    };
    let mut response = json_error(status, code, err.to_string());
    crate::range::apply_base_security_headers(response.headers_mut());
    response
}

#[derive(Deserialize)]
struct ThumbnailQuery {
    edge: Option<u32>,
}

async fn media_thumbnail_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
    Query(query): Query<ThumbnailQuery>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let Some(id) = FileId::new(raw_id) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_file_id",
            "invalid file id",
        );
    };
    let edge = query.edge.unwrap_or(256);
    if !(16..=512).contains(&edge) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_edge",
            "thumbnail edge must be between 16 and 512",
        );
    }
    if state.auth.is_file_blocked(id) {
        return blocked_file_response();
    }
    match state
        .media_coordinator
        .get_or_create_thumbnail(id, edge)
        .await
    {
        Ok(_) if require_retrieval(&state, id).is_err() => blocked_file_response(),
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "private, no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; sandbox",
                ),
            ],
            bytes::Bytes::copy_from_slice(&bytes),
        )
            .into_response(),
        Err(err) => media_error(err, true),
    }
}

async fn cache_stats_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    json_ok(json!(state.media_coordinator.cache_stats()))
}

async fn cache_purge_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    state.media_coordinator.purge_all();
    json_ok(json!({ "stats": state.media_coordinator.cache_stats() }))
}

async fn downloads_list_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let copies = match state.catalog.list_local_copies() {
        Ok(rows) => rows
            .into_iter()
            .map(|r| {
                json!({
                    "local_copy_id": r.local_copy_id.to_string(),
                    "file_id": r.file_id,
                    "managed_rel_path": r.managed_rel_path,
                    "blake3_hex": r.blake3_hex,
                    "byte_size": r.byte_size,
                    "state": r.state,
                    "verified_at_utc": r.verified_at_utc,
                })
            })
            .collect::<Vec<_>>(),
        Err(err) => return contract_err_response(err),
    };
    match JobStore(&state.catalog).list() {
        Ok(jobs) => json_ok(
            json!({"local_copies":copies, "jobs":jobs.into_iter().filter(|j| j.kind == JobKind::FileDownload).collect::<Vec<_>>()}),
        ),
        Err(err) => contract_err_response(err),
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum DownloadsRequest {
    File(DownloadRequest),
    Manifest { manifest_id: ManifestId },
}

async fn downloads_enqueue_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<DownloadsRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let offline = match Coordinator(&state.catalog).is_offline() {
        Ok(offline) => offline,
        Err(err) => return contract_err_response(err),
    };
    if state.media_coordinator.storage_root().is_none()
        || (!offline && !state.media_coordinator.has_pools())
    {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "downloads_unavailable",
            "download storage and providers are required",
        );
    }
    let requests = match req {
        DownloadsRequest::File(r) => vec![r],
        DownloadsRequest::Manifest { manifest_id } => match state
            .catalog
            .list_selection_manifest_items(manifest_id.get())
        {
            Ok(ids) if ids.is_empty() => {
                return json_error(
                    StatusCode::NOT_FOUND,
                    "manifest_not_found",
                    "empty or unknown manifest",
                );
            }
            Ok(ids) => ids
                .into_iter()
                .map(|file_id| DownloadRequest {
                    file_id,
                    dest_rel_path: None,
                })
                .collect(),
            Err(e) => return contract_err_response(e),
        },
    };
    let mut payloads = Vec::new();
    for mut req in requests {
        if let Err(err) = require_retrieval(&state, req.file_id) {
            return contract_err_response(err);
        }
        req.dest_rel_path = match req.destination(&state.catalog) {
            Ok(path) => Some(path),
            Err(e) => return contract_err_response(e),
        };
        payloads.push(req);
    }
    if offline {
        return match publish_offline_downloads(&state, payloads).await {
            Ok(response) => response,
            Err(err) => err.into_response(),
        };
    }
    let store = JobStore(&state.catalog);
    let mut jobs = Vec::new();
    for payload in payloads {
        let key = format!("dl:{}", payload.file_id);
        let job = match store
            .enqueue(
                JobKind::FileDownload,
                &json!(payload).to_string(),
                Some(&key),
                3,
            )
            .and_then(|id| store.get(id))
        {
            Ok(Some(job)) => job,
            Ok(None) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "jobs_error",
                    "missing job",
                );
            }
            Err(e) => return contract_err_response(e),
        };
        state.events.publish(
            "job_updated",
            json!({"job_id":job.job_id,"state":job.state}),
        );
        jobs.push(job);
    }
    state.jobs_runner.notify();
    json_with_status(StatusCode::CREATED, json!({"jobs":jobs}))
}

fn json_ok(value: Value) -> Response {
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(value),
    )
        .into_response()
}

fn provider_lock_error() -> ContractError {
    ContractError::Persistence("provider runtime lock poisoned".into())
}

fn provider_json(row: &ProviderEndpointRow, runtime: &ProviderRuntimeState) -> Value {
    json!({
        "endpoint_id": row.endpoint_id, "name": row.name, "host": row.host, "port": row.port,
        "tls_mode": row.tls_mode, "role": row.role, "max_connections": row.max_connections,
        "has_credentials": runtime.endpoints_with_credentials.contains(&row.endpoint_id),
        "credentials_locked": runtime.credentials_locked,
    })
}

async fn providers_handler(State(state): State<Arc<AppState>>) -> ApiResult {
    let runtime = state.providers.read().map_err(|_| provider_lock_error())?;
    let rows = state.catalog.list_provider_endpoints()?;
    let providers: Vec<_> = rows
        .iter()
        .map(|row| provider_json(row, &runtime))
        .collect();
    Ok(json_ok(json!({ "providers": providers })))
}

#[derive(Deserialize)]
struct ProviderUpsertPayload {
    name: String,
    host: String,
    port: u16,
    tls_mode: String,
    role: String,
    max_connections: u32,
    username: Option<String>,
    password: Option<String>,
    clear_credentials: Option<bool>,
}

type ProviderBody = Result<Json<ProviderUpsertPayload>, axum::extract::rejection::JsonRejection>;

async fn create_provider(State(state): State<Arc<AppState>>, body: ProviderBody) -> ApiResult {
    save_provider(&state, None, body)
}

async fn update_provider(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: ProviderBody,
) -> ApiResult {
    save_provider(&state, Some(ProviderEndpointId(decimal_id(&id)?)), body)
}

fn existing_provider(
    state: &AppState,
    id: ProviderEndpointId,
) -> Result<ProviderEndpointRow, ApiError> {
    state
        .catalog
        .list_provider_endpoints()?
        .into_iter()
        .find(|row| row.endpoint_id == id)
        .ok_or(ApiError::Missing("provider endpoint not found"))
}

fn save_provider(
    state: &AppState,
    id: Option<ProviderEndpointId>,
    body: ProviderBody,
) -> ApiResult {
    // JSON extraction errors can quote input values, including credentials.
    let Json(payload) = match body {
        Ok(body) => body,
        Err(err) => {
            return Ok(json_error(
                err.status(),
                "invalid_request",
                "invalid provider payload",
            ));
        }
    };
    let clear = payload.clear_credentials.unwrap_or(false);
    let credentials = match (payload.username.as_deref(), payload.password.as_deref()) {
        (None, None) => None,
        _ if clear => None,
        (Some(user), Some(pass))
            if !user.is_empty()
                && !pass.is_empty()
                && !user.contains(['\r', '\n', '\0'])
                && !pass.contains(['\r', '\n', '\0']) =>
        {
            Some((user, pass))
        }
        _ => {
            return Err(invalid(
                "both username and password are required to update provider credentials",
            )
            .into());
        }
    };
    let input = ProviderEndpointInput {
        name: payload.name,
        host: payload.host,
        port: payload.port,
        tls_mode: payload.tls_mode,
        role: payload.role,
        max_connections: payload.max_connections,
    };
    if rustls_pki_types::ServerName::try_from(input.host.trim()).is_err() {
        return Err(invalid("invalid TLS server name").into());
    }
    let mut runtime = state.providers.write().map_err(|_| provider_lock_error())?;
    let previous = id.map(|id| existing_provider(state, id)).transpose()?;
    let target_changed = previous.as_ref().is_some_and(|old| {
        !old.host.eq_ignore_ascii_case(input.host.trim())
            || old.port != input.port
            || old.tls_mode != input.tls_mode
    });
    let mutate_vault = clear || credentials.is_some() || target_changed;
    let row = if mutate_vault {
        let root = root(state)?;
        if !matches!(input.role.as_str(), "primary" | "fill" | "disabled") {
            return Err(invalid("invalid provider role").into());
        }
        // Catalog and vault are separate files. A restart between writes must never
        // connect to a new host using the previous host's credentials.
        let staged = ProviderEndpointInput {
            role: "disabled".into(),
            ..input.clone()
        };
        let staged_id = state
            .catalog
            .upsert_provider_endpoint(id, &staged)?
            .endpoint_id;
        let result = if let Some((user, pass)) = credentials {
            set_endpoint_credentials(
                &root,
                staged_id,
                &input.host,
                input.port,
                &input.tls_mode,
                user,
                pass,
            )
        } else {
            remove_endpoint_credentials(&root, staged_id)
        };
        if let Err(err) = result {
            if let Some(old) = previous {
                state.catalog.upsert_provider_endpoint(
                    id,
                    &ProviderEndpointInput {
                        name: old.name,
                        host: old.host,
                        port: old.port,
                        role: old.role,
                        tls_mode: old.tls_mode,
                        max_connections: old.max_connections,
                    },
                )?;
            } else {
                state.catalog.delete_provider_endpoint(staged_id)?;
            }
            state.reload_provider_pools_locked(&mut runtime)?;
            return Err(err.into());
        }
        state
            .catalog
            .upsert_provider_endpoint(Some(staged_id), &input)?
    } else {
        state.catalog.upsert_provider_endpoint(id, &input)?
    };
    state.reload_provider_pools_locked(&mut runtime)?;
    state.events.publish(
        "providers_updated",
        json!({ "endpoint_id": row.endpoint_id }),
    );
    Ok(json_ok(
        json!({ "provider": provider_json(&row, &runtime), "credentials_locked": runtime.credentials_locked }),
    ))
}

async fn delete_provider(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = ProviderEndpointId(decimal_id(&id)?);
    let mut runtime = state.providers.write().map_err(|_| provider_lock_error())?;
    existing_provider(&state, id)?;
    // SQLite may reuse a deleted row ID. Remove its private vault entry first.
    if let Some(root) = state.media_coordinator.storage_root() {
        remove_endpoint_credentials(&root, id)?;
    }
    let outcome = state.catalog.delete_provider_endpoint(id);
    state.reload_provider_pools_locked(&mut runtime)?;
    let status = match outcome? {
        ProviderDeleteOutcome::Deleted => "deleted",
        ProviderDeleteOutcome::DisabledInUse => "disabled_in_use",
        ProviderDeleteOutcome::NotFound => {
            return Err(ApiError::Missing("provider endpoint not found"));
        }
    };
    state
        .events
        .publish("providers_updated", json!({ "endpoint_id": id }));
    Ok(json_ok(json!({ "status": status })))
}

#[derive(Deserialize)]
struct GroupCreateRequest {
    endpoint_id: ProviderEndpointId,
    group_name: String,
    #[serde(default = "default_true")]
    followed: bool,
}

fn default_true() -> bool {
    true
}

async fn create_group(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GroupCreateRequest>,
) -> ApiResult {
    let _guard = state.providers.read().map_err(|_| provider_lock_error())?;
    let (group_id, epoch_id) =
        state
            .catalog
            .ensure_followed_newsgroup(req.endpoint_id, &req.group_name, req.followed)?;
    Ok(json_ok(
        json!({ "group": { "group_id": group_id, "group_name": req.group_name.trim(), "followed": req.followed }, "epoch_id": epoch_id }),
    ))
}

async fn groups_handler(State(state): State<Arc<AppState>>) -> Response {
    let Ok(rows) = state.catalog.list_newsgroups() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "catalog_error",
            "unable to list newsgroups",
        );
    };
    let groups: Vec<Value> = rows
        .into_iter()
        .map(|g| {
            json!({
                "group_id": g.group_id,
                "group_name": g.group_name,
                "followed": g.followed,
            })
        })
        .collect();
    json_ok(json!({ "groups": groups }))
}

async fn jobs_list_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let Ok(jobs) = JobStore(&state.catalog).list() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "jobs_error",
            "unable to list jobs",
        );
    };
    json_ok(json!({ "jobs": jobs }))
}

async fn job_get_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let Some(job_id) = JobId::new(raw_id) else {
        return json_error(StatusCode::BAD_REQUEST, "invalid_job_id", "invalid job id");
    };
    match JobStore(&state.catalog).get(job_id) {
        Ok(Some(job)) => json_ok(json!(job)),
        Ok(None) => json_error(StatusCode::NOT_FOUND, "job_not_found", "job not found"),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "jobs_error",
            "unable to load job",
        ),
    }
}

async fn job_transition(
    state: Arc<AppState>,
    raw_id: i64,
    headers: HeaderMap,
    action: &str,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let Some(job_id) = JobId::new(raw_id) else {
        return json_error(StatusCode::BAD_REQUEST, "invalid_job_id", "invalid job id");
    };
    let store = JobStore(&state.catalog);
    let updated = match action {
        "pause" => store.pause(job_id),
        "resume" => store.resume(job_id),
        "cancel" => state.jobs_runner.cancel_job(job_id),
        _ => Ok(false),
    };
    let Ok(changed) = updated else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "jobs_error",
            "unable to update job",
        );
    };
    let job = match store.get(job_id) {
        Ok(Some(job)) => job,
        Ok(None) => return json_error(StatusCode::NOT_FOUND, "job_not_found", "job not found"),
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "jobs_error",
                "unable to load job",
            );
        }
    };
    if changed {
        state.events.publish(
            "job_updated",
            json!({ "job_id": job.job_id, "state": job.state }),
        );
    }
    json_ok(json!({ "changed": changed, "job": job }))
}

fn json_with_status(status: StatusCode, value: Value) -> Response {
    (
        status,
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(value),
    )
        .into_response()
}

fn parse_set_id(raw: i64) -> Result<SetId, Response> {
    SetId::new(raw)
        .ok_or_else(|| json_error(StatusCode::BAD_REQUEST, "invalid_set_id", "invalid set id"))
}

fn contract_err_response(err: ContractError) -> Response {
    let (status, code) = match &err {
        ContractError::InvalidQuery(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        ContractError::StaleRevision => (StatusCode::CONFLICT, "stale_revision"),
        ContractError::ExternalFileConflict(_) => (StatusCode::CONFLICT, "conflict"),
        ContractError::Unauthorized(_) => (StatusCode::FORBIDDEN, "forbidden"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    };
    json_error(status, code, err.to_string())
}

#[derive(Deserialize)]
struct EnqueueJobRequest {
    kind: JobKind,
    #[serde(default)]
    payload: Value,
    dedupe_key: Option<String>,
    max_attempts: Option<i64>,
}

async fn jobs_enqueue_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<EnqueueJobRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let supported = match req.kind {
        JobKind::GroupingRefresh => true,
        JobKind::HeaderCrawl => state.media_coordinator.has_pools(),
        JobKind::FileDownload => state.media_coordinator.has_storage_and_pools(),
        JobKind::FileRetrieve => false,
    };
    if !supported {
        return json_error(
            StatusCode::BAD_REQUEST,
            "unsupported_job_kind",
            "job kind is unavailable with the current configuration",
        );
    }
    let payload_json = match req.payload {
        Value::Null => "{}".to_string(),
        other => match serde_json::to_string(&other) {
            Ok(s) => s,
            Err(e) => return json_error(StatusCode::BAD_REQUEST, "invalid_payload", e.to_string()),
        },
    };
    let max_attempts = req.max_attempts.unwrap_or(3);
    if !(1..=10).contains(&max_attempts) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_max_attempts",
            "max_attempts must be between 1 and 10",
        );
    }
    let store = JobStore(&state.catalog);
    let job_id = match store.enqueue(
        req.kind,
        &payload_json,
        req.dedupe_key.as_deref(),
        max_attempts,
    ) {
        Ok(id) => id,
        Err(err) => return contract_err_response(err),
    };
    let job = match store.get(job_id) {
        Ok(Some(j)) => j,
        Ok(None) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "jobs_error",
                "missing job",
            );
        }
        Err(err) => return contract_err_response(err),
    };
    state.jobs_runner.notify();
    state.events.publish(
        "job_updated",
        json!({ "job_id": job.job_id, "state": job.state }),
    );
    json_with_status(StatusCode::CREATED, json!(job))
}

#[derive(Deserialize)]
struct GroupingRefreshRequest {
    content_type: Option<ContentType>,
    block_cap: Option<usize>,
}

async fn grouping_refresh_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<GroupingRefreshRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let ct = req.content_type.unwrap_or(ContentType::Photos);
    let cap = req.block_cap.unwrap_or(500);
    let catalog = Arc::clone(&state.catalog);
    let res = tokio::task::spawn_blocking(move || catalog.refresh_grouping(ct, cap)).await;
    match res {
        Ok(Ok(summary)) => {
            state.events.publish(
                "catalog_updated",
                json!({
                    "catalog_revision": summary.meta.catalog_revision,
                    "policy_generation": summary.meta.policy_generation,
                }),
            );
            json_ok(json!(summary))
        }
        Ok(Err(err)) => contract_err_response(err),
        Err(join_err) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "grouping_error",
            join_err.to_string(),
        ),
    }
}

#[derive(Deserialize)]
struct SetMembersQuery {
    content_type: Option<ContentType>,
}

async fn set_members_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    Query(query): Query<SetMembersQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let set_id = match parse_set_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let ct = query.content_type.unwrap_or(ContentType::Photos);
    match state.catalog.list_eligible_members(set_id, ct) {
        Ok(rows) => {
            let members: Vec<Value> = rows
                .into_iter()
                .map(|(m, f)| {
                    json!({
                        "membership_id": m.membership_id,
                        "set_id": m.set_id,
                        "ordinal": m.ordinal,
                        "file_id": f.file_id,
                        "content_type": f.content_type,
                        "display_filename": f.display_filename,
                        "extension": f.extension,
                        "normalized_sender": f.normalized_sender,
                        "normalized_subject": f.normalized_subject,
                        "post_date_utc": f.post_date_utc,
                        "known_bytes": f.known_bytes,
                        "completeness": f.completeness,
                        "availability": f.availability,
                    })
                })
                .collect();
            json_ok(json!({ "set_id": set_id, "members": members }))
        }
        Err(err) => contract_err_response(err),
    }
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct SetLockRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    title: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    set_tag: Option<Option<String>>,
    user_confirmed: Option<bool>,
    membership_locked: Option<bool>,
    sequence_locked: Option<bool>,
}

async fn set_lock_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
    Json(req): Json<SetLockRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let set_id = match parse_set_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let title_ref = req.title.as_ref().map(|o| o.as_deref());
    let tag_ref = req.set_tag.as_ref().map(|o| o.as_deref());
    match state.catalog.update_set_metadata(
        set_id,
        title_ref,
        tag_ref,
        req.user_confirmed,
        req.membership_locked,
        req.sequence_locked,
    ) {
        Ok(meta) => {
            state.events.publish(
                "catalog_updated",
                json!({ "catalog_revision": meta.catalog_revision, "policy_generation": meta.policy_generation }),
            );
            json_ok(json!({ "set_id": set_id, "meta": meta }))
        }
        Err(err) => contract_err_response(err),
    }
}

#[derive(Deserialize)]
struct RejectMemberRequest {
    file_id: FileId,
}

async fn set_reject_member_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
    Json(req): Json<RejectMemberRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let set_id = match parse_set_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    match state.catalog.reject_set_member(set_id, req.file_id) {
        Ok(meta) => {
            state.events.publish(
                "catalog_updated",
                json!({ "catalog_revision": meta.catalog_revision, "policy_generation": meta.policy_generation }),
            );
            json_ok(json!({ "set_id": set_id, "file_id": req.file_id, "meta": meta }))
        }
        Err(err) => contract_err_response(err),
    }
}

#[derive(Deserialize)]
struct ReorderMembersRequest {
    file_ids: Vec<FileId>,
}

async fn set_reorder_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
    Json(req): Json<ReorderMembersRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let set_id = match parse_set_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    match state.catalog.reorder_set_members(set_id, &req.file_ids) {
        Ok(meta) => {
            state.events.publish(
                "catalog_updated",
                json!({ "catalog_revision": meta.catalog_revision, "policy_generation": meta.policy_generation }),
            );
            json_ok(json!({ "set_id": set_id, "meta": meta }))
        }
        Err(err) => contract_err_response(err),
    }
}

#[derive(Deserialize)]
struct MergeSetsRequest {
    target_set_id: SetId,
    source_set_ids: Vec<SetId>,
    title: Option<String>,
}

async fn sets_merge_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<MergeSetsRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    match state
        .catalog
        .merge_sets(req.target_set_id, &req.source_set_ids, req.title.as_deref())
    {
        Ok(meta) => {
            state.events.publish(
                "catalog_updated",
                json!({ "catalog_revision": meta.catalog_revision, "policy_generation": meta.policy_generation }),
            );
            json_ok(json!({ "target_set_id": req.target_set_id, "meta": meta }))
        }
        Err(err) => contract_err_response(err),
    }
}

#[derive(Deserialize)]
struct SplitSetRequest {
    file_ids: Vec<FileId>,
    title: Option<String>,
}

async fn set_split_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
    Json(req): Json<SplitSetRequest>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let set_id = match parse_set_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    match state
        .catalog
        .split_set(set_id, &req.file_ids, req.title.as_deref())
    {
        Ok((new_set_id, meta)) => {
            state.events.publish(
                "catalog_updated",
                json!({ "catalog_revision": meta.catalog_revision, "policy_generation": meta.policy_generation }),
            );
            json_with_status(
                StatusCode::CREATED,
                json!({ "set_id": new_set_id, "meta": meta }),
            )
        }
        Err(err) => contract_err_response(err),
    }
}

async fn file_hide_toggle(
    state: Arc<AppState>,
    raw_id: i64,
    headers: HeaderMap,
    hide: bool,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let Some(file_id) = FileId::new(raw_id) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_file_id",
            "invalid file id",
        );
    };
    let res = if hide {
        state.catalog.record_personal_hide(file_id)
    } else {
        state.catalog.clear_personal_hide(file_id)
    };
    match res {
        Ok(meta) => {
            state.events.publish(
                "policy_updated",
                json!({ "file_id": file_id, "hidden": hide, "policy_generation": meta.policy_generation }),
            );
            json_ok(
                json!({ "file_id": file_id, "hidden": hide, "policy_generation": meta.policy_generation }),
            )
        }
        Err(err) => contract_err_response(err),
    }
}

async fn hidden_files_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    match state.catalog.list_hidden_files() {
        Ok(rows) => {
            let files: Vec<Value> = rows.iter().map(serialize_file_row).collect();
            json_ok(json!({ "files": files }))
        }
        Err(err) => contract_err_response(err),
    }
}

async fn hide_file_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    file_hide_toggle(state, raw_id, headers, true).await
}

async fn unhide_file_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    file_hide_toggle(state, raw_id, headers, false).await
}

async fn job_pause_handler(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    job_transition(state, job_id, headers, "pause").await
}

async fn job_resume_handler(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    job_transition(state, job_id, headers, "resume").await
}

async fn job_cancel_handler(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    job_transition(state, job_id, headers, "cancel").await
}

async fn authenticate_request(
    State(state): State<Arc<AppState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !request.headers().contains_key(header::ORIGIN)
        && !matches!(*request.method(), Method::GET | Method::HEAD)
        && let Err(err) = state.auth.authenticate(&Method::GET, request.headers())
    {
        return auth_error_response(err);
    }
    if let Err(err) = state.auth.authenticate(request.method(), request.headers()) {
        return auth_error_response(err);
    }
    next.run(request).await
}

enum ApiError {
    Contract(ContractError),
    Unavailable(&'static str),
    Missing(&'static str),
}

impl From<ContractError> for ApiError {
    fn from(err: ContractError) -> Self {
        Self::Contract(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Contract(err) => contract_err_response(err),
            Self::Unavailable(message) => {
                json_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable", message)
            }
            Self::Missing(message) => json_error(StatusCode::NOT_FOUND, "not_found", message),
        }
    }
}

type ApiResult = Result<Response, ApiError>;

fn invalid(message: impl Into<String>) -> ContractError {
    ContractError::InvalidQuery(message.into())
}

fn decimal_id(text: &str) -> Result<i64, ContractError> {
    text.parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && text.bytes().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| invalid("expected a positive decimal ID"))
}

fn file_id(text: &str) -> Result<FileId, ContractError> {
    FileId::new(decimal_id(text)?).ok_or_else(|| invalid("invalid file ID"))
}

fn root(state: &AppState) -> Result<Arc<PrivateRootManager>, ApiError> {
    state
        .media_coordinator
        .storage_root()
        .ok_or(ApiError::Unavailable("private storage is not attached"))
}

pub(crate) fn sync_policy(state: &AppState) -> Result<(), ContractError> {
    let _guard = state
        .policy_sync
        .lock()
        .map_err(|_| ContractError::Persistence("policy sync lock poisoned".into()))?;
    sync_policy_locked(state)
}

fn sync_policy_locked(state: &AppState) -> Result<(), ContractError> {
    let ids = state.catalog.list_blocked_file_ids()?;
    for &id in &ids {
        state.media.evict(id);
        state.media_coordinator.purge_file(id);
    }
    state.auth.replace_blocked_files(ids);
    Ok(())
}

async fn policies(State(s): State<Arc<AppState>>) -> ApiResult {
    let engine = PolicyEngine(&s.catalog);
    Ok(json_ok(
        json!({"rules":engine.list_rules()?, "exceptions":engine.list_exceptions()?}),
    ))
}

#[derive(Deserialize)]
struct RuleRequest {
    axis: String,
    target_kind: String,
    target_id: Option<String>,
    predicate_json: Option<String>,
    enabled: Option<bool>,
}

fn rule_response(s: &AppState, id: i64, meta: QueryPublicationMeta) -> ApiResult {
    sync_policy(s)?;
    let rule = PolicyEngine(&s.catalog)
        .list_rules()?
        .into_iter()
        .find(|r| r.rule_id == id)
        .ok_or(ApiError::Missing("unknown rule"))?;
    Ok(json_ok(json!({"rule":rule, "meta":meta})))
}

async fn create_policy(State(s): State<Arc<AppState>>, Json(req): Json<RuleRequest>) -> ApiResult {
    let engine = PolicyEngine(&s.catalog);
    let (id, mut meta) = engine.create_rule(
        &req.axis,
        &req.target_kind,
        req.target_id.as_deref().map(decimal_id).transpose()?,
        req.predicate_json.as_deref(),
    )?;
    if req.enabled == Some(false) {
        meta = engine.toggle_rule(id, false)?.1;
    }
    rule_response(&s, id, meta)
}

#[derive(Deserialize)]
struct SwitchRequest {
    enabled: bool,
    reason: Option<String>,
}

async fn toggle_policy(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<SwitchRequest>,
) -> ApiResult {
    let id = decimal_id(&id)?;
    let (_, meta) = PolicyEngine(&s.catalog).toggle_rule(id, req.enabled)?;
    rule_response(&s, id, meta)
}

#[derive(Deserialize)]
struct Target {
    target_kind: String,
    target_id: String,
}

async fn policy_exception(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<Target>,
) -> ApiResult {
    let engine = PolicyEngine(&s.catalog);
    let (id, meta) = engine.add_exception(
        decimal_id(&id)?,
        &req.target_kind,
        decimal_id(&req.target_id)?,
    )?;
    sync_policy(&s)?;
    let exception = engine
        .list_exceptions()?
        .into_iter()
        .find(|e| e.exception_id == id)
        .ok_or(ApiError::Missing("unknown exception"))?;
    Ok(json_ok(json!({"exception":exception, "meta":meta})))
}

async fn delete_copy(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let outcome =
        PolicyEngine(&s.catalog).delete_local_copy(root(&s)?.as_ref(), decimal_id(&id)?)?;
    s.media_coordinator.purge_file(outcome.file_id);
    Ok(json_ok(
        json!({"local_copy_id":outcome.local_copy_id.to_string(),"deleted":true}),
    ))
}

async fn purge_metadata(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    let outcome = PolicyEngine(&s.catalog).purge_file_metadata(id)?;
    s.media.evict(id);
    s.media_coordinator.purge_file(id);
    Ok(json_ok(json!({"file_id":id,"meta":outcome.meta})))
}

#[derive(Deserialize)]
struct NzbRequest {
    xml: String,
}

async fn preview_nzb(State(s): State<Arc<AppState>>, Json(req): Json<NzbRequest>) -> ApiResult {
    Ok(json_ok(json!(nzb::parse_nzb_preview(
        &s.catalog,
        req.xml.as_bytes()
    )?)))
}

#[derive(Deserialize)]
struct ImportRequest {
    xml: String,
    group_name: Option<String>,
}

async fn import_nzb(State(s): State<Arc<AppState>>, Json(req): Json<ImportRequest>) -> ApiResult {
    if let Some(group) = req
        .group_name
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())
    {
        let files = nzb::parse_nzb(req.xml.as_bytes())?;
        if files
            .iter()
            .any(|file| !file.groups.iter().any(|g| g.eq_ignore_ascii_case(group)))
        {
            return Err(invalid("target group differs from the groups declared in the NZB").into());
        }
    }
    let out = nzb::import_nzb_into_catalog(&s.catalog, req.xml.as_bytes())?;
    Ok(json_ok(
        json!({"imported_files":out.imported_files,"imported_articles":out.imported_segments,"meta":out.meta}),
    ))
}

fn require_retrieval(s: &AppState, id: FileId) -> Result<(), ContractError> {
    if !PolicyEngine(&s.catalog)
        .evaluate_file_permissions(id)?
        .retrievable
        || s.auth.is_file_blocked(id)
    {
        return Err(ContractError::Unauthorized(
            "retrieval denied by policy".into(),
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct ExportRequest {
    file_ids: std::collections::BTreeSet<FileId>,
}

async fn export_nzb(State(s): State<Arc<AppState>>, Json(req): Json<ExportRequest>) -> ApiResult {
    for id in &req.file_ids {
        require_retrieval(&s, *id)?;
    }
    let ids: Vec<_> = req.file_ids.into_iter().collect();
    let xml = nzb::export_nzb(&s.catalog, &ids)?;
    Ok(json_ok(json!({"xml":xml,"file_count":ids.len()})))
}

async fn supplement_nzb(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<NzbRequest>,
) -> ApiResult {
    let id = JobId::new(decimal_id(&id)?).ok_or_else(|| invalid("invalid job ID"))?;
    let job = JobStore(&s.catalog)
        .get(id)?
        .ok_or(ApiError::Missing("unknown job"))?;
    if job.kind != JobKind::FileDownload {
        return Err(invalid("supplemental NZB requires a download job").into());
    }
    let download: DownloadRequest =
        serde_json::from_str(&job.payload_json).map_err(|e| invalid(e.to_string()))?;
    require_retrieval(&s, download.file_id)?;
    let segments: std::collections::HashSet<_> = s
        .catalog
        .get_file_segments(download.file_id)?
        .into_iter()
        .map(|s| s.message_id.trim_matches(['<', '>']).to_owned())
        .collect();
    for file in nzb::parse_nzb(req.xml.as_bytes())? {
        if !file
            .segments
            .iter()
            .any(|part| segments.contains(&part.message_id))
        {
            return Err(
                invalid("supplemental file does not reference a segment of this job").into(),
            );
        }
    }
    let out = nzb::reconcile_supplemental_nzb(&s.catalog, req.xml.as_bytes())?;
    Ok(json_ok(
        json!({"job_id":id,"added_segments":out.added_segments}),
    ))
}

async fn archive_entries(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    Ok(json_ok(
        json!({"file_id":id,"entries":archives::list_archive_entries(&s.catalog,id)?}),
    ))
}

async fn inspect_archive(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    const MAX_HEADER: usize = 2 * 1024 * 1024;
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    let local = if let Some(root) = s.media_coordinator.storage_root() {
        read_archive_header(&s.catalog, &root, id, MAX_HEADER)?
    } else {
        None
    };
    let bytes = if let Some(bytes) = local {
        Arc::new(bytes)
    } else {
        match s.media.get(id) {
            Some(crate::range::MediaEntry::Available { data, .. }) => data,
            _ => match s.media_coordinator.get_or_retrieve(id).await {
                Ok(bytes) => bytes,
                Err(err) => return Ok(media_error(err, false)),
            },
        }
    };
    let inspection = archives::inspect_archive_bytes(&bytes[..bytes.len().min(MAX_HEADER)])?;
    require_retrieval(&s, id)?;
    let entries = archives::record_archive_entries(&s.catalog, id, &inspection)?;
    Ok(json_ok(json!({"file_id":id,"entries":entries})))
}

async fn saved_searches(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(
        json!({"searches":s.catalog.list_saved_searches()?}),
    ))
}

async fn scopes(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!({"scopes":s.catalog.list_virtual_scopes()?})))
}

async fn provider_stats(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(
        json!({"providers":s.catalog.provider_contribution_stats()?}),
    ))
}

async fn delete_search(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    Ok(json_ok(
        json!({"deleted":s.catalog.delete_saved_search(decimal_id(&id)?)?}),
    ))
}

async fn delete_bookmark(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    Ok(json_ok(
        json!({"deleted":s.catalog.delete_bookmark(decimal_id(&id)?)?}),
    ))
}

#[derive(Deserialize)]
struct SearchRequest {
    name: String,
    query_ast: QueryAst,
    presentation: String,
}

#[derive(Deserialize)]
struct ScopeRequest {
    name: String,
    query_ast: QueryAst,
}

fn ast_json(ast: &QueryAst) -> Result<String, ContractError> {
    schmooze_engine::query::compile_query(ast)?;
    serde_json::to_string(ast).map_err(|err| invalid(err.to_string()))
}

async fn save_search(State(s): State<Arc<AppState>>, Json(req): Json<SearchRequest>) -> ApiResult {
    let search = s.catalog.upsert_saved_search(
        None,
        &req.name,
        &ast_json(&req.query_ast)?,
        &req.presentation,
    )?;
    Ok(json_with_status(
        StatusCode::CREATED,
        json!({"search":search}),
    ))
}

async fn save_scope(State(s): State<Arc<AppState>>, Json(req): Json<ScopeRequest>) -> ApiResult {
    let scope = s
        .catalog
        .upsert_virtual_scope(None, &req.name, &ast_json(&req.query_ast)?)?;
    Ok(json_with_status(
        StatusCode::CREATED,
        json!({"scope":scope}),
    ))
}

async fn review_scope(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    Ok(json_ok(
        json!({"scope":s.catalog.mark_virtual_scope_reviewed(decimal_id(&id)?)?}),
    ))
}

#[derive(Deserialize)]
struct BookmarkRequest {
    #[serde(flatten)]
    target: Target,
    label: String,
    note: Option<String>,
}

fn bookmark_json(row: schmooze_engine::catalog::maintenance::BookmarkRow) -> Value {
    let mut dto = json!(row);
    dto["target_id"] = json!(row.target_id.to_string());
    dto
}

async fn bookmarks(State(s): State<Arc<AppState>>) -> ApiResult {
    let rows = s
        .catalog
        .list_bookmarks()?
        .into_iter()
        .map(bookmark_json)
        .collect::<Vec<_>>();
    Ok(json_ok(json!({"bookmarks":rows})))
}

async fn save_bookmark(
    State(s): State<Arc<AppState>>,
    Json(req): Json<BookmarkRequest>,
) -> ApiResult {
    let row = s.catalog.upsert_bookmark(
        &req.target.target_kind,
        decimal_id(&req.target.target_id)?,
        &req.label,
        req.note.as_deref(),
    )?;
    Ok(json_with_status(
        StatusCode::CREATED,
        json!({"bookmark":bookmark_json(row)}),
    ))
}

async fn diagnostics(State(s): State<Arc<AppState>>) -> ApiResult {
    let stats = s.media_coordinator.cache_stats();
    Ok(json_ok(json!(lifecycle::collect_storage_diagnostics(
        root(&s)?.as_ref(),
        &s.catalog,
        stats.payload_bytes + stats.thumbnail_bytes
    )?)))
}

#[derive(Deserialize)]
struct PruneRequest {
    older_than_utc: Option<i64>,
    group_id: Option<schmooze_contracts::GroupId>,
    #[serde(default)]
    confirmed: bool,
}

async fn plan_prune(State(s): State<Arc<AppState>>, Json(req): Json<PruneRequest>) -> ApiResult {
    Ok(json_ok(json!(
        s.catalog.plan_prune(req.older_than_utc, req.group_id)?
    )))
}

async fn execute_prune(State(s): State<Arc<AppState>>, Json(req): Json<PruneRequest>) -> ApiResult {
    if !req.confirmed {
        return Err(invalid("prune requires confirmation").into());
    }
    let out = s.catalog.execute_prune(req.older_than_utc, req.group_id)?;
    s.media_coordinator.purge_all();
    Ok(json_ok(json!(out)))
}

async fn maintenance(State(s): State<Arc<AppState>>) -> ApiResult {
    let root = root(&s)?;
    let catalog = &s.catalog;
    let disk_bytes = || -> Result<u64, ContractError> {
        let stats = lifecycle::collect_storage_diagnostics(&root, catalog, 0)?;
        Ok(stats.catalog_db_bytes + stats.catalog_wal_bytes + stats.catalog_shm_bytes)
    };
    let before = disk_bytes()?;
    catalog.run_maintenance()?;
    catalog.quick_check()?;
    Ok(json_ok(
        json!({"freed_bytes":before.saturating_sub(disk_bytes()?),"integrity_ok":true}),
    ))
}

async fn backups(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(
        json!({"receipts":lifecycle::list_backup_receipts(&s.catalog)?}),
    ))
}

#[derive(Deserialize)]
struct BackupRequest {
    tier: String,
}

async fn create_backup(
    State(s): State<Arc<AppState>>,
    Json(req): Json<BackupRequest>,
) -> ApiResult {
    let root = root(&s)?;
    let (receipt, _) = match req.tier.as_str() {
        "tier_a" => lifecycle::create_tier_a_backup(&root, &s.catalog)?,
        "tier_b" => lifecycle::create_tier_b_backup(&root, &s.catalog)?,
        _ => return Err(invalid("unknown backup tier").into()),
    };
    Ok(json_ok(json!({"receipt":receipt})))
}

#[derive(Deserialize)]
struct RestoreRequest {
    bundle_json: String,
}

async fn restore_backup(
    State(s): State<Arc<AppState>>,
    Json(req): Json<RestoreRequest>,
) -> ApiResult {
    let _claims = s.jobs_runner.lock_claims();
    let r = lifecycle::restore_tier_a_bundle(&s.catalog, &req.bundle_json)?;
    if Coordinator(&s.catalog).is_offline()? {
        s.jobs_runner.requeue_network_jobs()?;
    }
    s.media_coordinator.purge_all();
    sync_policy(&s)?;
    s.jobs_runner.notify();
    let count = r.restored_searches
        + r.restored_bookmarks
        + r.restored_scopes
        + r.restored_rules
        + r.restored_settings
        + r.restored_switches;
    Ok(json_ok(
        json!({"restored_rows":count,"meta":s.catalog.current_publication_meta()?}),
    ))
}

fn profile_dto(name: String, limits: EffectiveLimits) -> ApiResult {
    let defaults = ResourceProfile::parse(&name)?.base_limits();
    Ok(json_ok(
        json!({"profile_name":name,"effective_limits":limits,"defaults":defaults,"custom_limits":(name=="custom").then_some(limits)}),
    ))
}

async fn profile(State(s): State<Arc<AppState>>) -> ApiResult {
    let (name, limits) = Coordinator(&s.catalog).get_profile()?;
    profile_dto(name, limits)
}

#[derive(Deserialize)]
struct ProfileRequest {
    profile_name: String,
    custom_limits: Option<EffectiveLimits>,
}

async fn update_profile(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ProfileRequest>,
) -> ApiResult {
    let defaults = ResourceProfile::parse(&req.profile_name)
        .map_err(|_| invalid("unknown resource profile"))?
        .base_limits();
    let l = req.custom_limits.as_ref();
    if l.is_some_and(|limits| limits.max_concurrent_downloads != defaults.max_concurrent_downloads)
    {
        return Err(
            invalid("the coordinator currently fixes concurrent downloads per profile").into(),
        );
    }
    let (name, limits) = Coordinator(&s.catalog).set_profile(
        &req.profile_name,
        l.map(|l| l.max_connections_per_provider),
        l.map(|l| l.prefetch_window),
        l.map(|l| l.batch_size),
    )?;
    profile_dto(name, limits)
}

async fn switches(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(
        json!({"switches":Coordinator(&s.catalog).get_switches()?}),
    ))
}

async fn update_switch(
    State(s): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<SwitchRequest>,
) -> ApiResult {
    let coordinator = Coordinator(&s.catalog);
    let _claims = s.jobs_runner.lock_claims();
    let previous = coordinator.is_switch_enabled(&key)?;
    let switches = coordinator.set_switch(&key, req.enabled, req.reason.as_deref())?;
    let switch = switches
        .into_iter()
        .find(|r| r.switch_key == key)
        .ok_or(ApiError::Missing("unknown switch"))?;
    if key == "offline_mode" && switch.enabled {
        s.jobs_runner.requeue_network_jobs()?;
    }
    if previous != switch.enabled {
        s.events.publish("automation_updated", json!(switch));
        s.jobs_runner.notify();
    }
    Ok(json_ok(json!({"switch":switch})))
}

#[derive(Deserialize)]
struct EvidenceQuery {
    limit: Option<usize>,
}

async fn decision_evidence(
    State(s): State<Arc<AppState>>,
    Query(req): Query<EvidenceQuery>,
) -> ApiResult {
    Ok(json_ok(
        json!({"events":Coordinator(&s.catalog).list_decision_evidence(req.limit.unwrap_or(50))?}),
    ))
}

async fn publish_offline_downloads(state: &AppState, requests: Vec<DownloadRequest>) -> ApiResult {
    use schmooze_engine::storage::{DestinationRoot, FilesystemIntentManager};
    let root = root(state)?;
    for request in requests {
        let id = request.file_id;
        require_retrieval(state, id)?;
        let bytes = match state.media.get(id) {
            Some(crate::range::MediaEntry::Available { data, .. }) => data,
            _ => match state.media_coordinator.get_or_retrieve(id).await {
                Ok(bytes) => bytes,
                Err(err) => return Ok(media_error(err, false)),
            },
        };
        require_retrieval(state, id)?;
        let destination = request.destination(&state.catalog)?;
        let managed = format!("downloads/{destination}");
        if state
            .catalog
            .get_local_copy_for_path(id, &managed)?
            .is_some()
            && let Some(file) = schmooze_engine::storage::open_managed_file(&root, &managed)?
            && file
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
        {
            let mut hash = blake3::Hasher::new();
            if hash.update_reader(file).is_ok() && hash.finalize() == blake3::hash(&bytes) {
                continue;
            }
        }
        crate::worker::ensure_parents(&root, &destination)?;
        FilesystemIntentManager::new(&root, &state.catalog).publish(
            id,
            DestinationRoot::Downloads,
            &destination,
            bytes.as_slice(),
        )?;
    }
    Ok(json_ok(json!({"jobs":[]})))
}

fn read_archive_header(
    catalog: &SqliteCatalog,
    root: &PrivateRootManager,
    id: FileId,
    limit: usize,
) -> Result<Option<Vec<u8>>, ContractError> {
    for row in catalog
        .list_local_copies()?
        .into_iter()
        .filter(|r| r.file_id == id && r.state == "finalized")
    {
        if let Some(header) = schmooze_engine::storage::read_managed_file_prefix_checked(
            root,
            &row.managed_rel_path,
            limit,
            Some(row.byte_size),
        )? {
            return Ok(Some(header));
        }
    }
    Ok(None)
}
