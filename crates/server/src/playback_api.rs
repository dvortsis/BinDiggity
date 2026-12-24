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
    InputState, MediaInfo, MediaInput, Picture, Playback, PlaybackEngine, PlaybackPolicy, Quality,
    RunningStream, StreamRecipe, VideoOutput, choose, picture_plays, sizes,
};
use bindiggity_engine::media::subtitles::{MAX_SUBTITLE_FILE_BYTES, shifted, to_utf8};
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
/// Subtitles of a long film are spread over the whole file, which has to be read once.
const SUBTITLE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_CACHED_SUBTITLES: usize = 8;
const CHUNK_BYTES: usize = 64 * 1024;
const MAX_STREAM_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_STREAM_TIME: Duration = Duration::from_secs(12 * 60 * 60);
/// A paused player stops reading. After this long the worker is released; the player asks again.
const MAX_IDLE: Duration = Duration::from_secs(10 * 60);

type Viewer = (String, FileId);
/// A video and the id of one of its subtitles.
type SubtitleKey = (FileId, String);

pub(crate) struct PlaybackSessions {
    slots: Arc<Semaphore>,
    /// One generated stream per viewer and file. A seek replaces it.
    active: Mutex<HashMap<Viewer, (u64, Arc<Notify>)>>,
    next: AtomicU64,
    info: Mutex<VecDeque<(FileId, Arc<MediaInfo>)>>,
    /// Whole WebVTT files. Every seek asks for its track again.
    subtitles: Mutex<VecDeque<(SubtitleKey, Arc<str>)>>,
    subtitle_slot: Semaphore,
}

impl Default for PlaybackSessions {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(MAX_STREAMS)),
            active: Mutex::default(),
            next: AtomicU64::new(0),
            info: Mutex::default(),
            subtitles: Mutex::default(),
            subtitle_slot: Semaphore::new(1),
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
        .route("/api/v1/playback/{id}/subtitles", get(subtitle_list))
        .route("/api/v1/playback/{id}/subtitles/{track}", get(subtitle))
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
    #[serde(default)]
    quality: Picture,
}

struct Plan<'a> {
    status: &'static str,
    mode: &'static str,
    reason: Option<&'a str>,
    info: Option<&'a MediaInfo>,
    transcode_available: bool,
    transcode_enabled: bool,
    /// Whether the picture plays without conversion, and the sizes it can be converted to.
    original_plays: bool,
    sizes: Vec<Quality>,
    /// The size of the picture that this plan converts to.
    converted_to: Option<Quality>,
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
            "original_plays": self.original_plays,
            "sizes": self.sizes,
            "converted_to": self.converted_to,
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
        original_plays: true,
        sizes: Vec::new(),
        converted_to: None,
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
            plan.reason = Some(
                crate::failure_text::own_setting(&err)
                    .unwrap_or("The file could not be retrieved."),
            );
            return Ok(plan.respond());
        }
    };
    plan.info = Some(&info);
    let codecs: Vec<_> = query.codecs.split(',').collect();
    plan.original_plays = picture_plays(&info, &codecs);
    plan.sizes = sizes(&info, &codecs);
    match choose(&info, &codecs, query.direct_failed, query.quality) {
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
            plan.converted_to = (recipe.video == VideoOutput::Vp9).then_some(recipe.quality);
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
async fn generated(
    s: &AppState,
    file_id: FileId,
    codecs: &str,
    picture: Picture,
) -> Result<Generated, ApiError> {
    require_retrieval(s, file_id)?;
    let engine = s
        .media_coordinator
        .playback_engine()
        .ok_or(ApiError::Unavailable("video conversion is not installed"))?;
    let info = inspect(s, &engine, file_id)
        .await?
        .ok_or(ApiError::Unavailable("download this file first"))?;
    let codecs: Vec<_> = codecs.split(',').collect();
    match choose(&info, &codecs, true, picture) {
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
    #[serde(default)]
    quality: Picture,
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
    } = generated(&s, file_id, &query.codecs, query.quality).await?;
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
    quality: Picture,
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
    } = generated(&s, file_id, &query.codecs, query.quality).await?;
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

#[derive(Deserialize)]
struct SubtitleListQuery {
    /// Whether a small video may be fetched to look inside it.
    #[serde(default)]
    fetch: bool,
}

/// The subtitles of a video. Without `fetch`, nothing is downloaded to find them: `inside` then
/// says what looking into the video would take.
async fn subtitle_list(
    State(s): State<Arc<AppState>>,
    Path(file_id): Path<FileId>,
    Query(query): Query<SubtitleListQuery>,
) -> ApiResult {
    require_retrieval(&s, file_id)?;
    let Some(engine) = s.media_coordinator.playback_engine() else {
        return Ok(json_ok(
            json!({"inside":"not_installed","local":false,"tracks":[]}),
        ));
    };
    let catalog = s.catalog.clone();
    let files = work(move || catalog.subtitle_files(file_id)).await?;
    let input = s.media_coordinator.input_state(file_id)?;
    let known = cached_info(&s, file_id);
    let look = known.is_some() || input == InputState::Ready || query.fetch;
    let info = match known {
        Some(info) => Some(info),
        None if look && input != InputState::TooLarge => {
            inspect(&s, &engine, file_id).await.unwrap_or_else(|err| {
                tracing::info!(file_id = %file_id, error = %err, "unable to look for subtitles");
                None
            })
        }
        None => None,
    };
    let inside = match (&info, input) {
        (Some(_), _) => json!("ready"),
        (None, InputState::Fetch | InputState::Ready) if look => json!("unavailable"),
        (None, state) => json!(state),
    };
    let mut tracks: Vec<Value> = info
        .iter()
        .flat_map(|info| &info.subtitles)
        .map(|track| {
            json!({
                "id": format!("s{}", track.stream), "language": track.language, "title": track.title,
                "default": track.default, "forced": track.forced, "file": null,
                "playable": track.is_text(),
            })
        })
        .collect();
    tracks.extend(
        files
            .into_iter()
            .filter(|file| require_retrieval(&s, file.file_id).is_ok())
            .map(|file| {
                json!({
                    "id": format!("f{}", file.file_id), "language": file.language, "title": null,
                    "default": false, "forced": file.forced, "file": file.name, "playable": true,
                })
            }),
    );
    let local = input == InputState::Ready;
    Ok(json_ok(
        json!({"inside":inside,"local":local,"tracks":tracks}),
    ))
}

#[derive(Deserialize)]
struct SubtitleQuery {
    #[serde(default)]
    start_ms: u64,
}

/// One subtitle as WebVTT, moved so that it fits a stream that starts at `start_ms`.
async fn subtitle(
    State(s): State<Arc<AppState>>,
    Path((file_id, track)): Path<(FileId, String)>,
    Query(query): Query<SubtitleQuery>,
) -> ApiResult {
    require_retrieval(&s, file_id)?;
    let track = track
        .strip_suffix(".vtt")
        .ok_or(ApiError::Missing("no such subtitles"))?;
    let (source, number) = match (track.get(..1), track.get(1..).map(str::parse::<i64>)) {
        (Some(source @ ("s" | "f")), Some(Ok(number))) => (source, number),
        _ => return Err(ApiError::Missing("no such subtitles")),
    };
    let sidecar = (source == "f").then_some(FileId(number));
    if let Some(sidecar) = sidecar {
        require_retrieval(&s, sidecar)?;
    }
    let key = (file_id, format!("{source}{number}"));
    let text = match cached_subtitle(&s, &key) {
        Some(text) => text,
        None => read_subtitle(&s, key, number, sidecar).await?,
    };
    let mut response = shifted(&text, query.start_ms).into_response();
    let headers = response.headers_mut();
    apply_base_security_headers(headers);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/vtt; charset=utf-8"),
    );
    Ok(response)
}

