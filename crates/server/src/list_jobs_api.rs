//! The jobs that make long lists: which there are, their order, and what happens to one when the
//! next is asked for. The engine runs them, see `bindiggity_engine::catalog::list_jobs`.

use crate::api::{ApiError, ApiResult, AppState, json_ok};
use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::*;
use bindiggity_engine::catalog::{
    Asker, FileBrowseRequest,
    facets::FacetQueryRequest,
    grouped_list::GroupedOptions,
    list_jobs::{Listing, Switch, Whole},
    threaded::{ThreadGroupKey, ThreadNodesRequest},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Open pages hear of progress this often.
const REPORT_EVERY: Duration = Duration::from_secs(1);

/// A request for a list that may go on as a job when its page is left.
#[derive(Deserialize)]
pub(crate) struct Opens<T> {
    /// Whether the user has just opened the list, or their page only asks again for one that it
    /// shows. Without this field the list is dropped when nobody waits for it.
    #[serde(default)]
    pub opens: Option<bool>,
    /// Opt-in collapsing of multi-volume archive parts in the returned file rows.
    #[serde(default)]
    pub collapse_archives: bool,
    #[serde(flatten)]
    pub request: T,
}

/// What limits a list.
struct Limits<'a> {
    scope: &'a QueryScope,
    content_type: Option<ContentType>,
    phrase: Option<&'a str>,
    within: Value,
    /// Every other filter.
    filters: Value,
    max_crosspost_groups: Option<u32>,
}

/// `shape` is how the list is arranged, which is `levels`, `sort` or both.
fn listing(
    view: &str,
    mut limits: Limits<'_>,
    shape: Value,
    mut request: Value,
    opens: bool,
) -> Listing {
    if let Some(limit) = limits.max_crosspost_groups {
        limits.filters.as_array_mut().unwrap().push(json!(limit));
        request["max_crosspost_groups"] = json!(limit);
    }
    let phrase = limits.phrase.map(str::trim).filter(|p| !p.is_empty());
    let empty = |value: &Value| match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(values) => values.is_empty(),
        _ => false,
    };
    let filtered = (limits.filters.as_array().into_iter().flatten()).any(|f| !empty(f));
    let within = !empty(&limits.within);
    let lane = json!([
        view,
        limits.scope,
        limits.content_type,
        limits.within,
        shape
    ])
    .to_string();
    let mut about = json!({
        "view": view, "scope": limits.scope, "content_type": limits.content_type,
        "phrase": phrase, "filtered": filtered, "within": limits.within,
    });
    if let (Value::Object(about), Value::Object(shape)) = (&mut about, shape) {
        about.extend(shape);
    }
    let tree = json!([lane, phrase, limits.filters]).to_string();
    Listing {
        about,
        request,
        identity: tree.clone(),
        tree,
        above: Vec::new(),
        lane,
        page: json!([limits.scope, limits.content_type]).to_string(),
        opens,
        counts: view == "counts",
        pinned: false,
        whole: (!filtered && !within && phrase.is_none()).then(|| Whole {
            scope: limits.scope.clone(),
            content_type: limits.content_type,
            newsgroup: None,
        }),
    }
}

fn of_query<'a>(request: &FileBrowseRequest<'a>, within: Value) -> Limits<'a> {
    let ast = request.ast;
    Limits {
        scope: &ast.scope,
        content_type: Some(ast.content_type),
        max_crosspost_groups: request.max_crosspost_groups,
        phrase: request.search_phrase,
        within,
        filters: json!([
            ast.member_selector,
            request.branch,
            ast.set_gate,
            ast.hide_known_incomplete
        ]),
    }
}

pub(crate) fn sets(request: &FileBrowseRequest<'_>, opens: bool) -> Listing {
    let shape = json!({ "sort": request.ast.sort_keys });
    let again = json!({
        "ast": request.ast, "search_phrase": request.search_phrase, "branch": request.branch,
    });
    listing("sets", of_query(request, json!([])), shape, again, opens)
}

pub(crate) fn grouped(
    request: &FileBrowseRequest<'_>,
    options: &GroupedOptions,
    opens: bool,
) -> Listing {
    let view = if options.levels.is_empty() {
        "sorted"
    } else {
        "grouped"
    };
    let shape = json!({ "levels": options.levels, "sort": request.ast.sort_keys });
    let again = json!({
        "ast": request.ast, "search_phrase": request.search_phrase, "branch": request.branch,
        "levels": options.levels, "within": options.within,
    });
    let mut limits = of_query(request, json!(options.within));
    limits.max_crosspost_groups = options
        .max_crosspost_groups
        .or(request.max_crosspost_groups);
    listing(view, limits, shape, again, opens)
}

