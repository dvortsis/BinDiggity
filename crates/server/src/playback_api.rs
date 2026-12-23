//! Playback plans, seeking and generated video streams (`MRC-020` to `MRC-023`).

use crate::api::{ApiError, ApiResult, AppState, json_error, json_ok, require_retrieval};
use crate::range::apply_base_security_headers;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use bindiggity_contracts::{ContractError, FileId};
use bindiggity_engine::media::playback::{
    MediaInfo, MediaInput, Playback, PlaybackEngine, PlaybackPolicy, RunningStream, StreamRecipe,
    VideoOutput, choose,
};
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc};

/// Videos repackaged or converted at once, for all viewers together.
const MAX_STREAMS: usize = 2;
const SLOT_WAIT: Duration = Duration::from_secs(5);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_CACHED_INFO: usize = 64;
const CHUNK_BYTES: usize = 64 * 1024;
const MAX_STREAM_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_STREAM_TIME: Duration = Duration::from_secs(12 * 60 * 60);
/// A paused player stops reading. After this long the worker is released; the player asks again.
const MAX_IDLE: Duration = Duration::from_secs(10 * 60);

type Viewer = (String, FileId);

pub(crate) struct PlaybackSessions {
    slots: Arc<Semaphore>,
    /// One generated stream per viewer and file. A seek replaces it.
    active: Mutex<HashMap<Viewer, (u64, Arc<Notify>)>>,
    next: AtomicU64,
    info: Mutex<VecDeque<(FileId, Arc<MediaInfo>)>>,
}

impl Default for PlaybackSessions {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(MAX_STREAMS)),
            active: Mutex::default(),
            next: AtomicU64::new(0),
            info: Mutex::default(),
        }
    }
}

struct Active {
    state: Arc<AppState>,
    viewer: Viewer,
    id: u64,
    replaced: Arc<Notify>,
    _slot: OwnedSemaphorePermit,
}

impl Drop for Active {
    fn drop(&mut self) {
        let mut active = self.state.playback.active.lock().expect("playback lock");
        if active
            .get(&self.viewer)
            .is_some_and(|(id, _)| *id == self.id)
        {
            active.remove(&self.viewer);
        }
    }
}

async fn admit(state: &Arc<AppState>, viewer: Viewer) -> Result<Active, ApiError> {
    let sessions = &state.playback;
    let replaced = Arc::new(Notify::new());
    let id = sessions.next.fetch_add(1, Ordering::Relaxed);
    let previous = sessions
        .active
        .lock()
        .expect("playback lock")
        .insert(viewer.clone(), (id, replaced.clone()));
    if let Some((_, previous)) = previous {
        previous.notify_one();
    }
    let slot = tokio::time::timeout(SLOT_WAIT, sessions.slots.clone().acquire_owned()).await;
    let Ok(Ok(slot)) = slot else {
        let mut active = sessions.active.lock().expect("playback lock");
        if active
            .get(&viewer)
            .is_some_and(|(current, _)| *current == id)
        {
            active.remove(&viewer);
        }
        return Err(ApiError::Unavailable(
            "two other videos are being converted already",
        ));
    };
    Ok(Active {
        state: state.clone(),
        viewer,
        id,
        replaced,
        _slot: slot,
    })
}

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/playback/{id}", get(plan))
        .route("/api/v1/playback/{id}/seek", get(seek))
        .route("/api/v1/playback/{id}/stream", get(stream))
        .route(
            "/api/v1/settings/playback",
            get(settings).post(save_settings),
        )
}

fn settings_view(s: &AppState, policy: PlaybackPolicy) -> Value {
    let engine = s.media_coordinator.playback_engine();
    json!({
        "policy": policy,
        "engine_available": engine.is_some(),
        "engine_detail": engine.map_or_else(
            || "Not installed. Videos play when the browser supports them.".to_owned(),
            |engine| engine.describe().to_owned(),
        ),
    })
}

