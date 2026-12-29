//! Backups: made by hand, made automatically, removed and restored.

use crate::api::{ApiError, ApiResult, AppState, decimal_id, invalid, json_ok, root, sync_policy};
use crate::automation::{daily_switch, jobs_running, now};
use crate::work::{self, Kind, Work};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::ContractError;
use bindiggity_engine::catalog::CatalogReadRepository;
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::storage::backup_upkeep::{
    self, BackupKind, BackupPolicy, BackupProblem, BackupStatus,
};
use bindiggity_engine::storage::lifecycle::{self, BackupOrigin, BackupReceiptRow, CopyProgress};
use bindiggity_engine::storage::{PrivateRootManager, lifecycle::TierARestoreResult};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const CHECK_EVERY: Duration = Duration::from_secs(20);
const MAX_RESTORE_BODY: usize = 64 * 1024 * 1024;

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/backups", get(show).post(create))
        .route("/api/v1/backups/policy", put(update_policy))
        .route(
            "/api/v1/backups/restore-tier-a",
            post(restore_bundle).layer(DefaultBodyLimit::max(MAX_RESTORE_BODY)),
        )
        .route("/api/v1/backups/{id}", delete(remove))
        .route("/api/v1/backups/{id}/restore", post(restore_receipt))
}

/// The full backup that is being made, and the signal that ends it when the application stops.
#[derive(Default)]
pub(crate) struct BackupRuns {
    stop: Arc<AtomicBool>,
    running: Mutex<Option<Running>>,
}

#[derive(Clone, Copy, Serialize)]
struct Running {
    origin: BackupOrigin,
    started_at_utc: i64,
}

impl BackupRuns {
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub(crate) fn is_running(&self) -> bool {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    fn set_running(&self, running: Option<Running>) {
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = running;
    }
}

fn announce(state: &AppState, receipt: &BackupReceiptRow) {
    state.events.publish(
        "backup_created",
        json!({"tier":receipt.tier,"origin":receipt.origin}),
    );
}

fn back_up_full(
    state: &AppState,
    root: &PrivateRootManager,
    origin: BackupOrigin,
    stop: &Arc<AtomicBool>,
    copied: &dyn Fn(CopyProgress),
) -> Result<BackupReceiptRow, ContractError> {
    let needed = lifecycle::full_backup_space(&state.catalog)?;
    if state.catalog.volume_free_bytes()? < needed {
        return Err(ContractError::Persistence(format!(
            "ResourcePressure: a full backup needs {needed} free bytes"
        )));
    }
    struct Turn<'a>(&'a BackupRuns);
    impl Drop for Turn<'_> {
        fn drop(&mut self) {
            self.0.set_running(None);
        }
    }
    // Two requests at once are told apart by the engine, which refuses the second.
    let _turn = {
        let mut running = state
            .backups
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if running.is_some() {
            return Err(invalid("A full backup is already being made."));
        }
        *running = Some(Running {
            origin,
            started_at_utc: now(),
        });
        Turn(&state.backups)
    };
    let (receipt, _) = lifecycle::back_up_catalog(root, &state.catalog, origin, stop, copied)?;
    announce(state, &receipt);
    Ok(receipt)
}

/// Records the outcome of an automatic backup and removes the ones it replaces.
fn finish(
    state: &AppState,
    root: &PrivateRootManager,
    kind: BackupKind,
    now: i64,
    made: Result<BackupReceiptRow, ContractError>,
) -> Result<(), ContractError> {
    let receipt = match made {
        Ok(receipt) => receipt,
        // A shutdown is not a failure. The next start begins again.
        Err(_) if state.backups.stop.load(Ordering::Acquire) => return Ok(()),
        Err(err) => {
            BackupStatus::record(&state.catalog, kind, now, Err(BackupProblem::Failed))?;
            return Err(err);
        }
    };
    BackupStatus::record(&state.catalog, kind, now, Ok(()))?;
    if Coordinator(&state.catalog).is_switch_enabled("auto_backup_cleanup")? {
        let keep = BackupPolicy::load(&state.catalog)?.keep(kind);
        let removed = backup_upkeep::remove_old_backups(
            root,
            &state.catalog,
            &receipt,
            keep,
            &state.backups.stop,
        )?;
        if removed > 0 {
            tracing::info!(tier = kind.tier(), removed, "removed old automatic backups");
        }
    }
    Ok(())
}

