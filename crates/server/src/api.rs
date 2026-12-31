//! Axum HTTP router and handlers enforcing unified same-origin auth, CSRF,
//! query execution, selection manifest snapshots, personal blocking, SSE, and Range streaming.

use crate::auth::{AuthError, AuthManager};
use crate::list_jobs_api::{self, Opens};
use crate::qol_api;
use crate::range::{MediaRegistry, serve_media, serve_reader_with_range};
use crate::sse::{EventBus, stream_events, unauthorized_sse_response};
use crate::work::{self, Kind, Work};
use crate::worker::{DownloadRequest, JobRunner, automatic_destinations};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::GroupId;
use bindiggity_contracts::{
    ContentType, ContractError, FileId, HealthResponse, JobId, ManifestId, MemberExpr, Projection,
    ProviderEndpointId, QueryAst, QueryPublicationMeta, SetId,
};
use bindiggity_engine::catalog::{
    AggregateWait, Asker, BrowseSetItem, CatalogFileRow, CatalogReadRepository,
    DirectorySearchQuery, FileBrowseRequest, MAX_SENDERS, PopulationSummary, ProviderDeleteOutcome,
    ProviderEndpointInput, ProviderEndpointRow, SqliteCatalog, Wants,
    facets::FacetQueryRequest,
    grouped_list::GroupedOptions,
    threaded::{ThreadDownload, ThreadNodesRequest},
};
use bindiggity_engine::grouping::{self, subject_pattern, subject_title};
use bindiggity_engine::jobs::coordinator::{Coordinator, EffectiveLimits, ResourceProfile};
use bindiggity_engine::jobs::{JobKind, JobStore};
use bindiggity_engine::media::{DEFAULT_THUMBNAIL_RAM_BYTES, MediaCoordinator, ThumbnailDecoder};
use bindiggity_engine::nntp::Pool;
use bindiggity_engine::query::QueryInputs;
use bindiggity_engine::storage::{
    DraftCredentials, DraftEndpoint, FilesystemIntentManager, PrivateRootManager,
    ProviderPoolBuildResult, build_draft_pool, build_provider_pools, remove_endpoint_credentials,
    set_endpoint_credentials,
};
use bindiggity_engine::{
    archives, downloads, nzb,
    policies::{ExistingRule, PolicyEngine, RuleDraft},
    storage::lifecycle,
};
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
    pub(crate) qol: RwLock<bindiggity_engine::qol::UsenetQolSettings>,
    pub catalog: Arc<SqliteCatalog>,
    pub auth: Arc<AuthManager>,
    pub events: Arc<EventBus>,
    pub media: Arc<MediaRegistry>,
    pub media_coordinator: Arc<MediaCoordinator>,
    pub jobs_runner: Arc<JobRunner>,
    providers: RwLock<ProviderRuntimeState>,
    /// Held while the stored pause schedule is read, changed and written back.
    pub(crate) schedule_changes: std::sync::Mutex<()>,
    pub(crate) playback: crate::playback_api::PlaybackSessions,
    /// What stopped automatic scans at the scheduler's last pass.
    pub(crate) scan_hold: std::sync::Mutex<Option<crate::scheduler::ScanHold>>,
    /// Set to have the scheduler look at once for scans to start.
    pub(crate) scan_now: std::sync::atomic::AtomicBool,
    pub(crate) backups: crate::backups_api::BackupRuns,
    pub(crate) compact: crate::compact_api::CompactState,
    /// What goes on in the background because it can take long.
    pub works: crate::work::Works,
    /// Looks into scrambled files to find out what they are.
    pub content: Arc<bindiggity_engine::unscramble::ContentChecker>,
    pub(crate) storage_sizes: crate::storage_sizes::StorageSizes,
    /// Present where the browser runs on the computer that has the files.
    pub(crate) locations: crate::storage_locations::Locations,
    pub(crate) file_opener: std::sync::OnceLock<Arc<dyn crate::saved_files_api::FileOpener>>,
    /// Unknown for a program built without its Git history.
    pub(crate) build: std::sync::OnceLock<crate::about_api::Build>,
}

impl AppState {
    /// It guards no value of its own, so a panic while it was held must not end every later
    /// change, among them the start of a crawl.
    pub(crate) fn changing_schedule(&self) -> std::sync::MutexGuard<'_, ()> {
        self.schedule_changes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn new(
        catalog: Arc<SqliteCatalog>,
        auth: Arc<AuthManager>,
        events: Arc<EventBus>,
        media: Arc<MediaRegistry>,
    ) -> Result<Arc<Self>, ContractError> {
        // Reconcile any interrupted `running` jobs from an unclean shutdown fail-closed at startup.
        JobStore(&catalog).reconcile_interrupted_jobs()?;
        // Personal blocks hold from the first request on.
        auth.check_each_file({
            let catalog = catalog.clone();
            move |id| {
                PolicyEngine(&catalog)
                    .is_effectively_blocked(id)
                    .inspect_err(|err| {
                        tracing::warn!(error = %err, "unable to check a file against the rules");
                    })
                    .ok()
            }
        });
        let media_coordinator = MediaCoordinator::new(
            catalog.clone(),
            64 * 1024 * 1024,
            DEFAULT_THUMBNAIL_RAM_BYTES,
        );
        let qol = catalog.with_reader(bindiggity_engine::qol::load)?;
        bindiggity_engine::qol::apply_runtime(&qol);
        media_coordinator.refresh_routing(&qol.provider_routing);
        let app = Arc::new_cyclic(|state| Self {
            jobs_runner: JobRunner::with_state(
                catalog.clone(),
                events.clone(),
                media_coordinator.clone(),
                state.clone(),
            ),
            content: Arc::new(bindiggity_engine::unscramble::ContentChecker::new(
                catalog.clone(),
                media_coordinator.clone(),
            )),
            catalog,
            auth,
            events,
            media,
            media_coordinator,
            providers: Default::default(),
            schedule_changes: Default::default(),
            playback: Default::default(),
            scan_hold: Default::default(),
            scan_now: Default::default(),
            backups: Default::default(),
            compact: Default::default(),
            works: Default::default(),
            storage_sizes: Default::default(),
            locations: Default::default(),
            file_opener: Default::default(),
            build: Default::default(),
            qol: RwLock::new(qol),
        });
        app.jobs_runner
            .set_propagation(&app.qol.read().unwrap().propagation_delay);
        Ok(app)
    }

    pub fn attach_storage_and_pools(
        &self,
        root: Arc<PrivateRootManager>,
        pools: Vec<Arc<Pool>>,
    ) -> Result<(), ContractError> {
        root.check_downloads_identity(&self.catalog)?;
        let _claims = self.jobs_runner.lock_claims();
        self.media_coordinator
            .attach_storage_and_pools(root.clone(), pools);
        // Allowances and the bandwidth cap must hold before the first transfer.
        self.accounts().load()?;
        crate::automation::apply_bandwidth(self)?;
        // Finish or abandon download publications interrupted by a crash, and
        // reclaim their `.inflight` residue. One unrecoverable intent must not
        // keep the application from starting, so a failure is reported and skipped.
        match FilesystemIntentManager::new(&root, &self.catalog).reconcile_intents() {
            Ok(counts) => tracing::info!(
                finalized = counts.finalized,
                abandoned = counts.abandoned,
                conflicts = counts.conflicts,
                unsafe_paths = counts.unsafe_paths,
                residuals_removed = counts.residuals_removed,
                "reconciled interrupted download publications"
            ),
            Err(err) => tracing::warn!(error = %err, "download publication recovery failed"),
        }
        let recovered = PolicyEngine(&self.catalog).recover_pending_local_deletions(&root)?;
        for id in &recovered.deleted_file_ids {
            self.media.evict(*id);
        }
        self.media_coordinator
            .purge_files(&recovered.deleted_file_ids);
        crate::automation::apply_queue_auto_clear(self, true);
        self.jobs_runner.notify();
        Ok(())
    }

    pub(crate) fn accounts(&self) -> bindiggity_engine::accounts::ProviderAccounts<'_> {
        bindiggity_engine::accounts::ProviderAccounts {
            catalog: &self.catalog,
            governor: self.media_coordinator.governor(),
        }
    }

    pub fn attach_thumbnail_decoder(&self, decoder: Arc<dyn ThumbnailDecoder>) {
        self.media_coordinator.attach_thumbnail_decoder(decoder);
    }

    /// Lets the page open downloaded files on this computer. Only for an application that
    /// nobody can reach from another one.
    pub fn attach_file_opener(&self, opener: Arc<dyn crate::saved_files_api::FileOpener>) {
        let _ = self.file_opener.set(opener);
    }

    /// Names the commit that this program was built from, for the About page.
    pub fn attach_build(&self, build: crate::about_api::Build) {
        let _ = self.build.set(build);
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
                // A new account or role changes which work each provider may do.
                self.accounts().load()?;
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
        .route("/api/v1/media/thumbnails/stream", post(thumbnail_stream))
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
        .route("/api/v1/crawls/estimate", post(crawl_estimate_handler))
        .route("/api/v1/jobs/{id}", get(job_get_handler))
        .route("/api/v1/jobs/{id}/pause", post(job_pause_handler))
        .route("/api/v1/jobs/{id}/resume", post(job_resume_handler))
        .route("/api/v1/jobs/{id}/cancel", post(job_cancel_handler))
        .merge(phase_five_router(state.clone()))
        .merge(
            crate::accounts_api::routes()
                .merge(crate::library_api::routes())
                .merge(crate::download_queue::routes())
                .merge(crate::work::routes())
                .merge(crate::aliases_api::routes())
                .merge(list_jobs_api::routes())
                .route_layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    authenticate_request,
                )),
        )
        .layer(axum::middleware::from_fn(off_runtime))
        .with_state(state)
}

/// Requests handled at once. Below Tokio's limit of 512 blocking threads, because
/// a handler can itself wait for blocking work.
static HANDLERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(128);

struct Waiting(Asker);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.leave();
    }
}

/// Lists, counts and exports change nothing, and neither do lookups. So they can end half way
/// when the user has gone on to another list, cancels the export or leaves the page.
fn wants(method: &Method, path: &str) -> Wants {
    /// These store what they fetch, or note that it could not be had.
    const FETCH: [&str; 4] = [
        "/api/v1/media/",
        "/api/v1/playback/",
        "/api/v1/downloads/",
        "/api/v1/files/",
    ];
    if path == "/api/v1/query"
        || path.starts_with("/api/v1/query/")
        || path == "/api/v1/files/status"
        || path == "/api/v1/nzb/export"
    {
        Wants::List
    } else if method == Method::GET && !FETCH.iter().any(|fetch| path.starts_with(fetch)) {
        Wants::Lookup
    } else {
        Wants::Change
    }
}

/// How long the body of a request may take to arrive. Everything but an NZB file is small.
const BODY_TIME: std::time::Duration = std::time::Duration::from_secs(20);
/// The most that a handler with a small body accepts, which is also Axum's own limit.
const SMALL_BODY: usize = 2 * 1024 * 1024;

fn takes_large_body(path: &str) -> bool {
    path.starts_with("/api/v1/nzb/")
        || path.contains("/supplemental-nzb")
        || path == "/api/v1/backups/restore-tier-a"
}

/// Waits for the body before the request takes a place among the handlers. Otherwise a few slow
/// clients, who need not be signed in, could take all of them. Requests that may carry a large
/// file are checked for a session first and pass unread.
async fn with_body(request: axum::extract::Request) -> Result<axum::extract::Request, Response> {
    use axum::body::HttpBody;
    if request.body().is_end_stream() || takes_large_body(request.uri().path()) {
        return Ok(request);
    }
    let (parts, body) = request.into_parts();
    match tokio::time::timeout(BODY_TIME, axum::body::to_bytes(body, SMALL_BODY)).await {
        Ok(Ok(bytes)) => Ok(axum::extract::Request::from_parts(parts, bytes.into())),
        Ok(Err(_)) => Err(json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "body_too_large",
            "the request is too large or was cut off",
        )),
        Err(_) => Err(json_error(
            StatusCode::REQUEST_TIMEOUT,
            "body_timeout",
            "the request took too long to arrive",
        )),
    }
}

