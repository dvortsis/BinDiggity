//! Work that can take longer than anyone wants to wait, such as counting before a deletion, or
//! the deletion itself.
//!
//! A request for such work is answered after a moment in any case: with the result when that is
//! there, or else with `202` and `{"work": …}`. The work then goes on by itself, the page shows
//! how far it is, and the user goes on with something else. A browser has few connections, so
//! long requests would keep it from asking for anything else.

use crate::api::{ApiError, ApiResult, AppState, json_ok, json_with_status};
use crate::automation::now;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use bindiggity_contracts::ContractError;
use bindiggity_engine::catalog::{Asker, Wants};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a request waits for the end of its work.
const ANSWER_WITHIN: Duration = Duration::from_secs(2);
/// A count ends when no page has asked for it for this long. Browsers let pages in the
/// background ask once a minute.
const COUNT_IS_WANTED: Duration = Duration::from_secs(180);
/// The page hears of progress this often at most.
const REPORT_EVERY: Duration = Duration::from_millis(700);
/// So many ended pieces of work are kept until the user has seen them.
const KEPT: usize = 20;
const MAX_LABEL_CHARS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    CountDelete,
    CountBlock,
    CountPrune,
    CountGroup,
    DeleteFiles,
    DeleteCopies,
    DeleteDownloads,
    DeleteBlockedCopies,
    RemoveGroup,
    QueueDownloads,
    IdentifyFiles,
    BuildSelection,
    Prune,
    CheckCatalog,
    BackUpSettings,
    BackUpCatalog,
}

impl Kind {
    /// It changes nothing, and nobody needs it once the page is gone.
    fn is_count(self) -> bool {
        use Kind::*;
        matches!(self, CountDelete | CountBlock | CountPrune | CountGroup)
    }

