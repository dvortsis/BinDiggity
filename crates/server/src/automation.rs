//! Periodic upkeep and the optional automation switches (F-008, CFW-002, CFW-010, CFW-017).

use crate::api::{ApiError, AppState};
use crate::work::{self, Kind, Work};
use bindiggity_contracts::{ContractError, FileId};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::schedule::ScheduleStore;
use bindiggity_engine::jobs::{JobState, JobStore};
use bindiggity_engine::policies::PolicyEngine;
use bindiggity_engine::qol::{AutoClearMode, QueueAutoClearRule};
use bindiggity_engine::watches::Watches;
use bindiggity_engine::{accounts, archives, duplicates::DownloadHistory, storage};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(5);
const DAY: i64 = 86_400;
/// How long one tick may look for new watch matches. The rest waits for the next tick.
const WATCH_BUDGET: Duration = Duration::from_secs(2);
/// Archive listings need the start of the file only.
const MAX_ARCHIVE_HEADER: usize = 2 * 1024 * 1024;

fn clear_downloads(s: &AppState, rule: &QueueAutoClearRule, cutoff: Option<i64>) {
    let states = [JobState::Succeeded, JobState::Cancelled, JobState::Failed];
    let count = if rule.include_failed { 3 } else { 2 };
    match JobStore(&s.catalog).auto_clear_downloads(&states[..count], cutoff) {
        Ok(n) if n > 0 => jobs_changed(s),
        Err(err) => tracing::warn!(error=%err,"unable to clear ended downloads"),
        _ => {}
    }
}

pub(crate) fn clear_immediate_downloads(s: &AppState, outcome: JobState) {
    let rule = s.qol.read().unwrap().queue_auto_clear.downloads.clone();
    if rule.mode == AutoClearMode::Immediately
        && (matches!(outcome, JobState::Succeeded | JobState::Cancelled)
            || (outcome == JobState::Failed && rule.include_failed))
    {
        clear_downloads(s, &rule, None);
    }
}

