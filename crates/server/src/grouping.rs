//! Groups files into sets in the background, soon after they arrive. After an update, it first
//! gives the known .nzb files their own type, which decides what set they belong to.

use crate::api::{AppState, files_changed};
use crate::failure_text::is_catalog_busy;
use bindiggity_contracts::ContractError;
use bindiggity_engine::catalog::CatalogReadRepository;
use bindiggity_engine::jobs::coordinator::Coordinator;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CHECK_EVERY: Duration = Duration::from_secs(2);
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(60);
/// How often open screens hear about a long run.
const REPORT_EVERY: Duration = Duration::from_secs(10);
/// Files in one step, which bounds how long a crawl waits for it.
const STEP_FILES: usize = 5_000;
/// Subjects that are read again in one step, each from another place on the drive.
const STEP_SUBJECTS: usize = 500;

pub(crate) fn spawn(
    state: Arc<AppState>,
    stopping: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut next = Instant::now();
        let nzb = Arc::new(Mutex::new(NzbFiles::default()));
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if Instant::now() < next {
                continue;
            }
            let (state, stop) = (state.clone(), stopping.clone());
            let nzb = nzb.clone();
            let work = move || {
                move_nzb_files(
                    &state,
                    &stop,
                    &mut nzb.lock().unwrap_or_else(|e| e.into_inner()),
                )?;
                run(&state, &stop)
            };
            let pause = match tokio::task::spawn_blocking(work).await {
                Ok(Err(err)) if !is_catalog_busy(&err) => {
                    tracing::warn!(error = %err, "unable to group new files");
                    RETRY_AFTER_ERROR
                }
                _ => CHECK_EVERY,
            };
            next = Instant::now() + pause;
        }
    })
}

/// How far the known .nzb files have been looked at since the start.
#[derive(Default)]
struct NzbFiles {
    after: i64,
    moved: usize,
    kept: usize,
    /// All that counted as archives have been looked at.
    archives_done: bool,
    finished: bool,
}

/// Gives the .nzb files that counted as archives before the update their own type, and then those
/// whose subjects this version is the first to read as such. New ones get it when they arrive, so
/// once it is done nothing is left to find, and the next start ends this with two short looks.
fn move_nzb_files(
    state: &AppState,
    stopping: &AtomicBool,
    files: &mut NzbFiles,
) -> Result<(), ContractError> {
    if files.finished {
        return Ok(());
    }
    let mut unreported = false;
    let mut reported = Instant::now();
    let result = loop {
        if held(state, stopping)? {
            break Ok(());
        }
        let started = Instant::now();
        let step = if files.archives_done {
            state.catalog.nzb_names_step(STEP_SUBJECTS)
        } else {
            state.catalog.nzb_step(files.after, STEP_FILES)
        };
        let step = match step {
            Ok(step) => step,
            Err(err) => break Err(err),
        };
        // Crawls and downloads get at least as much time to write as this takes.
        let step_time = started.elapsed();
        files.after = step.last;
        files.moved += step.moved;
        files.kept += step.kept;
        unreported |= step.moved > 0;
        if step.finished && !files.archives_done {
            files.archives_done = true;
            continue;
        }
        if step.finished {
            files.finished = true;
            if files.moved + files.kept > 0 {
                tracing::info!(
                    moved = files.moved,
                    kept_in_sets = files.kept,
                    "the known .nzb files have their own type now"
                );
            }
            break Ok(());
        }
        if unreported && reported.elapsed() >= REPORT_EVERY {
            report(state)?;
            unreported = false;
            reported = Instant::now();
        }
        std::thread::sleep(step_time);
    };
    if unreported {
        report(state)?;
    }
    result
}

/// "Pause all" holds this too, as it holds the jobs.
fn held(state: &AppState, stopping: &AtomicBool) -> Result<bool, ContractError> {
    Ok(stopping.load(Ordering::Acquire)
        || state.catalog.is_compacting()
        || Coordinator(&state.catalog).is_paused_all()?)
}

/// Groups every waiting file. The next run goes on where this one stopped.
fn run(state: &AppState, stopping: &AtomicBool) -> Result<(), ContractError> {
    let mut unreported = false;
    let mut reported = Instant::now();
    let mut result = Ok(());
    while !held(state, stopping)? {
        let started = Instant::now();
        let step = match state.catalog.grouping_step(STEP_FILES) {
            Ok(step) => step,
            Err(err) => {
                result = Err(err);
                break;
            }
        };
        // Crawls and downloads get at least as much time to write as this takes.
        let step_time = started.elapsed();
        unreported |= step.changed;
        if step.finished {
            break;
        }
        if unreported && reported.elapsed() >= REPORT_EVERY {
            report(state)?;
            unreported = false;
            reported = Instant::now();
        }
        std::thread::sleep(step_time);
    }
    if unreported {
        report(state)?;
    }
    result
}

fn report(state: &AppState) -> Result<(), ContractError> {
    // Hide and block rules can name a set.
    files_changed(state);
    state.events.publish(
        "catalog_updated",
        json!(state.catalog.current_publication_meta()?),
    );
    Ok(())
}
