//! Groups files into sets in the background, soon after they arrive.

use crate::api::{AppState, files_changed};
use crate::failure_text::is_catalog_busy;
use bindiggity_contracts::ContractError;
use bindiggity_engine::catalog::CatalogReadRepository;
use bindiggity_engine::jobs::coordinator::Coordinator;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CHECK_EVERY: Duration = Duration::from_secs(2);
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(60);
/// How often open screens hear about a long run.
const REPORT_EVERY: Duration = Duration::from_secs(10);
/// Files in one step, which bounds how long a crawl waits for it.
const STEP_FILES: usize = 5_000;

pub(crate) fn spawn(
    state: Arc<AppState>,
    stopping: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut next = Instant::now();
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if Instant::now() < next {
                continue;
            }
            let (state, stop) = (state.clone(), stopping.clone());
            let pause = match tokio::task::spawn_blocking(move || run(&state, &stop)).await {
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

/// Groups every waiting file. The next run goes on where this one stopped.
/// "Pause all" holds this too, as it holds the jobs.
fn run(state: &AppState, stopping: &AtomicBool) -> Result<(), ContractError> {
    let mut unreported = false;
    let mut reported = Instant::now();
    let mut result = Ok(());
    while !stopping.load(Ordering::Acquire)
        && !state.catalog.is_compacting()
        && !Coordinator(&state.catalog).is_paused_all()?
    {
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
