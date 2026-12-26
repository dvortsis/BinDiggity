//! RFC 9110 single-range byte serving with untrusted-origin response isolation
//! and bounded mid-stream revocation (`<= 64 KiB` / `<= 250 ms` write stop).

use crate::auth::AuthManager;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bindiggity_contracts::FileId;
use bindiggity_engine::retrieval::reader::MediaReader;
use bytes::Bytes;
use futures_core::Stream;
use std::collections::{BTreeSet, HashMap};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// Read from the source at once; delivered in [`STREAM_CHUNK_BYTES`] pieces.
const READ_BUFFER_BYTES: usize = 256 * 1024;
pub const STREAM_CHUNK_BYTES: usize = 16 * 1024; // 16 KiB <= 64 KiB revocation budget
/// A synchronous catalog authorization that has not answered by then denies.
pub const AUTHORIZE_TIMEOUT: Duration = Duration::from_millis(250);

type Authorizer = Arc<dyn Fn(FileId) -> bool + Send + Sync>;

/// Run a blocking point authorization on the blocking pool, never on a
/// runtime worker. A panic, cancellation or timeout fails closed.
async fn authorize_off_runtime(authorize: &Authorizer, file_id: FileId) -> bool {
    let check = Arc::clone(authorize);
    matches!(
        tokio::time::timeout(
            AUTHORIZE_TIMEOUT,
            tokio::task::spawn_blocking(move || check(file_id)),
        )
        .await,
        Ok(Ok(true))
    )
}

#[derive(Clone, Debug)]
pub enum MediaEntry {
    Available {
        data: Arc<Vec<u8>>,
        chunk_delay: Option<Duration>,
    },
    Unavailable,
}

#[derive(Default)]
pub struct MediaRegistry {
    entries: RwLock<HashMap<FileId, MediaEntry>>,
}

impl MediaRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn insert_bytes(&self, file_id: FileId, bytes: Vec<u8>) {
        self.entries.write().expect("media registry lock").insert(
            file_id,
            MediaEntry::Available {
                data: Arc::new(bytes),
                chunk_delay: None,
            },
        );
    }

    pub fn insert_throttled(&self, file_id: FileId, bytes: Vec<u8>, chunk_delay: Duration) {
        self.entries.write().expect("media registry lock").insert(
            file_id,
            MediaEntry::Available {
                data: Arc::new(bytes),
                chunk_delay: Some(chunk_delay),
            },
        );
    }

    pub fn insert_unavailable(&self, file_id: FileId) {
        self.entries
            .write()
            .expect("media registry lock")
            .insert(file_id, MediaEntry::Unavailable);
    }

    pub fn files(&self) -> BTreeSet<FileId> {
        let entries = self.entries.read().expect("media registry lock");
        entries.keys().copied().collect()
    }

    pub fn evict(&self, file_id: FileId) {
        self.entries
            .write()
            .expect("media registry lock")
            .remove(&file_id);
    }

    pub fn get(&self, file_id: FileId) -> Option<MediaEntry> {
        self.entries
            .read()
            .expect("media registry lock")
            .get(&file_id)
            .cloned()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ParsedRange {
    Full,
    Partial { start: u64, end: u64 },
}

/// `Err` means a well-formed range that this file cannot satisfy (416). Malformed
/// and multi-range requests are ignored, as RFC 9110 section 14.2 allows, so the
/// client gets the whole file instead of an error.
fn parse_single_range(headers: &HeaderMap, total: u64) -> Result<ParsedRange, ()> {
    let mut values = headers.get_all(header::RANGE).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return Ok(ParsedRange::Full);
    };
    let Some((start, end)) = value.to_str().ok().and_then(byte_range) else {
        return Ok(ParsedRange::Full);
    };
    match (start, end) {
        (None, Some(suffix)) if suffix > 0 && total > 0 => Ok(ParsedRange::Partial {
            start: total.saturating_sub(suffix),
            end: total - 1,
        }),
        (Some(start), end) if start < total => Ok(ParsedRange::Partial {
            start,
            end: end.map_or(total - 1, |end| end.min(total - 1)),
        }),
        _ => Err(()),
    }
}

