//! Quiet hours, pauses, scan cadence and connection use (`AID-013` to `AID-015`, `AID-018`).

use crate::api::{ApiResult, AppState, json_ok};
use crate::automation::now as utc_now;
use crate::scheduler::{
    cancel_older_scans, current_scan_hold, older_hold, pause_scans, resume_jobs,
};
use axum::extract::State;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::{ContractError, GroupId, ProviderEndpointId};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::schedule::{Pause, QuietHours, ScheduleStore, WorkSchedule};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

const MAX_PAUSE_MINUTES: i64 = 30 * 24 * 60;

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/v1/automation/schedule",
            get(schedule).put(update_schedule),
        )
        .route("/api/v1/automation/refresh", put(update_refresh))
        .route("/api/v1/automation/pause", post(pause))
        .route("/api/v1/automation/resume", post(resume))
}

fn view(s: &AppState, schedule: &WorkSchedule) -> Result<Value, ContractError> {
    let store = ScheduleStore(&s.catalog);
    let cadence = store.load_cadence()?;
    let read_back = store.load_read_back()?;
    let keep_days = s.catalog.keep_days()?;
    let reading: Vec<_> = store
        .open_scans()?
        .into_iter()
        .filter(|scan| (scan.older || scan.history) && !scan.paused)
        .filter_map(|scan| scan.group_id)
        .collect();
    let groups: Vec<_> = store
        .followed_groups()?
        .into_iter()
        .map(|group| {
            json!({
                "group_id": group.group_id,
                "group_name": group.group_name,
                "cadence": cadence.get(&group.group_id),
                "read_back": read_back.get(&group.group_id),
                "reading_older": reading.contains(&group.group_id),
                "keep_days": keep_days.get(&group.group_id),
            })
        })
        .collect();
    let connections: Vec<_> = s
        .media_coordinator
        .pools()
        .iter()
        .map(|pool| json!({ "endpoint_id": pool.endpoint_id(), "load": pool.load() }))
        .collect();
    Ok(json!({
        "schedule": schedule,
        "scan_hold": current_scan_hold(s)?,
        "older_hold": older_hold(s, schedule)?,
        "groups": groups,
        "connections": connections,
        "prefetch": s.media_coordinator.prefetch_status(),
        "now_utc": utc_now(),
    }))
}

async fn schedule(State(s): State<Arc<AppState>>) -> ApiResult {
    let schedule = ScheduleStore(&s.catalog).load()?;
    Ok(json_ok(view(&s, &schedule)?))
}

fn change(
    s: &AppState,
    edit: impl FnOnce(&mut WorkSchedule) -> Result<(), ContractError>,
) -> ApiResult {
    let schedule = {
        let _changing = s.schedule_changes.lock().expect("schedule lock");
        let store = ScheduleStore(&s.catalog);
        let mut schedule = store.load()?;
        edit(&mut schedule)?;
        store.save(&schedule)?;
        schedule
    };
    s.events.publish("automation_updated", json!({}));
    s.jobs_runner.notify();
    Ok(json_ok(view(s, &schedule)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleRequest {
    quiet_hours: QuietHours,
    fixed_connections: bool,
}

async fn update_schedule(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ScheduleRequest>,
) -> ApiResult {
    change(&s, |schedule| {
        schedule.quiet_hours = req.quiet_hours;
        schedule.fixed_connections = req.fixed_connections;
        Ok(())
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshRequest {
    /// `null` means no limit, so leaving it out is an error.
    #[serde(deserialize_with = "Option::deserialize")]
    headers_per_refresh: Option<u64>,
    read_older: bool,
}

async fn update_refresh(
    State(s): State<Arc<AppState>>,
    Json(req): Json<RefreshRequest>,
) -> ApiResult {
    let mut smaller = false;
    change(&s, |schedule| {
        let size = schedule.refresh_size();
        schedule.headers_per_refresh = req.headers_per_refresh;
        schedule.read_older = req.read_older;
        smaller = schedule.refresh_size() < size;
        Ok(())
    })?;
    if smaller || !req.read_older {
        // What it has read is kept, and the next refresh goes on with the new settings.
        cancel_older_scans(&s)?;
    }
    Ok(json_ok(view(&s, &ScheduleStore(&s.catalog).load()?)?))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
enum Scope {
    All,
    Optional,
    Group { id: GroupId },
    Provider { id: ProviderEndpointId },
}

#[derive(Deserialize)]
struct PauseRequest {
    #[serde(flatten)]
    scope: Scope,
    /// Until resumed by hand when absent.
    minutes: Option<i64>,
}

async fn pause(State(s): State<Arc<AppState>>, Json(req): Json<PauseRequest>) -> ApiResult {
    if req
        .minutes
        .is_some_and(|m| !(1..=MAX_PAUSE_MINUTES).contains(&m))
    {
        return Err(ContractError::InvalidQuery("invalid pause length".into()).into());
    }
    let until_utc = req.minutes.map(|minutes| utc_now() + minutes * 60);
    change(&s, |schedule| {
        match req.scope {
            Scope::All => {
                let _claims = s.jobs_runner.lock_claims();
                Coordinator(&s.catalog).set_switch("pause_all", true, None)?;
                schedule.pause_all_until_utc = until_utc;
            }
            Scope::Optional => {
                schedule.optional = Some(Pause {
                    until_utc,
                    job_ids: Vec::new(),
                });
            }
            Scope::Group { id } => {
                let pause = schedule.groups.entry(id).or_default();
                pause.until_utc = until_utc;
                pause
                    .job_ids
                    .extend(pause_scans(&s, |scan| scan.group_id == Some(id))?);
            }
            Scope::Provider { id } => {
                let pause = schedule.providers.entry(id).or_default();
                pause.until_utc = until_utc;
                pause
                    .job_ids
                    .extend(pause_scans(&s, |scan| scan.endpoint_id == Some(id))?);
            }
        }
        Ok(())
    })
}

async fn resume(State(s): State<Arc<AppState>>, Json(scope): Json<Scope>) -> ApiResult {
    change(&s, |schedule| {
        let ended = match scope {
            Scope::All => {
                let _claims = s.jobs_runner.lock_claims();
                Coordinator(&s.catalog).set_switch("pause_all", false, None)?;
                schedule.pause_all_until_utc = None;
                None
            }
            Scope::Optional => schedule.optional.take(),
            Scope::Group { id } => schedule.groups.remove(&id),
            Scope::Provider { id } => schedule.providers.remove(&id),
        };
        resume_jobs(&s, &ended.unwrap_or_default().job_ids)
    })
}
