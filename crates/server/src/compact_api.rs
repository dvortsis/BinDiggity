//! Compacting the catalog on request, with its progress and the way to cancel it.

use crate::api::{ApiResult, AppState, invalid, json_ok};
use crate::automation::now;
use axum::Router;
use axum::extract::State;
use axum::routing::{get, post};
use bindiggity_contracts::ContractError;
use bindiggity_engine::catalog::compact::{CompactOutcome, CompactPhase, CompactRun};
use serde::Serialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const REPEAT: Duration = Duration::from_secs(5);

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/storage/compact", get(show).post(start))
        .route("/api/v1/storage/compact/cancel", post(cancel))
}

#[derive(Default)]
pub(crate) struct CompactState(Mutex<Runs>);

#[derive(Default)]
struct Runs {
    current: Option<Current>,
    /// How the last run ended since the application started.
    last: Option<Ended>,
}

#[derive(Clone)]
struct Current {
    run: Arc<CompactRun>,
    started_at_utc: i64,
}

#[derive(Clone, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
enum Ended {
    Done(CompactOutcome),
    Cancelled,
    Failed { message: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
struct Progress {
    phase: CompactPhase,
    percent: u8,
    cancelling: bool,
    started_at_utc: i64,
}

impl Current {
    fn progress(&self) -> Progress {
        let (phase, percent) = self.run.progress();
        Progress {
            phase,
            percent,
            cancelling: self.run.is_cancelled(),
            started_at_utc: self.started_at_utc,
        }
    }
}

impl CompactState {
    fn runs(&self) -> MutexGuard<'_, Runs> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Cancels a run because the application stops.
    pub(crate) fn stop(&self) {
        if let Some(current) = &self.runs().current {
            current.run.cancel();
        }
    }

    pub(crate) async fn has_ended(&self, within: Duration) -> bool {
        let started = Instant::now();
        while self.runs().current.is_some() {
            if started.elapsed() > within {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }
}

fn view(state: &AppState) -> ApiResult {
    let plan = state.catalog.compact_plan()?;
    let runs = state.compact.runs();
    Ok(json_ok(json!({
        "plan": plan,
        "running": runs.current.as_ref().map(Current::progress),
        "last": runs.last,
    })))
}

async fn show(State(s): State<Arc<AppState>>) -> ApiResult {
    view(&s)
}

async fn start(State(s): State<Arc<AppState>>) -> ApiResult {
    if s.backups.is_running() {
        return Err(invalid(
            "A full backup is being made. Compact the catalog when it is finished.",
        )
        .into());
    }
    if !s.jobs_runner.removing().is_empty() {
        return Err(invalid(
            "A newsgroup is being removed. Compact the catalog when it is finished.",
        )
        .into());
    }
    if s.works.are_changing() {
        return Err(invalid(
            "Files are still being deleted or checked in the background. Compact the catalog when that is finished.",
        )
        .into());
    }
    s.catalog.compact_plan()?.check()?;
    let current = {
        let mut runs = s.compact.runs();
        if runs.current.is_some() {
            return Err(invalid("The catalog is already being compacted.").into());
        }
        let current = Current {
            run: Arc::default(),
            started_at_utc: now(),
        };
        runs.last = None;
        runs.current = Some(current.clone());
        current
    };
    let state = s.clone();
    // Not on the runtime's blocking threads, which it waits for without a limit when it stops.
    std::thread::spawn(move || run(&state, &current));
    view(&s)
}

fn run(state: &AppState, current: &Current) {
    /// Also after a panic, so that a later run is not refused for ever.
    struct End<'a>(&'a AppState, Option<Ended>);
    impl Drop for End<'_> {
        fn drop(&mut self) {
            let ended = self.1.take().unwrap_or_else(|| Ended::Failed {
                message: "Compacting stopped unexpectedly. The catalog is as it was.".into(),
            });
            {
                let mut runs = self.0.compact.runs();
                runs.current = None;
                runs.last = Some(ended.clone());
            }
            self.0.events.publish("compact_finished", json!(ended));
        }
    }
    let mut end = End(state, None);
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| report_progress(state, current, &done));
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compact(state, current)));
        done.store(true, Ordering::Release);
        result
    });
    end.1 = match result {
        Ok(Ok(outcome)) => {
            tracing::info!(
                before_mb = outcome.before_bytes / 1_000_000,
                after_mb = outcome.after_bytes / 1_000_000,
                seconds = outcome.seconds,
                "compacted the catalog"
            );
            Some(Ended::Done(outcome))
        }
        Ok(Err(_)) if current.run.is_cancelled() => Some(Ended::Cancelled),
        Ok(Err(err)) => Some(Ended::Failed {
            message: crate::failure_text::response(&err),
        }),
        Err(_) => None,
    };
}

fn compact(state: &AppState, current: &Current) -> Result<CompactOutcome, ContractError> {
    let _held = state.jobs_runner.hold(|| {
        if current.run.is_cancelled() {
            return Err(ContractError::Persistence("cancelled".into()));
        }
        Ok(())
    })?;
    state.catalog.compact(&current.run)
}

fn report_progress(state: &AppState, current: &Current, done: &AtomicBool) {
    let mut last: Option<(Progress, Instant)> = None;
    while !done.load(Ordering::Acquire) {
        let progress = current.progress();
        // Repeated without a change too, for a window that was opened in the meantime.
        if last.is_none_or(|(sent, at)| sent != progress || at.elapsed() > REPEAT) {
            state.events.publish("compact_progress", json!(progress));
            last = Some((progress, Instant::now()));
        }
        for _ in 0..5 {
            if !done.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

async fn cancel(State(s): State<Arc<AppState>>) -> ApiResult {
    let current = s.compact.runs().current.clone();
    if current.is_some_and(|current| !current.run.cancel()) {
        return Err(invalid("It is too late to cancel. The catalog is almost ready.").into());
    }
    view(&s)
}