async fn settings(State(s): State<Arc<AppState>>) -> ApiResult {
    let policy = PlaybackPolicy::load(&s.catalog)?;
    Ok(json_ok(settings_view(&s, policy)))
}

async fn save_settings(
    State(s): State<Arc<AppState>>,
    Json(policy): Json<PlaybackPolicy>,
) -> ApiResult {
    policy.save(&s.catalog)?;
    Ok(json_ok(settings_view(&s, policy)))
}

fn cached_info(s: &AppState, file_id: FileId) -> Option<Arc<MediaInfo>> {
    let cache = s.playback.info.lock().expect("playback lock");
    cache
        .iter()
        .find(|(id, _)| *id == file_id)
        .map(|(_, info)| info.clone())
}

/// Runs one worker job on a blocking thread.
async fn work<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, ContractError> + Send + 'static,
) -> Result<T, ContractError> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|e| ContractError::MandatorySandboxUnavailable(e.to_string()))?
}

/// The input is returned too when it had to be opened. `None` when the file is too large to
/// convert before it is downloaded.
async fn inspect(
    s: &AppState,
    engine: &Arc<dyn PlaybackEngine>,
    file_id: FileId,
) -> Result<Option<Arc<MediaInfo>>, ContractError> {
    if let Some(info) = cached_info(s, file_id) {
        return Ok(Some(info));
    }
    let Some(input) = s.media_coordinator.open_input(file_id).await? else {
        return Ok(None);
    };
    let engine = engine.clone();
    let info = Arc::new(work(move || engine.inspect(&input, INSPECT_TIMEOUT)).await?);
    let mut cache = s.playback.info.lock().expect("playback lock");
    if cache.len() == MAX_CACHED_INFO {
        cache.pop_front();
    }
    cache.push_back((file_id, info.clone()));
    Ok(Some(info))
}

#[derive(Deserialize)]
struct PlanQuery {
    #[serde(default)]
    codecs: String,
    #[serde(default)]
    direct_failed: bool,
}

struct Plan<'a> {
    status: &'static str,
    mode: &'static str,
    reason: Option<&'a str>,
    info: Option<&'a MediaInfo>,
    transcode_available: bool,
    transcode_enabled: bool,
}

impl Plan<'_> {
    fn respond(&self) -> Response {
        let video = self.info.and_then(|info| info.video.as_ref());
        json_ok(json!({
            "status": self.status,
            "mode": self.mode,
            "reason": self.reason,
            "duration_ms": self.info.and_then(|info| info.duration_ms),
            "container": self.info.map(|info| &info.container),
            "video_codec": video.map(|video| &video.codec),
            "audio_codec": self.info.and_then(|info| info.audio_codec.as_ref()),
            "width": video.map(|video| video.width),
            "height": video.map(|video| video.height),
            "transcode_available": self.transcode_available,
            "transcode_enabled": self.transcode_enabled,
        }))
    }
}