fn cached_subtitle(s: &AppState, key: &SubtitleKey) -> Option<Arc<str>> {
    let cache = s.playback.subtitles.lock().expect("playback lock");
    cache
        .iter()
        .find(|(known, _)| known == key)
        .map(|(_, text)| text.clone())
}

async fn read_subtitle(
    s: &AppState,
    key: SubtitleKey,
    stream: i64,
    sidecar: Option<FileId>,
) -> Result<Arc<str>, ApiError> {
    const MISSING: ApiError = ApiError::Missing("no such subtitles");
    let engine = s
        .media_coordinator
        .playback_engine()
        .ok_or(ApiError::Unavailable("video conversion is not installed"))?;
    let _slot = s.playback.subtitle_slot.acquire().await;
    // Another request may have read it in the meantime.
    if let Some(text) = cached_subtitle(s, &key) {
        return Ok(text);
    }
    let video = key.0;
    let (input, stream) = match sidecar {
        Some(sidecar) => {
            let catalog = s.catalog.clone();
            let files = work(move || catalog.subtitle_files(video)).await?;
            if !files.iter().any(|file| file.file_id == sidecar) {
                return Err(MISSING);
            }
            let bytes = s.media_coordinator.get_or_retrieve(sidecar).await?;
            if bytes.len() as u64 > MAX_SUBTITLE_FILE_BYTES {
                return Err(MISSING);
            }
            (MediaInput::Memory(Arc::new(to_utf8(&bytes))), None)
        }
        None => {
            let info = inspect(s, &engine, video)
                .await?
                .ok_or(ApiError::Unavailable("download this file first"))?;
            let track = info
                .subtitles
                .iter()
                .find(|track| i64::from(track.stream) == stream && track.is_text())
                .ok_or(MISSING)?;
            (open(s, video).await?, Some(track.stream))
        }
    };
    let text = work(move || {
        let text = engine.subtitles(&input, stream, SUBTITLE_TIMEOUT);
        drop(input);
        engine.drop_unused_copies();
        text
    })
    .await?;
    let text: Arc<str> = String::from_utf8_lossy(&text).into();
    let mut cache = s.playback.subtitles.lock().expect("playback lock");
    if cache.len() == MAX_CACHED_SUBTITLES {
        cache.pop_front();
    }
    cache.push_back((key, text.clone()));
    Ok(text)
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
