//! What takes how much space. Folders with many files and a large catalog take minutes to
//! measure on a slow drive, so the page gets what is known at once and the rest when it is there.

use crate::api::{ApiError, ApiResult, AppState, json_ok, root};
use axum::extract::{Query, State};
use bindiggity_engine::storage::lifecycle::{self, StorageContents};
use serde::Deserialize;
use serde_json::json;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;

/// How long a request waits for the figures that take longer.
const ANSWER_WITHIN: Duration = Duration::from_millis(800);

#[derive(Default)]
struct Measured {
    last: Option<StorageContents>,
    /// Closes when the measurement that goes on now has ended.
    running: Option<watch::Receiver<()>>,
}

#[derive(Default)]
pub(crate) struct StorageSizes(Mutex<Measured>);

impl StorageSizes {
    fn measured(&self) -> MutexGuard<'_, Measured> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Measures on a thread of its own, unless that goes on already.
fn measure(s: &Arc<AppState>) -> Result<watch::Receiver<()>, ApiError> {
    let root = root(s)?;
    let mut measured = s.storage_sizes.measured();
    if let Some(running) = &measured.running {
        return Ok(running.clone());
    }
    /// Also after a panic, so that the page does not wait for ever.
    struct End(Arc<AppState>, #[allow(dead_code)] watch::Sender<()>);
    impl Drop for End {
        fn drop(&mut self) {
            self.0.storage_sizes.measured().running = None;
        }
    }
    let (sender, running) = watch::channel(());
    measured.running = Some(running.clone());
    let end = End(s.clone(), sender);
    std::thread::spawn(move || {
        let s = &end.0;
        match lifecycle::collect_storage_contents(&root, &s.catalog) {
            Ok(contents) => s.storage_sizes.measured().last = Some(contents),
            Err(err) => tracing::warn!(error = %err, "unable to measure the used space"),
        }
    });
    Ok(running)
}

#[derive(Deserialize)]
pub(crate) struct Ask {
    /// Waits for the measurement that goes on, and does not begin another.
    #[serde(default)]
    follow: bool,
}

pub(crate) async fn diagnostics(
    State(s): State<Arc<AppState>>,
    Query(ask): Query<Ask>,
) -> ApiResult {
    let running = if ask.follow {
        s.storage_sizes.measured().running.clone()
    } else {
        Some(measure(&s)?)
    };
    if let Some(mut running) = running {
        // An error says that it has ended.
        let _ = tokio::time::timeout(ANSWER_WITHIN, running.changed()).await;
    }
    let cache = s.media_coordinator.cache_stats();
    let quick = lifecycle::collect_storage_diagnostics(
        root(&s)?.as_ref(),
        &s.catalog,
        cache.payload_bytes + cache.thumbnail_bytes,
    )?;
    let mut answer = json!(quick);
    let measured = s.storage_sizes.measured();
    if let (Some(answer), serde_json::Value::Object(contents)) =
        (answer.as_object_mut(), json!(measured.last))
    {
        answer.extend(contents);
    }
    answer["measuring"] = measured.running.is_some().into();
    Ok(json_ok(answer))
}
