use axum::{
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use bindiggity_contracts::FileId;
use bindiggity_engine::{
    catalog::{SqliteCatalog, generate_synthetic_corpus},
    storage::PrivateRootManager,
};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router,
    random_256bit_hex,
    range::{AUTHORIZE_TIMEOUT, STREAM_CHUNK_BYTES, serve_bytes_with_range_checked},
};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
// Shared helpers; not every one is exercised by this gate.
#[allow(dead_code)]
#[path = "support/phase6_http.rs"]
mod http;
use http::{Client, TempDir, send_http};

struct Fixture {
    client: Client,
    state: Arc<AppState>,
    server: tokio::task::JoinHandle<()>,
    _temp: TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
async fn fixture() -> Fixture {
    let tmp = TempDir::new("phase7_revocation");
    let root = Arc::new(PrivateRootManager::open(&tmp.0.join("root")).unwrap());
    let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
    catalog
        .ensure_provider_group_epoch("sim", "localhost", 563, "alt.test")
        .unwrap();
    catalog
        .ingest_batch(&generate_synthetic_corpus(6, 2))
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let host = addr.to_string();
    let origin = format!("http://{host}");
    let nonce = random_256bit_hex();
    let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
        expected_host: host.clone(),
        expected_origin: origin.clone(),
        bootstrap_nonce: nonce.clone(),
    });
    let state = AppState::new(catalog, auth, EventBus::new(64), MediaRegistry::new()).unwrap();
    let router = build_router(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let boot = send_http(
        addr,
        "POST",
        "/api/v1/auth/bootstrap",
        &[("Host", &host), ("Origin", &origin)],
        Some(json!({"nonce":nonce}).to_string().as_bytes()),
    )
    .await;
    let client = Client {
        addr,
        cookie: boot
            .header("set-cookie")
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .into(),
        csrf: boot.json()["csrf_token"].as_str().unwrap().into(),
    };
    state.attach_storage_and_pools(root, Vec::new()).unwrap();
    Fixture {
        client,
        state,
        server,
        _temp: tmp,
    }
}

/// Statuses of a full and a single-range read of `/api/v1/media/{id}`.
async fn media_statuses(c: &Client, id: i64) -> (u16, u16) {
    let path = format!("/api/v1/media/{id}");
    let full = c.get(&path).await.status;
    let ranged = c
        .request("GET", &path, None, Some("bytes=0-3"))
        .await
        .status;
    (full, ranged)
}

#[tokio::test]
async fn policy_sync_failure_denies_all_media_until_full_rebuild() {
    let f = fixture().await;
    let (c, auth) = (&f.client, &f.state.auth);
    f.state
        .media
        .insert_bytes(FileId(1), b"payload-one".to_vec());
    f.state
        .media
        .insert_bytes(FileId(2), b"payload-two".to_vec());
    assert_eq!(c.get("/api/v1/media/1").await.body, b"payload-one");
    assert_eq!(media_statuses(c, 1).await, (200, 206));
    assert_eq!(media_statuses(c, 2).await, (200, 206));

    auth.mark_policy_sync_failed();
    assert_eq!(media_statuses(c, 1).await, (403, 403));
    assert_eq!(media_statuses(c, 2).await, (403, 403));

    // Incremental deltas never clear the failed state, even when they unblock a file.
    auth.apply_blocked_file_delta(&[FileId(2)], &[FileId(1)]);
    auth.apply_blocked_file_delta(&[], &[FileId(2)]);
    assert!(auth.is_file_blocked(FileId(1)) && auth.is_file_blocked(FileId(2)));
    assert_eq!(media_statuses(c, 1).await, (403, 403));
    assert_eq!(media_statuses(c, 2).await, (403, 403));

    // A full rebuild clears it even when the rebuilt set equals the pre-failure set.
    auth.replace_blocked_files(Vec::<FileId>::new());
    assert_eq!(media_statuses(c, 1).await, (200, 206));
    assert_eq!(media_statuses(c, 2).await, (200, 206));

    auth.mark_policy_sync_failed();
    auth.replace_blocked_files([FileId(2)]);
    assert_eq!(media_statuses(c, 1).await, (200, 206));
    assert_eq!(media_statuses(c, 2).await, (403, 403));
}

type Revoke = fn(&AuthManager);

