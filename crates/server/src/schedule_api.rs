//! Quiet hours, pauses, scan cadence and connection use (`AID-013` to `AID-015`, `AID-018`), and
//! the settings, the crawl order and the start and stop of each newsgroup.

use crate::api::{ApiResult, AppState, json_ok, off_the_runtime};
use crate::automation::now as utc_now;
use crate::scheduler::{
    cancel_automatic_scans, current_scan_hold, give_back_places, older_hold, pause_scans,
    resume_jobs,
};
use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::{ContractError, GroupId, ProviderEndpointId};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::group_crawl::{GroupCrawls, GroupRefresh};
use bindiggity_engine::jobs::schedule::{
    Pause, QuietHours, ScanTarget, ScheduleStore, WorkSchedule,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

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
        .route("/api/v1/automation/crawl-order", put(update_crawl_order))
        .route(
            "/api/v1/automation/groups-at-once",
            put(update_groups_at_once),
        )
        .route("/api/v1/automation/groups/{id}", put(update_group))
        .route("/api/v1/automation/groups/{id}/start", post(start_group))
}

fn view(s: &AppState, schedule: &WorkSchedule) -> Result<Value, ContractError> {
    let store = ScheduleStore(&s.catalog);
    let cadence = store.load_cadence()?;
    let read_back = store.load_read_back()?;
    let keep_days = s.catalog.keep_days()?;
    let crawls = store.load_group_crawls()?;
    let auto_default = Coordinator(&s.catalog).is_switch_enabled("auto_crawl")?;
    let reading: HashSet<_> = store
        .open_scans()?
        .into_iter()
        .filter(|scan| (scan.older || scan.history) && !scan.paused)
        .filter_map(|scan| {
            Some(ScanTarget {
                group_id: scan.group_id?,
                endpoint_id: scan.endpoint_id?,
            })
        })
        .collect();
    let mut groups = store.followed_groups()?;
    groups.sort_by_key(|group| crawls.rank(group.group_id));
    let epochs = groups.iter().flat_map(|group| &group.sources);
    let oldest = s
        .catalog
        .oldest_posts(epochs.filter_map(|source| source.1))?;
    let groups: Vec<_> = groups
        .into_iter()
        .map(|group| {
            let id = group.group_id;
            let sources: Vec<_> = group
                .sources
                .iter()
                .map(|&(endpoint_id, epoch)| {
                    let target = ScanTarget {
                        group_id: id,
                        endpoint_id,
                    };
                    json!({
                        "endpoint_id": endpoint_id,
                        "epoch_id": epoch,
                        "cadence": cadence.get(&target),
                        "read_back": epoch.and_then(|epoch| read_back.get(&epoch)),
                        "reading_older": reading.contains(&target),
                        "oldest_post_utc": epoch.and_then(|epoch| oldest.get(&epoch)),
                        "used": crawls.uses(id, endpoint_id),
                    })
                })
                .collect();
            json!({
                "group_id": id,
                "group_name": group.group_name,
                "settings": crawls.settings.get(&id).cloned().unwrap_or_default(),
                "effective": crawls.refresh(id, schedule, auto_default),
                "started": crawls.started.contains_key(&id),
                "sources": sources,
                "keep_days": keep_days.get(&id),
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
        "auto_refresh": auto_default,
        "crawl_order": crawls.order,
        "scan_hold": current_scan_hold(s)?,
        "older_hold": older_hold(s, schedule)?,
        "groups": groups,
        "connections": connections,
        "prefetch": s.media_coordinator.prefetch_status(),
        "now_utc": utc_now(),
    }))
}

async fn schedule(State(s): State<Arc<AppState>>) -> ApiResult {
    off_the_runtime(move || {
        let schedule = ScheduleStore(&s.catalog).load()?;
        Ok(json_ok(view(&s, &schedule)?))
    })
    .await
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
    announce(s);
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
    off_the_runtime(move || {
        change(&s, |schedule| {
            schedule.quiet_hours = req.quiet_hours;
            schedule.fixed_connections = req.fixed_connections;
            Ok(())
        })
    })
    .await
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
    off_the_runtime(move || {
        let crawls = ScheduleStore(&s.catalog).load_group_crawls()?;
        let mut before = WorkSchedule::default();
        change(&s, |schedule| {
            before = schedule.clone();
            schedule.headers_per_refresh = req.headers_per_refresh;
            schedule.read_older = req.read_older;
            Ok(())
        })?;
        let now = ScheduleStore(&s.catalog).load()?;
        end_outdated_scans(&s, (&before, &crawls), (&now, &crawls))?;
        Ok(json_ok(view(&s, &now)?))
    })
    .await
}

/// Ends scans for older posts that read more than the new settings allow, and all from a provider
/// that is no longer used. What they have read is kept, and the next refresh goes on with the new
/// settings.
fn end_outdated_scans(
    s: &AppState,
    before: (&WorkSchedule, &GroupCrawls),
    now: (&WorkSchedule, &GroupCrawls),
) -> Result<(), ContractError> {
    cancel_automatic_scans(s, |scan| {
        let Some(id) = scan.group_id else {
            return false;
        };
        let old = before.1.refresh(id, before.0, true);
        let new = now.1.refresh(id, now.0, true);
        let unused = scan.endpoint_id.is_some_and(|p| !now.1.uses(id, p));
        unused || scan.older && (!new.read_older || new.size() < old.size())
    })
}

/// Changes what was chosen for single newsgroups.
fn change_groups(
    s: &AppState,
    edit: impl FnOnce(&mut GroupCrawls) -> Result<(), ContractError>,
) -> ApiResult {
    let schedule = {
        let _changing = s.schedule_changes.lock().expect("schedule lock");
        let store = ScheduleStore(&s.catalog);
        let schedule = store.load()?;
        let before = store.load_group_crawls()?;
        let mut crawls = before.clone();
        edit(&mut crawls)?;
        store.save_group_crawls(&crawls)?;
        end_outdated_scans(s, (&schedule, &before), (&schedule, &crawls))?;
        schedule
    };
    announce(s);
    Ok(json_ok(view(s, &schedule)?))
}

fn announce(s: &AppState) {
    s.events.publish("automation_updated", json!({}));
    s.scan_now.store(true, Ordering::Release);
    s.jobs_runner.notify();
}

fn group_id(text: &str) -> Result<GroupId, ContractError> {
    text.parse()
        .ok()
        .and_then(GroupId::new)
        .ok_or_else(|| ContractError::InvalidQuery("invalid newsgroup ID".into()))
}

async fn update_group(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(own): Json<GroupRefresh>,
) -> ApiResult {
    off_the_runtime(move || {
        let id = group_id(&id)?;
        change_groups(&s, |crawls| {
            if own == GroupRefresh::default() {
                crawls.settings.remove(&id);
            } else {
                crawls.settings.insert(id, own);
            }
            Ok(())
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupsAtOnceRequest {
    count: usize,
}

/// How many newsgroups are crawled side by side. With fewer than before, the last ones go back to
/// the queue at once.
async fn update_groups_at_once(
    State(s): State<Arc<AppState>>,
    Json(req): Json<GroupsAtOnceRequest>,
) -> ApiResult {
    off_the_runtime(move || {
        let reply = change(&s, |schedule| {
            schedule.groups_at_once = req.count;
            Ok(())
        })?;
        let crawls = ScheduleStore(&s.catalog).load_group_crawls()?;
        give_back_places(&s, &crawls, req.count)?;
        s.jobs_runner.notify();
        Ok(reply)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrawlOrderRequest {
    /// From first to last. Empty to let the newsgroups take turns.
    group_ids: Vec<GroupId>,
}

async fn update_crawl_order(
    State(s): State<Arc<AppState>>,
    Json(req): Json<CrawlOrderRequest>,
) -> ApiResult {
    off_the_runtime(move || {
        let mut seen = HashSet::new();
        if !req.group_ids.iter().all(|id| seen.insert(*id)) {
            return Err(ContractError::InvalidQuery(
                "a newsgroup is in the crawl order twice".into(),
            )
            .into());
        }
        change_groups(&s, |crawls| {
            crawls.order = req.group_ids;
            Ok(())
        })
    })
    .await
}

/// Crawls a newsgroup now, at every provider that has it, and until it is covered. Also ends a
/// stop, and goes on with every paused crawl of the newsgroup.
async fn start_group(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    off_the_runtime(move || {
    let id = group_id(&id)?;
    let store = ScheduleStore(&s.catalog);
    let group = store
        .followed_groups()?
        .into_iter()
        .find(|group| group.group_id == id)
        .ok_or_else(|| ContractError::InvalidQuery("follow this newsgroup to crawl it".into()))?;
    let usable: BTreeSet<_> = s
        .media_coordinator
        .background_pools()
        .iter()
        .map(|pool| pool.endpoint_id())
        .collect();
    let carriers: BTreeSet<_> = group
        .sources
        .iter()
        .map(|&(endpoint, _)| endpoint)
        .filter(|endpoint| usable.contains(endpoint))
        .collect();
    if carriers.is_empty() {
        return Err(ContractError::InvalidQuery(
            "no provider that is in use carries this newsgroup".into(),
        )
        .into());
    }
    let schedule = {
        let _changing = s.schedule_changes.lock().expect("schedule lock");
        let mut crawls = store.load_group_crawls()?;
        let providers: BTreeSet<_> = carriers
            .into_iter()
            .filter(|&endpoint| crawls.uses(id, endpoint))
            .collect();
        if providers.is_empty() {
            return Err(ContractError::InvalidQuery(
                "none of the accounts chosen for this newsgroup is in use; choose another in its settings".into(),
            )
            .into());
        }
        let mut schedule = store.load()?;
        schedule.groups.remove(&id);
        store.save(&schedule)?;
        crawls.start(id, providers);
        store.save_group_crawls(&crawls)?;
        let paused: Vec<_> = store
            .open_scans()?
            .into_iter()
            .filter(|scan| scan.paused && scan.group_id == Some(id))
            .map(|scan| scan.job_id)
            .collect();
        resume_jobs(&s, &paused)?;
        schedule
    };
    announce(&s);
    Ok(json_ok(view(&s, &schedule)?))
    })
    .await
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
    off_the_runtime(move || {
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
                    let store = ScheduleStore(&s.catalog);
                    let mut crawls = store.load_group_crawls()?;
                    if crawls.started.remove(&id).is_some() {
                        store.save_group_crawls(&crawls)?;
                    }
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
    })
    .await
}

async fn resume(State(s): State<Arc<AppState>>, Json(scope): Json<Scope>) -> ApiResult {
    off_the_runtime(move || {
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
    })
    .await
}
