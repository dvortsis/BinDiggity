//! Watches, duplicate evidence, download history, destination presets, media facts and exports
//! (CFW-010, CFW-013, CFW-014, CFW-017).

use crate::api::{
    ApiError, ApiResult, AppState, decimal_id, enqueue_downloads, file_id, invalid, json_ok,
    json_with_status, media_error, publish_offline_downloads, require_retrieval, root,
};
use crate::automation::now;
use crate::work::{self, Kind, Soon, Work};
use crate::worker::DownloadRequest;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bindiggity_contracts::{FileId, JobId};
use bindiggity_engine::duplicates::{DownloadHistory, Duplicates};
use bindiggity_engine::jobs::JobStore;
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::media::facts::media_facts;
use bindiggity_engine::presets::{PlanState, PlannedDownload, PresetInput, Presets};
use bindiggity_engine::watches::{WatchInput, Watches};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/watches", get(watches).post(create_watch))
        .route(
            "/api/v1/watches/{id}",
            put(update_watch).delete(delete_watch),
        )
        .route("/api/v1/watches/{id}/enabled", post(enable_watch))
        .route("/api/v1/review-items", get(review_items))
        .route("/api/v1/review-items/reviewed", post(mark_reviewed))
        .route("/api/v1/files/status", post(file_statuses))
        .route("/api/v1/files/export", post(export_files))
        .route("/api/v1/files/{id}/duplicates", get(duplicates))
        .route(
            "/api/v1/files/{id}/media-facts",
            get(read_media_facts).post(probe_media_facts),
        )
        .route(
            "/api/v1/download-history",
            get(history).put(set_history).delete(clear_history),
        )
        .route(
            "/api/v1/destination-presets",
            get(presets).post(create_preset),
        )
        .route(
            "/api/v1/destination-presets/{id}",
            put(update_preset).delete(delete_preset),
        )
        .route("/api/v1/destination-presets/preview", post(preview_preset))
        .route("/api/v1/downloads/preset", post(download_with_preset))
        .route("/api/v1/jobs/{id}/priority", post(set_job_priority))
}

async fn watches(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!({"watches":Watches(&s.catalog).list()?})))
}

fn watch_response(s: &AppState, id: i64, status: StatusCode) -> ApiResult {
    let watch = Watches(&s.catalog)
        .get(id)?
        .ok_or(ApiError::Missing("unknown watch"))?;
    Ok(json_with_status(status, json!({"watch":watch})))
}

async fn create_watch(State(s): State<Arc<AppState>>, Json(input): Json<WatchInput>) -> ApiResult {
    let id = Watches(&s.catalog).save(None, &input)?;
    watch_response(&s, id, StatusCode::CREATED)
}

