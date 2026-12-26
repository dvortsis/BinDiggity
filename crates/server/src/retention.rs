//! Removes old posts once a day from the newsgroups that the user set a limit for.

use crate::api::{ApiResult, AppState, files_changed, invalid, json_ok};
use crate::automation::now;
use crate::failure_text::is_catalog_busy;
use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use bindiggity_contracts::{ContractError, GroupId};
use bindiggity_engine::catalog::{
    CatalogReadRepository, GroupRetention, RetentionRule, RetentionStep, StepLimit,
};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::schedule::{HoldReason, ScheduleStore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CHECK_EVERY: Duration = Duration::from_secs(20);
const RETRY_AFTER_ERROR: i64 = 3_600;
/// How often open screens hear about a long cleanup.
const REPORT_EVERY: Duration = Duration::from_secs(10);

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/storage/retention", get(show).put(update))
        .route("/api/v1/storage/retention/plan", post(plan))
}

/// Why no newsgroup is cleaned up now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Hold {
    Compacting,
    ProtectRule,
    SwitchedOff,
    PauseAll,
    OptionalPaused,
    QuietHours,
}

fn hold(state: &AppState, now: i64) -> Result<Option<Hold>, ContractError> {
    if state.catalog.is_compacting() {
        return Ok(Some(Hold::Compacting));
    }
    if state.catalog.pruning_stopped_by_rule()? {
        return Ok(Some(Hold::ProtectRule));
    }
    let coordinator = Coordinator(&state.catalog);
    if !coordinator.is_switch_enabled("optional_automation")? {
        return Ok(Some(Hold::SwitchedOff));
    }
    if coordinator.is_paused_all()? {
        return Ok(Some(Hold::PauseAll));
    }
    Ok(ScheduleStore(&state.catalog)
        .load()?
        .optional_hold(now)
        .map(|reason| match reason {
            HoldReason::OptionalPaused => Hold::OptionalPaused,
            HoldReason::QuietHours => Hold::QuietHours,
        }))
}

fn view(state: &AppState) -> Result<Value, ContractError> {
    Ok(json!({
        "rules": state.catalog.retention_rules()?,
        "hold": hold(state, now())?,
    }))
}

async fn show(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(view(&s)?))
}

#[derive(Deserialize)]
struct PlanRequest {
    group_id: GroupId,
    keep_days: u32,
}

async fn plan(State(s): State<Arc<AppState>>, Json(req): Json<PlanRequest>) -> ApiResult {
    Ok(json_ok(json!(s.catalog.plan_retention(
        req.group_id,
        req.keep_days,
        now()
    )?)))
}

#[derive(Deserialize)]
struct UpdateRequest {
    group_id: GroupId,
    /// `null` turns the cleanup off.
    keep_days: Option<u32>,
    #[serde(default)]
    confirmed: bool,
}

async fn update(State(s): State<Arc<AppState>>, Json(req): Json<UpdateRequest>) -> ApiResult {
    if req.keep_days.is_some() && !req.confirmed {
        return Err(invalid("automatic cleanup requires confirmation").into());
    }
    s.catalog.set_retention(req.group_id, req.keep_days)?;
    Ok(json_ok(view(&s)?))
}

pub(crate) fn spawn(
    state: Arc<AppState>,
    stopping: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut cleaner = Cleaner::default();
        let mut next = Instant::now();
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if Instant::now() < next {
                continue;
            }
            let (state, stop) = (state.clone(), stopping.clone());
            let ran = tokio::task::spawn_blocking(move || {
                if let Err(err) = cleaner.run_due(&state, now, &stop) {
                    tracing::warn!(error = %err, "unable to remove old posts");
                }
                cleaner
            });
            cleaner = ran.await.unwrap_or_default();
            next = Instant::now() + CHECK_EVERY;
        }
    })
}

/// Runs the cleanups that are due.
#[derive(Default)]
pub struct Cleaner {
    retry_at: HashMap<GroupId, i64>,
}

impl Cleaner {
    pub fn run_due(
        &mut self,
        state: &AppState,
        clock: impl Fn() -> i64,
        stopping: &AtomicBool,
    ) -> Result<(), ContractError> {
        for group in state.catalog.retention_rules()? {
            let id = group.group_id;
            let waiting = self.retry_at.get(&id).is_some_and(|at| clock() < *at);
            if waiting || !group.rule.is_due(clock()) {
                continue;
            }
            self.retry_at.remove(&id);
            if let Err(err) = clean(state, &group, &clock, stopping) {
                if is_catalog_busy(&err) {
                    // Compacting began during a step. The newsgroup stays due.
                    return Ok(());
                }
                tracing::warn!(group = %group.group_name, error = %err, "unable to remove old posts");
                self.retry_at.insert(id, clock() + RETRY_AFTER_ERROR);
                state.catalog.record_retention_run(
                    id,
                    &RetentionRule {
                        last_error: Some(err.to_string()),
                        ..group.rule
                    },
                )?;
            }
        }
        Ok(())
    }
}

/// Cleans one newsgroup to the end. A pause, a stop or a changed rule ends it early; it then
/// stays due, and the next check goes on with what is left.
fn clean(
    state: &AppState,
    group: &GroupRetention,
    clock: &impl Fn() -> i64,
    stopping: &AtomicBool,
) -> Result<(), ContractError> {
    // One cutoff for the whole run.
    let started = clock();
    let (mut removed, mut kept) = (0_u64, 0_u64);
    let mut reported = Instant::now();
    let mut cursor = Some(Default::default());
    let publish = || -> Result<(), ContractError> {
        state.events.publish(
            "catalog_updated",
            json!(state.catalog.current_publication_meta()?),
        );
        Ok(())
    };
    while let Some(at) = cursor {
        if stopping.load(Ordering::Acquire) || hold(state, clock())?.is_some() {
            break;
        }
        let step_started = Instant::now();
        let RetentionStep::Removed {
            file_ids,
            kept_files,
            next,
            ..
        } = state
            .catalog
            .retention_step(group.group_id, at, started, StepLimit::default())?
        else {
            break;
        };
        // Crawls and downloads get at least as much time to write as this takes.
        let step_time = step_started.elapsed();
        for id in &file_ids {
            state.media.evict(*id);
        }
        state.media_coordinator.purge_files(&file_ids);
        removed += file_ids.len() as u64;
        kept += kept_files as u64;
        cursor = next;
        if !file_ids.is_empty() && reported.elapsed() >= REPORT_EVERY {
            publish()?;
            reported = Instant::now();
        }
        if cursor.is_some() {
            std::thread::sleep(step_time);
        }
    }
    if removed > 0 {
        files_changed(state);
        publish()?;
        tracing::info!(group = %group.group_name, removed, kept, "removed old posts");
    }
    if cursor.is_none() {
        state.catalog.record_retention_run(
            group.group_id,
            &RetentionRule {
                keep_days: group.rule.keep_days,
                last_run_utc: Some(clock()),
                last_removed_files: removed,
                last_kept_files: kept,
                last_error: None,
            },
        )?;
    }
    Ok(())
}