pub(crate) fn apply_queue_auto_clear(s: &AppState, startup: bool) {
    let settings = s.qol.read().unwrap().queue_auto_clear.clone();
    let jobs = &settings.jobs;
    s.catalog.set_list_jobs_immediate_clear(
        (jobs.mode == AutoClearMode::Immediately).then_some(jobs.include_failed),
    );
    let due = |rule: &QueueAutoClearRule| match rule.mode {
        AutoClearMode::OnRestart if startup => Some(None),
        AutoClearMode::Immediately => Some(None),
        AutoClearMode::AfterDuration => Some(Some(now() - 60 * i64::from(rule.after_minutes))),
        _ => None,
    };
    if let Some(cutoff) = due(&settings.downloads) {
        clear_downloads(s, &settings.downloads, cutoff);
    }
    if !startup && let Some(cutoff) = due(jobs) {
        if s.catalog.auto_clear_list_jobs(jobs.include_failed, cutoff) > 0 {
            s.events
                .publish("list_jobs_updated", crate::list_jobs_api::state_of(s));
        }
        s.works.auto_clear_ended(s, jobs.include_failed, cutoff);
    }
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A switch that only acts while `optional_automation` is on too.
fn optional_switch(state: &AppState, key: &str) -> Result<bool, ContractError> {
    let coordinator = Coordinator(&state.catalog);
    Ok(coordinator.is_switch_enabled("optional_automation")?
        && coordinator.is_switch_enabled(key)?)
}

/// The same for daily work, which waits while automatic work is paused or during quiet hours.
/// Work that follows one user action does not wait, because nothing would start it again later.
pub(crate) fn daily_switch(state: &AppState, key: &str) -> Result<bool, ContractError> {
    Ok(optional_switch(state, key)?
        && ScheduleStore(&state.catalog)
            .load()?
            .optional_hold(now())
            .is_none())
}

pub(crate) fn apply_bandwidth(state: &AppState) -> Result<(), ContractError> {
    let policy = accounts::bandwidth_policy(&state.catalog)?;
    state
        .media_coordinator
        .governor()
        .set_bandwidth(policy.effective(now()));
    Ok(())
}

pub(crate) fn spawn(
    state: Arc<AppState>,
    stopping: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    // The first search of a watch can take minutes, and must not hold up the rest.
    let watches = {
        let (state, stopping) = (state.clone(), stopping.clone());
        async move {
            while !stopping.load(Ordering::Acquire) {
                let worker = state.clone();
                let _ = tokio::task::spawn_blocking(move || tick_watches(&worker)).await;
                let next = Instant::now() + TICK;
                while !stopping.load(Ordering::Acquire) && Instant::now() < next {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    };
    let upkeep = async move {
        let mut last_maintenance = None;
        let mut next = Instant::now();
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if Instant::now() < next {
                continue;
            }
            let worker = state.clone();
            let ticked = tokio::task::spawn_blocking(move || {
                upkeep(&worker, now(), &mut last_maintenance);
                last_maintenance
            });
            if let Ok(time) = ticked.await {
                last_maintenance = time;
            }
            next = Instant::now() + TICK;
        }
    };
    tokio::spawn(async move {
        tokio::join!(watches, upkeep);
    })
}

fn report(task: &str, result: Result<(), ContractError>) {
    if let Err(err) = result {
        tracing::warn!(task, error = %err, "background task failed");
    }
}

/// Runs every due task once.
pub fn tick(state: &AppState, now: i64, last_maintenance: &mut Option<i64>) {
    tick_watches(state);
    upkeep(state, now, last_maintenance);
}

fn tick_watches(state: &AppState) {
    if !state.catalog.is_compacting() {
        report("evaluate watches", evaluate_watches(state));
    }
}

/// One failure is logged and does not stop the others.
fn upkeep(state: &AppState, now: i64, last_maintenance: &mut Option<i64>) {
    apply_queue_auto_clear(state, false);
    if state.catalog.is_compacting() {
        return;
    }
    report("save provider usage", state.accounts().save());
    report("apply usage resets", apply_resets(state, now));
    report("apply bandwidth cap", apply_bandwidth(state));
    report(
        "settings backup",
        crate::backups_api::back_up_settings(state, now),
    );
    report(
        "automatic maintenance",
        maintain(state, now, last_maintenance),
    );
}

fn apply_resets(state: &AppState, now: i64) -> Result<(), ContractError> {
    let reset = state.accounts().apply_due_resets(now)?;
    if !reset.is_empty() {
        state
            .events
            .publish("provider_usage_updated", json!({"endpoint_ids":reset}));
        state.jobs_runner.notify();
    }
    Ok(())
}

fn evaluate_watches(state: &AppState) -> Result<(), ContractError> {
    if Coordinator(&state.catalog).is_paused_all()? {
        return Ok(());
    }
    let notices = Watches(&state.catalog).evaluate(WATCH_BUDGET)?;
    if !notices.is_empty() {
        state
            .events
            .publish("watch_matches", json!({"watches":notices}));
    }
    Ok(())
}

/// Tells open pages to read the jobs again, after a change of many at once.
pub(crate) fn jobs_changed(state: &AppState) {
    state.events.publish("job_updated", json!({}));
}

pub(crate) fn jobs_running(state: &AppState) -> Result<bool, ContractError> {
    state.catalog.with_reader(|db| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM durable_jobs WHERE state='running')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| ContractError::Persistence(e.to_string()))
    })
}

/// Checkpoints and optimizes the catalog once a day, while no job is running.
fn maintain(state: &AppState, now: i64, last: &mut Option<i64>) -> Result<(), ContractError> {
    // The first day counts from startup, so that a restart does not always mean maintenance.
    let last_time = *last.get_or_insert(now);
    if now - last_time < DAY || !daily_switch(state, "auto_maintenance")? {
        return Ok(());
    }
    if !jobs_running(state)? {
        *last = Some(now);
        state.catalog.run_maintenance()?;
    }
    Ok(())
}

/// Follow-up work on a finished download. The download itself succeeded, so problems are logged.
pub(crate) fn after_download(state: &AppState, file_id: FileId, blake3_hex: &str, byte_size: u64) {
    if let Err(err) = DownloadHistory(&state.catalog).record(file_id, blake3_hex, byte_size, now())
    {
        tracing::warn!(file_id = %file_id, error = %err, "unable to record download history");
    }
    if let Err(err) = state.media_coordinator.note_local_media_facts(file_id) {
        tracing::warn!(file_id = %file_id, error = %err, "unable to read media metadata");
    }
    if let Err(err) = list_archive(state, file_id) {
        // Many files are not archives, or use a format without a readable listing.
        tracing::debug!(file_id = %file_id, error = %err, "no archive listing");
    }
}

