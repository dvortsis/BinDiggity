//! Joins files that earlier versions split into one per part. Runs once per catalog.

use crate::api::{AppState, files_changed};
use crate::failure_text::is_catalog_busy;
use bindiggity_contracts::ContractError;
use bindiggity_engine::catalog::{CatalogReadRepository, RejoinLimit};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const RETRY_AFTER: Duration = Duration::from_secs(60);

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
            match tokio::task::spawn_blocking(move || run(&state, &stop)).await {
                Ok(Ok(true)) => return,
                Ok(Err(err)) if !is_catalog_busy(&err) => {
                    tracing::warn!(error = %err, "unable to join split files");
                }
                _ => {}
            }
            next = Instant::now() + RETRY_AFTER;
        }
    })
}

/// Returns whether the whole catalog is done. The next run goes on where this one stopped.
fn run(state: &AppState, stopping: &AtomicBool) -> Result<bool, ContractError> {
    let (mut parts, mut removed) = (0, 0);
    let result = loop {
        // A protect rule with search conditions stops all removals.
        if stopping.load(Ordering::Acquire)
            || state.catalog.is_compacting()
            || state.catalog.pruning_stopped_by_rule()?
        {
            break Ok(false);
        }
        let started = Instant::now();
        let step = match state.catalog.rejoin_step(RejoinLimit::default()) {
            Ok(step) => step,
            Err(err) => break Err(err),
        };
        // Crawls and downloads get at least as much time to write as this takes.
        let step_time = started.elapsed();
        for id in &step.removed {
            state.media.evict(*id);
        }
        state.media_coordinator.purge_files(&step.removed);
        parts += step.joined_parts;
        removed += step.removed.len();
        if step.finished {
            break Ok(true);
        }
        std::thread::sleep(step_time);
    };
    if parts > 0 || removed > 0 {
        files_changed(state);
        state.events.publish(
            "catalog_updated",
            json!(state.catalog.current_publication_meta()?),
        );
        tracing::info!(
            parts,
            removed,
            "joined files that were split into their parts"
        );
    }
    result
}