/// One settings backup a day.
pub(crate) fn back_up_settings(state: &AppState, now: i64) -> Result<(), ContractError> {
    let Some(root) = state.media_coordinator.storage_root() else {
        return Ok(());
    };
    let kind = BackupKind::Settings;
    if !daily_switch(state, "auto_backup")? || !backup_upkeep::is_due(&state.catalog, kind, now)? {
        return Ok(());
    }
    let made = lifecycle::back_up_settings(&root, &state.catalog, BackupOrigin::Auto)
        .map(|(receipt, _)| receipt)
        .inspect(|receipt| announce(state, receipt));
    finish(state, &root, kind, now, made)
}

fn obstacle(jobs_running: bool, free_bytes: u64, needed_bytes: u64) -> Option<BackupProblem> {
    if jobs_running {
        Some(BackupProblem::JobsRunning)
    } else if free_bytes < needed_bytes {
        Some(BackupProblem::LowSpace { needed_bytes })
    } else {
        None
    }
}

/// One full backup a week, while no job is running and the disk has room for it.
pub fn back_up_catalog(state: &AppState, now: i64) -> Result<(), ContractError> {
    let Some(root) = state.media_coordinator.storage_root() else {
        return Ok(());
    };
    let kind = BackupKind::Full;
    if state.catalog.is_compacting() {
        return Ok(());
    }
    if !daily_switch(state, "auto_backup_full")?
        || !backup_upkeep::is_due(&state.catalog, kind, now)?
    {
        return Ok(());
    }
    let needed = lifecycle::full_backup_space(&state.catalog)?;
    let free = state.catalog.volume_free_bytes()?;
    if let Some(problem) = obstacle(jobs_running(state)?, free, needed) {
        return BackupStatus::record(&state.catalog, kind, now, Err(problem));
    }
    let made = back_up_full(
        state,
        &root,
        BackupOrigin::Auto,
        &state.backups.stop,
        &|_| {},
    );
    finish(state, &root, kind, now, made)
}

/// Checks for a due full backup on a thread of its own, because copying a large catalog takes
/// minutes and the other automatic work must not wait for it. Resolves when the thread ends.
pub(crate) fn spawn(state: Arc<AppState>, stopping: Arc<AtomicBool>) -> oneshot::Receiver<()> {
    if let Some(root) = state.media_coordinator.storage_root() {
        match backup_upkeep::remove_abandoned_copies(&root) {
            Ok(0) => {}
            Ok(files) => tracing::info!(files, "removed unfinished backups"),
            Err(err) => tracing::warn!(error = %err, "unable to remove unfinished backups"),
        }
    }
    let (done, ended) = oneshot::channel();
    std::thread::spawn(move || {
        let mut next = Instant::now();
        while !stopping.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(200));
            if Instant::now() < next {
                continue;
            }
            if let Err(err) = back_up_catalog(&state, now()) {
                tracing::warn!(error = %err, "automatic full backup failed");
            }
            next = Instant::now() + CHECK_EVERY;
        }
        let _ = done.send(());
    });
    ended
}

/// Runs work that can take minutes. Not on the runtime's own blocking threads, because the
/// runtime waits for those without a limit when the application stops.
async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let (done, result) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    result
        .await
        .map_err(|_| ContractError::Persistence("backup task failed".into()))?
}

fn view(state: &AppState) -> ApiResult {
    let root = state.media_coordinator.storage_root();
    let receipts: Vec<_> = lifecycle::list_backup_receipts(&state.catalog)?
        .into_iter()
        .map(|receipt| {
            let present = root
                .as_ref()
                .is_some_and(|root| backup_upkeep::is_present(root, &receipt));
            let mut row = json!(receipt);
            row["file_present"] = present.into();
            row
        })
        .collect();
    let running = *state
        .backups
        .running
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Ok(json_ok(json!({
        "receipts": receipts,
        "policy": BackupPolicy::load(&state.catalog)?,
        "status": BackupStatus::load(&state.catalog)?,
        "full_backup_bytes": lifecycle::full_backup_bytes(&state.catalog)?,
        "running": running,
    })))
}