pub(crate) fn threaded(request: &ThreadNodesRequest, opens: bool) -> Listing {
    let limits = Limits {
        scope: &request.scope,
        content_type: request.content_type,
        max_crosspost_groups: request.max_crosspost_groups,
        phrase: request.search_phrase.as_deref(),
        within: json!(request.within),
        filters: json!([request.member_selector, request.hide_known_incomplete]),
    };
    // One level is made at a time, and the ones inside it when somebody opens a branch.
    let shape = json!({ "levels": request.levels });
    let mut made = listing("threaded", limits, shape, json!(request), opens);
    let Some((last, before)) = request.path.split_last() else {
        return made;
    };
    made.about["path"] = json!(request.path);
    if request.path.len() == request.levels.len() {
        made.about["sort"] = json!(request.leaf_sort_keys);
    }
    let inside = |depth: usize| match depth {
        0 => made.tree.clone(),
        _ => json!([made.tree, request.path[..depth]]).to_string(),
    };
    made.above = (0..request.path.len()).map(inside).collect();
    made.identity = inside(request.path.len());
    made.pinned = true;
    // The catalog knows how many files a newsgroup has, but not how many there are in it from
    // one sender, for example.
    let newsgroup = (before.is_empty() && last.key == ThreadGroupKey::GroupName)
        .then(|| last.value.clone())
        .flatten();
    made.whole = made.whole.filter(|_| newsgroup.is_some());
    if let Some(whole) = &mut made.whole {
        whole.newsgroup = newsgroup;
    }
    made
}

pub(crate) fn counts(request: &FacetQueryRequest, opens: bool) -> Listing {
    let limits = Limits {
        scope: &request.scope,
        content_type: request.content_type,
        max_crosspost_groups: request.max_crosspost_groups,
        phrase: request.search_phrase.as_deref(),
        within: json!(request.within),
        filters: json!([request.member_selector, request.hide_known_incomplete]),
    };
    let shape = json!({
        "dimensions": request.dimensions, "sort_by": request.sort_by, "ascending": request.ascending,
    });
    listing("counts", limits, shape, json!(request), opens)
}

/// Reads a list as a job. While the list is not complete, the answer names the job.
pub(crate) fn with_job(
    listing: Option<Listing>,
    read: impl FnOnce() -> Result<Value, ContractError>,
) -> Result<Value, ContractError> {
    let Some(listing) = listing else {
        return read();
    };
    let asker = Asker::current().unwrap_or_default().asking_for(listing);
    let mut body = Asker::during(Some(asker.clone()), read)?;
    if body["pending"] == true
        && let Some(id) = asker.job()
    {
        body["job_id"] = json!(id.to_string());
    }
    Ok(body)
}

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/list-jobs", get(list))
        .route("/api/v1/list-jobs/setting", put(set_switch))
        .route("/api/v1/list-jobs/clear", post(clear_all))
        .route("/api/v1/list-jobs/cancel-branch", post(cancel_branch))
        .route("/api/v1/list-jobs/{id}", get(show).delete(clear))
        .route("/api/v1/list-jobs/{id}/run-now", post(run_now))
        .route("/api/v1/list-jobs/{id}/cancel", post(cancel))
}

const UNKNOWN: ApiError = ApiError::Missing("this job is no longer known");

fn state_of(s: &AppState) -> Value {
    json!({
        "jobs": s.catalog.list_jobs(), "when_another_starts": s.catalog.list_job_switch(),
    })
}

/// Answers with the jobs as they are now, and tells the other pages.
fn changed(s: &AppState) -> ApiResult {
    let now = state_of(s);
    s.events.publish("list_jobs_updated", now.clone());
    Ok(json_ok(now))
}

fn number(id: &str) -> Result<u64, ApiError> {
    id.parse().map_err(|_| UNKNOWN)
}

async fn list(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(state_of(&s)))
}

/// What the page needs to open the list again.
async fn show(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let request = s.catalog.list_job_request(number(&id)?).ok_or(UNKNOWN)?;
    Ok(json_ok(json!({ "request": request })))
}

async fn run_now(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    if !s.catalog.run_list_job_now(number(&id)?) {
        return Err(UNKNOWN);
    }
    changed(&s)
}

async fn cancel(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    if !s.catalog.cancel_list_job(number(&id)?) {
        return Err(UNKNOWN);
    }
    changed(&s)
}

async fn cancel_branch(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ThreadNodesRequest>,
) -> ApiResult {
    let listing = threaded(&req, false);
    s.catalog.cancel_list_jobs_for_branch(&listing.identity);
    changed(&s)
}

async fn clear(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    s.catalog.clear_list_jobs(Some(number(&id)?));
    changed(&s)
}

async fn clear_all(State(s): State<Arc<AppState>>) -> ApiResult {
    s.catalog.clear_list_jobs(None);
    changed(&s)
}

#[derive(Deserialize, Serialize)]
struct Setting {
    when_another_starts: Switch,
}

async fn set_switch(State(s): State<Arc<AppState>>, Json(setting): Json<Setting>) -> ApiResult {
    s.catalog.set_list_job_switch(setting.when_another_starts)?;
    changed(&s)
}

/// Tells the open pages how the jobs are doing, as long as something about them changes.
pub(crate) async fn report(s: Arc<AppState>, stopping: Arc<AtomicBool>) {
    let mut last = s.catalog.list_jobs();
    while !stopping.load(Ordering::Acquire) {
        tokio::time::sleep(REPORT_EVERY).await;
        let now = s.catalog.list_jobs();
        if now != last {
            s.events.publish("list_jobs_updated", state_of(&s));
            last = now;
        }
    }
}
