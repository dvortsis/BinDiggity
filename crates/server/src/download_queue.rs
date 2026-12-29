//! The download queue: its controls, and the figures that show whether it moves (CFW-015).

use crate::api::{
    ApiError, ApiResult, AppState, decimal_id, evict_files, file_id, invalid, json_ok, root,
};
use crate::automation::{jobs_changed, now};
use crate::work::{self, Kind, Work};
use crate::worker::{DownloadRequest, JobRunner};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use bindiggity_contracts::{ContractError, FileId, JobId};
use bindiggity_engine::accounts;
use bindiggity_engine::catalog::{CatalogReadRepository, LocalCopyRow};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::queue::{QueueAction, QueuePlace, QueueSettings};
use bindiggity_engine::jobs::schedule::ScheduleStore;
use bindiggity_engine::jobs::{DurableJob, JobKind, JobState, JobStore};
use bindiggity_engine::policies::PolicyEngine;
use bindiggity_engine::retrieval::DownloadProgress;
use bindiggity_engine::storage::{FilesystemIntentManager, PrivateRootManager};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How far back the figures go.
const SPAN_SECS: u64 = 120;
/// Articles arrive in pieces of almost a megabyte, so a speed is the average of this long.
const WINDOW_SECS: u64 = 10;
/// Less than this says nothing about the speed.
const SHORTEST_SECS: f64 = 2.0;
/// The distance between two points of the history. Each averages as much as the speed beside the line, so that the two agree.
const STEP_SECS: u64 = 2;
const POINT_SECS: u64 = WINDOW_SECS;
/// Longer than a download needs to record its parts after it was told to stop.
const STOPS_WITHIN: Duration = Duration::from_secs(30);
/// The longest pause that is accepted, a month.
const LONGEST_PAUSE_MINUTES: i64 = 31 * 24 * 60;

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/downloads/queue", get(status))
        .route("/api/v1/downloads/queue/pause", post(pause))
        .route("/api/v1/downloads/queue/resume", post(resume))
        .route("/api/v1/downloads/queue/at-once", post(set_at_once))
        .route("/api/v1/downloads/queue/move", post(move_jobs))
        .route("/api/v1/downloads/queue/start", post(start_now))
        .route("/api/v1/downloads/queue/change", post(change))
        .route("/api/v1/downloads/queue/clear", post(clear))
        .route(
            "/api/v1/downloads/local-copies/clear",
            post(clear_local_copies),
        )
        .route("/api/v1/downloads/partials/clear", post(clear_partials))
        .route("/api/v1/downloads/delete", post(delete))
}

/// Bytes that came in, by second.
#[derive(Default)]
struct Flow {
    seconds: VecDeque<(u64, u64)>,
    /// When this began after a time without anything.
    since: f64,
}

impl Flow {
    fn add(&mut self, at: f64, bytes: u64) {
        let second = at as u64;
        match self.seconds.back_mut() {
            Some((last, sum)) if *last == second => *sum += bytes,
            last => {
                if last.is_none_or(|(last, _)| second - *last > WINDOW_SECS) {
                    self.since = at;
                }
                self.seconds.push_back((second, bytes));
            }
        }
        while self
            .seconds
            .front()
            .is_some_and(|(first, _)| first + SPAN_SECS + POINT_SECS < second)
        {
            self.seconds.pop_front();
        }
    }

    /// The bytes of the `length` seconds that end with `last`.
    fn sum(&self, last: u64, length: u64) -> u64 {
        self.seconds
            .iter()
            .filter(|(second, _)| *second <= last && second + length > last)
            .map(|(_, bytes)| bytes)
            .sum()
    }

    fn bytes_per_sec(&self, at: f64) -> Option<u64> {
        let measured = at - self.since;
        if self.seconds.is_empty() || measured < SHORTEST_SECS {
            return None;
        }
        // The second that is going on counts only as far as it has come.
        let window = (WINDOW_SECS - 1) as f64 + at.fract();
        Some((self.sum(at as u64, WINDOW_SECS) as f64 / measured.min(window)) as u64)
    }