    /// Mutating catalog/download actions serialize one at a time in the queue so
    /// conflicting large actions never race each other.
    fn is_mutating(self) -> bool {
        use Kind::*;
        matches!(
            self,
            DeleteFiles
                | DeleteCopies
                | DeleteDownloads
                | DeleteBlockedCopies
                | RemoveGroup
                | QueueDownloads
                | IdentifyFiles
                | Prune
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Queued,
    Running,
    Done,
    /// The user stopped it. What it did until then stays done.
    Stopped,
    Failed,
}

struct Progress {
    ended_at_utc: Option<i64>,
    collected: bool,
    phase: Phase,
    done: u64,
    total: Option<u64>,
    result: Option<Value>,
    error: Option<String>,
    error_code: Option<&'static str>,
    reported: Instant,
    /// When a page last asked for it.
    asked: Instant,
}

impl Progress {
    fn awaiting_collection(&self, current: i64) -> bool {
        !self.collected
            && self
                .ended_at_utc
                .is_some_and(|end| current.saturating_sub(end) < COUNT_IS_WANTED.as_secs() as i64)
    }
}

pub(crate) struct Work {
    id: u64,
    kind: Kind,
    /// What it is about, in the words of the page.
    label: String,
    started_at_utc: i64,
    asker: Asker,
    stopping: Arc<AtomicBool>,
    /// Its request was answered, so the list shows it.
    listed: AtomicBool,
    progress: Mutex<Progress>,
}

impl Work {
    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn view_with_position(&self, queue_position: Option<usize>) -> Value {
        let progress = self.progress();
        let mut view = json!({
            "id": self.id.to_string(), "kind": self.kind, "label": self.label,
            "ended_at_utc": progress.ended_at_utc,
            "started_at_utc": self.started_at_utc, "state": progress.phase,
            "queue_position": if progress.phase == Phase::Queued { queue_position } else { None },
            "stopping": matches!(progress.phase, Phase::Running | Phase::Queued) && self.is_stopped(),
            "done": progress.done, "total": progress.total,
            "result": progress.result, "error": progress.error,
        });
        if let Some(code) = progress.error_code {
            view["error_code"] = json!(code);
        }
        view
    }

    fn publish_update(&self, s: &AppState) -> Value {
        let view = self.view_with_position(s.works.queue_position(self.id));
        if self.listed.load(Ordering::Acquire) {
            s.events.publish("work_updated", view.clone());
        }
        view
    }

    fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        self.asker.leave();
    }

    /// Long work asks this between its steps.
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    /// The same for work that is not given the whole of this.
    pub(crate) fn stop_signal(&self) -> &Arc<AtomicBool> {
        &self.stopping
    }

    /// Reads the catalog in a way that a stop ends at once. Nothing may be written in it.
    pub(crate) fn reading<T>(&self, read: impl FnOnce() -> T) -> T {
        Asker::during(Some(self.asker.clone()), read)
    }

    /// Says how much is done.
    pub(crate) fn report(&self, s: &AppState, done: u64, total: Option<u64>) {
        {
            let mut progress = self.progress();
            (progress.done, progress.total) = (done, total);
            if progress.reported.elapsed() < REPORT_EVERY || !self.listed.load(Ordering::Acquire) {
                return;
            }
            progress.reported = Instant::now();
        }
        self.publish_update(s);
    }

    fn record_result(&self, result: &Job) {
        let mut progress = self.progress();
        progress.ended_at_utc = Some(now());
        progress.phase = match result {
            // It may have been through before it heard of the stop.
            Ok(value) if value["stopped"] == true => Phase::Stopped,
            Ok(value) if value["error"].is_string() => Phase::Failed,
            Ok(_) => Phase::Done,
            Err(_) if self.is_stopped() => Phase::Stopped,
            Err(_) => Phase::Failed,
        };
        if progress.phase == Phase::Done
            && let Some(total) = progress.total
        {
            progress.done = total;
        }
        match result {
            Ok(value) => {
                progress.error = value["message"].as_str().map(str::to_owned);
                progress.result = Some(outline(value));
            }
            Err(err) if progress.phase == Phase::Failed => {
                progress.error = Some(err.message());
                if matches!(
                    err,
                    ApiError::Contract(ContractError::StaleRevision)
                        | ApiError::Media(ContractError::StaleRevision)
                ) {
                    progress.error_code = Some("stale_revision");
                }
            }
            Err(_) => {}
        }
    }

    fn end(&self, s: &AppState, result: &Job) {
        self.record_result(result);
        if self.listed.load(Ordering::Acquire) {
            self.publish_update(s);
            s.works.clear_immediate(s);
        }
        if self.kind.is_mutating() {
            s.works.publish_queued(s);
        }
    }
}

/// The list says only how many there were of a long list of jobs or paths. All of them could be
/// megabytes, sent to every open page.
fn outline(result: &Value) -> Value {
    let mut result = result.clone();
    for value in result
        .as_object_mut()
        .into_iter()
        .flat_map(|o| o.values_mut())
    {
        if let Value::Array(entries) = value
            && entries.len() > 20
        {
            *value = json!(entries.len());
        }
    }
    result
}

pub struct Works {
    next: AtomicU64,
    list: Mutex<Vec<Arc<Work>>>,
    answer_within_ms: AtomicU64,
}

impl Default for Works {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(1),
            list: Mutex::default(),
            answer_within_ms: AtomicU64::new(ANSWER_WITHIN.as_millis() as u64),
        }
    }
}

