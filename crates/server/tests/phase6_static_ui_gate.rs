use axum::http::{HeaderMap, header};
use bindiggity_contracts::{ContentType, FileId};
use bindiggity_engine::{
    catalog::{IngestRecord, SqliteCatalog},
    jobs::{JobKind, JobState, JobStore},
};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router_with_static_ui,
};
use std::{fs, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

struct Server {
    state: Arc<AppState>,
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("phase6-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Server {
    async fn new(dir: &Directory) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: addr.to_string(),
            expected_origin: format!("http://{addr}"),
            bootstrap_nonce: "test".into(),
        });
        let catalog = Arc::new(SqliteCatalog::open(&dir.0).unwrap());
        let state = AppState::new(catalog, auth, EventBus::new(32), MediaRegistry::new()).unwrap();
        let dist = dir.0.join("dist");
        fs::create_dir(&dist).unwrap();
        fs::write(dist.join("index.html"), "test index").unwrap();
        let app = build_router_with_static_ui(state.clone(), Some(dist));
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { state, addr, task }
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        body: &str,
    ) -> (u16, String, String) {
        self.request_with_host(method, path, &self.addr.to_string(), headers, body)
            .await
    }

    async fn request_with_host(
        &self,
        method: &str,
        path: &str,
        host: &str,
        headers: &str,
        body: &str,
    ) -> (u16, String, String) {
        let mut socket = TcpStream::connect(self.addr).await.unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{headers}\r\n{body}",
            body.len()
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (
            head.split_whitespace().nth(1).unwrap().parse().unwrap(),
            head.to_owned(),
            body.to_owned(),
        )
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn static_assets_spa_and_api_namespace() {
    let dir = Directory::new();
    let server = Server::new(&dir).await;
    let dist = dir.0.join("dist");
    fs::write(dist.join("app.mjs"), "export default 7").unwrap();
    fs::write(dir.0.join("private.txt"), "outside").unwrap();
    for path in ["/", "/sets/123"] {
        let (status, headers, body) = server.request("GET", path, "", "").await;
        assert_eq!(status, 200);
        assert_eq!(body, "test index");
        let headers = headers.to_ascii_lowercase();
        for header in [
            "content-security-policy: default-src 'self'; img-src 'self' data: blob:; media-src 'self'; frame-src https://ko-fi.com; style-src 'self' 'unsafe-inline'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
            "x-content-type-options: nosniff",
            "x-frame-options: deny",
            "referrer-policy: no-referrer",
            "cache-control: no-store",
            "content-type: text/html; charset=utf-8",
        ] {
            assert!(headers.lines().any(|line| line == header), "{header}");
        }
    }
    for (method, path) in [
        ("GET", "/"),
        ("HEAD", "/"),
        ("GET", "/app.mjs"),
        ("GET", "/api/unknown"),
    ] {
        let (status, _, _) = server
            .request_with_host(method, path, "foreign.example", "", "")
            .await;
        assert_eq!(status, 403, "{method} {path}");
    }
    let (status, _, body) = server.request("HEAD", "/", "", "").await;
    assert_eq!(status, 200);
    assert!(body.is_empty());
    assert_eq!(
        server
            .request("GET", "/", "Origin: https://foreign.example\r\n", "")
            .await
            .0,
        403
    );
    let origin = format!("Origin: http://{}\r\n", server.addr);
    assert_eq!(
        server.request("POST", "/index.html", &origin, "").await.0,
        405
    );
    let (status, headers, body) = server.request("GET", "/app.mjs?v=1", "", "").await;
    assert_eq!(status, 200);
    assert!(headers.contains("text/javascript"));
    assert_eq!(body, "export default 7");
    for path in [
        "/%2e%2e/etc/passwd",
        "/../Cargo.toml",
        "/../private.txt",
        "/missing.js",
    ] {
        assert_eq!(server.request("GET", path, "", "").await.0, 404, "{path}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.0.join("private.txt"), dist.join("outside.txt")).unwrap();
        assert_eq!(server.request("GET", "/outside.txt", "", "").await.0, 404);
    }
    let (status, headers, body) = server.request("GET", "/api/v1/nonexistent", "", "").await;
    assert_eq!(status, 404);
    assert!(headers.contains("application/json"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"error":"not_found","message":"unknown api route"})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn policy_sync_from_concurrent_requests_and_completed_refresh() {
    let dir = Directory::new();
    let server = Server::new(&dir).await;
    let s = &server.state;
    let (_, _, epoch_id) = s
        .catalog
        .ensure_provider_group_epoch("p", "news.example", 563, "alt.test")
        .unwrap();
    let records = (1..=10)
        .map(|id| IngestRecord {
            message_id: Some(format!("<{id}@example.test>")),
            subject: format!("photo {id}"),
            sender: None,
            post_date_utc: None,
            declared_bytes: Some(10),
            epoch_id,
            article_number: id,
            observed_at_utc: 1000,
            file_id: FileId(id),
            filename: Some(format!("{id}.jpg")),
            content_type: ContentType::Photos,
            known_bytes: Some(10),
            part_number: 1,
            range_start: 0,
            range_end: 10,
        })
        .collect::<Vec<_>>();
    s.catalog.ingest_batch(&records).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, server.addr.to_string().parse().unwrap());
    headers.insert(
        header::ORIGIN,
        format!("http://{}", server.addr).parse().unwrap(),
    );
    let session = s.auth.bootstrap_windows(&headers, "test").unwrap();
    let headers = format!(
        "Origin: http://{}\r\nCookie: {}={}\r\nX-CSRF-Token: {}\r\n",
        server.addr,
        s.auth.cookie_name(),
        session.token,
        session.csrf_token
    );
    for id in 1..=8 {
        let path = format!("/api/v1/files/{id}/block");
        let (block, sync) = tokio::join!(
            server.request("POST", &path, &headers, ""),
            server.request(
                "POST",
                "/api/v1/policies",
                &headers,
                r#"{"axis":"hide","target_kind":"logical_file","target_id":"9"}"#
            )
        );
        assert_eq!(block.0, 200, "{}", block.2);
        assert_eq!(sync.0, 200, "{}", sync.2);
        assert!((1..=id).all(|i| s.auth.is_file_blocked(FileId(i))));
    }

    let id = FileId(10);
    s.catalog.record_personal_block(id).unwrap();
    s.media.insert_bytes(id, vec![42]);
    // The saved rule counts at once, and the job lets go of what is in memory.
    assert!(s.auth.is_file_blocked(id) && s.media.get(id).is_some());
    let store = JobStore(&s.catalog);
    let job = store
        .enqueue(JobKind::GroupingRefresh, "{}", None, 1)
        .unwrap();
    let runner = s.start_job_runner();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match store.get(job).unwrap().unwrap().state {
                JobState::Queued | JobState::Running => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                state => {
                    assert_eq!(state, JobState::Succeeded);
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(s.auth.is_file_blocked(id));
    assert!(s.media.get(id).is_none());
    runner.abort();
    let _ = runner.await;
}
