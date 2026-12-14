//! Axum HTTP router and handlers enforcing unified same-origin auth, CSRF,
//! query execution, selection manifest snapshots, personal blocking, SSE, and Range streaming.

use crate::auth::{AuthError, AuthManager};
use crate::range::{MediaRegistry, serve_media};
use crate::sse::{EventBus, stream_events, unauthorized_sse_response};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use schmooze_contracts::{ContractError, FileId, HealthResponse, Projection, QueryAst};
use schmooze_engine::catalog::{CatalogReadRepository, SqliteCatalog};
use schmooze_engine::query::compile_query;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct AppState {
    pub catalog: Arc<SqliteCatalog>,
    pub auth: Arc<AuthManager>,
    pub events: Arc<EventBus>,
    pub media: Arc<MediaRegistry>,
}

impl AppState {
    pub fn new(
        catalog: Arc<SqliteCatalog>,
        auth: Arc<AuthManager>,
        events: Arc<EventBus>,
        media: Arc<MediaRegistry>,
    ) -> Result<Arc<Self>, ContractError> {
        // Hydrate persisted personal blocks from `policy_rules` fail-closed at startup.
        let blocked = catalog.list_blocked_file_ids()?;
        auth.seed_blocked_files(blocked);
        Ok(Arc::new(Self {
            catalog,
            auth,
            events,
            media,
        }))
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/auth/bootstrap", post(bootstrap_handler))
        .route("/api/v1/auth/login", post(login_handler))
        .route("/api/v1/auth/logout", post(logout_handler))
        .route("/api/v1/files/{id}/block", post(block_file_handler))
        .route("/api/v1/query", post(query_handler))
        .route("/api/v1/selections", post(create_selection_handler))
        .route("/api/v1/events", get(events_handler))
        .route("/api/v1/media/{id}", get(media_handler))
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

async fn query_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(ast): Json<QueryAst>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let compiled = match compile_query(&ast) {
        Ok(c) => c,
        Err(err) => return json_error(StatusCode::BAD_REQUEST, "invalid_query", err.to_string()),
    };
    match ast.projection {
        Projection::Files => match state.catalog.execute_file_query(&compiled) {
            Ok(page) => {
                let items: Vec<Value> = page
                    .items
                    .into_iter()
                    .map(|r| {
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
                    })
                    .collect();
                (
                    StatusCode::OK,
                    [
                        (header::CACHE_CONTROL, "private, no-store"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    Json(json!({
                        "meta": page.meta,
                        "total_distinct": page.total_distinct,
                        "next_cursor": page.next_cursor,
                        "items": items,
                    })),
                )
                    .into_response()
            }
            Err(err) => json_error(StatusCode::BAD_REQUEST, "query_failed", err.to_string()),
        },
        Projection::Sets => match state.catalog.execute_set_query(&compiled) {
            Ok(page) => {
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
                (
                    StatusCode::OK,
                    [
                        (header::CACHE_CONTROL, "private, no-store"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    Json(json!({
                        "meta": page.meta,
                        "total_distinct": page.total_distinct,
                        "next_cursor": page.next_cursor,
                        "items": items,
                    })),
                )
                    .into_response()
            }
            Err(err) => json_error(StatusCode::BAD_REQUEST, "query_failed", err.to_string()),
        },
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
    serve_media(
        state.auth.clone(),
        state.media.clone(),
        session.token,
        file_id,
        &headers,
    )
}