async fn update_watch(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(input): Json<WatchInput>,
) -> ApiResult {
    let id = Watches(&s.catalog).save(Some(decimal_id(&id)?), &input)?;
    watch_response(&s, id, StatusCode::OK)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enabled {
    enabled: bool,
}

async fn enable_watch(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<Enabled>,
) -> ApiResult {
    let id = decimal_id(&id)?;
    Watches(&s.catalog).set_enabled(id, req.enabled)?;
    watch_response(&s, id, StatusCode::OK)
}

async fn delete_watch(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    if !Watches(&s.catalog).delete(decimal_id(&id)?)? {
        return Err(ApiError::Missing("unknown watch"));
    }
    Ok(json_ok(json!({"deleted":true})))
}

#[derive(Deserialize)]
struct InboxQuery {
    watch_id: Option<i64>,
    #[serde(default)]
    include_reviewed: bool,
    before: Option<i64>,
    limit: Option<usize>,
}

async fn review_items(State(s): State<Arc<AppState>>, Query(req): Query<InboxQuery>) -> ApiResult {
    let limit = req.limit.unwrap_or(50).clamp(1, 200);
    let page = Watches(&s.catalog).inbox(req.watch_id, req.include_reviewed, req.before, limit)?;
    Ok(json_ok(json!(page)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedRequest {
    watch_id: Option<i64>,
    /// `None` marks everything, or everything in `watch_id`.
    item_ids: Option<Vec<i64>>,
}

async fn mark_reviewed(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ReviewedRequest>,
) -> ApiResult {
    let reviewed = match &req.item_ids {
        Some(ids) if ids.is_empty() => 0,
        ids => Watches(&s.catalog).mark_reviewed(req.watch_id, ids.as_deref().unwrap_or(&[]))?,
    };
    Ok(json_ok(json!({"reviewed":reviewed})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileList {
    file_ids: Vec<FileId>,
}

async fn file_statuses(State(s): State<Arc<AppState>>, Json(req): Json<FileList>) -> ApiResult {
    let root = s.media_coordinator.storage_root();
    let statuses = Duplicates {
        catalog: &s.catalog,
        root: root.as_deref().map(|r| r.path()),
    }
    .statuses(&req.file_ids)?;
    Ok(json_ok(json!({"files":statuses})))
}

async fn duplicates(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let root = s.media_coordinator.storage_root();
    let report = Duplicates {
        catalog: &s.catalog,
        root: root.as_deref().map(|r| r.path()),
    }
    .report(file_id(&id)?)?;
    Ok(json_ok(json!(report)))
}

async fn read_media_facts(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    s.catalog.visible_file(id)?;
    Ok(json_ok(json!({"facts":media_facts(&s.catalog, id)?})))
}

/// Reads the header of one file because the user asked. Uses the downloaded copy when there is
/// one, and the preview limits otherwise.
async fn probe_media_facts(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    s.media_coordinator.note_local_media_facts(id)?;
    if media_facts(&s.catalog, id)?.is_none()
        && let Err(err) = s.media_coordinator.get_or_retrieve(id).await
    {
        return Ok(media_error(err, false));
    }
    s.media_coordinator.settle_notes().await;
    Ok(json_ok(json!({"facts":media_facts(&s.catalog, id)?})))
}

async fn history(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!(DownloadHistory(&s.catalog).summary()?)))
}

async fn set_history(State(s): State<Arc<AppState>>, Json(req): Json<Enabled>) -> ApiResult {
    DownloadHistory(&s.catalog).set_enabled(req.enabled, now())?;
    history(State(s)).await
}

async fn clear_history(State(s): State<Arc<AppState>>) -> ApiResult {
    DownloadHistory(&s.catalog).clear(now())?;
    history(State(s)).await
}

async fn presets(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!({
        "presets": Presets(&s.catalog).list()?,
        "tokens": bindiggity_engine::presets::TOKENS,
    })))
}

async fn create_preset(
    State(s): State<Arc<AppState>>,
    Json(input): Json<PresetInput>,
) -> ApiResult {
    let id = Presets(&s.catalog).save(None, &input)?;
    Ok(json_with_status(
        StatusCode::CREATED,
        json!({"preset":Presets(&s.catalog).get(id)?}),
    ))
}

async fn update_preset(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(input): Json<PresetInput>,
) -> ApiResult {
    let id = Presets(&s.catalog).save(Some(decimal_id(&id)?), &input)?;
    Ok(json_ok(json!({"preset":Presets(&s.catalog).get(id)?})))
}

async fn delete_preset(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    if !Presets(&s.catalog).delete(decimal_id(&id)?)? {
        return Err(ApiError::Missing("unknown preset"));
    }
    Ok(json_ok(json!({"deleted":true})))
}

fn plan(
    s: &AppState,
    preset: &PresetInput,
    file_ids: &[FileId],
) -> Result<Vec<PlannedDownload>, ApiError> {
    for &id in file_ids {
        require_retrieval(s, id)?;
    }
    Ok(Presets(&s.catalog).plan(Some(root(s)?.path()), preset, file_ids)?)
}

fn preset(s: &AppState, id: i64) -> Result<PresetInput, ApiError> {
    Ok(Presets(&s.catalog)
        .get(id)?
        .ok_or(ApiError::Missing("unknown preset"))?
        .preset)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewRequest {
    preset_id: i64,
    file_ids: Vec<FileId>,
}

async fn preview_preset(
    State(s): State<Arc<AppState>>,
    Json(req): Json<PreviewRequest>,
) -> ApiResult {
    let preset = preset(&s, req.preset_id)?;
    Ok(json_ok(json!({"items":plan(&s, &preset, &req.file_ids)?})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmedItem {
    file_id: FileId,
    dest_rel_path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetDownloadRequest {
    preset_id: i64,
    /// The previewed paths the user confirmed.
    items: Vec<ConfirmedItem>,
}

/// Queues exactly the previewed paths. If anything changed since the preview, nothing is queued
/// and the new plan comes back. Each job keeps its path, also when the preset changes later.
async fn download_with_preset(
    State(s): State<Arc<AppState>>,
    Json(req): Json<PresetDownloadRequest>,
) -> ApiResult {
    if req.items.is_empty() {
        return Err(invalid("no files to download").into());
    }
    let offline = Coordinator(&s.catalog).is_offline()?;
    if !offline && !s.media_coordinator.has_pools() {
        return Err(ApiError::Unavailable("no provider is ready"));
    }
    let preset = preset(&s, req.preset_id)?;
    let changed = |plan: Value| Ok(json_with_status(StatusCode::CONFLICT, plan));
    if offline {
        let confirmed = {
            let _claims = s.jobs_runner.lock_claims();
            confirmed_downloads(&s, &preset, &req.items)?
        };
        return match confirmed {
            Ok(requests) => publish_offline_downloads(&s, requests).await,
            Err(plan) => changed(plan),
        };
    }
    let queue = move |s: &Arc<AppState>, work: &Work| {
        // Nothing else may be queued between the check of the paths and the end.
        let _claims = s.jobs_runner.lock_claims();
        match confirmed_downloads(s, &preset, &req.items)? {
            Ok(requests) => enqueue_downloads(s, requests, preset.priority, work),
            Err(plan) => Ok(plan),
        }
    };
    match work::finish_soon(&s, Kind::QueueDownloads, None, queue).await {
        Soon::Done(Ok(plan)) if plan["error"].is_string() => changed(plan),
        Soon::Done(result) => Ok(json_with_status(StatusCode::CREATED, result?)),
        Soon::Later(work) => Ok(work::accepted(work)),
    }
}

/// The downloads as they were previewed, or else what the page gets when a path has changed.
fn confirmed_downloads(
    s: &AppState,
    preset: &PresetInput,
    items: &[ConfirmedItem],
) -> Result<Result<Vec<DownloadRequest>, Value>, ApiError> {
    let ids: Vec<_> = items.iter().map(|i| i.file_id).collect();
    let planned = plan(s, preset, &ids)?;
    let unchanged = planned.len() == items.len()
        && planned.iter().zip(items).all(|(p, item)| {
            matches!(p.state, PlanState::Ready | PlanState::Renamed)
                && p.dest_rel_path == item.dest_rel_path
        });
    if !unchanged {
        return Ok(Err(json!({
            "error": "preset_plan_changed",
            "message": "The destinations changed since the preview. Check them again.",
            "items": planned,
        })));
    }
    let mut requests = Vec::with_capacity(planned.len());
    for item in planned {
        let request = DownloadRequest {
            file_id: item.file_id,
            dest_rel_path: Some(item.dest_rel_path),
            repair: false,
        };
        // The same check that every other download destination passes.
        request.destination(&s.catalog, None)?;
        requests.push(request);
    }
    Ok(Ok(requests))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PriorityRequest {
    priority: i64,
}

async fn set_job_priority(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<PriorityRequest>,
) -> ApiResult {
    if !(-1..=1).contains(&req.priority) {
        return Err(invalid("the priority must be -1, 0 or 1").into());
    }
    let id = JobId::new(decimal_id(&id)?).ok_or_else(|| invalid("invalid job ID"))?;
    let store = JobStore(&s.catalog);
    if !store.set_priority(id, req.priority)? {
        return Err(invalid("only a waiting job can change its priority").into());
    }
    s.events
        .publish("job_updated", json!({"job_id":id,"state":"queued"}));
    Ok(json_ok(json!({"job":store.get(id)?})))
}

/// One CSV cell. A leading formula character is neutralised, because names come from strangers.
fn csv_cell(value: Option<String>) -> String {
    let mut text = value.unwrap_or_default();
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        text.insert(0, '\'');
    }
    if text.contains(['"', ',', '\n', '\r']) {
        text = format!("\"{}\"", text.replace('"', "\"\""));
    }
    text
}

/// Exports the listed files with their media fields. Unknown values are empty, and a duration
/// that the file contradicts is exported as `conflict`.
async fn export_files(State(s): State<Arc<AppState>>, Json(req): Json<FileList>) -> ApiResult {
    const MAX_ROWS: usize = 10_000;
    const HEADER: &str = "file_id,filename,sender,posted_utc,size_bytes,completeness,width_px,\
        height_px,duration_ms,video_codec,audio_codec,frame_rate_milli,bit_rate,\
        audio_sample_rate_hz,audio_channels,media_evidence\r\n";
    if req.file_ids.len() > MAX_ROWS {
        return Err(invalid(format!("at most {MAX_ROWS} files can be exported at once")).into());
    }
    let mut csv = HEADER.to_owned();
    for id in req.file_ids {
        let Some(row) = s.catalog.visible_file(id)? else {
            continue;
        };
        let known = media_facts(&s.catalog, id)?;
        let evidence = known.as_ref().map(|row| row.evidence.clone());
        let facts = known.map(|row| row.facts).unwrap_or_default();
        let text = |n: Option<u32>| n.map(|n| n.to_string());
        let cells = [
            Some(id.to_string()),
            row.display_filename,
            row.normalized_sender,
            row.post_date_utc.map(|n| n.to_string()),
            row.known_bytes.map(|n| n.to_string()),
            Some(row.completeness),
            text(facts.width),
            text(facts.height),
            if facts.duration_conflict {
                Some("conflict".into())
            } else {
                facts.duration_ms.map(|n| n.to_string())
            },
            facts.video_codec,
            facts.audio_codec,
            text(facts.frame_rate_milli),
            facts.bit_rate.map(|n| n.to_string()),
            text(facts.audio_sample_rate),
            text(facts.audio_channels),
            evidence,
        ];
        csv.push_str(&cells.map(csv_cell).join(","));
        csv.push_str("\r\n");
    }
    let mut response = csv.into_response();
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
        (
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"bindiggity-files.csv\"",
        ),
        (header::CACHE_CONTROL, "private, no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells_quote_separators_and_disarm_formulas() {
        for (raw, cell) in [
            ("plain.jpg", "plain.jpg"),
            ("a,\"b\"", "\"a,\"\"b\"\"\""),
            ("=HYPERLINK(1)", "'=HYPERLINK(1)"),
            ("line\nbreak", "\"line\nbreak\""),
        ] {
            assert_eq!(csv_cell(Some(raw.into())), cell);
        }
        assert_eq!(csv_cell(None), "");
    }

    #[test]
    fn every_safe_preset_name_passes_the_download_name_check() {
        for raw in [
            "../../etc",
            "nul",
            "COM¹.txt",
            "con .jpg",
            "a\u{7}b",
            "x. .",
            ".inflight",
            "é?*",
            " lead",
            "LPT9.tar.gz",
            "...x",
        ] {
            let safe = bindiggity_engine::presets::safe_name(raw).unwrap();
            assert!(
                crate::worker::valid_filename(&safe),
                "{raw:?} became {safe:?}"
            );
        }
    }
}