    /// The speeds up to now, oldest first.
    fn history(&self, at: f64) -> Vec<u64> {
        // Whole steps, so that the line moves on without changing its shape.
        let last = (at as u64 / STEP_SECS * STEP_SECS).saturating_sub(1);
        (0..SPAN_SECS / STEP_SECS)
            .rev()
            .map(|n| last.checked_sub(n * STEP_SECS))
            .map(|end| end.map_or(0, |end| self.sum(end, POINT_SECS) / POINT_SECS))
            .collect()
    }
}

struct JobFlow {
    /// The bytes that were there before. They came in at an earlier time.
    had: u64,
    progress: DownloadProgress,
    flow: Flow,
    started: f64,
}

#[derive(Serialize)]
struct JobFigures {
    bytes_per_sec: Option<u64>,
    bytes_done: u64,
    bytes_total: Option<u64>,
    parts_done: usize,
    parts_total: usize,
    parts_missing: usize,
}

/// Measures what downloads bring in, while the application runs.
pub(crate) struct TransferMeter {
    begun: Instant,
    jobs: BTreeMap<JobId, JobFlow>,
    all: Flow,
    session_bytes: u64,
}

impl Default for TransferMeter {
    fn default() -> Self {
        Self {
            begun: Instant::now(),
            jobs: BTreeMap::new(),
            all: Flow::default(),
            session_bytes: 0,
        }
    }
}

impl TransferMeter {
    fn at(&self) -> f64 {
        self.begun.elapsed().as_secs_f64()
    }

    /// Returns for how many seconds the download has run, once this run got something new.
    pub(crate) fn moved(&mut self, job: JobId, progress: DownloadProgress) -> Option<f64> {
        self.moved_at(self.at(), job, progress)
    }

    fn moved_at(&mut self, at: f64, job: JobId, progress: DownloadProgress) -> Option<f64> {
        let entry = self.jobs.entry(job).or_insert_with(|| JobFlow {
            had: progress.bytes_done,
            progress,
            flow: Flow::default(),
            started: at,
        });
        let new = progress
            .bytes_done
            .saturating_sub(entry.progress.bytes_done);
        // Damaged parts are given up and fetched again.
        entry.had = entry.had.min(progress.bytes_done);
        entry.progress = progress;
        entry.flow.add(at, new);
        self.all.add(at, new);
        self.session_bytes += new;
        (progress.bytes_done > entry.had).then_some(at - entry.started)
    }

    pub(crate) fn ended(&mut self, job: JobId) {
        self.jobs.remove(&job);
    }

    fn figures(&self) -> serde_json::Value {
        let at = self.at();
        let jobs: BTreeMap<String, JobFigures> = self
            .jobs
            .iter()
            .map(|(id, job)| {
                let figures = JobFigures {
                    bytes_per_sec: job.flow.bytes_per_sec(at),
                    bytes_done: job.progress.bytes_done,
                    bytes_total: job.progress.bytes_total,
                    parts_done: job.progress.parts_done,
                    parts_total: job.progress.parts_total,
                    parts_missing: job.progress.parts_missing,
                };
                (id.to_string(), figures)
            })
            .collect();
        json!({
            "bytes_per_sec": self.all.bytes_per_sec(at).filter(|_| !jobs.is_empty()),
            "history": self.all.history(at),
            "history_step_secs": STEP_SECS,
            "session_bytes": self.session_bytes,
            "jobs": jobs,
        })
    }
}

impl JobRunner {
    /// How many downloads may run side by side.
    fn downloads_at_once(&self, queue: &QueueSettings) -> Result<usize, ContractError> {
        let profile = Coordinator(&self.catalog).get_profile()?.1;
        Ok(queue.at_once.unwrap_or(profile.max_concurrent_downloads) as usize)
    }

    /// Changes the settings of the queue so that no download is claimed under the old ones.
    fn change_queue(
        &self,
        edit: impl FnOnce(&mut QueueSettings),
    ) -> Result<QueueSettings, ContractError> {
        let _claims = self.lock_claims();
        let store = JobStore(&self.catalog);
        let mut queue = store.queue_settings()?;
        edit(&mut queue);
        store.save_queue_settings(&queue)?;
        if queue.is_paused(now()) {
            self.requeue_running(&[JobKind::FileDownload])?;
        } else {
            self.keep_running(self.downloads_at_once(&queue)?)?;
        }
        self.notify();
        Ok(queue)
    }