async fn plan(
    State(s): State<Arc<AppState>>,
    Path(file_id): Path<FileId>,
    Query(query): Query<PlanQuery>,
) -> ApiResult {
    let policy = PlaybackPolicy::load(&s.catalog)?;
    let mut plan = Plan {
        status: "ready",
        mode: "direct",
        reason: None,
        info: None,
        transcode_available: false,
        transcode_enabled: policy.transcode,
    };
    if require_retrieval(&s, file_id).is_err() {
        plan.status = "blocked";
        plan.reason = Some("You blocked this file.");
        return Ok(plan.respond());
    }
    let Some(engine) = s.media_coordinator.playback_engine() else {
        if query.direct_failed {
            plan.status = "unsupported";
            plan.reason =
                Some("The browser cannot play this video, and conversion is not installed.");
        }
        return Ok(plan.respond());
    };
    let info = match inspect(&s, &engine, file_id).await {
        Ok(Some(info)) => info,
        Ok(None) => {
            if query.direct_failed {
                plan.status = "unsupported";
                plan.reason = Some(
                    "The browser cannot play this video while it is remote. Download it first, then open it again.",
                );
            }
            return Ok(plan.respond());
        }
        Err(ContractError::InvalidQuery(reason)) => {
            plan.status = "unsupported";
            plan.reason = Some(&reason);
            return Ok(plan.respond());
        }
        Err(err) => {
            tracing::info!(file_id = %file_id, error = %err, "unable to prepare playback");
            plan.status = "unavailable";
            plan.reason = Some("The file could not be retrieved.");
            return Ok(plan.respond());
        }
    };
    plan.info = Some(&info);
    let codecs: Vec<_> = query.codecs.split(',').collect();
    match choose(&info, &codecs, query.direct_failed) {
        Playback::Direct => {}
        Playback::Unsupported(reason) => {
            plan.status = "unsupported";
            plan.reason = Some(reason);
        }
        Playback::Generated(recipe) => {
            plan.mode = if recipe.converts() {
                "transcode"
            } else {
                "remux"
            };
            plan.transcode_available = recipe.converts();
            if !policy.allows(&recipe) {
                plan.status = "unsupported";
                plan.reason = Some(if recipe.converts() {
                    "This video has to be converted to play here, which uses a lot of processor time."
                } else {
                    "This video has to be repackaged to play here, which is switched off in Settings."
                });
            }
        }
    }
    Ok(plan.respond())
}

struct Generated {
    engine: Arc<dyn PlaybackEngine>,
    info: Arc<MediaInfo>,
    recipe: StreamRecipe,
}

/// Decides again from the file itself, so a request cannot ask for work the policy does not allow.
async fn generated(s: &AppState, file_id: FileId, codecs: &str) -> Result<Generated, ApiError> {
    require_retrieval(s, file_id)?;
    let engine = s
        .media_coordinator
        .playback_engine()
        .ok_or(ApiError::Unavailable("video conversion is not installed"))?;
    let info = inspect(s, &engine, file_id)
        .await?
        .ok_or(ApiError::Unavailable("download this file first"))?;
    let codecs: Vec<_> = codecs.split(',').collect();
    match choose(&info, &codecs, true) {
        Playback::Generated(recipe) if PlaybackPolicy::load(&s.catalog)?.allows(&recipe) => {
            Ok(Generated {
                engine,
                info,
                recipe,
            })
        }
        Playback::Generated(_) => Err(ApiError::Unavailable("conversion is switched off")),
        _ => Err(ContractError::InvalidQuery("this video cannot be converted".into()).into()),
    }
}

async fn open(s: &AppState, file_id: FileId) -> Result<MediaInput, ApiError> {
    s.media_coordinator
        .open_input(file_id)
        .await?
        .ok_or(ApiError::Unavailable("download this file first"))
}

#[derive(Deserialize)]
struct SeekQuery {
    #[serde(default)]
    codecs: String,
    t_ms: u64,
}

async fn seek(
    State(s): State<Arc<AppState>>,
    Path(file_id): Path<FileId>,
    Query(query): Query<SeekQuery>,
) -> ApiResult {
    let Generated {
        engine,
        info,
        recipe,
    } = generated(&s, file_id, &query.codecs).await?;
    let duration = info.duration_ms.ok_or_else(|| {
        ContractError::InvalidQuery("the length of this video is unknown, so it cannot seek".into())
    })?;
    let requested = query.t_ms.min(duration.saturating_sub(1));
    let actual = if requested == 0 || recipe.video == VideoOutput::Vp9 {
        // Conversion decodes from the picture before and discards up to the exact position.
        requested
    } else {
        let input = open(&s, file_id).await?;
        work(move || engine.keyframe_before(&input, &info, requested, INSPECT_TIMEOUT)).await?
    };
    Ok(json_ok(
        json!({ "requested_ms": query.t_ms, "actual_ms": actual }),
    ))
}

#[derive(Deserialize)]
struct StreamQuery {
    #[serde(default)]
    codecs: String,
    #[serde(default)]
    start_ms: u64,
}