async fn show(State(s): State<Arc<AppState>>) -> ApiResult {
    view(&s)
}

#[derive(Deserialize)]
struct CreateRequest {
    tier: String,
}

async fn create(State(s): State<Arc<AppState>>, Json(req): Json<CreateRequest>) -> ApiResult {
    let kind = match req.tier.as_str() {
        "tier_a" => Kind::BackUpSettings,
        "tier_b" => Kind::BackUpCatalog,
        _ => return Err(invalid("unknown backup tier").into()),
    };
    let root = root(&s)?;
    let back_up = move |s: &Arc<AppState>, work: &Work| {
        let receipt = if kind == Kind::BackUpCatalog {
            back_up_full(
                s,
                &root,
                BackupOrigin::Manual,
                work.stop_signal(),
                &|copied| work.report(s, copied.bytes, copied.total),
            )?
        } else {
            lifecycle::create_tier_a_backup(&root, &s.catalog)?.0
        };
        Ok(json!({ "receipt": receipt }))
    };
    work::run(&s, StatusCode::OK, kind, None, back_up).await
}

async fn update_policy(
    State(s): State<Arc<AppState>>,
    Json(policy): Json<BackupPolicy>,
) -> ApiResult {
    policy.save(&s.catalog)?;
    view(&s)
}

async fn remove(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let (id, root) = (decimal_id(&id)?, root(&s)?);
    off_thread(move || {
        backup_upkeep::delete_backup(&root, &s.catalog, id)?
            .ok_or(ApiError::Missing("this backup no longer exists"))?;
        view(&s)
    })
    .await
}

#[derive(Deserialize)]
struct RestoreRequest {
    bundle_json: String,
}

async fn restore_bundle(
    State(s): State<Arc<AppState>>,
    Json(req): Json<RestoreRequest>,
) -> ApiResult {
    restore(&s, &req.bundle_json)
}

async fn restore_receipt(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let root = root(&s)?;
    let bundle = backup_upkeep::read_settings_backup(&root, &s.catalog, decimal_id(&id)?)?
        .ok_or(ApiError::Missing("this backup no longer exists"))?;
    restore(&s, &bundle)
}

fn restore(s: &AppState, bundle_json: &str) -> ApiResult {
    let _claims = s.jobs_runner.lock_claims();
    let restored = lifecycle::restore_tier_a_bundle(&s.catalog, bundle_json);
    if let Ok(settings) = s.catalog.with_reader(bindiggity_engine::qol::load) {
        bindiggity_engine::qol::apply_runtime(&settings);
        crate::qol_api::install(s, settings);
    }
    let TierARestoreResult {
        restored_searches,
        restored_bookmarks,
        restored_scopes,
        restored_rules,
        restored_settings,
        restored_switches,
        restored_watches,
        restored_presets,
    } = restored?;
    if Coordinator(&s.catalog).is_offline()? {
        s.jobs_runner.requeue_network_jobs()?;
    }
    s.media_coordinator.purge_all();
    sync_policy(s)?;
    s.jobs_runner.notify();
    let count = restored_searches
        + restored_bookmarks
        + restored_scopes
        + restored_rules
        + restored_settings
        + restored_switches
        + restored_watches
        + restored_presets;
    Ok(json_ok(
        json!({"restored_rows":count,"meta":s.catalog.current_publication_meta()?}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weekly_backup_waits_for_jobs_and_for_space() {
        let low = BackupProblem::LowSpace { needed_bytes: 100 };
        assert_eq!(obstacle(true, 200, 100), Some(BackupProblem::JobsRunning));
        assert_eq!(obstacle(false, 99, 100), Some(low));
        assert_eq!(obstacle(false, 100, 100), None);
    }
}