/// Lists what a downloaded archive contains. Nothing is unpacked, because the plan rules out
/// automatic extraction.
fn list_archive(state: &AppState, file_id: FileId) -> Result<(), ContractError> {
    let Some(root) = state.media_coordinator.storage_root() else {
        return Ok(());
    };
    let is_archive = || {
        state.catalog.with_reader(|db| {
            db.query_row(
                "SELECT content_type='archives' FROM files WHERE file_id=?",
                [file_id.get()],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| ContractError::Persistence(e.to_string()))
        })
    };
    if !optional_switch(state, "auto_extract")? || !is_archive()? {
        return Ok(());
    }
    for copy in state.catalog.list_local_copies()? {
        if copy.file_id == file_id
            && copy.state == "finalized"
            && let Some(header) = storage::read_managed_file_prefix_checked(
                &root,
                &copy.managed_rel_path,
                MAX_ARCHIVE_HEADER,
                Some(copy.byte_size),
            )?
        {
            let inspection = archives::inspect_archive_bytes(&header)?;
            archives::record_archive_entries(&state.catalog, file_id, &inspection)?;
            state
                .events
                .publish("archive_listed", json!({"file_id":file_id}));
            return Ok(());
        }
    }
    Ok(())
}

/// Deletes downloaded copies of files that one user action blocks (`auto_delete_on_block`).
/// Copies of files that were blocked before the action are left alone.
pub(crate) struct BlockCleanup {
    /// Copies of files that were not blocked. `None` when the switch is off.
    unblocked: Option<Vec<(i64, FileId)>>,
}

impl BlockCleanup {
    pub(crate) fn prepare(state: &AppState) -> Result<Self, ContractError> {
        if !optional_switch(state, "auto_delete_on_block")? {
            return Ok(Self { unblocked: None });
        }
        let copies = state.catalog.list_local_copies()?;
        Ok(Self {
            unblocked: Some(
                copies
                    .iter()
                    .filter(|c| !state.auth.is_file_blocked(c.file_id))
                    .map(|c| (c.local_copy_id, c.file_id))
                    .collect(),
            ),
        })
    }

    /// Call after the new rules are in force. Protected files and changed files are kept. What
    /// takes long goes on in the background.
    pub(crate) async fn finish(self, state: &Arc<AppState>) {
        let copies = self.unblocked.unwrap_or_default();
        if copies.is_empty() {
            return;
        }
        let deletion = work::finish_soon(state, Kind::DeleteBlockedCopies, None, |state, work| {
            Ok(delete_blocked_copies(state, copies.into_iter(), work))
        });
        deletion.await;
    }
}

/// Deletes those of the downloaded copies whose file is blocked now. Protected files and
/// changed files are kept. Says how many files lost their copies and how many kept some.
pub(crate) fn delete_blocked_copies(
    state: &AppState,
    copies: impl ExactSizeIterator<Item = (i64, FileId)>,
    work: &Work,
) -> Value {
    let total = copies.len() as u64;
    let mut deleted = HashSet::new();
    let mut kept = HashSet::new();
    let mut stopped = false;
    let root = state.media_coordinator.storage_root();
    for (done, (copy, file)) in copies.enumerate() {
        let Some(root) = &root else {
            break;
        };
        if work.is_stopped() {
            stopped = true;
            break;
        }
        work.report(state, done as u64, Some(total));
        // Asked for each one just before it goes, because the user can take the rule back.
        if !state.auth.is_known_to_be_blocked(file) {
            continue;
        }
        match PolicyEngine(&state.catalog).delete_local_copy(root, copy) {
            Ok(_) => deleted.insert(file),
            Err(err) => {
                tracing::warn!(file_id = %file, error = %err, "kept the local copy of a blocked file");
                kept.insert(file)
            }
        };
    }
    if !deleted.is_empty() || !kept.is_empty() {
        state.events.publish(
            "blocked_copies_deleted",
            json!({"deleted_files":deleted.len(),"kept_files":kept.len()}),
        );
    }
    json!({"deleted_copies": deleted.len(), "kept_copies": kept.len(), "stopped": stopped})
}

/// Refuses network tests while the user has stopped network work.
pub(crate) fn require_network(state: &AppState) -> Result<(), ApiError> {
    let coordinator = Coordinator(&state.catalog);
    if coordinator.is_offline()? {
        return Err(ApiError::Unavailable(
            "Offline mode is on. Turn it off, then try again.",
        ));
    }
    if coordinator.is_paused_all()? {
        return Err(ApiError::Unavailable(
            "All work is paused. Resume it, then try again.",
        ));
    }
    Ok(())
}

/// Resolves once the user turns on offline mode or pauses all work.
pub(crate) async fn network_stopped(state: &AppState) {
    while require_network(state).is_ok() {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
