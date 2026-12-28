//! Keeps the index of files and the count of posts up to date in the background, so that long
//! lists and the statistics of the providers open quickly.

use crate::api::AppState;
use crate::failure_text::is_catalog_busy;
use bindiggity_contracts::ContractError;
use bindiggity_engine::jobs::coordinator::Coordinator;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CHECK_EVERY: Duration = Duration::from_secs(3);
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(60);
/// Storing this many blocks takes long enough for a line in the log.
const MANY_BLOCKS: u64 = 100;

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
                    tracing::warn!(error = %err, "unable to store the index of files");
                    RETRY_AFTER_ERROR
                }
                _ => CHECK_EVERY,
            };
            next = Instant::now() + pause;
        }
    })
}

/// Stores what is missing. The next run goes on where this one stopped.
fn run(state: &AppState, stopping: &AtomicBool) -> Result<(), ContractError> {
    let began = Instant::now();
    let mut first = None;
    // "Pause all" holds this too, but not while someone looks at a page that needs it.
    while !stopping.load(Ordering::Acquire)
        && !state.catalog.is_compacting()
        && (state.catalog.is_file_index_awaited()
            || state.catalog.is_post_count_awaited()
            || !Coordinator(&state.catalog).is_paused_all()?)
    {
        let started = Instant::now();
        if state.catalog.is_post_count_awaited() && !state.catalog.is_file_index_awaited() {
            // Someone looks at how far this is, and the index has time.
            if !state.catalog.count_posts_step()? {
                std::thread::sleep(started.elapsed() / 2);
                continue;
            }
        }
        let step = state.catalog.file_index_step()?;
        let step_time = started.elapsed();
        let before = *first.get_or_insert(step.stored);
        if step.finished {
            if step.stored.saturating_sub(before) > MANY_BLOCKS {
                tracing::info!(
                    blocks = step.stored,
                    seconds = began.elapsed().as_secs(),
                    "the index of files is complete"
                );
            }
            if state.catalog.count_posts_step()? {
                break;
            }
            std::thread::sleep(started.elapsed());
            continue;
        }
        if !state.catalog.is_file_index_awaited() {
            // Crawls and downloads get at least as much time as this takes.
            std::thread::sleep(step_time);
        }
    }
    Ok(())
}