    /// Puts running downloads back to their place in the queue, the last ones first, until this
    /// many are left. Their finished parts are kept. The caller holds the claim lock.
    fn keep_running(&self, most: usize) -> Result<(), ContractError> {
        let _guard = self.transition();
        let running = JobStore(&self.catalog).running_downloads()?;
        for &id in running.iter().skip(most) {
            self.requeue_running_job(id)?;
        }
        Ok(())
    }

    /// Lets the profile decide again how many downloads run at once.
    pub(crate) fn forget_downloads_at_once(&self) -> Result<(), ContractError> {
        self.change_queue(|queue| queue.at_once = None).map(drop)
    }

    /// Puts a download first and makes room for it, if all places are taken.
    fn start_download_now(&self, id: JobId) -> Result<bool, ContractError> {
        let _claims = self.lock_claims();
        let store = JobStore(&self.catalog);
        let job = store.get(id)?.filter(|job| {
            job.kind == JobKind::FileDownload
                && matches!(job.state, JobState::Queued | JobState::Paused)
        });
        if job.is_none() {
            return Ok(false);
        }
        store.move_downloads(&[id], QueuePlace::First)?;
        store.change_all(&[id], QueueAction::Resume)?;
        let queue = store.queue_settings()?;
        if !queue.is_paused(now()) {
            self.keep_running(self.downloads_at_once(&queue)?.saturating_sub(1))?;
        }
        self.notify();
        Ok(true)
    }

    fn change_downloads(
        &self,
        ids: &[JobId],
        action: QueueAction,
    ) -> Result<Vec<JobId>, ContractError> {
        let changed = {
            let _guard = self.transition();
            let store = JobStore(&self.catalog);
            let changed = store.change_all(ids, action)?;
            if action != QueueAction::Resume {
                changed.iter().for_each(|&id| self.signal_cancel(id));
            }
            if action == QueueAction::Cancel {
                for &id in &changed {
                    self.waits().forget(id);
                    if let Some(job) = store.get(id)? {
                        self.discard_partial(&job);
                    }
                }
            }
            changed
        };
        self.notify();
        Ok(changed)
    }