/// The single range of a valid `bytes=` header: first and last position, or a
/// suffix length in second place when the first is absent.
fn byte_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (unit, spec) = value.trim().split_once('=')?;
    let (start, end) = spec.trim().split_once('-')?;
    // Positions past u64 are valid syntax and lie beyond any file.
    let position = |s: &str| match s {
        "" => Some(None),
        _ if s.bytes().all(|b| b.is_ascii_digit()) => Some(Some(s.parse().unwrap_or(u64::MAX))),
        _ => None,
    };
    let range = (position(start)?, position(end)?);
    let valid = match range {
        (None, None) => false,
        (Some(start), Some(end)) => start <= end,
        _ => true,
    };
    (unit.eq_ignore_ascii_case("bytes") && valid).then_some(range)
}

#[cfg(test)]
mod range_header_tests {
    use super::*;

    #[test]
    fn malformed_and_multiple_ranges_are_ignored_and_only_unsatisfiable_ones_fail() {
        let parse = |values: &[&str], total| {
            let mut headers = HeaderMap::new();
            for value in values {
                headers.append(header::RANGE, HeaderValue::from_str(value).unwrap());
            }
            parse_single_range(&headers, total).map(|range| match range {
                ParsedRange::Full => None,
                ParsedRange::Partial { start, end } => Some((start, end)),
            })
        };
        for (value, expected) in [
            ("bytes=0-9", Ok(Some((0, 9)))),
            ("bytes=90-", Ok(Some((90, 99)))),
            ("bytes=-10", Ok(Some((90, 99)))),
            ("bytes=-500", Ok(Some((0, 99)))),
            ("bytes=5-99999999999999999999999", Ok(Some((5, 99)))),
            ("bytes=100-", Err(())),
            ("bytes=99999999999999999999999-", Err(())),
            ("bytes=-0", Err(())),
            ("bytes=0-1,5-6", Ok(None)),
            ("bytes=9-5", Ok(None)),
            ("bytes=-", Ok(None)),
            ("bytes=a-b", Ok(None)),
            ("bytes", Ok(None)),
            ("items=0-9", Ok(None)),
        ] {
            assert_eq!(parse(&[value], 100), expected, "{value}");
        }
        assert_eq!(parse(&["bytes=0-1", "bytes=3-4"], 100), Ok(None));
        assert_eq!(parse(&["bytes=0-"], 0), Err(()));
        assert_eq!(parse(&[], 100), Ok(None));
    }
}

struct MediaChunkStream {
    rx: mpsc::Receiver<std::io::Result<Bytes>>,
}

impl Stream for MediaChunkStream {
    type Item = std::io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

pub(crate) fn apply_base_security_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
}

fn apply_security_headers(headers: &mut HeaderMap, file_id: FileId) {
    apply_base_security_headers(headers);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!(
        "attachment; filename=\"file_{}.bin\"",
        file_id.get()
    )) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
}

fn security_error_response(status: StatusCode, msg: &'static str) -> Response {
    let mut resp = (status, msg).into_response();
    apply_base_security_headers(resp.headers_mut());
    resp
}

pub fn serve_media(
    auth: Arc<AuthManager>,
    media: Arc<MediaRegistry>,
    session_token: String,
    file_id: FileId,
    headers: &HeaderMap,
) -> Response {
    if auth.is_file_blocked(file_id) {
        return security_error_response(StatusCode::FORBIDDEN, "file is personally blocked");
    }

    let Some(entry) = media.get(file_id) else {
        return security_error_response(StatusCode::NOT_FOUND, "media not found");
    };

    let (data, chunk_delay) = match entry {
        MediaEntry::Available { data, chunk_delay } => (data, chunk_delay),
        MediaEntry::Unavailable => {
            return security_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "media source temporarily unavailable",
            );
        }
    };

    serve_bytes_with_range(auth, session_token, file_id, data, chunk_delay, headers)
}