/// Handlers read and write the catalog directly, and a write waits for the crawl
/// commit in progress. Run them on the blocking pool, so that none of that stalls
/// the network connections, streams and timers on the async runtime.
async fn off_runtime(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let request = match with_body(request).await {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    let _permit = HANDLERS.acquire().await.expect("never closed");
    let runtime = tokio::runtime::Handle::current();
    // Both are dropped with this future when the client disconnects.
    let (_connected, disconnected) = tokio::sync::oneshot::channel::<()>();
    let asker = Asker::new(wants(request.method(), request.uri().path()));
    let _waiting = Waiting(asker.clone());
    let handled = tokio::task::spawn_blocking(move || {
        Asker::during(Some(asker), || {
            runtime.block_on(async move {
                tokio::select! {
                    response = next.run(request) => Some(response),
                    _ = disconnected => None,
                }
            })
        })
    })
    .await;
    match handled {
        Ok(Some(response)) => response,
        Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
        _ => json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "shutting_down",
            "the server is shutting down",
        ),
    }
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
        .route(
            "/api/v1/providers/reconnect",
            post(crate::connections::try_now),
        )
        .route(
            "/api/v1/providers/refresh",
            post(crate::stuck_jobs::refresh_providers),
        )
        .route("/api/v1/query/summary", post(query_summary))
        .route("/api/v1/query/matches", post(query_matches))
        .route("/api/v1/query/facets", post(query_facets))
        .route("/api/v1/query/grouped", post(query_grouped))
        .route("/api/v1/senders", get(senders))
        .route("/api/v1/query/grouped/files", post(query_grouped_files))
        .route("/api/v1/query/quick-preview", post(query_quick_preview))
        .route("/api/v1/query/thread-nodes", post(thread_nodes))
        .route("/api/v1/sets", post(create_set))
        .route("/api/v1/sets/{id}/add-members", post(add_set_members))
        .route("/api/v1/sets/{id}/dissolve", post(dissolve_set))
        .route("/api/v1/files/{id}/sets", get(sets_of_file))
        .route(
            "/api/v1/categories/policy",
            post(crate::category_api::apply_policy),
        )
        .route(
            "/api/v1/categories/policy/plan",
            post(crate::category_api::plan_policy),
        )
        .route(
            "/api/v1/categories/policy/undo",
            post(crate::category_api::undo_policy),
        )
        .route(
            "/api/v1/categories/delete/plan",
            post(crate::category_api::plan_delete),
        )
        .route(
            "/api/v1/categories/delete/execute",
            post(crate::category_api::delete),
        )
        .route(
            "/api/v1/qol/queue-auto-clear/{queue}",
            put(qol_api::put_queue_auto_clear),
        )
        .route(
            "/api/v1/settings/usenet-qol",
            get(crate::qol_api::get).put(crate::qol_api::put),
        )
        .route(
            "/api/v1/settings/ui-preferences",
            get(ui_preferences).post(save_ui_preferences),
        )
        .route("/api/v1/groups/directory", get(group_directory))
        .route("/api/v1/groups/directory/sync", post(sync_directory))
        .route(
            "/api/v1/groups/{id}",
            axum::routing::patch(update_group).delete(crate::group_removal::remove_group),
        )
        .route("/api/v1/groups/{id}/remove/plan", post(plan_group))
        .route("/api/v1/groups/{id}/coverage", get(group_coverage))
        .route(
            "/api/v1/policies/{id}",
            axum::routing::put(update_policy).delete(delete_rule),
        )
        .route("/api/v1/virtual-scopes/{id}", delete(delete_scope))
        .route("/api/v1/files/{id}", get(single_file))
        .route("/api/v1/jobs/{id}/retry", post(retry_job))
        .route("/api/v1/selections/{id}/execute", post(execute_selection))
        .route(
            "/api/v1/selection-manifests/from-query",
            post(create_selection_from_query_handler),
        )
        .route(
            "/api/v1/selection-manifests/{id}/status",
            get(selection_manifest_status_handler),
        )
        .route("/api/v1/groups", get(groups_handler).post(create_group))
        .route("/api/v1/policies", get(policies).post(create_policy))
        .route("/api/v1/policies/{id}/toggle", post(toggle_policy))
        .route("/api/v1/policies/{id}/exceptions", post(policy_exception))
        .route("/api/v1/downloads/{id}", delete(delete_copy))
        .route("/api/v1/files/{id}/metadata", delete(purge_metadata))
        .route("/api/v1/files/{id}/repair-plan", get(repair_plan))
        .route("/api/v1/downloads/partials/{id}", delete(discard_partial))
        .route(
            "/api/v1/nzb/preview",
            post(preview_nzb).layer(axum::extract::DefaultBodyLimit::max(MAX_NZB_BODY)),
        )
        .route(
            "/api/v1/nzb/import",
            post(import_nzb).layer(axum::extract::DefaultBodyLimit::max(MAX_NZB_BODY)),
        )
        .route("/api/v1/nzb/export", post(export_nzb))
        .route(
            "/api/v1/jobs/{id}/supplemental-nzb",
            post(supplement_nzb).layer(axum::extract::DefaultBodyLimit::max(MAX_NZB_BODY)),
        )
        .route(
            "/api/v1/jobs/{id}/supplemental-nzb/preview",
            post(preview_supplement).layer(axum::extract::DefaultBodyLimit::max(MAX_NZB_BODY)),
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
        .route(
            "/api/v1/storage/diagnostics",
            get(crate::storage_sizes::diagnostics),
        )
        .route("/api/v1/storage/prune/plan", post(plan_prune))
        .route("/api/v1/storage/prune/execute", post(execute_prune))
        .route("/api/v1/storage/maintenance", post(maintenance))
        .route(
            "/api/v1/settings/profile",
            get(profile).post(update_profile),
        )
        .route("/api/v1/automation/switches", get(switches))
        .route("/api/v1/automation/switches/{key}", post(update_switch))
        .route("/api/v1/providers/stats", get(provider_stats))
        .route("/api/v1/decision-evidence", get(decision_evidence))
        .route("/api/v1/prefetch", post(prefetch))
        .merge(crate::backups_api::router())
        .merge(crate::compact_api::router())
        .merge(crate::retention::router())
        .merge(crate::schedule_api::router())
        .merge(crate::playback_api::router())
        .merge(crate::passwords_api::router())
        .merge(crate::saved_files_api::router())
        .merge(crate::storage_locations::router())
        .merge(crate::about_api::router())
        .merge(crate::content_api::routes())
        .merge(crate::thumbnail_api::router())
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

pub(crate) fn json_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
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
    state.media_coordinator.clear_prefetch();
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
    let cleanup = match crate::automation::BlockCleanup::prepare(&state) {
        Ok(cleanup) => cleanup,
        Err(err) => return contract_err_response(err),
    };
    // Stop running streams first: saving the block waits for the disk, and a
    // slow one would let the file play on past the revocation limit.
    state.auth.block_file(file_id);
    let meta = match state.catalog.record_personal_block(file_id) {
        Ok(m) => m,
        Err(err) => {
            state.auth.apply_blocked_file_delta(&[], &[file_id]);
            return json_error(StatusCode::BAD_REQUEST, "block_failed", err.to_string());
        }
    };
    evict_files(&state, &[file_id]);
    // From here on the saved rule refuses the file, until the user takes that back.
    state.auth.rules_changed();
    state.auth.apply_blocked_file_delta(&[], &[file_id]);
    cleanup.finish(&state).await;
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
        "subject_pattern": subject_pattern(
            r.normalized_subject.as_deref(),
            r.display_filename.as_deref(),
        ),
        "subject_title": subject_title(
            r.normalized_subject.as_deref(),
            r.display_filename.as_deref(),
        ),
        "post_date_utc": r.post_date_utc,
        "known_bytes": r.known_bytes,
        "completeness": r.completeness,
        "availability": r.availability,
    })
}

/// Opt-in collapsing of multi-volume archive parts within one release context
/// (`normalized_sender` + `subject_pattern`). When disabled, rows are returned untouched.
fn collapse_archive_json_rows(rows: Vec<Value>) -> Vec<Value> {
    if rows.len() < 2 {
        return rows;
    }
    let contexts: Vec<String> = rows
        .iter()
        .map(|row| {
            let sender = row["normalized_sender"].as_str().unwrap_or("");
            let pattern = row["subject_pattern"]
                .as_str()
                .filter(|pattern| !pattern.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    subject_pattern(
                        row["normalized_subject"].as_str(),
                        row["display_filename"].as_str(),
                    )
                })
                .unwrap_or_default();
            format!("{sender}\x1f{pattern}")
        })
        .collect();
    let names: Vec<&str> = rows
        .iter()
        .map(|row| row["display_filename"].as_str().unwrap_or(""))
        .collect();
    let inputs: Vec<(&str, &str)> = contexts
        .iter()
        .map(String::as_str)
        .zip(names.iter().copied())
        .collect();
    let collapsed = bindiggity_engine::grouping::collapse_archive_parts(&inputs);
    if collapsed.is_empty() {
        return rows;
    }
    let mut by_rep = std::collections::HashMap::new();
    let mut absorbed = vec![false; rows.len()];
    for group in collapsed {
        for &idx in &group.member_indices {
            if idx != group.representative_index {
                absorbed[idx] = true;
            }
        }
        by_rep.insert(group.representative_index, group);
    }
    let mut out = Vec::with_capacity(rows.len());
    for (idx, mut row) in rows.iter().cloned().enumerate() {
        if absorbed[idx] {
            continue;
        }
        if let Some(group) = by_rep.remove(&idx) {
            let member_file_ids: Vec<Value> = group
                .member_indices
                .iter()
                .filter_map(|&m| rows[m].get("file_id").cloned())
                .collect();
            let members: Vec<Value> = group
                .member_indices
                .iter()
                .map(|&m| rows[m].clone())
                .collect();
            if let Some(obj) = row.as_object_mut() {
                obj.insert(
                    "collapsed_archive".into(),
                    json!({
                        "base_name": group.base_name,
                        "pattern": group.pattern,
                        "member_file_ids": member_file_ids,
                        "present_count": group.present_count,
                        "missing_parts": group.missing_parts,
                        "missing_count": group.missing_count,
                        "has_duplicates": group.has_duplicates,
                        "unknown_completeness": group.unknown_completeness,
                        "members": members,
                    }),
                );
            }
        }
        out.push(row);
    }
    out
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
        #[serde(default)]
        max_crosspost_groups: Option<u32>,
        search_phrase: Option<String>,
        branch: Option<MemberExpr>,
        cursor: Option<String>,
        #[serde(default)]
        opens: Option<bool>,
        #[serde(default)]
        collapse_archives: bool,
    },
    Plain {
        #[serde(default)]
        max_crosspost_groups: Option<u32>,
        #[serde(flatten)]
        ast: QueryAst,
    },
}

impl QueryPayload {
    fn request(&self) -> FileBrowseRequest<'_> {
        match self {
            Self::WithInputs {
                ast,
                search_phrase,
                max_crosspost_groups,
                branch,
                cursor,
                ..
            } => FileBrowseRequest {
                ast,
                search_phrase: search_phrase.as_deref(),
                max_crosspost_groups: *max_crosspost_groups,
                branch: branch.as_ref(),
                cursor: cursor.as_deref(),
            },
            Self::Plain {
                ast,
                max_crosspost_groups,
            } => FileBrowseRequest {
                ast,
                max_crosspost_groups: *max_crosspost_groups,
                search_phrase: None,
                branch: None,
                cursor: None,
            },
        }
    }

    /// See [`list_jobs_api::Opens`].
    fn opens(&self) -> Option<bool> {
        match self {
            Self::WithInputs { opens, .. } => *opens,
            Self::Plain { .. } => None,
        }
    }

    fn collapse_archives(&self) -> bool {
        match self {
            Self::WithInputs {
                collapse_archives, ..
            } => *collapse_archives,
            Self::Plain { .. } => false,
        }
    }
}

fn summary_fields(summary: PopulationSummary) -> Value {
    let hierarchy: Vec<Value> = summary
        .hierarchy
        .into_iter()
        .map(|(key, buckets)| json!({ "key": key, "buckets": buckets }))
        .collect();
    json!({
        "total_distinct": summary.total,
        "total_is_exact": summary.total_is_exact,
        "pending": summary.pending,
        "hierarchy": hierarchy,
    })
}

fn browse_page(
    state: &AppState,
    req: FileBrowseRequest<'_>,
    collapse_archives: bool,
) -> Result<Value, ContractError> {
    let page = state.catalog.browse_files(req, AggregateWait::default())?;
    let mut body = summary_fields(page.summary);
    body["meta"] = json!(page.meta);
    body["next_cursor"] = json!(page.next_cursor);
    let mut items: Vec<Value> = page.items.iter().map(serialize_file_row).collect();
    if collapse_archives {
        items = collapse_archive_json_rows(items);
    }
    body["items"] = Value::Array(items);
    Ok(body)
}

/// How long a request for pending counts waits for them. A browser has six connections at most,
/// so a longer wait would hold up the rest of the page.
const SUMMARY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// After this long, the facets come from the newest files, and the page asks again.
const FACETS_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// The counts of a file query whose page was returned before they were ready.
async fn query_summary(
    State(s): State<Arc<AppState>>,
    Json(payload): Json<QueryPayload>,
) -> ApiResult {
    off_the_runtime(move || {
        let opens = payload.opens();
        let request = FileBrowseRequest {
            cursor: None,
            ..payload.request()
        };
        let wait = AggregateWait {
            small: SUMMARY_WAIT,
            large: SUMMARY_WAIT,
        };
        let sets = SqliteCatalog::browses_sets_by_position(request.ast);
        let listing = if sets {
            opens.map(|o| list_jobs_api::sets(&request, o))
        } else if SqliteCatalog::browses_by_position(request.ast) {
            opens.map(|o| list_jobs_api::files(&request, o, payload.collapse_archives()))
        } else {
            return Err(invalid("this query always returns its counts with the page").into());
        };
        Ok(json_ok(list_jobs_api::with_job(listing, || {
            let (meta, summary) = if sets {
                s.catalog.browse_sets_summary(request, wait)?
            } else {
                s.catalog.browse_summary(request, wait)?
            };
            let mut body = summary_fields(summary);
            body["meta"] = json!(meta);
            Ok(body)
        })?))
    })
    .await
}

#[derive(Deserialize)]
struct MatchRequest {
    query: QueryPayload,
    file_ids: Vec<FileId>,
}

/// Which of the named files a query matches.
async fn query_matches(
    State(s): State<Arc<AppState>>,
    Json(MatchRequest { query, file_ids }): Json<MatchRequest>,
) -> ApiResult {
    let request = FileBrowseRequest {
        cursor: None,
        ..query.request()
    };
    if !SqliteCatalog::browses_by_position(request.ast) {
        return Err(invalid("only a file query can be matched against files").into());
    }
    let (meta, file_ids) = s.catalog.matching_files(request, &file_ids)?;
    Ok(json_ok(json!({ "meta": meta, "file_ids": file_ids })))
}

fn serialize_set_item(item: &BrowseSetItem) -> Value {
    match item {
        BrowseSetItem::Singleton(file) => {
            let mut dto = serialize_file_row(file);
            dto["is_singleton"] = json!(true);
            dto
        }
        BrowseSetItem::Set {
            row,
            user_confirmed,
            membership_locked,
            sequence_locked,
        } => json!({
            "user_confirmed": user_confirmed,
            "membership_locked": membership_locked,
            "sequence_locked": sequence_locked,
            "set_id": row.set_id,
            "title": row.title,
            "content_type": row.content_type,
            "set_tag": row.set_tag,
            "total_authorized_count": row.total_authorized_count,
            "eligible_count": row.eligible_count,
            "matching_count": row.matching_count,
        }),
    }
}