impl Works {
    fn list(&self) -> MutexGuard<'_, Vec<Arc<Work>>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, id: &str) -> Option<Arc<Work>> {
        let id: u64 = id.parse().ok()?;
        self.list().iter().find(|work| work.id == id).cloned()
    }

    fn clear_immediate(&self, s: &AppState) {
        let rule = s.qol.read().unwrap().queue_auto_clear.jobs.clone();
        if rule.mode == bindiggity_engine::qol::AutoClearMode::Immediately {
            self.auto_clear_ended(s, rule.include_failed, None);
        }
    }

    pub(crate) fn auto_clear_ended(
        &self,
        s: &AppState,
        include_failed: bool,
        older_than_utc: Option<i64>,
    ) -> Vec<u64> {
        let mut removed = Vec::new();
        let current = now();
        self.list().retain(|work| {
            let p = work.progress();
            let Some(end) = p.ended_at_utc else {
                return true;
            };
            if !work.listed.load(Ordering::Acquire) {
                return p.awaiting_collection(current);
            }
            if matches!(p.phase, Phase::Running | Phase::Queued)
                || (!include_failed && p.phase == Phase::Failed)
                || older_than_utc.is_some_and(|cutoff| end > cutoff)
            {
                return true;
            }
            work.listed.store(false, Ordering::Release);
            removed.push(work.id);
            p.awaiting_collection(current)
        });
        for id in &removed {
            s.events
                .publish("work_removed", json!({"id":id.to_string()}));
        }
        removed
    }

    fn forget(&self, id: u64) {
        self.list().retain(|work| work.id != id);
    }

    // All transitions out of Queued take the list lock, including promotion.
    fn stop_work(&self, id: u64) -> Option<Arc<Work>> {
        let list = self.list();
        let work = list.iter().find(|work| work.id == id)?;
        work.stop();
        let mut progress = work.progress();
        if progress.phase == Phase::Queued {
            progress.phase = Phase::Stopped;
            progress.ended_at_utc = Some(now());
        }
        Some(work.clone())
    }

    fn dismiss_work(&self, id: u64) -> Result<Arc<Work>, ApiError> {
        let mut list = self.list();
        let index = list.iter().position(|work| work.id == id).ok_or(UNKNOWN)?;
        let work = &list[index];
        {
            let mut progress = work.progress();
            match progress.phase {
                Phase::Running if !work.kind.is_count() => {
                    return Err(crate::api::invalid("stop it first").into());
                }
                Phase::Running => work.stop(),
                Phase::Queued => {
                    work.stop();
                    progress.phase = Phase::Stopped;
                    progress.ended_at_utc = Some(now());
                }
                _ => {}
            }
        }
        work.listed.store(false, Ordering::Release);
        Ok(list.remove(index))
    }

    fn begin(&self, kind: Kind, label: Option<String>) -> Arc<Work> {
        let label = label.unwrap_or_default();
        let now_instant = Instant::now();
        let mut list = self.list();
        let active_mutating = kind.is_mutating()
            && list.iter().any(|w| {
                w.kind.is_mutating() && matches!(w.progress().phase, Phase::Running | Phase::Queued)
            });
        let initial_phase = if active_mutating {
            Phase::Queued
        } else {
            Phase::Running
        };
        let work = Arc::new(Work {
            id: self.next.fetch_add(1, Ordering::Relaxed),
            kind,
            label: label.chars().take(MAX_LABEL_CHARS).collect(),
            started_at_utc: now(),
            asker: Asker::new(Wants::List),
            stopping: Arc::default(),
            listed: AtomicBool::new(false),
            progress: Mutex::new(Progress {
                ended_at_utc: None,
                collected: false,
                phase: initial_phase,
                done: 0,
                total: None,
                result: None,
                error: None,
                error_code: None,
                reported: now_instant,
                asked: now_instant,
            }),
        });
        // History pressure must not evict a result promised by a 202 response.
        let current = now();
        let ended = |work: &Arc<Work>| {
            let p = work.progress();
            p.ended_at_utc.is_some() && !p.awaiting_collection(current)
        };
        let mut surplus = (list.iter().filter(|work| ended(work)).count() + 1).saturating_sub(KEPT);
        list.retain(|work| {
            let drop = surplus > 0 && ended(work);
            surplus -= usize::from(drop);
            !drop
        });
        list.push(work.clone());
        work
    }

    /// 1-based queue position for a `Phase::Queued` work item.
    fn queue_position(&self, id: u64) -> Option<usize> {
        let list = self.list();
        let mut pos = 0usize;
        for w in list.iter() {
            if w.progress().phase == Phase::Queued {
                pos += 1;
                if w.id == id {
                    return Some(pos);
                }
            }
        }
        None
    }

    /// Count unlisted jobs too, just as queue_position does. Keep one consistent
    /// snapshot for the whole update, without rescanning the queue for each job.
    fn publish_queued(&self, s: &AppState) {
        let list = self.list();
        let mut position = 0;
        for work in list.iter() {
            if work.kind.is_mutating() && work.progress().phase == Phase::Queued {
                position += 1;
                if work.listed.load(Ordering::Acquire) {
                    s.events
                        .publish("work_updated", work.view_with_position(Some(position)));
                }
            }
        }
    }

    /// Atomically verifies `id` is the head of the mutating queue, no other mutating
    /// work is running, and `id` has not been stopped; transitions it to `Phase::Running`
    /// under the same lock to prevent TOCTOU races.
    fn try_claim_mutating(&self, id: u64) -> bool {
        let list = self.list();
        for w in list.iter() {
            if !w.kind.is_mutating() {
                continue;
            }
            let phase = w.progress().phase;
            if phase == Phase::Running && w.id != id {
                return false;
            }
            if phase == Phase::Queued {
                if w.id != id {
                    return false;
                }
                if w.is_stopped() {
                    return false;
                }
                w.progress().phase = Phase::Running;
                return true;
            }
        }
        false
    }

    fn run_when_ready(
        &self,
        own: &Work,
        promoted: impl FnOnce(),
        job: impl FnOnce() -> Job,
    ) -> Job {
        // A stop before the thread started may already have changed Queued to Stopped.
        if own.is_stopped() {
            return Ok(json!({ "stopped": true }));
        }
        if own.kind.is_mutating() && own.progress().phase == Phase::Queued {
            while !self.try_claim_mutating(own.id) {
                if own.is_stopped() {
                    return Ok(json!({ "stopped": true }));
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            promoted();
        }
        if own.is_stopped() {
            return Ok(json!({ "stopped": true }));
        }
        job()
    }

    /// Whether something goes on that changes the catalog.
    pub(crate) fn are_changing(&self) -> bool {
        let list = self.list();
        (list.iter()).any(|work| {
            !work.kind.is_count() && matches!(work.progress().phase, Phase::Running | Phase::Queued)
        })
    }

    /// The application ends.
    pub(crate) fn stop_all(&self) {
        for work in self.list().iter() {
            work.stop();
        }
    }

    /// Waits until everything that was told to stop has done so.
    pub(crate) async fn have_ended(&self, within: Duration) -> bool {
        let started = Instant::now();
        let active =
            |work: &Arc<Work>| matches!(work.progress().phase, Phase::Running | Phase::Queued);
        while self.list().iter().any(active) {
            if started.elapsed() > within {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    pub fn answer_within(&self, patience: Duration) {
        let ms = u64::try_from(patience.as_millis()).unwrap_or(u64::MAX);
        self.answer_within_ms.store(ms, Ordering::Relaxed);
    }
}

type Job = Result<Value, ApiError>;

/// Runs work on a thread of its own, and keeps it in the list until the user has seen its end.
fn start(
    s: &Arc<AppState>,
    kind: Kind,
    label: Option<String>,
    job: impl FnOnce(&Arc<AppState>, &Work) -> Job + Send + 'static,
) -> (Arc<Work>, tokio::sync::oneshot::Receiver<Job>) {
    /// Also after a panic, so that the page does not wait for ever.
    struct End<'a>(
        &'a AppState,
        &'a Work,
        Option<tokio::sync::oneshot::Sender<Job>>,
    );
    impl End<'_> {
        fn with(&mut self, result: Job) {
            self.1.end(self.0, &result);
            if let Some(answer) = self.2.take() {
                let _ = answer.send(result);
            }
        }
    }
    impl Drop for End<'_> {
        fn drop(&mut self) {
            if self.2.is_some() {
                self.with(Err(ApiError::Unavailable("It stopped unexpectedly.")));
            }
        }
    }
    let work = s.works.begin(kind, label);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let (state, own) = (s.clone(), work.clone());
    // Not on the runtime's blocking threads, which it waits for without a limit when it stops.
    std::thread::spawn(move || {
        let mut end = End(&state, &own, Some(sender));
        let result = state.works.run_when_ready(
            &own,
            || {
                own.publish_update(&state);
                state.works.publish_queued(&state);
            },
            || job(&state, &own),
        );
        end.with(result);
    });
    (work, receiver)
}

/// Runs work to its end.
#[cfg(test)]
pub(crate) fn finish(
    s: &Arc<AppState>,
    job: impl FnOnce(&Arc<AppState>, &Work) -> Job + Send + 'static,
) -> Job {
    start(s, Kind::DeleteFiles, None, job)
        .1
        .blocking_recv()
        .unwrap()
}

/// Runs work that no request asks for, such as the rest of what the last run began.
pub(crate) fn start_listed(
    s: &Arc<AppState>,
    kind: Kind,
    label: Option<String>,
    job: impl FnOnce(&Arc<AppState>, &Work) -> Job + Send + 'static,
) {
    let (work, _) = start(s, kind, label, job);
    // Background work has no polling client.
    work.progress().collected = true;
    work.listed.store(true, Ordering::Release);
    s.works.clear_immediate(s);
}

/// Runs work and answers its request: with `status` and the result if that is there in a moment,
/// or else with `202` and the state of the work.
pub(crate) async fn run(
    s: &Arc<AppState>,
    status: StatusCode,
    kind: Kind,
    label: Option<String>,
    job: impl FnOnce(&Arc<AppState>, &Work) -> Job + Send + 'static,
) -> ApiResult {
    match finish_soon(s, kind, label, job).await {
        Soon::Done(result) => Ok(json_with_status(status, result?)),
        Soon::Later(work) => Ok(accepted(work)),
    }
}

pub(crate) fn accepted(work: Value) -> Response {
    json_with_status(StatusCode::ACCEPTED, json!({ "work": work }))
}

pub(crate) enum Soon {
    Done(Job),
    Later(Value),
}

pub(crate) async fn finish_soon(
    s: &Arc<AppState>,
    kind: Kind,
    label: Option<String>,
    job: impl FnOnce(&Arc<AppState>, &Work) -> Job + Send + 'static,
) -> Soon {
    /// Whoever asked may be gone before the answer. A count then ends, and a change shows in the
    /// list.
    struct Unanswered(Arc<Work>, Arc<AppState>, bool);
    impl Drop for Unanswered {
        fn drop(&mut self) {
            if !self.2 {
                if self.0.kind.is_count() {
                    self.0.stop();
                    self.1.works.forget(self.0.id);
                } else {
                    self.0.listed.store(true, Ordering::Release);
                }
            }
        }
    }
    let (work, mut end) = start(s, kind, label, job);
    let mut unanswered = Unanswered(work.clone(), s.clone(), false);
    let patience = Duration::from_millis(s.works.answer_within_ms.load(Ordering::Relaxed));
    // Without patience the answer is always the early one, however fast the work is.
    let soon = if patience.is_zero() {
        None
    } else {
        tokio::time::timeout(patience, &mut end).await.ok()
    };
    unanswered.2 = true;
    if let Some(done) = soon {
        s.works.forget(work.id);
        let gone = || Err(ApiError::Unavailable("It stopped unexpectedly."));
        return Soon::Done(done.unwrap_or_else(|_| gone()));
    }
    work.listed.store(true, Ordering::Release);
    if kind.is_count() {
        tokio::spawn(end_unwanted(s.clone(), work.clone()));
    }
    let view = work.publish_update(s);
    // It may have finished before we marked it listed.
    if view["ended_at_utc"].is_number() {
        s.works.clear_immediate(s);
    }
    Soon::Later(view)
}

async fn end_unwanted(s: Arc<AppState>, work: Arc<Work>) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let (phase, unwanted) = {
            let progress = work.progress();
            (
                progress.phase,
                progress.asked.elapsed() > COUNT_IS_WANTED && !progress.awaiting_collection(now()),
            )
        };
        if unwanted {
            work.stop();
            s.works.forget(work.id);
            return;
        }
        // The result of a count stays for as long as a page wants it.
        if phase != Phase::Running && s.works.get(&work.id.to_string()).is_none() {
            return;
        }
    }
}

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/work", get(list))
        .route("/api/v1/work/{id}", get(show).delete(dismiss))
        .route("/api/v1/work/{id}/stop", post(stop))
}

