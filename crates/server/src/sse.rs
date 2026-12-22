//! Authenticated SSE event stream with monotonic IDs, `Last-Event-ID` replay,
//! `resync_required` eviction/lag notifications, and immediate revocation termination.

use crate::auth::AuthManager;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_core::Stream;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::sync::{mpsc, watch};

#[derive(Clone, Debug)]
pub struct SseEvent {
    pub id: u64,
    pub event: String,
    pub data: String,
}

impl SseEvent {
    pub fn to_wire_bytes(&self) -> Bytes {
        Bytes::from(format!(
            "id: {}\nevent: {}\ndata: {}\n\n",
            self.id, self.event, self.data
        ))
    }
}

struct EventBusInner {
    next_id: u64,
    capacity: usize,
    retained: VecDeque<SseEvent>,
    subscribers: Vec<mpsc::Sender<SseEvent>>,
}

pub struct EventBus {
    inner: Mutex<EventBusInner>,
}

enum Subscription {
    Ready {
        replay: Vec<SseEvent>,
        rx: mpsc::Receiver<SseEvent>,
    },
    Resync {
        latest_id: u64,
        rx: mpsc::Receiver<SseEvent>,
    },
}

impl EventBus {
    pub fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(EventBusInner {
                next_id: 0,
                capacity: capacity.max(1),
                retained: VecDeque::new(),
                subscribers: Vec::new(),
            }),
        })
    }

    pub fn latest_id(&self) -> u64 {
        self.inner.lock().expect("event bus lock").next_id
    }

    pub fn publish(&self, event: impl Into<String>, payload: Value) -> u64 {
        let mut inner = self.inner.lock().expect("event bus lock");
        inner.next_id += 1;
        let sse = SseEvent {
            id: inner.next_id,
            event: event.into(),
            data: payload.to_string(),
        };
        inner.retained.push_back(sse.clone());
        while inner.retained.len() > inner.capacity {
            inner.retained.pop_front();
        }
        // Drop both disconnected and lagged subscribers so slow readers see `resync_required` instead of silent drops.
        inner
            .subscribers
            .retain(|tx| tx.try_send(sse.clone()).is_ok());
        sse.id
    }

    fn subscribe(&self, last_event_id: Option<&str>) -> Subscription {
        let mut inner = self.inner.lock().expect("event bus lock");
        let (tx, rx) = mpsc::channel(inner.capacity.max(32));
        inner.subscribers.push(tx);

        let Some(raw) = last_event_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Subscription::Ready {
                replay: Vec::new(),
                rx,
            };
        };
        let Ok(requested) = raw.parse::<u64>() else {
            return Subscription::Resync {
                latest_id: inner.next_id,
                rx,
            };
        };

        let first_needed = requested.saturating_add(1);
        let earliest_retained = inner.retained.front().map(|e| e.id);
        let needs_resync = if requested > inner.next_id {
            true
        } else if requested == inner.next_id {
            false
        } else {
            earliest_retained.is_none_or(|earliest| first_needed < earliest)
        };

        if needs_resync {
            Subscription::Resync {
                latest_id: inner.next_id,
                rx,
            }
        } else {
            let replay = inner
                .retained
                .iter()
                .filter(|e| e.id > requested)
                .cloned()
                .collect();
            Subscription::Ready { replay, rx }
        }
    }
}

struct SseResponseStream {
    rx: mpsc::Receiver<Result<Bytes, Infallible>>,
    auth: Arc<AuthManager>,
    session_token: String,
    revoked_emitted: bool,
}

impl Stream for SseResponseStream {
    type Item = Result<Bytes, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.revoked_emitted {
            return Poll::Ready(None);
        }
        if !self.auth.is_session_active(&self.session_token) {
            self.revoked_emitted = true;
            return Poll::Ready(Some(Ok(Bytes::from(
                "event: revoked\ndata: {\"reason\":\"session_revoked\"}\n\n",
            ))));
        }
        self.rx.poll_recv(cx)
    }
}

pub fn stream_events(
    auth: Arc<AuthManager>,
    bus: Arc<EventBus>,
    session_token: String,
    headers: &HeaderMap,
) -> Response {
    let last_id = headers.get("last-event-id").and_then(|v| v.to_str().ok());
    let sub = bus.subscribe(last_id);
    let mut rev_rx: watch::Receiver<u64> = auth.subscribe_revocation();

    // Capacity 1 keeps queued backlog minimal; `SseResponseStream::poll_next` preempts immediately on revocation.
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(1);
    let auth_for_stream = auth.clone();
    let token_for_stream = session_token.clone();
    let bus_for_lag = bus.clone();

    tokio::spawn(async move {
        match sub {
            Subscription::Ready {
                replay,
                rx: mut bus_rx,
            } => {
                for ev in replay {
                    if !send_checked(&auth, &session_token, &mut rev_rx, &tx, ev.to_wire_bytes())
                        .await
                    {
                        return;
                    }
                }
                forward_live_events(
                    auth,
                    bus_for_lag,
                    &session_token,
                    &mut bus_rx,
                    &mut rev_rx,
                    tx,
                )
                .await;
            }
            Subscription::Resync {
                latest_id,
                rx: mut bus_rx,
            } => {
                let resync_msg = Bytes::from(format!(
                    "id: {latest_id}\nevent: resync_required\ndata: {}\n\n",
                    json!({ "latest_id": latest_id })
                ));
                if !send_checked(&auth, &session_token, &mut rev_rx, &tx, resync_msg).await {
                    return;
                }
                forward_live_events(
                    auth,
                    bus_for_lag,
                    &session_token,
                    &mut bus_rx,
                    &mut rev_rx,
                    tx,
                )
                .await;
            }
        }
    });

    let mut resp = Response::new(Body::from_stream(SseResponseStream {
        rx,
        auth: auth_for_stream,
        session_token: token_for_stream,
        revoked_emitted: false,
    }));
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    resp
}