async fn query_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(payload): Json<QueryPayload>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    let opens = payload.opens();
    let collapse_archives = payload.collapse_archives();
    let request = payload.request();
    let ast = request.ast;
    if SqliteCatalog::browses_by_position(ast) {
        let listing = opens.map(|o| list_jobs_api::files(&request, o, collapse_archives));
        return list_jobs_api::with_job(listing, || {
            browse_page(&state, request, collapse_archives)
        })
        .map_or_else(contract_err_response, json_ok);
    }
    if SqliteCatalog::browses_sets_by_position(ast) {
        let listing = opens.map(|opens| list_jobs_api::sets(&request, opens));
        let body = list_jobs_api::with_job(listing, || {
            let page = state
                .catalog
                .browse_sets(request, AggregateWait::default())?;
            let mut body = summary_fields(page.summary);
            body["meta"] = json!(page.meta);
            body["next_cursor"] = json!(page.next_cursor);
            body["items"] = page.items.iter().map(serialize_set_item).collect();
            Ok(body)
        });
        return body.map_or_else(contract_err_response, json_ok);
    }
    let (offset, expected_snapshot) = match parse_cursor(request.cursor) {
        Ok(parsed) => parsed,
        Err(resp) => return resp,
    };
    let (policy_snapshot, rules) = match PolicyEngine(&state.catalog).query_predicate_rules() {
        Ok(ids) => ids,
        Err(err) => return contract_err_response(err),
    };
    let snapshot = (
        policy_snapshot.catalog_revision,
        policy_snapshot.policy_generation,
    );
    if expected_snapshot.is_some_and(|s| s != snapshot) {
        return contract_err_response(ContractError::StaleRevision);
    }
    let expected_snapshot = Some(snapshot);
    let inputs = QueryInputs {
        inline_predicate_rules: Some(rules),
        search_phrase: request.search_phrase,
        max_crosspost_groups: request.max_crosspost_groups,
        branch: request.branch,
        unbounded: true,
        ..Default::default()
    };
    let compiled = match bindiggity_engine::query::compile_browse(ast, &inputs) {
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
                let mut items: Vec<Value> = page.items.iter().map(serialize_file_row).collect();
                if collapse_archives {
                    items = collapse_archive_json_rows(items);
                }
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
                .execute_browse_sets(&compiled, offset, expected_snapshot)
            {
                Ok(page) => {
                    let next_cursor = format_cursor(&page.meta, page.next_cursor);
                    let items: Vec<Value> = page.items.iter().map(serialize_set_item).collect();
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
    let (manifest_id, digest_hex, meta, stats) = match state
        .catalog
        .create_selection_summary(&req.action_kind, &req.file_ids)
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
            "known_bytes":stats.known_bytes,"unknown_size_count":stats.unknown_size_count,
            "excluded_blocked_count":stats.excluded_blocked_count,"excluded_hidden_count":stats.excluded_hidden_count,
            "meta": meta,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct SelectionFromQueryPayload {
    action_kind: String,
    query: QueryPayload,
    #[serde(default)]
    options: Option<GroupedOptions>,
    #[serde(default)]
    group: Vec<String>,
    #[serde(default)]
    expected_catalog_revision: Option<i64>,
    #[serde(default)]
    expected_policy_generation: Option<i64>,
    #[serde(default)]
    expected_alias_generation: Option<i64>,
    #[serde(default)]
    label: Option<String>,
}

async fn create_selection_from_query_handler(
    State(s): State<Arc<AppState>>,
    Json(payload): Json<SelectionFromQueryPayload>,
) -> ApiResult {
    let label = payload.label.clone();
    let job = move |s: &Arc<AppState>, work: &Work| -> Result<Value, ApiError> {
        let req = FileBrowseRequest {
            cursor: None,
            ..payload.query.request()
        };
        let built = s.catalog.build_selection_manifest_from_query(
            &payload.action_kind,
            req,
            payload.options.as_ref(),
            &payload.group,
            payload.expected_catalog_revision,
            payload.expected_policy_generation,
            payload.expected_alias_generation,
            || work.is_stopped(),
            |done, total| work.report(s, done, total),
        )?;
        Ok(json!({
            "manifest_id": built.manifest_id.to_string(),
            "digest_hex": built.digest_hex,
            "total_files": built.total_files,
            "known_bytes": built.known_bytes,
            "unknown_size_count": built.unknown_size_count,
            "meta": built.meta,
            "alias_generation": built.alias_generation,
        }))
    };
    work::run(&s, StatusCode::CREATED, Kind::BuildSelection, label, job).await
}

async fn selection_manifest_status_handler(
    State(s): State<Arc<AppState>>,
    Path(id): Path<ManifestId>,
) -> ApiResult {
    let status = s
        .catalog
        .manifest_status(id.get())?
        .ok_or(ApiError::Missing("unknown selection manifest"))?;
    Ok(json_ok(json!({
        "manifest_id": id,
        "state": status.state,
        "action_kind": status.action_kind,
        "catalog_revision": status.catalog_revision,
        "policy_generation": status.policy_generation,
        "total_files": status.total_files,
        "progress_done": status.progress_done,
    })))
}

#[derive(Deserialize)]
struct ExecuteSelection {
    confirmed: bool,
    set_id: Option<SetId>,
}
async fn execute_selection(
    State(s): State<Arc<AppState>>,
    Path(id): Path<ManifestId>,
    Json(req): Json<ExecuteSelection>,
) -> ApiResult {
    if !req.confirmed {
        return Err(invalid("confirmation required").into());
    }
    let action = s
        .catalog
        .selection_action(id.get())?
        .ok_or(ApiError::Missing("unknown selection"))?;
    let changed = match action.as_str() {
        "delete_local_copy" => {
            let root = root(&s)?;
            let job =
                move |s: &Arc<AppState>, work: &Work| delete_selected_copies(s, work, &root, id);
            return work::run(&s, StatusCode::OK, Kind::DeleteCopies, None, job).await;
        }
        "delete_set_relationship" | "remove_from_set" => {
            let count = s
                .catalog
                .remove_selection_relationships(id.get(), req.set_id)?;
            sync_policy(&s)?;
            count
        }
        _ => return Err(invalid("unsupported selection action").into()),
    };
    let meta = s.catalog.current_publication_meta()?;
    s.events.publish("catalog_updated", json!(&meta));
    Ok(json_ok(
        json!({"manifest_id":id,"changed":changed,"failed_local_paths":[],"meta":meta}),
    ))
}

fn delete_selected_copies(
    s: &AppState,
    work: &Work,
    root: &PrivateRootManager,
    id: ManifestId,
) -> Result<Value, ApiError> {
    let (mut done, mut all) = (0, 0);
    let result = PolicyEngine(&s.catalog).delete_selection_local_copies(
        root,
        id.get(),
        |so_far, total| {
            (done, all) = (so_far, total);
            work.report(s, so_far as u64, Some(total as u64));
            !work.is_stopped()
        },
    )?;
    evict_files(s, &result.deleted_file_ids);
    let meta = s.catalog.current_publication_meta()?;
    s.events.publish("catalog_updated", json!(&meta));
    Ok(json!({
        "manifest_id": id, "changed": result.deleted_file_ids.len(),
        "failed_local_paths": result.failed_local_paths, "meta": meta,
        "total_copies": all, "stopped": done < all,
    }))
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
    match state.media_coordinator.open_reader(file_id).await {
        Ok(_) if require_retrieval(&state, file_id).is_err() => blocked_file_response(),
        Ok(reader) => {
            serve_reader_with_range(state.auth.clone(), session.token, file_id, reader, &headers)
        }
        Err(err) => media_error(err, false),
    }
}

fn blocked_file_response() -> Response {
    media_error(
        ContractError::Unauthorized("file is personally blocked".into()),
        false,
    )
}

pub(crate) fn media_error(err: ContractError, thumbnail: bool) -> Response {
    let (status, code) = media_error_kind(&err, thumbnail);
    let mut response = json_error(status, code, crate::failure_text::response(&err));
    crate::range::apply_base_security_headers(response.headers_mut());
    response
}

fn media_error_kind(err: &ContractError, thumbnail: bool) -> (StatusCode, &'static str) {
    match err {
        ContractError::Unauthorized(_) => (StatusCode::FORBIDDEN, "forbidden"),
        ContractError::InvalidQuery(m) if thumbnail && !m.contains("no segments") => {
            (StatusCode::BAD_REQUEST, "invalid_thumbnail")
        }
        ContractError::InvalidQuery(_) => (StatusCode::NOT_FOUND, "media_not_found"),
        _ => (StatusCode::SERVICE_UNAVAILABLE, "media_unavailable"),
    }
}

#[derive(Deserialize)]
struct ThumbnailBatch {
    items: Vec<ThumbnailItem>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Hash)]
struct ThumbnailItem {
    file_id: FileId,
    edge: u32,
}

type ThumbnailResult = Result<(Arc<Vec<u8>>, Option<u64>), ContractError>;

fn forbidden_thumbnail() -> ThumbnailResult {
    Err(ContractError::Unauthorized(
        "file is personally blocked".into(),
    ))
}

fn thumbnail_frame(item: ThumbnailItem, result: ThumbnailResult) -> bytes::Bytes {
    let mut header = json!({"file_id":item.file_id, "edge":item.edge, "ok":result.is_ok()});
    let image: &[u8] = match &result {
        Ok((bytes, duration)) => {
            header["content_type"] = json!(
                bindiggity_engine::media::thumbnail_type(bytes)
                    .unwrap_or("application/octet-stream")
            );
            if let Some(ms) = duration {
                header["duration_ms"] = json!(ms);
            }
            bytes
        }
        Err(err) => {
            header["code"] = json!(media_error_kind(err, true).1);
            header["error"] = json!(crate::failure_text::response(err));
            &[]
        }
    };
    header["body_len"] = json!(image.len());
    let json = header.to_string();
    let mut frame = Vec::with_capacity(4 + json.len() + image.len());
    frame.extend_from_slice(&(json.len() as u32).to_be_bytes());
    frame.extend_from_slice(json.as_bytes());
    frame.extend_from_slice(image);
    frame.into()
}

struct ThumbnailStream {
    auth: Arc<AuthManager>,
    token: Arc<str>,
    rx: tokio::sync::mpsc::Receiver<(ThumbnailItem, u64, bytes::Bytes)>,
    // Dropping the HTTP body aborts every worker, including reads waiting on NNTP.
    workers: tokio::task::JoinSet<()>,
}

impl futures_core::Stream for ThumbnailStream {
    type Item = Result<bytes::Bytes, std::convert::Infallible>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use std::task::Poll;
        let next = self.rx.poll_recv(cx);
        if !self.auth.is_session_valid(&self.token) {
            self.workers.abort_all();
            return Poll::Ready(None);
        }
        next.map(|frame| {
            frame.map(|(item, frame_gen, bytes)| {
                Ok(
                    if self.auth.is_file_blocked_in_memory(item.file_id) != Some(false)
                        || frame_gen != self.auth.revocation_generation()
                    {
                        thumbnail_frame(item, forbidden_thumbnail())
                    } else {
                        bytes
                    },
                )
            })
        })
    }
}

const STREAM_WORKERS: usize = 8;
static THUMBNAIL_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);

async fn thumbnail_allowed(auth: &Arc<AuthManager>, id: FileId, gen_before: u64) -> bool {
    let check = auth.clone();
    tokio::task::spawn_blocking(move || !check.is_file_blocked(id))
        .await
        .unwrap_or(false)
        && auth.revocation_generation() == gen_before
}

async fn thumbnail_allowed_current(auth: &Arc<AuthManager>, id: FileId) -> bool {
    for _ in 0..2 {
        let gen_now = auth.revocation_generation();
        let check = auth.clone();
        let allowed = tokio::task::spawn_blocking(move || !check.is_file_blocked(id))
            .await
            .unwrap_or(false);
        if !allowed {
            return false;
        }
        if auth.revocation_generation() == gen_now {
            return true;
        }
    }
    false
}

fn stream_thumbnails<F, Fut>(
    auth: Arc<AuthManager>,
    token: String,
    items: Vec<ThumbnailItem>,
    fetch: F,
) -> Response
where
    F: Fn(ThumbnailItem, std::time::Instant) -> Fut + Clone + Sync + Send + 'static,
    Fut: Future<Output = ThumbnailResult> + Send,
{
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_WORKERS);
    let token: Arc<str> = token.into();
    let mut workers = tokio::task::JoinSet::new();
    let count = items.len().min(STREAM_WORKERS);
    // Include time waiting behind the per-stream worker limit as well as global admission.
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(15);
    let items = Arc::new(std::sync::Mutex::new(items.into_iter()));
    for _ in 0..count {
        let (auth, token, tx, items, fetch) = (
            auth.clone(),
            token.clone(),
            tx.clone(),
            items.clone(),
            fetch.clone(),
        );
        workers.spawn(async move {
            let mut rev = auth.subscribe_revocation();
            loop {
                let Some(item) = items.lock().unwrap().next() else {
                    return;
                };
                rev.borrow_and_update();
                let gen_before = auth.revocation_generation();
                let lookup = async {
                    let _permit = THUMBNAIL_SLOTS.acquire().await.unwrap();
                    if Instant::now() >= deadline {
                        return Err(ContractError::MandatorySandboxUnavailable("thumbnail deadline exceeded".into()));
                    }
                    if !auth.is_session_valid(&token)
                        || !thumbnail_allowed(&auth, item.file_id, gen_before).await {
                        return forbidden_thumbnail();
                    }
                    let result = fetch(item, deadline).await;
                    if !thumbnail_allowed(&auth, item.file_id, gen_before).await {
                        return forbidden_thumbnail();
                    }
                    result
                };
                let result = tokio::select! {
                    biased;
                    _ = rev.changed() => forbidden_thumbnail(),
                    result = tokio::time::timeout_at(deadline.into(), lookup) =>
                        result.unwrap_or_else(|_| Err(ContractError::MandatorySandboxUnavailable("thumbnail deadline exceeded".into()))),
                };
                if !auth.is_session_valid(&token) {
                    return;
                }
                if tx
                    .send((item, gen_before, thumbnail_frame(item, result)))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        });
    }
    let stream = ThumbnailStream {
        auth,
        token,
        rx,
        workers,
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

async fn thumbnail_stream(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    batch: Result<Json<ThumbnailBatch>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match state.auth.authenticate(&Method::POST, &headers) {
        Ok(session) => session,
        Err(err) => return auth_error_response(err),
    };
    let Ok(Json(mut batch)) = batch else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !(1..=64).contains(&batch.items.len())
        || batch.items.iter().any(|i| !(16..=512).contains(&i.edge))
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_thumbnail",
            "expected 1 to 64 thumbnails with edges between 16 and 512",
        );
    }
    let mut seen = HashSet::new();
    batch.items.retain(|i| seen.insert(*i));
    stream_thumbnails(
        state.auth.clone(),
        session.token,
        batch.items,
        move |item, deadline| {
            let media = state.media_coordinator.clone();
            async move {
                let bytes = media
                    .get_or_create_thumbnail_until(item.file_id, item.edge, deadline)
                    .await?;
                let duration =
                    tokio::task::spawn_blocking(move || media.thumbnail_duration_ms(item.file_id))
                        .await
                        .ok()
                        .flatten();
                Ok((bytes, duration))
            }
        },
    )
}

