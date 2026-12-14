//! Axum HTTP router and handlers enforcing unified same-origin auth, CSRF,
//! query execution, selection manifest snapshots, personal blocking, SSE, and Range streaming.

use crate::auth::{AuthError, AuthManager};
use crate::range::{MediaRegistry, serve_bytes_with_range, serve_media};
use crate::sse::{EventBus, stream_events, unauthorized_sse_response};
use crate::worker::{DownloadRequest, JobRunner};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use schmooze_contracts::{
    ContentType, ContractError, FileId, HealthResponse, JobId, ManifestId, MemberExpr, Projection,
    QueryAst, QueryPublicationMeta, SetId,
};
use schmooze_engine::catalog::{CatalogFileRow, CatalogReadRepository, SqliteCatalog};
use schmooze_engine::jobs::{JobKind, JobStore};
use schmooze_engine::media::{MediaCoordinator, ThumbnailDecoder};
use schmooze_engine::nntp::Pool;
use schmooze_engine::query::{QueryInputs, compile_with_inputs};
use schmooze_engine::storage::PrivateRootManager;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct AppState {
    pub catalog: Arc<SqliteCatalog>,
    pub auth: Arc<AuthManager>,
    pub events: Arc<EventBus>,
    pub media: Arc<MediaRegistry>,
    pub media_coordinator: Arc<MediaCoordinator>,
    pub jobs_runner: Arc<JobRunner>,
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
        let jobs_runner =
            JobRunner::new(catalog.clone(), events.clone(), media_coordinator.clone());
        Ok(Arc::new(Self {
            catalog,
            auth,
            events,
            media,
            media_coordinator,
            jobs_runner,
        }))
    }

    pub fn attach_storage_and_pools(&self, root: Arc<PrivateRootManager>, pools: Vec<Arc<Pool>>) {
        self.media_coordinator.attach_storage_and_pools(root, pools);
        self.jobs_runner.notify();
    }

    pub fn attach_thumbnail_decoder(&self, decoder: Arc<dyn ThumbnailDecoder>) {
        self.media_coordinator.attach_thumbnail_decoder(decoder);
    }

    pub fn start_job_runner(&self) -> tokio::task::JoinHandle<()> {
        self.jobs_runner.spawn()
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health_handler))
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
        .route("/api/v1/providers", get(providers_handler))
        .route("/api/v1/groups", get(groups_handler))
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
        .with_state(state)
}

fn auth_error_response(err: AuthError) -> Response {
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
    let meta = match state.catalog.record_personal_block(file_id) {
        Ok(m) => m,
        Err(err) => return json_error(StatusCode::BAD_REQUEST, "block_failed", err.to_string()),
    };
    state.auth.block_file(file_id);
    state.media.evict(file_id);
    state.media_coordinator.purge_file(file_id);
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
    let inputs = QueryInputs {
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
    json_ok(json!(state.media_coordinator.cache_stats()))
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
    if !state.media_coordinator.has_storage_and_pools() {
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
    let blocked = match state.catalog.list_blocked_file_ids() {
        Ok(ids) => ids.into_iter().collect::<std::collections::HashSet<_>>(),
        Err(e) => return contract_err_response(e),
    };
    let mut payloads = Vec::new();
    for mut req in requests {
        if blocked.contains(&req.file_id) || state.auth.is_file_blocked(req.file_id) {
            return blocked_file_response();
        }
        req.dest_rel_path = match req.destination(&state.catalog) {
            Ok(path) => Some(path),
            Err(e) => return contract_err_response(e),
        };
        payloads.push(req);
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

async fn providers_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let Ok(rows) = state.catalog.list_provider_endpoints() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "catalog_error",
            "unable to list provider endpoints",
        );
    };
    let providers: Vec<Value> = rows
        .into_iter()
        .map(|p| {
            json!({
                "endpoint_id": p.endpoint_id,
                "name": p.name,
                "host": p.host,
                "port": p.port,
                "tls_mode": p.tls_mode,
                "role": p.role,
                "max_connections": p.max_connections,
            })
        })
        .collect();
    json_ok(json!({ "providers": providers }))
}

async fn groups_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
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
        "cancel" => store.cancel(job_id),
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
        if action == "cancel" {
            state.jobs_runner.signal_cancel(job_id);
        }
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