pub fn serve_bytes_with_range(
    auth: Arc<AuthManager>,
    session_token: String,
    file_id: FileId,
    bytes: Arc<Vec<u8>>,
    chunk_delay: Option<Duration>,
    headers: &HeaderMap,
) -> Response {
    if auth.is_file_blocked(file_id) {
        return security_error_response(StatusCode::FORBIDDEN, "file is personally blocked");
    }
    stream_range(
        auth,
        session_token,
        file_id,
        MediaReader::from_bytes(bytes),
        chunk_delay,
        headers,
        None,
    )
}

/// Serves a reader of any size. Only a small window is in memory at a time.
pub fn serve_reader_with_range(
    auth: Arc<AuthManager>,
    session_token: String,
    file_id: FileId,
    reader: MediaReader,
    headers: &HeaderMap,
) -> Response {
    if auth.is_file_blocked(file_id) {
        return security_error_response(StatusCode::FORBIDDEN, "file is personally blocked");
    }
    stream_range(auth, session_token, file_id, reader, None, headers, None)
}

/// Hybrid callers pass `coordinator.stream_authorizer()`. Recheck after
/// backpressure and artificial delays, when the chunk can actually be sent.
/// Each check runs on the blocking pool, bounded by [`AUTHORIZE_TIMEOUT`].
pub async fn serve_bytes_with_range_checked(
    auth: Arc<AuthManager>,
    session_token: String,
    file_id: FileId,
    bytes: Arc<Vec<u8>>,
    chunk_delay: Option<Duration>,
    headers: &HeaderMap,
    authorize_now: impl Fn(FileId) -> bool + Send + Sync + 'static,
) -> Response {
    let authorize_now: Authorizer = Arc::new(authorize_now);
    if auth.is_file_blocked(file_id) || !authorize_off_runtime(&authorize_now, file_id).await {
        return security_error_response(StatusCode::FORBIDDEN, "file is personally blocked");
    }
    stream_range(
        auth,
        session_token,
        file_id,
        MediaReader::from_bytes(bytes),
        chunk_delay,
        headers,
        Some(authorize_now),
    )
}