/// A stream is made once and has no positions, so only its beginning can be asked for.
fn asks_for_the_rest(headers: &HeaderMap) -> bool {
    headers
        .get(header::RANGE)
        .is_some_and(|range| !range.as_bytes().starts_with(b"bytes=0-"))
}

async fn stream(
    State(s): State<Arc<AppState>>,
    Path(file_id): Path<FileId>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> ApiResult {
    let session = match s.auth.authenticate(&Method::GET, &headers) {
        Ok(session) => session,
        Err(err) => return Ok(crate::api::auth_error_response(err)),
    };
    if asks_for_the_rest(&headers) {
        // This is an old media element that lost its connection. It must not replace the stream
        // that took its place. "416" would tell the element that its video ended normally.
        return Ok(json_error(
            StatusCode::CONFLICT,
            "stream_ended",
            "this stream has ended",
        ));
    }
    let Generated {
        engine,
        info,
        recipe,
    } = generated(&s, file_id, &query.codecs).await?;
    let active = admit(&s, (session.token, file_id)).await?;
    let input = open(&s, file_id).await?;
    let running = work(move || engine.stream(&input, &info, recipe, query.start_ms)).await?;
    let mut response = Body::from_stream(pump(active, running)).into_response();
    let headers = response.headers_mut();
    apply_base_security_headers(headers);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(recipe.mime()),
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    Ok(response)
}

struct ChunkStream(mpsc::Receiver<std::io::Result<Bytes>>);

impl futures_core::Stream for ChunkStream {
    type Item = std::io::Result<Bytes>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

/// Moves the worker's output to the client. The worker ends as soon as the client leaves, the
/// session or the file loses access, another stream replaces this one, or a limit is reached.
fn pump(active: Active, running: RunningStream) -> ChunkStream {
    let RunningStream { mut output, stop } = running;
    let (chunks, mut produced) = mpsc::channel::<std::io::Result<Bytes>>(2);
    tokio::task::spawn_blocking(move || {
        let mut buffer = vec![0; CHUNK_BYTES];
        loop {
            let chunk = match output.read(&mut buffer) {
                Ok(0) => return,
                Ok(n) => Ok(Bytes::copy_from_slice(&buffer[..n])),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => Err(e),
            };
            let failed = chunk.is_err();
            if chunks.blocking_send(chunk).is_err() || failed {
                return;
            }
        }
    });
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        // Dropped on every way out, which ends the worker and unblocks the reader.
        let _stop = stop;
        let auth = active.state.auth.clone();
        let (token, file_id) = &active.viewer;
        let allowed = || auth.is_session_active(token) && !auth.is_file_blocked(*file_id);
        let mut revoked = auth.subscribe_revocation();
        let deadline = tokio::time::sleep(MAX_STREAM_TIME);
        tokio::pin!(deadline);
        let mut sent = 0u64;
        let deliver = async {
            while let Some(chunk) = produced.recv().await {
                let chunk = chunk.map_err(|_| "the worker stopped")?;
                sent += chunk.len() as u64;
                if sent > MAX_STREAM_BYTES {
                    return Err("the stream is too long");
                }
                let permit = match tokio::time::timeout(MAX_IDLE, tx.reserve()).await {
                    Ok(Ok(permit)) => permit,
                    Ok(Err(_)) => return Ok(()),
                    Err(_) => return Err("the player was paused for a long time"),
                };
                if !allowed() {
                    return Err("access was withdrawn");
                }
                permit.send(Ok(chunk));
            }
            Ok(())
        };
        let withdrawn = async { while revoked.changed().await.is_ok() && allowed() {} };
        let result = tokio::select! {
            result = deliver => result,
            () = tx.closed() => Ok(()),
            () = withdrawn => Err("access was withdrawn"),
            () = active.replaced.notified() => Err("another position was opened"),
            () = &mut deadline => Err("the stream ran for too long"),
        };
        if let Err(reason) = result {
            // An error, not an end, so that the player does not take it for the end of the video.
            let _ = tx.try_send(Err(std::io::Error::other(reason)));
        }
    });
    ChunkStream(rx)
}