const UNKNOWN: ApiError = ApiError::Missing("this work is no longer known");

pub(crate) async fn list(State(s): State<Arc<AppState>>) -> ApiResult {
    let works: Vec<_> = s.works.list().clone();
    let shown = (works.iter()).filter(|work| work.listed.load(Ordering::Acquire));
    Ok(json_ok(json!({
        "work": shown
            .map(|work| work.view_with_position(s.works.queue_position(work.id)))
            .collect::<Vec<_>>()
    })))
}

async fn show(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let work = s.works.get(&id).ok_or(UNKNOWN)?;
    work.progress().asked = Instant::now();
    let view = work.view_with_position(s.works.queue_position(work.id));
    if view["ended_at_utc"].is_number() {
        work.progress().collected = true;
        if work.listed.load(Ordering::Acquire) {
            s.works.clear_immediate(&s);
        } else {
            s.works.forget(work.id);
        }
    }
    Ok(json_ok(json!({ "work": view })))
}

pub(crate) async fn stop(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let work = s
        .works
        .stop_work(id.parse().map_err(|_| UNKNOWN)?)
        .ok_or(UNKNOWN)?;
    let view = work.publish_update(&s);
    if view["ended_at_utc"].is_number() {
        s.works.clear_immediate(&s);
    }
    if work.kind.is_mutating() {
        s.works.publish_queued(&s);
    }
    Ok(json_ok(json!({ "work": view })))
}