fn stream_range(
    auth: Arc<AuthManager>,
    session_token: String,
    file_id: FileId,
    reader: MediaReader,
    chunk_delay: Option<Duration>,
    headers: &HeaderMap,
    authorize_now: Option<Authorizer>,
) -> Response {
    let total = reader.len();
    let parsed = match parse_single_range(headers, total) {
        Ok(r) => r,
        Err(()) => {
            let mut resp =
                (StatusCode::RANGE_NOT_SATISFIABLE, "range not satisfiable").into_response();
            apply_security_headers(resp.headers_mut(), file_id);
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total}")) {
                resp.headers_mut().insert(header::CONTENT_RANGE, cr);
            }
            return resp;
        }
    };

    let (status, start, end) = match parsed {
        ParsedRange::Full => (StatusCode::OK, 0, total.saturating_sub(1)),
        ParsedRange::Partial { start, end } => (StatusCode::PARTIAL_CONTENT, start, end),
    };
    let content_len = if total == 0 { 0 } else { end - start + 1 };

    let mut rev_rx: watch::Receiver<u64> = auth.subscribe_revocation();
    // Bounded small channel keeps at most 1 queued chunk ahead of the HTTP socket.
    let (tx, rx) = mpsc::channel::<std::io::Result<Bytes>>(1);
    tokio::spawn(async move {
        if content_len == 0 {
            return;
        }
        let mut offset = start;
        let stop = end + 1;
        let mut buffered = Bytes::new();
        while offset < stop {
            let mut delay_done = chunk_delay.is_none();
            loop {
                if !auth.is_session_active(&session_token) || auth.is_file_blocked(file_id) {
                    let _ = tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "revoked",
                        )))
                        .await;
                    return;
                }
                if !delay_done && let Some(delay) = chunk_delay {
                    tokio::select! {
                        biased;
                        changed = rev_rx.changed() => {
                            if changed.is_err()
                                || !auth.is_session_active(&session_token)
                                || auth.is_file_blocked(file_id)
                            {
                                let _ = tx
                                    .send(Err(std::io::Error::new(
                                        std::io::ErrorKind::PermissionDenied,
                                        "revoked",
                                    )))
                                    .await;
                                return;
                            }
                            continue;
                        }
                        _ = tokio::time::sleep(delay) => {
                            delay_done = true;
                        }
                    }
                }
                if buffered.is_empty() {
                    let want = (stop - offset).min(READ_BUFFER_BYTES as u64) as usize;
                    // A slow provider must not delay the reaction to a revocation
                    // or a closed connection.
                    let read = tokio::select! {
                        biased;
                        _ = rev_rx.changed() => continue,
                        () = tx.closed() => return,
                        read = reader.read_at(offset, want) => read,
                    };
                    match read {
                        Ok(bytes) if !bytes.is_empty() => buffered = bytes,
                        // The length was already sent, so the only honest end is an
                        // aborted body.
                        failed => {
                            if let Err(err) = failed {
                                tracing::warn!(file_id = %file_id, error = %err, "media stream stopped");
                            }
                            let _ = tx
                                .send(Err(std::io::Error::other("media source failed")))
                                .await;
                            return;
                        }
                    }
                }
                let chunk = buffered.slice(..buffered.len().min(STREAM_CHUNK_BYTES));
                tokio::select! {
                    biased;
                    changed = rev_rx.changed() => {
                        if changed.is_err()
                            || !auth.is_session_active(&session_token)
                            || auth.is_file_blocked(file_id)
                        {
                            let _ = tx
                                .send(Err(std::io::Error::new(
                                    std::io::ErrorKind::PermissionDenied,
                                    "revoked",
                                )))
                                .await;
                            return;
                        }
                        // Unrelated revocation fired: retry reserve for the SAME chunk without advancing `offset`.
                    }
                    permit = tx.reserve() => {
                        let Ok(permit) = permit else {
                            return;
                        };
                        let authorized = match &authorize_now {
                            Some(check) => authorize_off_runtime(check, file_id).await,
                            None => true,
                        };
                        if !authorized
                            || !auth.is_session_active(&session_token)
                            || auth.is_file_blocked(file_id)
                        {
                            permit.send(Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "revoked")));
                            return;
                        }
                        offset += chunk.len() as u64;
                        buffered = buffered.slice(chunk.len()..);
                        permit.send(Ok(chunk));
                        break;
                    }
                }
            }
        }
    });

    let mut resp = Response::new(Body::from_stream(MediaChunkStream { rx }));
    *resp.status_mut() = status;
    let resp_headers = resp.headers_mut();
    apply_security_headers(resp_headers, file_id);
    if let Ok(cl) = HeaderValue::from_str(&content_len.to_string()) {
        resp_headers.insert(header::CONTENT_LENGTH, cl);
    }
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}"))
    {
        resp_headers.insert(header::CONTENT_RANGE, cr);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::DeploymentMode;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn canonical_revocation_without_watch_notification_stops_chunk_delivery() {
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1234".into(),
            expected_origin: "http://127.0.0.1:1234".into(),
            bootstrap_nonce: "once".into(),
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:1234"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:1234"),
        );
        let session = auth.bootstrap_windows(&headers, "once").unwrap();
        let checks = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&checks);
        let response = serve_bytes_with_range_checked(
            auth,
            session.token,
            FileId(1),
            Arc::new(vec![0; STREAM_CHUNK_BYTES * 3]),
            None,
            &headers,
            move |_| count.fetch_add(1, Ordering::SeqCst) < 2,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            axum::body::to_bytes(response.into_body(), STREAM_CHUNK_BYTES * 3)
                .await
                .is_err()
        );
        assert_eq!(checks.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn stalled_authorizer_fails_closed_off_the_runtime_thread() {
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1234".into(),
            expected_origin: "http://127.0.0.1:1234".into(),
            bootstrap_nonce: "once".into(),
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:1234"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:1234"),
        );
        let session = auth.bootstrap_windows(&headers, "once").unwrap();
        let started = std::time::Instant::now();
        // The current-thread runtime would be stalled if the check ran inline.
        let response = serve_bytes_with_range_checked(
            auth,
            session.token,
            FileId(1),
            Arc::new(vec![0; 8]),
            None,
            &headers,
            |_| {
                std::thread::sleep(AUTHORIZE_TIMEOUT * 4);
                true
            },
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(started.elapsed() < AUTHORIZE_TIMEOUT * 4);
    }
}