async fn send_checked(
    auth: &AuthManager,
    session_token: &str,
    rev_rx: &mut watch::Receiver<u64>,
    tx: &mpsc::Sender<Result<Bytes, Infallible>>,
    bytes: Bytes,
) -> bool {
    loop {
        if !auth.is_session_active(session_token) {
            let _ = tx.try_send(Ok(Bytes::from(
                "event: revoked\ndata: {\"reason\":\"session_revoked\"}\n\n",
            )));
            return false;
        }
        tokio::select! {
            biased;
            changed = rev_rx.changed() => {
                if changed.is_err() || !auth.is_session_active(session_token) {
                    let _ = tx
                        .try_send(Ok(Bytes::from(
                            "event: revoked\ndata: {\"reason\":\"session_revoked\"}\n\n",
                        )));
                    return false;
                }
            }
            permit = tx.reserve() => {
                let Ok(permit) = permit else {
                    return false;
                };
                permit.send(Ok(bytes));
                return true;
            }
        }
    }
}

/// Silence after which an event stream sends a comment.
const KEEP_ALIVE: std::time::Duration = std::time::Duration::from_secs(15);

async fn forward_live_events(
    auth: Arc<AuthManager>,
    bus: Arc<EventBus>,
    session_token: &str,
    bus_rx: &mut mpsc::Receiver<SseEvent>,
    rev_rx: &mut watch::Receiver<u64>,
    tx: mpsc::Sender<Result<Bytes, Infallible>>,
) {
    loop {
        tokio::select! {
            biased;
            _ = tx.closed() => {
                break;
            }
            changed = rev_rx.changed() => {
                if changed.is_err() || !auth.is_session_active(session_token) {
                    let _ = tx.try_send(Ok(Bytes::from(
                        "event: revoked\ndata: {\"reason\":\"session_revoked\"}\n\n",
                    )));
                    break;
                }
            }
            // Comment lines keep idle streams alive through reverse proxies and
            // surface dead clients. EventSource ignores them.
            _ = tokio::time::sleep(KEEP_ALIVE) => {
                let ping = Bytes::from_static(b": keep-alive\n\n");
                if !send_checked(&auth, session_token, rev_rx, &tx, ping).await {
                    break;
                }
            }
            maybe_ev = bus_rx.recv() => {
                let Some(ev) = maybe_ev else {
                    // Subscriber lagged or bus closed while session active -> signal `resync_required`.
                    if auth.is_session_active(session_token) {
                        let latest_id = bus.latest_id();
                        let _ = tx.try_send(Ok(Bytes::from(format!(
                            "id: {latest_id}\nevent: resync_required\ndata: {}\n\n",
                            json!({ "latest_id": latest_id, "reason": "lagged" })
                        ))));
                    }
                    break;
                };
                if !send_checked(&auth, session_token, rev_rx, &tx, ev.to_wire_bytes()).await {
                    break;
                }
            }
        }
    }
}

pub fn unauthorized_sse_response(status: StatusCode, body: String) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::DeploymentMode;

    #[tokio::test(start_paused = true)]
    async fn idle_stream_sends_keep_alive_comments() {
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "localhost".into(),
            expected_origin: "http://localhost".into(),
            bootstrap_nonce: "nonce".into(),
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost"));
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://localhost"));
        let session = auth.bootstrap_windows(&headers, "nonce").unwrap();
        let bus = EventBus::new(4);
        let (_sender, mut events) = mpsc::channel(1);
        let mut revocation = auth.subscribe_revocation();
        let (tx, mut rx) = mpsc::channel(1);
        let start = tokio::time::Instant::now();
        let stream = forward_live_events(
            auth.clone(),
            bus,
            &session.token,
            &mut events,
            &mut revocation,
            tx,
        );
        let pings = async {
            for n in 1..=2 {
                assert_eq!(rx.recv().await.unwrap().unwrap(), ": keep-alive\n\n");
                assert_eq!(start.elapsed(), KEEP_ALIVE * n);
            }
            drop(rx);
        };
        tokio::join!(stream, pings);
    }
}