    /// Pauses those of these downloads that wait or run, and returns once none of them writes any
    /// more. Their finished parts are recorded by then.
    fn stop_downloads(&self, ids: &[JobId]) -> Result<(), ApiError> {
        self.change_downloads(ids, QueueAction::Pause)?;
        let started = Instant::now();
        while ids.iter().any(|id| self.active().contains_key(id)) {
            if started.elapsed() > STOPS_WITHIN {
                return Err(ApiError::Unavailable(
                    "A download is still being stopped. Try again in a moment.",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// Deletes what these downloads left on the disk, and takes each off the list whose files are
    /// gone. All of them have ended or are paused.
    fn delete_downloads(
        &self,
        s: &AppState,
        work: &Work,
        root: &PrivateRootManager,
        ids: &[JobId],
        copy_ids: &[i64],
        partial_files: &[FileId],
    ) -> Result<serde_json::Value, ApiError> {
        let store = JobStore(&s.catalog);
        let intents = FilesystemIntentManager::new(root, &s.catalog);
        let mut partials_deleted = 0;
        for &file in partial_files {
            if work.is_stopped() {
                break;
            }
            // One that a download works on again by now stays.
            partials_deleted += usize::from(intents.discard_parts(file)? > 0);
        }
        if partials_deleted > 0 {
            intents.sweep_orphaned_stages()?;
        }
        let chosen: HashSet<JobId> = ids.iter().copied().collect();
        let (jobs, others): (Vec<_>, Vec<_>) = store
            .list()?
            .into_iter()
            .partition(|job| chosen.contains(&job.job_id));
        let request = |job: &DurableJob| -> Option<DownloadRequest> {
            serde_json::from_str(&job.payload_json).ok()
        };
        // Its parts belong to a download that goes on.
        let needed: HashSet<FileId> = others
            .iter()
            .filter(|job| job.kind == JobKind::FileDownload)
            .filter(|job| {
                matches!(
                    job.state,
                    JobState::Queued | JobState::Running | JobState::Paused
                )
            })
            .filter_map(|job| request(job).map(|request| request.file_id))
            .collect();
        let partials: HashSet<FileId> = intents
            .list_partials()?
            .iter()
            .map(|partial| partial.file_id)
            .collect();
        let mut copies: BTreeMap<i64, LocalCopyRow> = BTreeMap::new();
        for &id in copy_ids {
            if let Some(copy) = s.catalog.local_copy(id)? {
                copies.insert(id, copy);
            }
        }
        // The copy that each finished download saved.
        let mut saved: HashMap<JobId, i64> = HashMap::new();
        for job in &jobs {
            if work.is_stopped() {
                return Ok(json!({
                    "changed": 0, "cleared": 0, "partials": partials_deleted, "stopped": true,
                }));
            }
            let Some(request) = (job.kind == JobKind::FileDownload)
                .then(|| request(job))
                .flatten()
            else {
                continue;
            };
            if job.state == JobState::Succeeded {
                let of_file = s.catalog.local_copies_of(request.file_id)?;
                if of_file.is_empty() {
                    continue;
                }
                let path = format!("downloads/{}", request.destination(&s.catalog, Some(root))?);
                if let Some(copy) = of_file.into_iter().find(|c| c.managed_rel_path == path) {
                    saved.insert(job.job_id, copy.local_copy_id);
                    copies.insert(copy.local_copy_id, copy);
                }
            } else if partials.contains(&request.file_id) && !needed.contains(&request.file_id) {
                self.discard_partial(job);
            }
        }
        let (mut done, mut all) = (0, 0);
        let result = PolicyEngine(&s.catalog).delete_these_copies(
            root,
            copies.into_values().collect(),
            |so_far, total| {
                (done, all) = (so_far, total);
                work.report(s, so_far as u64, Some(total as u64));
                !work.is_stopped()
            },
        )?;
        let mut gone = Vec::new();
        for job in &jobs {
            let left = match saved.get(&job.job_id) {
                Some(&copy) => s.catalog.local_copy(copy)?.is_some(),
                None => false,
            };
            if !left {
                gone.push(job.job_id);
            }
        }
        let stopped = work.is_stopped() && done < all;
        let cleared = if gone.is_empty() {
            0
        } else {
            let ended = [
                JobState::Succeeded,
                JobState::Failed,
                JobState::Cancelled,
                JobState::Paused,
            ];
            let count = store.clear(Some(&gone), &ended)?;
            let mut waits = self.waits();
            for id in gone {
                waits.forget(id);
            }
            count
        };
        evict_files(s, &result.deleted_file_ids);
        if !result.deleted_file_ids.is_empty() {
            let meta = s.catalog.current_publication_meta()?;
            s.events.publish("catalog_updated", json!(&meta));
        }
        jobs_changed(s);
        Ok(json!({
            "changed": result.deleted_file_ids.len(), "total_copies": all,
            "failed_local_paths": result.failed_local_paths, "cleared": cleared,
            "partials": partials_deleted, "stopped": stopped,
        }))
    }
}

/// Why no download starts now, the widest reason first.
fn hold(s: &AppState, queue: &QueueSettings) -> Result<Option<&'static str>, ContractError> {
    let switches = Coordinator(&s.catalog);
    if switches.is_offline()? {
        return Ok(Some("offline"));
    }
    if switches.is_paused_all()? {
        return Ok(Some("pause_all"));
    }
    if queue.is_paused(now()) {
        return Ok(Some("paused"));
    }
    if ScheduleStore(&s.catalog).load()?.holds_queue(now()) {
        return Ok(Some("quiet_hours"));
    }
    if s.jobs_runner.is_held() {
        return Ok(Some("catalog"));
    }
    let pools = s.media_coordinator.queue_pools();
    if pools.is_empty() {
        return Ok(Some("no_provider"));
    }
    if pools.iter().all(|pool| pool.is_unreachable()) {
        return Ok(Some("unreachable"));
    }
    Ok(None)
}

pub(crate) fn annotate_waits(s: &AppState, jobs: &[DurableJob], rows: &mut serde_json::Value) {
    if s.jobs_runner
        .propagation_enabled
        .load(std::sync::atomic::Ordering::Acquire)
    {
        let waits = s.jobs_runner.waits();
        for (job, row) in jobs.iter().zip(rows.as_array_mut().unwrap()) {
            if job.state == JobState::Queued
                && let Some(until) = waits.propagation_wait_until_utc(job.job_id)
            {
                row["propagation_wait_until_utc"] = json!(until);
                row["waiting_propagation"] = json!(true);
            }
        }
    }
}

fn view(s: &AppState) -> ApiResult {
    let queue = JobStore(&s.catalog).queue_settings()?;
    let paused = queue.is_paused(now());
    let (mut active, mut limit) = (0, 0);
    for pool in s.media_coordinator.queue_pools() {
        let load = pool.load();
        active += load.active;
        limit += load.hard_cap;
    }
    let speed = accounts::bandwidth_policy(&s.catalog)?;
    let mut reply = s.jobs_runner.meter().figures();
    for (id, until) in s.jobs_runner.waits().propagation_jobs() {
        reply["jobs"][id.to_string()] =
            json!({"state":"queued","waiting_propagation":true,"propagation_wait_until_utc":until});
    }
    let settings = json!({
        "now_utc": now(),
        "paused": paused,
        "paused_until_utc": queue.paused_until_utc.filter(|_| paused),
        "at_once": s.jobs_runner.downloads_at_once(&queue)?,
        "hold": hold(s, &queue)?,
        "connections": {"active": active, "limit": limit},
        "speed_limit": speed.effective(now()),
    });
    if let (Some(reply), serde_json::Value::Object(settings)) = (reply.as_object_mut(), settings) {
        reply.extend(settings);
    }
    Ok(json_ok(reply))
}

async fn status(State(s): State<Arc<AppState>>) -> ApiResult {
    view(&s)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PauseRequest {
    /// Without it the queue stays paused until it is resumed.
    minutes: Option<i64>,
}

async fn pause(State(s): State<Arc<AppState>>, Json(req): Json<PauseRequest>) -> ApiResult {
    if req
        .minutes
        .is_some_and(|n| !(1..=LONGEST_PAUSE_MINUTES).contains(&n))
    {
        return Err(invalid("a pause lasts between a minute and 31 days").into());
    }
    s.jobs_runner.change_queue(|queue| {
        queue.paused = true;
        queue.paused_until_utc = req.minutes.map(|minutes| now() + minutes * 60);
    })?;
    view(&s)
}

async fn resume(State(s): State<Arc<AppState>>) -> ApiResult {
    s.jobs_runner.change_queue(|queue| {
        queue.paused = false;
        queue.paused_until_utc = None;
    })?;
    jobs_changed(&s);
    view(&s)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AtOnceRequest {
    downloads: u32,
}

async fn set_at_once(State(s): State<Arc<AppState>>, Json(req): Json<AtOnceRequest>) -> ApiResult {
    s.jobs_runner
        .change_queue(|queue| queue.at_once = Some(req.downloads))?;
    view(&s)
}

fn job_ids(texts: &[String]) -> Result<Vec<JobId>, ContractError> {
    texts
        .iter()
        .map(|text| decimal_id(text).map(JobId))
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveRequest {
    job_ids: Vec<String>,
    to: QueuePlace,
}

async fn move_jobs(State(s): State<Arc<AppState>>, Json(req): Json<MoveRequest>) -> ApiResult {
    let changed = JobStore(&s.catalog).move_downloads(&job_ids(&req.job_ids)?, req.to)?;
    if changed {
        jobs_changed(&s);
        s.jobs_runner.notify();
    }
    Ok(json_ok(json!({"changed": changed})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartRequest {
    job_id: String,
}

async fn start_now(State(s): State<Arc<AppState>>, Json(req): Json<StartRequest>) -> ApiResult {
    let started = s
        .jobs_runner
        .start_download_now(JobId(decimal_id(&req.job_id)?))?;
    if !started {
        return Err(invalid("only a waiting or paused download can be started").into());
    }
    jobs_changed(&s);
    Ok(json_ok(json!({"changed": true})))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Change {
    Pause,
    Resume,
    Cancel,
    Retry,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeRequest {
    job_ids: Vec<String>,
    action: Change,
}

async fn change(State(s): State<Arc<AppState>>, Json(req): Json<ChangeRequest>) -> ApiResult {
    let ids = job_ids(&req.job_ids)?;
    let action = match req.action {
        Change::Pause => Some(QueueAction::Pause),
        Change::Resume => Some(QueueAction::Resume),
        Change::Cancel => Some(QueueAction::Cancel),
        Change::Retry => None,
    };
    let changed = match action {
        Some(action) => s.jobs_runner.change_downloads(&ids, action)?.len(),
        None => {
            let _claims = s.jobs_runner.lock_claims();
            let store = JobStore(&s.catalog);
            let mut again = 0;
            for id in ids {
                // One whose file is gone must not keep the others from starting.
                again += usize::from(store.retry(id).unwrap_or_else(|err| {
                    tracing::info!(job_id = %id, error = %err, "not queued again");
                    false
                }));
            }
            s.jobs_runner.notify();
            again
        }
    };
    if changed > 0 {
        jobs_changed(&s);
    }
    Ok(json_ok(json!({"changed": changed})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClearRequest {
    /// Without it, every download in one of the `states`. Those that are not finished are
    /// stopped, and what they fetched stays as an interrupted download.
    job_ids: Option<Vec<String>>,
    states: Vec<JobState>,
}

async fn clear(State(s): State<Arc<AppState>>, Json(req): Json<ClearRequest>) -> ApiResult {
    if req.states.is_empty() {
        return Err(invalid("name the states to clear").into());
    }
    let ids = req.job_ids.as_deref().map(job_ids).transpose()?;
    let wanted = |job: &DurableJob| {
        req.states.contains(&job.state) && ids.as_ref().is_none_or(|ids| ids.contains(&job.job_id))
    };
    let store = JobStore(&s.catalog);
    let open: Vec<JobId> = store
        .list_unfinished()?
        .iter()
        .filter(|job| matches!(job.kind, JobKind::FileDownload | JobKind::FileRetrieve))
        .filter(|job| wanted(job))
        .map(|job| job.job_id)
        .collect();
    let mut cleared = 0;
    if !open.is_empty() {
        let state = s.clone();
        cleared += tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
            state.jobs_runner.stop_downloads(&open)?;
            // One of them may have finished before it heard of it.
            let states = [JobState::Paused, JobState::Succeeded, JobState::Failed];
            let count = JobStore(&state.catalog).clear(Some(&open), &states)?;
            let mut waits = state.jobs_runner.waits();
            for id in open {
                waits.forget(id);
            }
            Ok(count)
        })
        .await
        .map_err(|err| ContractError::Persistence(format!("clearing downloads: {err}")))??;
    }
    let ended: Vec<JobState> = (req.states.iter().copied())
        .filter(|state| {
            matches!(
                state,
                JobState::Succeeded | JobState::Failed | JobState::Cancelled
            )
        })
        .collect();
    if !ended.is_empty() {
        cleared += store.clear(ids.as_deref(), &ended)?;
    }
    if cleared > 0 {
        jobs_changed(&s);
    }
    Ok(json_ok(json!({"cleared": cleared})))
}

fn file_ids(texts: &[String]) -> Result<Vec<FileId>, ContractError> {
    texts.iter().map(|text| file_id(text)).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClearCopiesRequest {
    local_copy_ids: Vec<String>,
}

async fn clear_local_copies(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ClearCopiesRequest>,
) -> ApiResult {
    let ids = req
        .local_copy_ids
        .iter()
        .map(|id| decimal_id(id))
        .collect::<Result<Vec<_>, _>>()?;
    crate::api::off_the_runtime(move || {
        let cleared = s.catalog.clear_local_copies(&ids)?;
        if cleared > 0 {
            jobs_changed(&s);
        }
        Ok(json_ok(json!({"cleared": cleared})))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClearPartialsRequest {
    file_ids: Vec<String>,
}

/// Takes interrupted downloads off the list. Their parts stay on the disk.
async fn clear_partials(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ClearPartialsRequest>,
) -> ApiResult {
    let files = file_ids(&req.file_ids)?;
    let cleared =
        FilesystemIntentManager::new(root(&s)?.as_ref(), &s.catalog).clear_partials(&files)?;
    if cleared > 0 {
        jobs_changed(&s);
    }
    Ok(json_ok(json!({"cleared": cleared})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRequest {
    /// Downloads of the queue, whatever became of them.
    #[serde(default)]
    job_ids: Vec<String>,
    /// Files of the downloads folder.
    #[serde(default)]
    local_copy_ids: Vec<String>,
    /// Files whose interrupted downloads are deleted.
    #[serde(default)]
    partial_file_ids: Vec<String>,
    confirmed: bool,
}

/// Deletes downloads for good: the saved files, the parts of what is not finished, and the
/// entries of the queue.
async fn delete(State(s): State<Arc<AppState>>, Json(req): Json<DeleteRequest>) -> ApiResult {
    if !req.confirmed {
        return Err(invalid("confirmation required").into());
    }
    let ids = job_ids(&req.job_ids)?;
    let copies = (req.local_copy_ids.iter())
        .map(|id| decimal_id(id))
        .collect::<Result<Vec<i64>, _>>()?;
    let partials = file_ids(&req.partial_file_ids)?;
    if ids.is_empty() && copies.is_empty() && partials.is_empty() {
        return Err(invalid("name what to delete").into());
    }
    let root = root(&s)?;
    let job = move |s: &Arc<AppState>, work: &Work| {
        let runner = &s.jobs_runner;
        runner.stop_downloads(&ids)?;
        runner.delete_downloads(s, work, &root, &ids, &copies, &partials)
    };
    work::run(&s, StatusCode::OK, Kind::DeleteDownloads, None, job).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(bytes_done: u64) -> DownloadProgress {
        DownloadProgress {
            bytes_done,
            ..Default::default()
        }
    }

    #[test]
    fn a_resumed_download_counts_only_what_comes_in_now() {
        let mut meter = TransferMeter::default();
        let (one, two) = (JobId(1), JobId(2));
        // It had 900 MB from before the restart.
        assert_eq!(meter.moved_at(100.0, one, at(900_000_000)), None);
        for second in 1..=20 {
            let now = 100.0 + f64::from(second);
            let ran = meter.moved_at(now, one, at(900_000_000 + 2_000_000 * second as u64));
            assert_eq!(ran, Some(f64::from(second)));
            meter.moved_at(now, two, at(1_000_000 * second as u64));
        }
        assert_eq!(meter.session_bytes, 40_000_000 + 19_000_000);
        let speed = |flow: &Flow| flow.bytes_per_sec(120.5).unwrap() as f64 / 1e6;
        assert!((1.9..2.2).contains(&speed(&meter.jobs[&one].flow)));
        assert!((2.8..3.3).contains(&speed(&meter.all)));
        let history = meter.all.history(120.5);
        assert_eq!(history.len() as u64, SPAN_SECS / STEP_SECS);
        assert_eq!((history[0], *history.last().unwrap()), (0, 3_000_000));
        // Nothing for a while means a speed of nothing, and later a new measurement.
        assert_eq!(meter.all.bytes_per_sec(140.0), Some(0));
        meter.moved_at(150.0, one, at(960_000_000));
        assert_eq!(meter.all.bytes_per_sec(151.0), None);
        meter.ended(one);
        assert_eq!(meter.jobs.len(), 1);
    }

    #[test]
    fn a_speed_is_known_after_two_seconds() {
        let mut meter = TransferMeter::default();
        meter.moved_at(10.0, JobId(1), at(0));
        meter.moved_at(11.0, JobId(1), at(1_000_000));
        assert_eq!(meter.all.bytes_per_sec(11.5), None);
        assert_eq!(meter.all.bytes_per_sec(12.0), Some(500_000));
    }
}