/// Takes work off the list. A count that still goes on ends.
pub(crate) async fn dismiss(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let work = s.works.dismiss_work(id.parse().map_err(|_| UNKNOWN)?)?;
    s.events.publish("work_removed", json!({ "id": id }));
    if work.kind.is_mutating() {
        s.works.publish_queued(&s);
    }
    Ok(json_ok(json!({ "removed": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn auto_clear_protects_uncollected_work() {
        use crate::{AuthManager, DeploymentMode, EventBus, MediaRegistry};
        let dir = std::env::temp_dir().join(format!("bd-work-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = Arc::new(bindiggity_engine::catalog::SqliteCatalog::open(&dir).unwrap());
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1".into(),
            expected_origin: "http://127.0.0.1:1".into(),
            bootstrap_nonce: crate::random_256bit_hex(),
        });
        let s = AppState::new(catalog, auth, EventBus::new(16), MediaRegistry::new()).unwrap();
        let work = s.works.begin(Kind::BuildSelection, None);
        work.listed.store(true, Ordering::Release);
        work.record_result(&Ok(json!({"selection":"ready"})));
        work.progress().ended_at_utc = Some(now() - 120);
        assert!(s.works.auto_clear_ended(&s, true, Some(0)).is_empty());
        assert_eq!(s.works.auto_clear_ended(&s, false, None), vec![work.id]);
        assert!(!work.listed.load(Ordering::Acquire));
        let id = work.id.to_string();
        assert_eq!(
            s.works.get(&id).unwrap().progress().result,
            Some(json!({"selection":"ready"}))
        );
        assert!(s.works.auto_clear_ended(&s, true, None).is_empty());
        assert!(show(State(s.clone()), Path(id.clone())).await.is_ok());
        assert!(work.progress().collected);
        assert!(s.works.get(&id).is_none());
        let failed = s.works.begin(Kind::CountDelete, None);
        failed.listed.store(true, Ordering::Release);
        failed.record_result(&Ok(json!({"error":"failed"})));
        failed.progress().ended_at_utc = Some(now() - 16);
        assert!(s.works.auto_clear_ended(&s, false, None).is_empty());
        assert_eq!(s.works.auto_clear_ended(&s, true, None), vec![failed.id]);
        assert!(s.works.get(&failed.id.to_string()).is_some());
        failed.progress().ended_at_utc = Some(now() - COUNT_IS_WANTED.as_secs() as i64);
        assert!(s.works.auto_clear_ended(&s, true, None).is_empty());
        assert!(s.works.get(&failed.id.to_string()).is_none());
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_revision_failure_has_a_machine_readable_work_error() {
        let works = Works::default();
        let work = works.begin(Kind::BuildSelection, None);
        assert!(work.view_with_position(None).get("error_code").is_none());
        work.record_result(&Err(ApiError::from(ContractError::StaleRevision)));
        let view = work.view_with_position(None);
        assert_eq!(view["state"], "failed");
        assert_eq!(view["error_code"], "stale_revision");
        assert!(view["error"].is_string());

        let stopped = works.begin(Kind::BuildSelection, None);
        stopped.stop();
        stopped.record_result(&Err(ApiError::from(ContractError::StaleRevision)));
        let view = stopped.view_with_position(None);
        assert_eq!(view["state"], "stopped");
        assert!(view.get("error_code").is_none());
    }

    #[test]
    fn mutating_works_serialize_in_fifo_order_and_queued_stop_skips_execution() {
        let works = Works::default();
        let w1 = works.begin(Kind::DeleteFiles, Some("first".into()));
        let w2 = works.begin(Kind::QueueDownloads, Some("second".into()));
        let w3 = works.begin(Kind::DeleteCopies, Some("third".into()));

        assert_eq!(w1.progress().phase, Phase::Running);
        assert_eq!(w2.progress().phase, Phase::Queued);
        assert_eq!(w3.progress().phase, Phase::Queued);
        assert_eq!(works.queue_position(w2.id), Some(1));
        assert_eq!(works.queue_position(w3.id), Some(2));
        assert!(!works.try_claim_mutating(w2.id));
        assert!(!works.try_claim_mutating(w3.id));

        // Stop w2 while queued: it must not claim or run, and w3 moves to position 1.
        works.stop_work(w2.id).unwrap();
        assert_eq!(w2.progress().phase, Phase::Stopped);
        assert!(!works.try_claim_mutating(w2.id));
        assert_eq!(works.queue_position(w3.id), Some(1));
        // Still blocked while w1 runs.
        assert!(!works.try_claim_mutating(w3.id));

        // Finish w1: w3 can now atomically claim Running.
        w1.progress().phase = Phase::Done;
        assert!(works.try_claim_mutating(w3.id));
        assert_eq!(w3.progress().phase, Phase::Running);
        assert_eq!(works.queue_position(w3.id), None);
        // Second claim attempt returns false because w3 is already Running.
        assert!(!works.try_claim_mutating(w3.id));
    }

    #[test]
    fn stops_before_start_and_during_promotion_skip_the_job() {
        let works = Works::default();
        let first = works.begin(Kind::DeleteFiles, None);
        let stopped = works.begin(Kind::QueueDownloads, None);
        let dismissed = works.begin(Kind::DeleteCopies, None);
        let racing = works.begin(Kind::Prune, None);
        works.stop_work(stopped.id).unwrap();
        assert!(works.dismiss_work(dismissed.id).is_ok());
        let never_run = || -> Job { panic!("stopped work ran") };
        for work in [&stopped, &dismissed] {
            let result = works.run_when_ready(work, || panic!("stopped work promoted"), never_run);
            assert_eq!(result.ok().unwrap()["stopped"], true);
        }

        // Force the other lock ordering: stop just after the claim, before dispatch.
        first.progress().phase = Phase::Done;
        std::thread::scope(|scope| {
            let promoted = || {
                assert_eq!(racing.progress().phase, Phase::Running);
                scope
                    .spawn(|| works.stop_work(racing.id).unwrap())
                    .join()
                    .unwrap();
            };
            let result = works.run_when_ready(&racing, promoted, never_run);
            assert_eq!(result.ok().unwrap()["stopped"], true);
        });
    }
}
