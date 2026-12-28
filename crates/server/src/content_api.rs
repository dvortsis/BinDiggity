//! Looking into scrambled files to find out what they are: what the background does, its limits,
//! and checks of files that the user chose. The engine does the work, see
//! `bindiggity_engine::unscramble`.

use crate::api::{ApiResult, AppState, files_changed, json_ok};
use crate::work::{self, Kind};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::{ContractError, FileId};
use bindiggity_engine::catalog::CatalogReadRepository;
use bindiggity_engine::unscramble::CheckSettings;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Each file costs an article, so more than this is left to the background.
const MAX_FILES: usize = 10_000;
/// Less than this in a day would not get through one file.
const LEAST_DAILY_BYTES: u64 = 100_000_000;
/// How often open screens hear of files with a new type or name.
const REPORT_EVERY: Duration = Duration::from_secs(5);

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/content-checks", get(status))
        .route("/api/v1/content-checks/settings", put(save_settings))
        .route("/api/v1/content-checks/files", post(check_files))
        .route("/api/v1/files/{id}/content", get(facts))
}

async fn status(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!(s.content.status()?)))
}

async fn save_settings(
    State(s): State<Arc<AppState>>,
    Json(settings): Json<CheckSettings>,
) -> ApiResult {
    if settings
        .daily_bytes
        .is_some_and(|bytes| bytes < LEAST_DAILY_BYTES)
    {
        return Err(ContractError::InvalidQuery("the daily limit is too small".into()).into());
    }
    s.content.save_settings(&settings)?;
    Ok(json_ok(json!(s.content.status()?)))
}

async fn facts(State(s): State<Arc<AppState>>, Path(id): Path<i64>) -> ApiResult {
    Ok(json_ok(
        json!({ "content": s.catalog.content_facts(FileId(id))? }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Files {
    file_ids: Vec<FileId>,
}

/// Goes on when the page is left. A stop keeps what was found until then.
async fn check_files(State(s): State<Arc<AppState>>, Json(req): Json<Files>) -> ApiResult {
    let mut files = req.file_ids;
    files.sort_unstable_by(|a, b| b.cmp(a));
    files.dedup();
    if files.is_empty() || files.len() > MAX_FILES {
        let message = format!("choose between 1 and {MAX_FILES} files");
        return Err(ContractError::InvalidQuery(message).into());
    }
    let runtime = tokio::runtime::Handle::current();
    let check = move |s: &Arc<AppState>, work: &work::Work| {
        let total = files.len() as u64;
        work.report(s, 0, Some(total));
        let (summary, changes) = runtime.block_on(s.content.check_files(
            &files,
            || work.is_stopped(),
            |summary| work.report(s, summary.checked as u64, Some(total)),
        ))?;
        if changes.changed > 0 {
            report(s)?;
        }
        let mut result = json!(summary);
        result["stopped"] = json!(work.is_stopped() && (summary.checked as u64) < total);
        Ok(result)
    };
    work::run(&s, StatusCode::OK, Kind::IdentifyFiles, None, check).await
}

fn report(state: &AppState) -> Result<(), ContractError> {
    // Hide and block rules can name a type, a name or a set.
    files_changed(state);
    state.events.publish(
        "catalog_updated",
        json!(state.catalog.current_publication_meta()?),
    );
    Ok(())
}

/// Runs the checks in the background until `stopping` is set.
pub(crate) async fn run(state: Arc<AppState>, stopping: Arc<AtomicBool>) {
    let unreported = AtomicBool::new(false);
    let ended = AtomicBool::new(false);
    let checks = async {
        let note = |_: &_| unreported.store(true, Ordering::Release);
        state.content.clone().run(&stopping, note).await;
        ended.store(true, Ordering::Release);
    };
    let reports = async {
        while !ended.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if unreported.swap(false, Ordering::AcqRel) {
                if let Err(err) = report(&state) {
                    tracing::warn!(error = %err, "unable to tell that files have new names");
                }
                let until = tokio::time::Instant::now() + REPORT_EVERY;
                while !ended.load(Ordering::Acquire) && tokio::time::Instant::now() < until {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    };
    tokio::join!(checks, reports);
}