#[tokio::test]
async fn mid_stream_range_revocation_is_bounded() {
    let revocations: [(&str, Revoke); 3] = [
        ("sync_failed", |a: &AuthManager| a.mark_policy_sync_failed()),
        ("full_rebuild", |a: &AuthManager| {
            a.replace_blocked_files([FileId(1)])
        }),
        ("delta", |a: &AuthManager| {
            a.apply_blocked_file_delta(&[FileId(1)], &[])
        }),
    ];
    for (label, revoke) in revocations {
        let f = fixture().await;
        let c = &f.client;
        let size = 2 * 1024 * 1024; // ~6.4 s at 50 ms per 16 KiB chunk
        f.state
            .media
            .insert_throttled(FileId(1), vec![42; size], Duration::from_millis(50));
        let mut socket = TcpStream::connect(c.addr).await.unwrap();
        let request = format!(
            "GET /api/v1/media/1 HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nRange: bytes=0-\r\nConnection: close\r\n\r\n",
            c.addr, c.cookie
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut stream = BufReader::new(socket);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("HTTP/1.1 206 "), "{label}: {line}");
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        assert_eq!(stream.read_u8().await.unwrap(), 42);

        revoke(f.state.auth.as_ref());
        // Include any unread bytes from before the revocation in the upper bound.
        let mut tail = Vec::new();
        let result =
            tokio::time::timeout(Duration::from_millis(250), stream.read_to_end(&mut tail))
                .await
                .unwrap_or_else(|_| panic!("{label}: stream exceeded revocation deadline"));
        if let Err(err) = result {
            assert!(
                matches!(
                    err.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ),
                "{label}: {err}"
            );
        }
        assert!(
            tail.len() <= 65_536,
            "{label}: {} trailing bytes",
            tail.len()
        );
        assert!(1 + tail.len() < size, "{label}: full payload delivered");
        assert!(tail.iter().all(|&b| b == 42), "{label}");
        assert_eq!(c.get("/api/v1/media/1").await.status, 403, "{label}");

        // Only a successful full rebuild restores access.
        f.state.auth.replace_blocked_files(Vec::<FileId>::new());
        let resumed = c
            .request("GET", "/api/v1/media/1", None, Some("bytes=0-15"))
            .await;
        assert_eq!(resumed.status, 206, "{label}");
        assert_eq!(resumed.body, vec![42u8; 16], "{label}");
    }
}

/// Serves `len` bytes through the hybrid checked path on a fresh loopback session.
async fn serve_checked(
    len: usize,
    policy_sync_failed: bool,
    authorize: impl Fn(FileId) -> bool + Send + Sync + 'static,
) -> Response {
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
    let token = auth.bootstrap_windows(&headers, "once").unwrap().token;
    if policy_sync_failed {
        auth.mark_policy_sync_failed();
    }
    let bytes = Arc::new(vec![7; len]);
    serve_bytes_with_range_checked(auth, token, FileId(1), bytes, None, &headers, authorize).await
}

/// Counts checks; allows the first `allowed`, then blocks until the sender drops.
fn gated_authorizer(
    allowed: usize,
) -> (
    mpsc::Sender<()>,
    Arc<AtomicUsize>,
    impl Fn(FileId) -> bool + Send + Sync + 'static,
) {
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let check = move |_: FileId| {
        if count.fetch_add(1, Ordering::SeqCst) >= allowed {
            let _ = gate.lock().unwrap().recv();
        }
        true
    };
    (release, calls, check)
}

#[tokio::test]
async fn checked_range_authorizer_denial_panic_and_sync_failure_fail_closed() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let denied = serve_checked(64, false, move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        false
    })
    .await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(denied.headers()[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let panicked = serve_checked(64, false, |_| -> bool {
        panic!("authorizer panic must fail closed")
    })
    .await;
    assert_eq!(panicked.status(), StatusCode::FORBIDDEN);

    // A failed policy sync short-circuits before the catalog authorizer runs.
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let failed = serve_checked(64, true, move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        true
    })
    .await;
    assert_eq!(failed.status(), StatusCode::FORBIDDEN);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn stalled_checked_authorizer_times_out_closed_before_and_mid_stream() {
    // Before headers: the very first check stalls on the current-thread runtime.
    let (release, calls, check) = gated_authorizer(0);
    let started = Instant::now();
    let response = serve_checked(8, false, check).await;
    let elapsed = started.elapsed();
    drop(release);
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        elapsed >= AUTHORIZE_TIMEOUT && elapsed < AUTHORIZE_TIMEOUT * 8,
        "{elapsed:?}"
    );

    // Mid-stream: the initial check passes, the first per-chunk check stalls.
    let (release, calls, check) = gated_authorizer(1);
    let total = STREAM_CHUNK_BYTES * 8;
    let response = serve_checked(total, false, check).await;
    assert_eq!(response.status(), StatusCode::OK);
    let started = Instant::now();
    let body = axum::body::to_bytes(response.into_body(), total).await;
    let elapsed = started.elapsed();
    drop(release);
    assert!(body.is_err(), "stalled authorizer must abort the body");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(elapsed < AUTHORIZE_TIMEOUT * 8, "{elapsed:?}");
}