#[derive(Deserialize)]
struct ThumbnailQuery {
    #[serde(default = "default_true")]
    include_duration: bool,
    edge: Option<u32>,
    /// Answers only with a thumbnail that exists already.
    #[serde(default)]
    stored: bool,
}

async fn media_thumbnail_handler(
    State(state): State<Arc<AppState>>,
    Path(raw_id): Path<i64>,
    headers: HeaderMap,
    Query(query): Query<ThumbnailQuery>,
) -> Response {
    let session = match state.auth.authenticate(&Method::GET, &headers) {
        Ok(session) => session,
        Err(err) => return auth_error_response(err),
    };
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
    if !thumbnail_allowed_current(&state.auth, id).await {
        return blocked_file_response();
    }
    let media = &state.media_coordinator;
    let thumbnail = if query.stored {
        match media.stored_thumbnail(id, edge).await {
            Ok(Some(bytes)) => Ok(bytes),
            Ok(None) => {
                return json_error(
                    StatusCode::NOT_FOUND,
                    "not_stored",
                    "no thumbnail is stored",
                );
            }
            Err(err) => Err(err),
        }
    } else {
        media.get_or_create_thumbnail(id, edge).await
    };
    match thumbnail {
        Ok(bytes) => {
            let mut response = (
                [
                    (
                        header::CONTENT_TYPE,
                        bindiggity_engine::media::thumbnail_type(&bytes)
                            .unwrap_or("application/octet-stream"),
                    ),
                    (header::CACHE_CONTROL, "private, no-store"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (
                        header::CONTENT_SECURITY_POLICY,
                        "default-src 'none'; sandbox",
                    ),
                ],
                bytes::Bytes::copy_from_slice(&bytes),
            )
                .into_response();
            // Making a still often reads the length too, so the tile gets both at once.
            let media = media.clone();
            if query.include_duration
                && let Ok(Some(ms)) =
                    tokio::task::spawn_blocking(move || media.thumbnail_duration_ms(id)).await
            {
                response
                    .headers_mut()
                    .insert("x-media-duration-ms", ms.into());
            }
            if !thumbnail_allowed_current(&state.auth, id).await {
                return blocked_file_response();
            }
            if !state.auth.is_session_valid(&session.token) {
                return auth_error_response(crate::auth::AuthError {
                    status: StatusCode::UNAUTHORIZED,
                    code: "session_revoked",
                    message: "session expired or revoked".into(),
                });
            }
            response
        }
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
    state.auth.bump_revocation_generation();
    state.events.publish("cache_purged", json!({}));
    json_ok(json!({ "stats": state.media_coordinator.cache_stats() }))
}

async fn downloads_list_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return Ok(auth_error_response(err));
    }
    off_the_runtime(move || {
        let copies = match state.catalog.list_local_copies() {
            Ok(rows) => rows
                .into_iter()
                .map(|r| {
                    json!({
                        "local_copy_id": r.local_copy_id.to_string(),
                        "file_id": r.file_id,
                        "openable": downloads::opens_directly(&r.managed_rel_path),
                        "managed_rel_path": r.managed_rel_path,
                        "blake3_hex": r.blake3_hex,
                        "byte_size": r.byte_size,
                        "state": r.state,
                        "verified_at_utc": r.verified_at_utc,
                    })
                })
                .collect::<Vec<_>>(),
            Err(err) => {
                return Ok(unreadable_response(
                    &err,
                    "downloads_error",
                    "The list of downloads",
                ));
            }
        };
        let partials = match state.media_coordinator.storage_root() {
            Some(root) => {
                match FilesystemIntentManager::new(&root, &state.catalog).visible_partials() {
                    Ok(partials) => partials,
                    Err(err) => {
                        return Ok(unreadable_response(
                            &err,
                            "downloads_error",
                            "The list of downloads",
                        ));
                    }
                }
            }
            None => Vec::new(),
        };
        Ok(match JobStore(&state.catalog).list_downloads() {
            Ok(jobs) => {
                let mut reply = json!({"local_copies":copies,"partials":partials,"jobs":jobs});
                crate::download_queue::annotate_waits(&state, &jobs, &mut reply["jobs"]);
                json_ok(reply)
            }
            Err(err) => unreadable_response(&err, "downloads_error", "The list of downloads"),
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum DownloadsRequest {
    File(DownloadRequest),
    ThreadFile {
        file_id: FileId,
        thread: ThreadDownload,
    },
    Manifest {
        manifest_id: ManifestId,
        thread: Option<ThreadDownload>,
        #[serde(default)]
        repair: bool,
    },
    FromQuery {
        query: Box<QueryPayload>,
        #[serde(default)]
        options: Box<Option<GroupedOptions>>,
        #[serde(default)]
        group: Vec<String>,
        #[serde(default)]
        thread: Option<ThreadDownload>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        expected_catalog_revision: Option<i64>,
        #[serde(default)]
        expected_policy_generation: Option<i64>,
        #[serde(default)]
        expected_alias_generation: Option<i64>,
    },
}

fn stream_manifest_downloads(
    s: &Arc<AppState>,
    work: &Work,
    manifest_id: i64,
    expected_total: Option<u64>,
    thread: Option<&ThreadDownload>,
    runtime: Option<&tokio::runtime::Handle>,
) -> Result<Value, ApiError> {
    const BATCH: usize = 5_000;
    let mut after = 0i64;
    let mut summary = DownloadSummary::new(expected_total, MAX_RETURNED_ITEMS);
    let mut stopped = false;
    work.report(s, 0, expected_total);
    loop {
        if work.is_stopped() {
            stopped = true;
            break;
        }
        let files = s
            .catalog
            .list_selection_manifest_items_after(manifest_id, after, BATCH)?;
        if files.is_empty() {
            if summary.done == 0 {
                return Err(ApiError::Missing("empty or unknown manifest"));
            }
            if expected_total.is_none() {
                work.report(s, summary.done, Some(summary.done));
            }
            break;
        }
        after = files.last().unwrap().get();
        let requests: Vec<DownloadRequest> = files
            .into_iter()
            .map(|file_id| DownloadRequest {
                file_id,
                dest_rel_path: None,
                repair: false,
            })
            .collect();
        let prepared = with_destinations(s, requests, thread, || !work.is_stopped())?;
        if let Some(runtime) = runtime {
            let root = root(s)?;
            for request in prepared {
                if work.is_stopped() {
                    break;
                }
                if let Some(path) = runtime.block_on(publish_offline_file(s, &root, &request))? {
                    summary.existing(request.file_id, path);
                }
                summary.advance(1, |done, total| work.report(s, done, total));
            }
        } else {
            enqueue_download_batch(s, &prepared, 0, work, &mut summary)?;
        }
    }
    Ok(summary.manifest_result(stopped))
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
    let (requests, thread) = match req {
        DownloadsRequest::File(request) => (vec![request], None),
        DownloadsRequest::ThreadFile { file_id, thread } => (
            vec![DownloadRequest {
                file_id,
                dest_rel_path: None,
                repair: false,
            }],
            Some(thread),
        ),
        DownloadsRequest::Manifest {
            manifest_id,
            thread,
            repair,
        } => {
            // Stream large manifests in keyset batches inside the queued worker so >100k
            // manifests never allocate a giant Vec synchronously on the HTTP thread.
            // Online manifests still in 'building' wait in the background worker;
            // offline mode keeps upfront readiness validation before queueing.
            let status = match state.catalog.manifest_status(manifest_id.get()) {
                Ok(Some(status)) => status,
                Ok(None) => {
                    return json_error(
                        StatusCode::NOT_FOUND,
                        "manifest_not_found",
                        "empty or unknown manifest",
                    );
                }
                Err(err) => return contract_err_response(err),
            };
            if status.state != "ready" && (offline || status.state != "building") {
                return json_error(
                    StatusCode::CONFLICT,
                    "manifest_not_ready",
                    "selection manifest is not ready yet",
                );
            }
            if status.state == "ready" && status.total_files == Some(0) {
                return json_error(
                    StatusCode::NOT_FOUND,
                    "manifest_not_found",
                    "empty or unknown manifest",
                );
            }
            if repair {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    if offline {
                        "repair is not available in offline mode"
                    } else {
                        "repair requires a single file"
                    },
                );
            }
            // The dedicated work thread has no current Tokio runtime of its own.
            let runtime = offline.then(tokio::runtime::Handle::current);
            let queue = move |s: &Arc<AppState>, work: &Work| -> Result<Value, ApiError> {
                let expected_total = loop {
                    if work.is_stopped() {
                        return Ok(json!({ "stopped": true }));
                    }
                    let current = s
                        .catalog
                        .manifest_status(manifest_id.get())?
                        .ok_or(ApiError::Missing("empty or unknown manifest"))?;
                    match current.state.as_str() {
                        "ready" => {
                            if current.total_files == Some(0) {
                                return Err(ApiError::Missing("empty or unknown manifest"));
                            }
                            break current.total_files.map(|n| n.max(0) as u64);
                        }
                        "building" => {
                            work.report(s, current.progress_done.max(0) as u64, None);
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                        _ => {
                            return Err(ApiError::Contract(ContractError::InvalidQuery(format!(
                                "selection manifest ended in state {}",
                                current.state
                            ))));
                        }
                    }
                };
                stream_manifest_downloads(
                    s,
                    work,
                    manifest_id.get(),
                    expected_total,
                    thread.as_ref(),
                    runtime.as_ref(),
                )
            };
            return work::run(
                &state,
                if offline {
                    StatusCode::OK
                } else {
                    StatusCode::CREATED
                },
                Kind::QueueDownloads,
                None,
                queue,
            )
            .await
            .unwrap_or_else(IntoResponse::into_response);
        }
        DownloadsRequest::FromQuery {
            query,
            options,
            group,
            thread,
            label,
            expected_catalog_revision,
            expected_policy_generation,
            expected_alias_generation,
        } => {
            let runtime = offline.then(tokio::runtime::Handle::current);
            let work_label = label.clone();
            let queue = move |s: &Arc<AppState>, work: &Work| -> Result<Value, ApiError> {
                let req = FileBrowseRequest {
                    cursor: None,
                    ..query.request()
                };
                let built = s.catalog.build_selection_manifest_from_query(
                    "download_matching",
                    req,
                    options.as_ref().as_ref(),
                    &group,
                    expected_catalog_revision,
                    expected_policy_generation,
                    expected_alias_generation,
                    || work.is_stopped(),
                    |done, total| work.report(s, done, total),
                )?;
                if built.total_files == 0 {
                    return Ok(json!({
                        "jobs": [],
                        "total_files": 0,
                        "already_downloaded": 0,
                        "missing_files": 0,
                    }));
                }
                stream_manifest_downloads(
                    s,
                    work,
                    built.manifest_id,
                    Some(built.total_files),
                    thread.as_ref(),
                    runtime.as_ref(),
                )
            };
            return work::run(
                &state,
                if offline {
                    StatusCode::OK
                } else {
                    StatusCode::CREATED
                },
                Kind::QueueDownloads,
                work_label,
                queue,
            )
            .await
            .unwrap_or_else(IntoResponse::into_response);
        }
    };
    let result = if offline {
        // Without a network they come from the cache, right away.
        match with_destinations(&state, requests, thread.as_ref(), || true) {
            Ok(requests) => publish_offline_downloads(&state, requests).await,
            Err(err) => Err(err),
        }
    } else {
        let queue = move |s: &Arc<AppState>, work: &Work| {
            let total = requests.len() as u64;
            work.report(s, 0, Some(total));
            let requests = with_destinations(s, requests, thread.as_ref(), || !work.is_stopped())?;
            enqueue_downloads(s, requests, 0, work)
        };
        work::run(
            &state,
            StatusCode::CREATED,
            Kind::QueueDownloads,
            None,
            queue,
        )
        .await
    };
    result.unwrap_or_else(IntoResponse::into_response)
}

/// Checks that the files may be downloaded, and works out where those go that have no place yet.
/// `go_on` ends it with `false`.
fn with_destinations(
    state: &AppState,
    mut requests: Vec<DownloadRequest>,
    thread: Option<&ThreadDownload>,
    go_on: impl Fn() -> bool,
) -> Result<Vec<DownloadRequest>, ApiError> {
    let mut automatic = Vec::new();
    for request in &requests {
        if !go_on() {
            return Ok(requests);
        }
        require_retrieval(state, request.file_id)?;
        if request.dest_rel_path.is_none() {
            automatic.push(request.file_id);
        } else {
            request.destination(&state.catalog, None)?;
        }
    }
    // Worked out for all files at once, because files with a common subject share a folder.
    let storage = state.media_coordinator.storage_root();
    let paths = if let Some(thread) = thread {
        let folders = thread.folders(&state.catalog, &automatic)?;
        automatic
            .iter()
            .zip(folders)
            .map(|(&id, labels)| {
                let filename = state.catalog.get_file_display_filename(id)?;
                Ok(crate::worker::thread_destination(
                    id,
                    filename.as_deref(),
                    &labels,
                ))
            })
            .collect::<Result<Vec<_>, ContractError>>()?
    } else {
        automatic_destinations(&state.catalog, storage.as_deref(), &automatic)?
    };
    let open = (requests.iter_mut()).filter(|request| request.dest_rel_path.is_none());
    for (request, path) in open.zip(paths) {
        request.dest_rel_path = Some(path);
    }
    Ok(requests)
}

const MAX_RETURNED_ITEMS: usize = 10_000;

/// One accumulator for the entire selection, across all keyset pages.
#[derive(Default)]
struct DownloadSummary {
    expected_total: Option<u64>,
    done: u64,
    missing_files: u64,
    limit: usize,
    jobs: Vec<Value>,
    jobs_count: u64,
    already_downloaded: Vec<Value>,
    already_downloaded_count: u64,
}

impl DownloadSummary {
    fn new(expected_total: Option<u64>, limit: usize) -> Self {
        Self {
            expected_total,
            limit,
            ..Self::default()
        }
    }

    fn advance(&mut self, processed: usize, report: impl FnOnce(u64, Option<u64>)) {
        self.done += processed as u64;
        report(self.done, self.expected_total);
    }

    fn existing(&mut self, file_id: FileId, path: String) {
        self.already_downloaded_count += 1;
        if self.already_downloaded.len() < self.limit {
            self.already_downloaded
                .push(json!({"file_id": file_id, "managed_rel_path": path}));
        }
    }

    fn queued(&mut self, job: &impl Serialize) {
        self.jobs_count += 1;
        if self.jobs.len() < self.limit {
            self.jobs.push(json!(job));
        }
    }

    fn manifest_result(self, stopped: bool) -> Value {
        let truncated = self.jobs_count > self.jobs.len() as u64
            || self.already_downloaded_count > self.already_downloaded.len() as u64;
        let mut result = json!({
            "jobs_count": self.jobs_count,
            "already_downloaded_count": self.already_downloaded_count,
            "items_truncated": truncated,
            "missing_files": self.missing_files,
            "total_files": self.done,
            "stopped": stopped,
        });
        result["jobs"] = Value::Array(self.jobs);
        result["already_downloaded"] = Value::Array(self.already_downloaded);
        result
    }
}

/// Puts files with a chosen place in the download queue. What is queued before a stop stays.
pub(crate) fn enqueue_downloads(
    state: &AppState,
    requests: Vec<DownloadRequest>,
    priority: i64,
    work: &Work,
) -> Result<Value, ApiError> {
    let total = requests.len() as u64;
    let mut summary = DownloadSummary::new(Some(total), usize::MAX);
    work.report(state, 0, Some(total));
    enqueue_download_batch(state, &requests, priority, work, &mut summary)?;
    Ok(json!({
        "jobs": summary.jobs, "already_downloaded": summary.already_downloaded,
        "missing_files": summary.missing_files, "total_files": total, "stopped": summary.done < total,
    }))
}

fn enqueue_download_batch(
    state: &AppState,
    requests: &[DownloadRequest],
    priority: i64,
    work: &Work,
    summary: &mut DownloadSummary,
) -> Result<(), ApiError> {
    /// Each step is one write, which waits for that of a crawl.
    const STEP: usize = 200;
    let store = JobStore(&state.catalog);
    let storage = state.media_coordinator.storage_root();
    for step in requests.chunks(STEP) {
        if work.is_stopped() {
            break;
        }
        let mut new = Vec::with_capacity(step.len());
        for request in step {
            if !request.repair
                && let (Some(root), Some(path)) = (&storage, &request.dest_rel_path)
            {
                let path = format!("downloads/{path}");
                if downloads::already_downloaded(root, &state.catalog, request.file_id, &path)? {
                    summary.existing(request.file_id, path);
                    continue;
                }
            }
            new.push((
                format!("dl:{}", request.file_id),
                json!(request).to_string(),
            ));
        }
        let queued = store.enqueue_downloads(&new, priority)?;
        summary.missing_files += (new.len() - queued.len()) as u64;
        summary.advance(step.len(), |done, total| work.report(state, done, total));
        state.jobs_runner.notify();
        for job in queued {
            state.events.publish(
                "job_updated",
                json!({"job_id":job.job_id,"state":job.state}),
            );
            summary.queued(&job);
        }
    }
    Ok(())
}

pub(crate) fn json_ok(value: Value) -> Response {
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

fn provider_json(
    row: &ProviderEndpointRow,
    runtime: &ProviderRuntimeState,
    media: &MediaCoordinator,
) -> Value {
    let pool = media.pool_for_endpoint(row.endpoint_id);
    json!({
        "unreachable_since_utc": pool.and_then(|pool| pool.unreachable_since()),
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
        .map(|row| provider_json(row, &runtime, &state.media_coordinator))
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

/// The user name and password in a provider form. Both or neither must be given.
fn entered_credentials<'a>(
    username: Option<&'a str>,
    password: Option<&'a str>,
    clear: bool,
) -> Result<Option<(&'a str, &'a str)>, ApiError> {
    match (username, password) {
        (None, None) => Ok(None),
        _ if clear => Ok(None),
        (Some(user), Some(pass))
            if !user.is_empty()
                && !pass.is_empty()
                && !user.contains(['\r', '\n', '\0'])
                && !pass.contains(['\r', '\n', '\0']) =>
        {
            Ok(Some((user, pass)))
        }
        _ => Err(
            invalid("both username and password are required to update provider credentials")
                .into(),
        ),
    }
}

/// The connection part of the provider form, before it is saved.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderDraft {
    /// The provider being edited. Absent while adding one.
    endpoint_id: Option<ProviderEndpointId>,
    host: String,
    port: u16,
    tls_mode: String,
    username: Option<String>,
    password: Option<String>,
    #[serde(default)]
    clear_credentials: bool,
}

/// The connection to test for unsaved settings, and which credentials it signs in with.
pub(crate) fn draft_pool(
    state: &AppState,
    draft: &ProviderDraft,
) -> Result<(Arc<Pool>, DraftCredentials), ApiError> {
    let entered = entered_credentials(
        draft.username.as_deref(),
        draft.password.as_deref(),
        draft.clear_credentials,
    )?;
    if rustls_pki_types::ServerName::try_from(draft.host.trim()).is_err() {
        return Err(invalid("invalid TLS server name").into());
    }
    let root = root(state)?;
    let runtime = state.providers.read().map_err(|_| provider_lock_error())?;
    let saved = draft
        .endpoint_id
        .map(|id| existing_provider(state, id))
        .transpose()?;
    let (pool, source) = build_draft_pool(
        &root,
        runtime.ca_cert_file.as_deref(),
        runtime.credentials_file.as_deref(),
        &DraftEndpoint {
            saved: saved.as_ref(),
            host: &draft.host,
            port: draft.port,
            tls_mode: &draft.tls_mode,
            entered,
            use_stored: !draft.clear_credentials,
        },
    )?;
    if let Some(saved) = &saved {
        // Unchanged settings use the provider's own connections, which may all be busy. The
        // provider would refuse one more.
        if source == DraftCredentials::Stored
            && let Some(own) = state.media_coordinator.pool_for_endpoint(saved.endpoint_id)
        {
            return Ok((own, source));
        }
        // Everything else on a known account still counts toward its allowance.
        pool.attach_governor(state.media_coordinator.governor().clone());
    }
    Ok((Arc::new(pool), source))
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
    let credentials = entered_credentials(
        payload.username.as_deref(),
        payload.password.as_deref(),
        clear,
    )?;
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
        json!({ "provider": provider_json(&row, &runtime, &state.media_coordinator), "credentials_locked": runtime.credentials_locked }),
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
        ProviderDeleteOutcome::Deleted => {
            if state
                .qol
                .read()
                .unwrap()
                .provider_routing
                .overrides
                .contains_key(&id.get())
            {
                let mut next = state.qol.read().unwrap().clone();
                next.provider_routing.overrides.remove(&id.get());
                if let Ok(saved) = bindiggity_engine::qol::save(&state.catalog, next) {
                    crate::qol_api::install(&state, saved);
                }
            }
            "deleted"
        }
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
    crate::group_removal::check_stays(&state, req.group_name.trim())?;
    let _guard = state.providers.read().map_err(|_| provider_lock_error())?;
    let (group_id, epoch_id) =
        state
            .catalog
            .ensure_followed_newsgroup(req.endpoint_id, &req.group_name, req.followed)?;
    Ok(json_ok(
        json!({ "group": { "group_id": group_id, "group_name": req.group_name.trim(), "followed": req.followed }, "epoch_id": epoch_id }),
    ))
}

/// Runs work that may wait for the drive, so that other requests go on meanwhile.
pub(crate) async fn off_the_runtime(
    work: impl FnOnce() -> ApiResult + Send + 'static,
) -> ApiResult {
    let asker = Asker::current();
    tokio::task::spawn_blocking(move || Asker::during(asker, work))
        .await
        .map_err(|err| ContractError::Persistence(format!("request task failed: {err}")))?
}

pub(crate) async fn groups_handler(State(s): State<Arc<AppState>>) -> ApiResult {
    off_the_runtime(move || {
        let removing = s.jobs_runner.removing().clone();
        let errors = s.jobs_runner.removal_errors().clone();
        // One that is being removed is gone for whoever removed it, however long the rest takes.
        let groups = s.catalog.list_newsgroups_enriched()?.into_iter();
        let groups = groups.filter(|group| !removing.contains(&group.group_id));
        let groups: Vec<_> = groups
            .map(|group| {
                let error = errors.get(&group.group_id);
                let mut group = json!(group);
                group["removal_error"] = json!(error);
                group
            })
            .collect();
        Ok(json_ok(json!({ "groups": groups })))
    })
    .await
}
/// How completely the group was read from each provider.
async fn group_coverage(State(s): State<Arc<AppState>>, Path(id): Path<GroupId>) -> ApiResult {
    Ok(json_ok(json!({"providers":s.catalog.group_coverage(id)?})))
}
async fn group_directory(
    State(s): State<Arc<AppState>>,
    Query(query): Query<DirectorySearchQuery>,
) -> ApiResult {
    off_the_runtime(move || {
        let removing = s.jobs_runner.removing().clone();
        let mut page = s.catalog.search_group_directory(&query)?;
        for group in &mut page.items {
            // A provider still has it, but it is not one of the user's any more.
            if group.group_id.is_some_and(|id| removing.contains(&id)) {
                (group.group_id, group.followed) = (None, false);
                group.catalog_stats = None;
            }
        }
        Ok(json_ok(json!(page)))
    })
    .await
}
#[derive(Deserialize)]
struct SyncDirectoryRequest {
    endpoint_id: Option<ProviderEndpointId>,
    wildmat: Option<String>,
    #[serde(default)]
    include_descriptions: bool,
}
async fn sync_directory(
    State(s): State<Arc<AppState>>,
    Json(req): Json<SyncDirectoryRequest>,
) -> ApiResult {
    let offline = || -> Result<(), ApiError> {
        if Coordinator(&s.catalog).is_offline()? {
            Err(ApiError::Unavailable(
                "Offline mode is on. Turn it off, then try again.",
            ))
        } else {
            Ok(())
        }
    };
    offline()?;
    let pools = match req.endpoint_id {
        Some(id) => vec![
            s.media_coordinator
                .pool_for_endpoint(id)
                .ok_or(ApiError::Missing("endpoint has no active pool"))?,
        ],
        None => s.media_coordinator.pools(),
    };
    let mut results = Vec::new();
    for pool in pools {
        offline()?;
        let remote = |e: bindiggity_engine::nntp::Error| match e {
            bindiggity_engine::nntp::Error::Configuration => {
                ApiError::Contract(invalid("invalid directory request"))
            }
            _ => ApiError::Unavailable("provider directory unavailable"),
        };
        let mut client = pool.acquire().await.map_err(remote)?;
        offline()?;
        let entries = client
            .list_active(req.wildmat.as_deref())
            .await
            .map_err(remote)?;
        let descriptions = if req.include_descriptions {
            offline()?;
            client
                .list_newsgroups(req.wildmat.as_deref())
                .await
                .map_err(remote)?
                .into_iter()
                .collect()
        } else {
            Default::default()
        };
        let (state, endpoint, whole) = (s.clone(), pool.endpoint_id(), req.wildmat.is_none());
        let stats = tokio::task::spawn_blocking(move || {
            (state.catalog).upsert_directory_entries(endpoint, &entries, &descriptions, whole)
        })
        .await
        .map_err(|err| ContractError::Persistence(format!("directory task failed: {err}")))??;
        s.events.publish("groups_updated", json!(&stats));
        results.push(stats);
    }
    Ok(json_ok(json!({"endpoints":results})))
}
#[derive(Deserialize)]
struct FollowRequest {
    followed: bool,
}
async fn update_group(
    State(s): State<Arc<AppState>>,
    Path(id): Path<GroupId>,
    Json(req): Json<FollowRequest>,
) -> ApiResult {
    let group = s.catalog.set_group_followed(id, req.followed)?;
    let result =
        json!({"group_id":group.group_id,"group_name":group.group_name,"followed":group.followed});
    s.events.publish("groups_updated", result.clone());
    s.events.publish(
        "catalog_updated",
        json!(s.catalog.current_publication_meta()?),
    );
    Ok(json_ok(result))
}
async fn plan_group(State(s): State<Arc<AppState>>, Path(id): Path<GroupId>) -> ApiResult {
    let count = move |s: &Arc<AppState>, work: &Work| {
        let (name, epochs) = s.catalog.group_epochs(id)?;
        let mut plan = json!(work.reading(|| s.catalog.plan_group_removal(id))?);
        let jobs = s
            .jobs_runner
            .count_active_jobs_for_group(id, &name, &epochs)?;
        plan["active_jobs"] = json!(jobs);
        Ok(plan)
    };
    work::run(&s, StatusCode::OK, Kind::CountGroup, None, count).await
}
/// Files that are gone must not be served from memory either.
pub(crate) fn evict_files(s: &AppState, ids: &[FileId]) {
    for id in ids {
        s.media.evict(*id);
    }
    s.media_coordinator.purge_files(ids);
}

async fn delete_rule(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let changed = PolicyEngine(&s.catalog).delete_rule(decimal_id(&id)?)?;
    sync_policy(&s)?;
    if changed {
        s.events.publish(
            "policy_updated",
            json!(s.catalog.current_publication_meta()?),
        );
    }
    Ok(json_ok(json!({"deleted":changed})))
}
async fn delete_scope(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    Ok(json_ok(
        json!({"deleted":s.catalog.delete_virtual_scope(decimal_id(&id)?)?}),
    ))
}
async fn single_file(State(s): State<Arc<AppState>>, Path(id): Path<FileId>) -> ApiResult {
    if s.auth.is_file_blocked(id) {
        return Ok(blocked_file_response());
    }
    let file = s
        .catalog
        .visible_file(id)?
        .ok_or(ApiError::Missing("file unavailable"))?;
    let mut row = serialize_file_row(&file);
    row["is_personally_hidden"] = json!(file.is_personally_hidden);
    row["is_personally_blocked"] = json!(file.is_personally_blocked);
    row["original_subject"] = json!(s.catalog.original_subject(id)?);
    row["posted_bytes"] = json!(s.catalog.posted_sizes([id])?.get(&id.get()));
    Ok(json_ok(row))
}
async fn retry_job(State(s): State<Arc<AppState>>, Path(id): Path<JobId>) -> ApiResult {
    let _claims = s.jobs_runner.lock_claims();
    let store = JobStore(&s.catalog);
    let changed = store.retry(id)?;
    let job = store.get(id)?.ok_or(ApiError::Missing("unknown job"))?;
    if changed {
        s.events
            .publish("job_updated", json!({"job_id":id,"state":job.state}));
        s.jobs_runner.notify();
    }
    Ok(json_ok(json!({"changed":changed,"job":job})))
}

async fn jobs_list_handler(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::GET, &headers) {
        return auth_error_response(err);
    }
    let jobs = match JobStore(&state.catalog).list() {
        Ok(jobs) => jobs,
        Err(err) => return unreadable_response(&err, "jobs_error", "The list of jobs"),
    };
    let mut waits = state.jobs_runner.crawl_waits().unwrap_or_else(|err| {
        tracing::warn!(error = %err, "unable to tell what the crawls wait for");
        Default::default()
    });
    let jobs: Vec<_> = (jobs.into_iter())
        .map(|job| {
            let wait = waits.remove(&job.job_id);
            let mut job = json!(job);
            if let Some(wait) = wait {
                job["waits"] = json!(wait);
            }
            job
        })
        .collect();
    // The page tells from it how long ago a running crawl last got something.
    json_ok(json!({
        "jobs": jobs,
        "now_utc": crate::automation::now(),
        // Work that seems to stand still may only be waiting for this.
        "writing_secs": state.catalog.current_write().map_or(0, |write| write.since.elapsed().as_secs()),
    }))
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
        "pause" => state.jobs_runner.pause_job(job_id),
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
        state.jobs_runner.notify();
    }
    json_ok(json!({ "changed": changed, "job": job }))
}

pub(crate) fn json_with_status(status: StatusCode, value: Value) -> Response {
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

/// For a list that the catalog keeps, so that a failure is never blamed on a provider.
fn unreadable_response(err: &ContractError, code: &str, what: &str) -> Response {
    let (status, code) = if crate::failure_text::is_catalog_busy(err) {
        (StatusCode::SERVICE_UNAVAILABLE, "catalog_busy")
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, code)
    };
    json_error(status, code, crate::failure_text::unreadable(err, what))
}

fn contract_err_response(err: ContractError) -> Response {
    let (status, code) = match &err {
        ContractError::InvalidQuery(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        ContractError::StaleRevision => (StatusCode::CONFLICT, "stale_revision"),
        ContractError::ExternalFileConflict(_) => (StatusCode::CONFLICT, "conflict"),
        ContractError::Unauthorized(_) => (StatusCode::FORBIDDEN, "forbidden"),
        _ if crate::failure_text::is_catalog_busy(&err) => {
            (StatusCode::SERVICE_UNAVAILABLE, "catalog_busy")
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    };
    json_error(status, code, crate::failure_text::response(&err))
}

#[derive(Deserialize)]
struct EnqueueJobRequest {
    kind: JobKind,
    #[serde(default)]
    payload: Value,
    dedupe_key: Option<String>,
    max_attempts: Option<i64>,
}

/// How large a crawl would be, so that the user can confirm a huge one first.
async fn crawl_estimate_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    if let Err(err) = state.auth.authenticate(&Method::POST, &headers) {
        return auth_error_response(err);
    }
    if let Err(err) = crate::automation::require_network(&state) {
        return err.into_response();
    }
    let estimate = state.jobs_runner.estimate_crawl(payload);
    match tokio::time::timeout(std::time::Duration::from_secs(20), estimate).await {
        Ok(Ok(estimate)) => Json(estimate).into_response(),
        Ok(Err(err @ ContractError::InvalidQuery(_))) => contract_err_response(err),
        Ok(Err(err)) => json_error(
            StatusCode::BAD_GATEWAY,
            "provider_unavailable",
            crate::failure_text::response(&err),
        ),
        Err(_) => json_error(
            StatusCode::GATEWAY_TIMEOUT,
            "provider_unavailable",
            "The provider did not answer in time.",
        ),
    }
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
    let _claims = state.jobs_runner.lock_claims();
    if req.kind == JobKind::FileDownload {
        let download: DownloadRequest = match serde_json::from_value(req.payload.clone()) {
            Ok(r) => r,
            Err(e) => return contract_err_response(invalid(e.to_string())),
        };
        if let Err(e) = require_retrieval(&state, download.file_id) {
            return contract_err_response(e);
        }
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
    let cap = req
        .block_cap
        .unwrap_or(bindiggity_engine::catalog::MAX_SET_FILES);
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
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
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
    let page = (state.catalog)
        .eligible_members(set_id, ct, query.offset, query.limit)
        .and_then(|rows| {
            let unsized_files = rows.iter().filter(|(_, f)| f.known_bytes.is_none());
            let posted = (state.catalog).posted_sizes(unsized_files.map(|(_, f)| f.file_id))?;
            Ok((rows, posted))
        });
    match page {
        Ok((rows, posted)) => {
            let volume_gaps =
                if query.offset == 0 && state.qol.read().unwrap().volume_gap_detection.enabled {
                    let full_rows;
                    let source = if query.limit.is_some_and(|lim| rows.len() >= lim) {
                        full_rows = state
                            .catalog
                            .eligible_members(set_id, ct, 0, Some(2001))
                            .unwrap_or_default();
                        &full_rows
                    } else {
                        &rows
                    };
                    let refs: Vec<&str> = source
                        .iter()
                        .filter_map(|(_, f)| f.display_filename.as_deref())
                        .collect();
                    grouping::detect_volume_gaps(&refs)
                } else {
                    None
                };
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
                        "posted_bytes": posted.get(&f.file_id.get()),
                        "completeness": f.completeness,
                        "availability": f.availability,
                    })
                })
                .collect();
            json_ok(json!({ "set_id": set_id, "members": members, "volume_gaps": volume_gaps }))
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

fn catalog_changed(state: &AppState, meta: &QueryPublicationMeta) {
    state.events.publish("catalog_updated", json!(meta));
}

#[derive(Deserialize)]
struct SetFilesRequest {
    file_ids: Vec<FileId>,
    title: Option<String>,
    set_tag: Option<String>,
}

/// Puts the chosen files together into a new set.
async fn create_set(State(s): State<Arc<AppState>>, Json(req): Json<SetFilesRequest>) -> ApiResult {
    let (set_id, meta) =
        s.catalog
            .create_set(&req.file_ids, req.title.as_deref(), req.set_tag.as_deref())?;
    catalog_changed(&s, &meta);
    Ok(json_with_status(
        StatusCode::CREATED,
        json!({ "set_id": set_id, "meta": meta }),
    ))
}

async fn add_set_members(
    State(s): State<Arc<AppState>>,
    Path(id): Path<SetId>,
    Json(req): Json<SetFilesRequest>,
) -> ApiResult {
    let (added, meta) = s.catalog.add_set_members(id, &req.file_ids)?;
    catalog_changed(&s, &meta);
    Ok(json_ok(
        json!({ "set_id": id, "added": added, "meta": meta }),
    ))
}

async fn dissolve_set(State(s): State<Arc<AppState>>, Path(id): Path<SetId>) -> ApiResult {
    let meta = s.catalog.dissolve_set(id)?;
    catalog_changed(&s, &meta);
    Ok(json_ok(json!({ "set_id": id, "meta": meta })))
}

async fn sets_of_file(State(s): State<Arc<AppState>>, Path(id): Path<FileId>) -> ApiResult {
    Ok(json_ok(json!({ "sets": s.catalog.sets_of_file(id)? })))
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

pub(crate) enum ApiError {
    Contract(ContractError),
    Media(ContractError),
    Unavailable(&'static str),
    Missing(&'static str),
}

impl From<ContractError> for ApiError {
    fn from(err: ContractError) -> Self {
        Self::Contract(err)
    }
}

impl ApiError {
    /// What the page says when there is no response to put it in.
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Contract(err) | Self::Media(err) => crate::failure_text::response(err),
            Self::Unavailable(message) | Self::Missing(message) => (*message).to_owned(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Contract(err) => contract_err_response(err),
            Self::Media(err) => media_error(err, false),
            Self::Unavailable(message) => {
                json_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable", message)
            }
            Self::Missing(message) => json_error(StatusCode::NOT_FOUND, "not_found", message),
        }
    }
}

pub(crate) type ApiResult = Result<Response, ApiError>;

pub(crate) fn invalid(message: impl Into<String>) -> ContractError {
    ContractError::InvalidQuery(message.into())
}

pub(crate) fn decimal_id(text: &str) -> Result<i64, ContractError> {
    text.parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && text.bytes().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| invalid("expected a positive decimal ID"))
}

pub(crate) fn file_id(text: &str) -> Result<FileId, ContractError> {
    FileId::new(decimal_id(text)?).ok_or_else(|| invalid("invalid file ID"))
}

pub(crate) fn root(state: &AppState) -> Result<Arc<PrivateRootManager>, ApiError> {
    state
        .media_coordinator
        .storage_root()
        .ok_or(ApiError::Unavailable("private storage is not attached"))
}

/// Call this once a change of the rules is saved. Each file is checked against them when it is
/// asked for, so this only lets go of what is still kept of files that are blocked now. Nothing
/// here may read the whole catalog, because that takes minutes for a large one.
pub(crate) fn sync_policy(state: &AppState) -> Result<(), ContractError> {
    state.auth.rules_changed();
    let mut kept = state.media.files();
    kept.append(&mut state.media_coordinator.files_in_memory());
    let blocked = PolicyEngine(&state.catalog).blocked_among(&kept)?;
    evict_files(state, &Vec::from_iter(blocked));
    remove_stored_thumbnails(state);
    Ok(())
}

/// Call this once files or their sets have changed, because rules can depend on both.
pub(crate) fn files_changed(state: &AppState) {
    state.auth.rules_changed();
}

/// Removes the stored small pictures of blocked files. There can be very many, so nobody waits
/// for it. They are not shown meanwhile.
pub(crate) fn remove_stored_thumbnails(state: &AppState) {
    const AT_ONCE: usize = 500;
    let (catalog, media) = (state.catalog.clone(), state.media_coordinator.clone());
    std::thread::spawn(move || {
        let files = Vec::from_iter(media.files_with_stored_thumbnails());
        for some in files.chunks(AT_ONCE) {
            let some = some.iter().copied().collect();
            match PolicyEngine(&catalog).blocked_among(&some) {
                Ok(blocked) if blocked.is_empty() => {}
                Ok(blocked) => media.purge_files(&Vec::from_iter(blocked)),
                Err(err) => {
                    tracing::warn!(error = %err, "unable to remove the small pictures of blocked files");
                    return;
                }
            }
        }
    });
}

async fn query_facets(
    State(s): State<Arc<AppState>>,
    Json(Opens {
        opens,
        request: req,
        ..
    }): Json<Opens<FacetQueryRequest>>,
) -> ApiResult {
    off_the_runtime(move || {
        let listing = opens.map(|opens| list_jobs_api::counts(&req, opens));
        Ok(json_ok(list_jobs_api::with_job(listing, || {
            Ok(json!(s.catalog.browse_facets(&req, FACETS_WAIT)?))
        })?))
    })
    .await
}

#[derive(Deserialize)]
struct SenderQuery {
    containing: String,
    content_type: Option<ContentType>,
}

/// Names for someone who is typing one.
async fn senders(State(s): State<Arc<AppState>>, Query(query): Query<SenderQuery>) -> ApiResult {
    off_the_runtime(move || {
        let found =
            s.catalog
                .senders_containing(&query.containing, query.content_type, MAX_SENDERS)?;
        Ok(json_ok(json!({ "senders": found })))
    })
    .await
}

#[derive(Deserialize)]
struct GroupedRequest {
    query: QueryPayload,
    #[serde(flatten)]
    options: GroupedOptions,
    /// The path of one group, for a request about its files.
    #[serde(default)]
    group: Vec<String>,
}

/// One page of files under the headings of their groups.
async fn query_grouped(
    State(s): State<Arc<AppState>>,
    Json(req): Json<GroupedRequest>,
) -> ApiResult {
    let opens = req.query.opens();
    let collapse_archives = req.query.collapse_archives();
    let request = req.query.request();
    let options = req.options;
    let listing = opens.map(|o| list_jobs_api::grouped(&request, &options, o, collapse_archives));
    Ok(json_ok(list_jobs_api::with_job(listing, || {
        let mut page = s.catalog.browse_grouped(request, &options)?;
        let mut items: Vec<Value> = page.items.iter().map(serialize_file_row).collect();
        if collapse_archives {
            // Consume the rows before each heading using its original offset. Parent
            // and child headings (and closed groups) may share the same offset.
            let len = items.len();
            let mut rows = items.into_iter();
            let mut collapsed = Vec::with_capacity(len);
            let mut start = 0;
            for heading in &mut page.headings {
                let end = heading.at.clamp(start, len);
                let slice = rows.by_ref().take(end - start).collect();
                collapsed.extend(collapse_archive_json_rows(slice));
                heading.at = collapsed.len();
                start = end;
            }
            collapsed.extend(collapse_archive_json_rows(rows.collect()));
            items = collapsed;
        }
        Ok(json!({
            "meta": page.meta,
            "items": items,
            "headings": page.headings,
            "next_cursor": page.next_cursor,
            "total_distinct": page.total,
            "total_is_exact": page.total_is_exact,
            "total_groups": page.groups,
            "pending": page.pending,
            "sizes_pending": page.sizes_pending,
            "hierarchy": [],
        }))
    })?))
}

#[derive(Deserialize)]
struct QuickPreviewRequest {
    #[serde(flatten)]
    query: QueryPayload,
    #[serde(default)]
    options: Option<GroupedOptions>,
    #[serde(default)]
    group: Vec<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// Fast, bounded preview of a few newest files in a query or group.
async fn query_quick_preview(
    State(s): State<Arc<AppState>>,
    Json(req): Json<QuickPreviewRequest>,
) -> ApiResult {
    off_the_runtime(move || {
        let collapse_archives = req.query.collapse_archives();
        let request = FileBrowseRequest {
            cursor: None,
            ..req.query.request()
        };
        let (meta, rows, has_more) = s.catalog.quick_preview_files(
            request,
            req.options.as_ref(),
            &req.group,
            req.limit.unwrap_or(6),
        )?;
        let mut items: Vec<Value> = rows.iter().map(serialize_file_row).collect();
        if collapse_archives {
            items = collapse_archive_json_rows(items);
        }
        Ok(json_ok(json!({
            "meta": meta,
            "files": items,
            "has_more": has_more,
        })))
    })
    .await
}

/// The files of one group, for actions on all of them.
async fn query_grouped_files(
    State(s): State<Arc<AppState>>,
    Json(req): Json<GroupedRequest>,
) -> ApiResult {
    let request = FileBrowseRequest {
        cursor: None,
        ..req.query.request()
    };
    let ids = s.catalog.grouped_files(request, &req.options, &req.group)?;
    Ok(json_ok(json!({
        "pending": ids.is_none(),
        "file_ids": ids.unwrap_or_default(),
    })))
}

async fn thread_nodes(
    State(s): State<Arc<AppState>>,
    Json(Opens {
        opens,
        collapse_archives,
        request: req,
    }): Json<Opens<ThreadNodesRequest>>,
) -> ApiResult {
    let listing = opens
        .or_else(|| (req.path.len() == req.levels.len()).then_some(true))
        .map(|opens| list_jobs_api::threaded(&req, opens));
    Ok(json_ok(list_jobs_api::with_job(listing, || {
        let mut body = json!(
            s.catalog
                .browse_thread_nodes(&req, AggregateWait::default())?
        );
        if collapse_archives
            && body["kind"] == "files"
            && let Some(files) = body.get_mut("files").and_then(Value::as_array_mut)
        {
            let owned = std::mem::take(files);
            *files = collapse_archive_json_rows(owned);
        }
        Ok(body)
    })?))
}

async fn ui_preferences(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(s.catalog.ui_preferences()?))
}
async fn save_ui_preferences(
    State(s): State<Arc<AppState>>,
    Json(prefs): Json<Value>,
) -> ApiResult {
    s.catalog.save_ui_preferences(&prefs)?;
    Ok(json_ok(prefs))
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
    /// All exceptions of the rule. Without a list a changed rule keeps those that it has.
    exceptions: Option<Vec<Target>>,
    /// The revision that a change began with, so that it never undoes one from another window.
    rule_revision: Option<i64>,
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
    save_policy(&s, None, req).await
}

async fn update_policy(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<RuleRequest>,
) -> ApiResult {
    let existing = ExistingRule {
        rule_id: decimal_id(&id)?,
        revision: req.rule_revision,
    };
    save_policy(&s, Some(existing), req).await
}

async fn save_policy(
    s: &Arc<AppState>,
    existing: Option<ExistingRule>,
    req: RuleRequest,
) -> ApiResult {
    let exceptions = req
        .exceptions
        .map(|all| {
            all.into_iter()
                .map(|e| Ok((e.target_kind, decimal_id(&e.target_id)?)))
                .collect::<Result<Vec<_>, ApiError>>()
        })
        .transpose()?;
    let draft = RuleDraft {
        axis: &req.axis,
        target_kind: &req.target_kind,
        target_id: req.target_id.as_deref().map(decimal_id).transpose()?,
        predicate_json: req.predicate_json.as_deref(),
        enabled: req.enabled != Some(false),
        exceptions: exceptions.as_deref(),
    };
    let cleanup = crate::automation::BlockCleanup::prepare(s)?;
    let (id, meta) = PolicyEngine(&s.catalog).save_rule(existing, &draft)?;
    let response = rule_response(s, id, meta)?;
    cleanup.finish(s).await;
    Ok(response)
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
    let cleanup = crate::automation::BlockCleanup::prepare(&s)?;
    let (_, meta) = PolicyEngine(&s.catalog).toggle_rule(id, req.enabled)?;
    let response = rule_response(&s, id, meta)?;
    cleanup.finish(&s).await;
    Ok(response)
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

/// Room for the largest accepted NZB sent as it is, plus JSON escaping of ordinary ones.
const MAX_NZB_BODY: usize = nzb::MAX_NZB_BYTES + 1024 * 1024;

#[derive(Default, Deserialize)]
struct NzbOptions {
    group_name: Option<String>,
    #[serde(default)]
    accept_name_match: bool,
    /// The name of the NZB file, which can hold the archive password.
    file_name: Option<String>,
}

#[derive(Deserialize)]
struct NzbJson {
    xml: String,
    #[serde(flatten)]
    options: NzbOptions,
}

/// Reads an NZB sent either as `{"xml": ...}` or, for large files, as the raw document with
/// its options in the query string. Raw bytes also keep encodings that JSON cannot carry.
fn nzb_document(
    headers: &HeaderMap,
    query: NzbOptions,
    body: axum::body::Bytes,
) -> Result<(axum::body::Bytes, NzbOptions), ContractError> {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    let (body, mut options) = if json {
        let request: NzbJson =
            serde_json::from_slice(&body).map_err(|e| invalid(format!("invalid request: {e}")))?;
        (request.xml.into(), request.options)
    } else {
        let file_name = crate::passwords_api::sent_file_name(headers);
        (body, NzbOptions { file_name, ..query })
    };
    options.file_name = options
        .file_name
        .filter(|name| name.len() <= crate::passwords_api::MAX_FILE_NAME_BYTES);
    Ok((body, options))
}

/// Runs NZB work off the async threads: a large document takes seconds.
async fn nzb_task<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let asker = Asker::current();
    tokio::task::spawn_blocking(move || Asker::during(asker, work))
        .await
        .map_err(|err| ContractError::Persistence(format!("NZB task failed: {err}")))?
}

async fn preview_nzb(
    State(s): State<Arc<AppState>>,
    Query(query): Query<NzbOptions>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult {
    let (xml, options) = nzb_document(&headers, query, body)?;
    let preview = move || nzb::parse_nzb_preview(&s.catalog, &xml, options.file_name.as_deref());
    nzb_task(move || Ok(json_ok(json!(preview()?)))).await
}

async fn import_nzb(
    State(s): State<Arc<AppState>>,
    Query(query): Query<NzbOptions>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult {
    let (xml, options) = nzb_document(&headers, query, body)?;
    nzb_task(move || {
        if let Some(group) = options
            .group_name
            .as_deref()
            .map(str::trim)
            .filter(|g| !g.is_empty())
            && nzb::parse_nzb(&xml)?
                .iter()
                .any(|file| !file.groups.iter().any(|g| g.eq_ignore_ascii_case(group)))
        {
            return Err(invalid("target group differs from the groups declared in the NZB").into());
        }
        let out = nzb::import_nzb_into_catalog(&s.catalog, &xml, options.file_name.as_deref())?;
        Ok(json_ok(json!({
            "imported_files": out.imported_files,
            "imported_articles": out.imported_segments,
            "skipped_duplicates": out.skipped_duplicates,
            "stored_passwords": out.stored_passwords,
            "newsgroup": out.newsgroup,
            "meta": out.meta,
        })))
    })
    .await
}

pub(crate) fn require_retrieval(s: &AppState, id: FileId) -> Result<(), ContractError> {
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
    #[serde(default)]
    allow_incomplete: bool,
}

/// Exports a selection. When parts are missing and the caller did not allow that, `xml` is null
/// and `report` says what is missing.
async fn export_nzb(State(s): State<Arc<AppState>>, Json(req): Json<ExportRequest>) -> ApiResult {
    nzb_task(move || {
        for id in &req.file_ids {
            require_retrieval(&s, *id)?;
        }
        let ids: Vec<_> = req.file_ids.into_iter().collect();
        let (report, xml) = nzb::export_nzb(&s.catalog, &ids, req.allow_incomplete)?;
        let file_count = ids.len() - report.empty_files.len();
        Ok(json_ok(
            json!({"xml":xml,"file_count":file_count,"report":report}),
        ))
    })
    .await
}

/// The file a supplemental NZB for this job may extend.
fn supplement_target(s: &AppState, id: &str) -> Result<(JobId, FileId), ApiError> {
    let id = JobId::new(decimal_id(id)?).ok_or_else(|| invalid("invalid job ID"))?;
    let job = JobStore(&s.catalog)
        .get(id)?
        .ok_or(ApiError::Missing("unknown job"))?;
    if job.kind != JobKind::FileDownload {
        return Err(invalid("supplemental NZB requires a download job").into());
    }
    let download: DownloadRequest =
        serde_json::from_str(&job.payload_json).map_err(|e| invalid(e.to_string()))?;
    require_retrieval(s, download.file_id)?;
    Ok((id, download.file_id))
}

async fn preview_supplement(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<NzbOptions>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult {
    let (xml, _) = nzb_document(&headers, query, body)?;
    nzb_task(move || {
        let (_, file) = supplement_target(&s, &id)?;
        Ok(json_ok(json!(nzb::propose_supplemental_nzb(
            &s.catalog, file, &xml
        )?)))
    })
    .await
}

async fn supplement_nzb(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<NzbOptions>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult {
    let (xml, options) = nzb_document(&headers, query, body)?;
    nzb_task(move || {
        let (id, file) = supplement_target(&s, &id)?;
        let out =
            nzb::reconcile_supplemental_nzb(&s.catalog, file, &xml, options.accept_name_match)?;
        Ok(json_ok(json!({
            "job_id": id,
            "added_segments": out.added_segments,
            "added_alternatives": out.added_alternatives,
            "missing_parts": out.proposal.missing_parts_after,
        })))
    })
    .await
}

/// Estimates whether PAR2 data can complete or repair a file. Starting the repair is a
/// download request with `repair` set.
async fn repair_plan(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    let plan = bindiggity_engine::repair::plan_repair(&s.media_coordinator, id).await?;
    Ok(json_ok(json!(plan)))
}

/// Gives back the disk space of an interrupted download.
async fn discard_partial(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    let discarded =
        FilesystemIntentManager::new(root(&s)?.as_ref(), &s.catalog).discard_partials(id)?;
    if discarded == 0 {
        return Err(ApiError::Missing("no unfinished download to delete"));
    }
    Ok(json_ok(json!({"file_id":id,"discarded":true})))
}

async fn archive_entries(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    let entries = archives::list_archive_entries(&s.catalog, id)?;
    Ok(archive_response(&s, id, &entries))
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
            // The header is all that is needed, so a huge archive costs a few articles.
            _ => match read_prefix(&s, id, MAX_HEADER).await {
                Ok(bytes) => Arc::new(bytes),
                Err(err) => return Ok(media_error(err, false)),
            },
        }
    };
    let inspection = archives::inspect_archive_bytes(&bytes[..bytes.len().min(MAX_HEADER)])?;
    require_retrieval(&s, id)?;
    let entries = archives::record_archive_entries(&s.catalog, id, &inspection)?;
    Ok(archive_response(&s, id, &entries))
}

fn archive_response(s: &AppState, id: FileId, entries: &[archives::ArchiveEntryRow]) -> Response {
    let dangerous = {
        let cfg = &s.qol.read().unwrap().archive_trap_warnings;
        if cfg.enabled {
            archives::dangerous_entries(entries, &cfg.dangerous_extensions)
        } else {
            Vec::new()
        }
    };
    json_ok(json!({"file_id":id, "entries":entries,
        "has_dangerous_entries": !dangerous.is_empty(), "dangerous_entries": dangerous}))
}

pub(crate) async fn read_prefix(
    state: &AppState,
    id: FileId,
    limit: usize,
) -> Result<Vec<u8>, ContractError> {
    let reader = state.media_coordinator.open_reader(id).await?;
    let mut prefix = Vec::new();
    while prefix.len() < limit {
        let chunk = reader
            .read_at(prefix.len() as u64, limit - prefix.len())
            .await?;
        if chunk.is_empty() {
            break;
        }
        prefix.extend_from_slice(&chunk);
    }
    Ok(prefix)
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
    Ok(json_ok(json!(s.catalog.provider_contribution_stats()?)))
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
    thread_config_json: Option<String>,
    search_phrase: Option<String>,
}

#[derive(Deserialize)]
struct ScopeRequest {
    name: String,
    query_ast: QueryAst,
    search_phrase: Option<String>,
}

fn ast_json(ast: &QueryAst) -> Result<String, ContractError> {
    bindiggity_engine::query::compile_query(ast)?;
    serde_json::to_string(ast).map_err(|err| invalid(err.to_string()))
}

async fn save_search(State(s): State<Arc<AppState>>, Json(req): Json<SearchRequest>) -> ApiResult {
    let search = s.catalog.upsert_saved_search_with_thread_config(
        None,
        &req.name,
        &ast_json(&req.query_ast)?,
        &req.presentation,
        req.thread_config_json.as_deref(),
        req.search_phrase.as_deref(),
    )?;
    Ok(json_with_status(
        StatusCode::CREATED,
        json!({"search":search}),
    ))
}

async fn save_scope(State(s): State<Arc<AppState>>, Json(req): Json<ScopeRequest>) -> ApiResult {
    let scope = s.catalog.upsert_virtual_scope(
        None,
        &req.name,
        &ast_json(&req.query_ast)?,
        req.search_phrase.as_deref(),
    )?;
    Ok(json_with_status(
        StatusCode::CREATED,
        json!({"scope":scope}),
    ))
}

#[derive(Deserialize)]
struct ReviewScopeRequest {
    /// The `counted_revision` of the list on the page.
    up_to_revision: Option<i64>,
}

async fn review_scope(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ReviewScopeRequest>,
) -> ApiResult {
    let scope = s
        .catalog
        .mark_virtual_scope_reviewed(decimal_id(&id)?, req.up_to_revision)?;
    Ok(json_ok(json!({"scope":scope})))
}

#[derive(Deserialize)]
struct BookmarkRequest {
    #[serde(flatten)]
    target: Target,
    label: String,
    note: Option<String>,
}

fn bookmark_json(row: bindiggity_engine::catalog::maintenance::BookmarkRow) -> Value {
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

#[derive(Deserialize)]
struct PruneRequest {
    older_than_utc: Option<i64>,
    group_id: Option<bindiggity_contracts::GroupId>,
    #[serde(default)]
    confirmed: bool,
}

async fn plan_prune(State(s): State<Arc<AppState>>, Json(req): Json<PruneRequest>) -> ApiResult {
    let count = move |s: &Arc<AppState>, work: &Work| {
        let plan = || s.catalog.plan_prune(req.older_than_utc, req.group_id);
        Ok(json!(work.reading(plan)?))
    };
    work::run(&s, StatusCode::OK, Kind::CountPrune, None, count).await
}

async fn execute_prune(State(s): State<Arc<AppState>>, Json(req): Json<PruneRequest>) -> ApiResult {
    if !req.confirmed {
        return Err(invalid("prune requires confirmation").into());
    }
    let prune = move |s: &Arc<AppState>, work: &Work| {
        let out = (s.catalog).execute_prune(req.older_than_utc, req.group_id, |files| {
            work.report(s, files as u64, None);
            !work.is_stopped()
        });
        s.media_coordinator.purge_all();
        files_changed(s);
        let out = out?;
        s.events.publish("catalog_updated", json!(&out.meta));
        let mut answer = json!(out);
        answer["stopped"] = json!(work.is_stopped());
        Ok(answer)
    };
    work::run(&s, StatusCode::OK, Kind::Prune, None, prune).await
}

async fn maintenance(State(s): State<Arc<AppState>>) -> ApiResult {
    let check = |s: &Arc<AppState>, work: &Work| {
        let catalog = &s.catalog;
        let before = lifecycle::catalog_disk_bytes(catalog);
        catalog.run_maintenance()?;
        work.reading(|| catalog.quick_check())?;
        Ok(
            json!({"freed_bytes":before.saturating_sub(lifecycle::catalog_disk_bytes(catalog)),"integrity_ok":true}),
        )
    };
    work::run(&s, StatusCode::OK, Kind::CheckCatalog, None, check).await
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
    if l.is_some_and(|limits| {
        !(1..=16).contains(&limits.max_concurrent_downloads)
            || (req.profile_name != "custom"
                && limits.max_concurrent_downloads != defaults.max_concurrent_downloads)
    }) {
        return Err(invalid("invalid concurrent download limit for profile").into());
    }
    let (name, limits) = Coordinator(&s.catalog).set_profile_with_downloads(
        &req.profile_name,
        l.map(|l| l.max_connections_per_provider),
        l.map(|l| l.prefetch_window),
        l.map(|l| l.batch_size),
        l.map(|l| l.max_concurrent_downloads),
    )?;
    for pool in s.media_coordinator.pools() {
        pool.set_connection_limit(limits.max_connections_per_provider as usize);
    }
    // The last choice counts, wherever it was made.
    s.jobs_runner.forget_downloads_at_once()?;
    profile_dto(name, limits)
}

/// The open file and its neighbours in the viewer's order (`MRC-003`).
async fn prefetch(
    State(s): State<Arc<AppState>>,
    Json(scope): Json<bindiggity_engine::media::PrefetchScope>,
) -> ApiResult {
    Ok(json_ok(
        json!({"accepted":s.media_coordinator.set_prefetch_scope(scope)?}),
    ))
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
    let _changing = s.changing_schedule();
    let _claims = s.jobs_runner.lock_claims();
    let previous = coordinator.is_switch_enabled(&key)?;
    let switches = coordinator.set_switch(&key, req.enabled, req.reason.as_deref())?;
    let switch = switches
        .into_iter()
        .find(|r| r.switch_key == key)
        .ok_or(ApiError::Missing("unknown switch"))?;
    if key == "pause_all" {
        // Set by hand, so an earlier timed pause no longer decides when it ends.
        let store = bindiggity_engine::jobs::schedule::ScheduleStore(&s.catalog);
        let mut schedule = store.load()?;
        if schedule.pause_all_until_utc.take().is_some() {
            store.save(&schedule)?;
        }
    }
    if key == "offline_mode" && switch.enabled {
        s.jobs_runner.requeue_network_jobs()?;
    }
    if previous != switch.enabled {
        s.events.publish("automation_updated", json!(switch));
        s.jobs_runner.notify();
        s.content.wake();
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

pub(crate) async fn publish_offline_downloads(
    state: &AppState,
    requests: Vec<DownloadRequest>,
) -> ApiResult {
    let root = root(state)?;
    if requests.iter().any(|request| request.repair) {
        return Err(invalid("repair is not available in offline mode").into());
    }
    for request in requests {
        let _ = publish_offline_file(state, &root, &request).await?;
    }
    Ok(json_ok(json!({"jobs":[]})))
}

/// Returns the managed path when the local copy already matched the cached bytes.
async fn publish_offline_file(
    state: &AppState,
    root: &PrivateRootManager,
    request: &DownloadRequest,
) -> Result<Option<String>, ApiError> {
    use bindiggity_engine::storage::DestinationRoot;
    let id = request.file_id;
    require_retrieval(state, id)?;
    let bytes = match state.media.get(id) {
        Some(crate::range::MediaEntry::Available { data, .. }) => data,
        _ => state
            .media_coordinator
            .get_or_retrieve(id)
            .await
            .map_err(ApiError::Media)?,
    };
    // Only the synchronous publication below needs the claims lock.
    let _claims = state.jobs_runner.lock_claims();
    require_retrieval(state, id)?;
    let destination = request.destination(&state.catalog, Some(root))?;
    let managed = format!("downloads/{destination}");
    if state
        .catalog
        .get_local_copy_for_path(id, &managed)?
        .is_some()
        && let Some(file) = bindiggity_engine::storage::open_managed_file(root, &managed)?
        && file
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
    {
        let mut hash = blake3::Hasher::new();
        if hash.update_reader(file).is_ok() && hash.finalize() == blake3::hash(&bytes) {
            return Ok(Some(managed));
        }
    }
    crate::worker::ensure_parents(root, &destination)?;
    FilesystemIntentManager::new(root, &state.catalog).publish(
        id,
        DestinationRoot::Downloads,
        &destination,
        bytes.as_slice(),
    )?;
    let hash = blake3::hash(&bytes).to_hex();
    crate::automation::after_download(state, id, &hash, bytes.len() as u64);
    Ok(None)
}

fn read_archive_header(
    catalog: &SqliteCatalog,
    root: &PrivateRootManager,
    id: FileId,
    limit: usize,
) -> Result<Option<Vec<u8>>, ContractError> {
    for row in catalog
        .local_copies_of(id)?
        .into_iter()
        .filter(|r| r.state == "finalized")
    {
        if let Some(header) = bindiggity_engine::storage::read_managed_file_prefix_checked(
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

#[cfg(test)]
mod start_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn stopped_manifest_counts_only_completed_steps_across_pages() {
        let mut summary = DownloadSummary::new(Some(10_000), MAX_RETURNED_ITEMS);
        let mut reports = Vec::new();
        // One full page, then a stop after the first write of the next page.
        for _ in 0..26 {
            summary.advance(200, |done, total| reports.push((done, total)));
        }
        assert_eq!(
            reports[24..],
            [(5_000, Some(10_000)), (5_200, Some(10_000))]
        );
        let result = summary.manifest_result(true);
        assert_eq!(result["total_files"], 5_200);
        assert_eq!(result["stopped"], true);
        assert_eq!(result["items_truncated"], false);
    }

    #[test]
    fn manifest_limits_each_array_but_counts_every_item() {
        for extra in [0, 1] {
            let mut summary = DownloadSummary::new(None, MAX_RETURNED_ITEMS);
            let count = MAX_RETURNED_ITEMS + extra;
            for id in 1..=count {
                summary.queued(&id);
                summary.existing(FileId::new(id as i64).unwrap(), format!("downloads/{id}"));
            }
            let result = summary.manifest_result(false);
            assert_eq!(result["jobs_count"], count);
            assert_eq!(result["already_downloaded_count"], count);
            assert_eq!(result["items_truncated"], extra != 0);
            for key in ["jobs", "already_downloaded"] {
                assert_eq!(result[key].as_array().unwrap().len(), MAX_RETURNED_ITEMS);
            }
        }
    }

    /// On one runtime thread, a handler that ran there would stop every timer.
    #[tokio::test(flavor = "current_thread")]
    async fn a_blocked_handler_leaves_the_runtime_running() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = Arc::new(std::sync::Mutex::new(wait));
        let app = Router::<()>::new()
            .route(
                "/",
                get(move || async move {
                    wait.lock().unwrap().recv().unwrap();
                    "done"
                }),
            )
            .layer(axum::middleware::from_fn(off_runtime));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let handled = tokio::spawn(async move {
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream
                .write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
                .await
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            response
        });
        for _ in 0..5 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(!handled.is_finished());
        release.send(()).unwrap();
        assert!(handled.await.unwrap().ends_with("done"));
    }

    /// The asker of a list or a lookup leaves with the connection. One that can change something
    /// stays, so its queries always finish.
    #[tokio::test]
    async fn a_list_is_given_up_when_its_browser_goes_away() {
        for (method, path, stops) in [
            ("POST", "/api/v1/query", true),
            ("GET", "/api/v1/automation/schedule", true),
            ("POST", "/api/v1/jobs", false),
            ("GET", "/api/v1/media/1/thumbnail", false),
        ] {
            let (started, mut start) = tokio::sync::mpsc::unbounded_channel();
            let app = Router::<()>::new()
                .route(
                    path,
                    axum::routing::any(move || async move {
                        started.send(Asker::current()).unwrap();
                        std::future::pending::<&str>().await
                    }),
                )
                .layer(axum::middleware::from_fn(off_runtime));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, app).await });
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream
                .write_all(
                    format!("{method} {path} HTTP/1.1\r\nhost: localhost\r\n\r\n").as_bytes(),
                )
                .await
                .unwrap();
            let asker = start.recv().await.unwrap().unwrap();
            assert_eq!(asker.wants() != Wants::Change, stops, "{method} {path}");
            if stops {
                assert!(!asker.has_left());
                drop(stream);
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    while !asker.has_left() {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("the asker leaves with the connection");
            }
        }
    }

    fn stream_session() -> (Arc<AuthManager>, String) {
        let auth = AuthManager::new(crate::auth::DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1".into(),
            expected_origin: "http://127.0.0.1:1".into(),
            bootstrap_nonce: "test".into(),
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:1".parse().unwrap());
        headers.insert(header::ORIGIN, "http://127.0.0.1:1".parse().unwrap());
        let session = auth.bootstrap_windows(&headers, "test").unwrap();
        (auth, session.token)
    }

    fn thumb(id: i64) -> ThumbnailItem {
        ThumbnailItem {
            file_id: FileId::new(id).unwrap(),
            edge: 256,
        }
    }

    async fn next_thumb(body: &mut axum::body::Body) -> (Value, bytes::Bytes) {
        use axum::body::HttpBody;
        let bytes = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            std::future::poll_fn(|cx| std::pin::Pin::new(&mut *body).poll_frame(cx)),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
        let end = 4 + u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        let header: Value = serde_json::from_slice(&bytes[4..end]).unwrap();
        assert_eq!(header["body_len"], bytes.len() - end);
        (header, bytes.slice(end..))
    }

    #[tokio::test]
    async fn thumbnail_invalidation_during_blocking_authorization_cannot_emit_bytes() {
        let (auth, token) = stream_session();
        let (started, waiting) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let gate = std::sync::Mutex::new((Some(started), resume));
        auth.check_each_file(move |_| {
            let mut gate = gate.lock().unwrap();
            gate.0.take().unwrap().send(()).unwrap();
            gate.1
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            Some(false)
        });
        let mut body = stream_thumbnails(auth.clone(), token, vec![thumb(1)], |_, _| async {
            Ok((Arc::new(vec![255, 216, 255, 1]), None))
        })
        .into_body();
        waiting.await.unwrap();
        auth.bump_revocation_generation();
        release.send(()).unwrap();
        let (header, bytes) = next_thumb(&mut body).await;
        assert_eq!(header["code"], "forbidden");
        assert!(bytes.is_empty());
    }

    #[tokio::test]
    async fn queued_thumbnail_cannot_survive_a_block_then_unblock() {
        let (auth, token) = stream_session();
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let item = thumb(1);
        let bytes = thumbnail_frame(item, Ok((Arc::new(vec![255, 216, 255, 1]), None)));
        tx.send((item, auth.revocation_generation(), bytes))
            .await
            .unwrap();
        auth.block_file(item.file_id);
        auth.replace_blocked_files([]);
        let mut body = axum::body::Body::from_stream(ThumbnailStream {
            auth,
            token: token.into(),
            rx,
            workers: tokio::task::JoinSet::new(),
        });
        let (header, bytes) = next_thumb(&mut body).await;
        assert_eq!(header["code"], "forbidden");
        assert!(bytes.is_empty());
    }

    #[tokio::test]
    async fn thumbnail_frames_follow_completion_and_recheck_queued_bytes() {
        let (auth, token) = stream_session();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let ready = Arc::new(tokio::sync::Notify::new());
        let mut body =
            stream_thumbnails(auth.clone(), token, vec![thumb(1), thumb(2), thumb(3)], {
                let release = release.clone();
                let ready = ready.clone();
                move |item, _| {
                    let release = release.clone();
                    let ready = ready.clone();
                    async move {
                        if item.file_id != thumb(2).file_id {
                            release.acquire().await.unwrap().forget();
                            if item.file_id == thumb(1).file_id {
                                return Err(ContractError::InvalidQuery("no segments".into()));
                            }
                            ready.notify_one();
                            std::future::pending::<()>().await;
                        }
                        Ok((Arc::new(vec![255, 216, 255, 0]), Some(12000)))
                    }
                }
            })
            .into_body();
        let (good, image) = next_thumb(&mut body).await;
        assert_eq!(
            good,
            json!({"file_id":"2","edge":256,"ok":true,"body_len":4,"duration_ms":12000,"content_type":"image/jpeg"})
        );
        assert_eq!(&image[..], &[255, 216, 255, 0]);
        release.add_permits(2);
        ready.notified().await;
        let mut codes = Vec::new();
        for i in 0..2 {
            if i == 1 {
                auth.block_file(thumb(3).file_id);
            }
            let (error, data) = next_thumb(&mut body).await;
            assert!(data.is_empty());
            assert_eq!(error["ok"], false);
            assert!(error.get("content_type").is_none());
            assert!(error["error"].is_string());
            codes.push(error["code"].as_str().unwrap().to_owned());
        }
        codes.sort();
        assert_eq!(codes, ["forbidden", "media_not_found"]);
    }

    #[tokio::test]
    async fn thumbnail_reads_stop_on_disconnect_logout_or_block() {
        for cause in ["disconnect", "logout", "block"] {
            let (auth, token) = stream_session();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let mut body =
                stream_thumbnails(auth.clone(), token.clone(), vec![thumb(1)], move |_, _| {
                    let tx = tx.clone();
                    async move {
                        tx.send(()).unwrap();
                        std::future::pending().await
                    }
                })
                .into_body();
            rx.recv().await.unwrap();
            match cause {
                "disconnect" => drop(body),
                "logout" => {
                    auth.logout(&token);
                    assert!(axum::body::to_bytes(body, 1024).await.unwrap().is_empty());
                }
                _ => {
                    auth.block_file(thumb(1).file_id);
                    let (frame, data) = next_thumb(&mut body).await;
                    assert_eq!(frame["code"], "forbidden");
                    assert!(data.is_empty());
                }
            }
            assert_eq!(
                tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap(),
                None
            );
        }
    }
}
