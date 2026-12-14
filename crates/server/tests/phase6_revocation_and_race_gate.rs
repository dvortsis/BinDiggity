use image::{ImageBuffer, ImageFormat, Rgb};
use schmooze_contracts::FileId;
use schmooze_desktop::worker_broker::WorkerBroker;
use schmooze_engine::{
    catalog::{SqliteCatalog, generate_synthetic_corpus},
    jobs::coordinator::Coordinator,
    storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager},
};
use schmooze_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
use serde_json::{Value, json};
use std::{fs, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use uuid::Uuid;
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "schmooze_phase6_gate_{label}_{}_{}",
            std::process::id(),
            Uuid::new_v4()
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "invalid json ({e}) for status {}: {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

async fn send_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let payload = body.unwrap_or(&[]);
    let mut req = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        ));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    if !payload.is_empty() {
        stream.write_all(payload).await.unwrap();
    }
    stream.flush().await.unwrap();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head_text = String::from_utf8_lossy(&raw[..head_end]);
    let mut lines = head_text.split("\r\n");
    let status: u16 = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    HttpResponse {
        status,
        headers,
        body: raw[head_end + 4..].to_vec(),
    }
}

struct Client {
    addr: SocketAddr,
    cookie: String,
    csrf: String,
}
impl Client {
    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        range: Option<&str>,
    ) -> HttpResponse {
        let host = self.addr.to_string();
        let origin = format!("http://{host}");
        let mut headers = vec![
            ("Host", host.as_str()),
            ("Origin", origin.as_str()),
            ("Cookie", &self.cookie),
            ("X-CSRF-Token", &self.csrf),
        ];
        if let Some(range) = range {
            headers.push(("Range", range));
        }
        send_http(
            self.addr,
            method,
            path,
            &headers,
            body.map(|v| v.to_string()).as_deref().map(str::as_bytes),
        )
        .await
    }
    async fn get(&self, path: &str) -> HttpResponse {
        self.request("GET", path, None, None).await
    }
    async fn post(&self, path: &str, body: Value) -> HttpResponse {
        self.request("POST", path, Some(body), None).await
    }
}

struct Fixture {
    client: Client,
    state: Arc<AppState>,
    root: Arc<PrivateRootManager>,
    server: tokio::task::JoinHandle<()>,
    _temp: TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
async fn fixture() -> Fixture {
    let tmp = TempDir::new("transport");
    let root = Arc::new(PrivateRootManager::open(&tmp.0.join("root")).unwrap());
    let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
    catalog
        .ensure_provider_group_epoch("sim", "localhost", 563, "alt.test")
        .unwrap();
    catalog
        .ingest_batch(&generate_synthetic_corpus(6, 1))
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
    let state = AppState::new(
        catalog.clone(),
        auth,
        EventBus::new(64),
        MediaRegistry::new(),
    )
    .unwrap();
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

    state.attach_storage_and_pools(root.clone(), Vec::new());
    Fixture {
        client,
        state,
        root,
        server,
        _temp: tmp,
    }
}

#[tokio::test]
async fn live_transport_revocation_bound() {
    for route in ["auth/logout", "files/1/block", "policies"] {
        let f = fixture().await;
        let c = &f.client;
        let size = 2 * 1024 * 1024;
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
        assert!(line.starts_with("HTTP/1.1 206 "), "{line}");
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        assert_eq!(stream.read_u8().await.unwrap(), 42);
        let body = if route == "policies" {
            let filename = generate_synthetic_corpus(6, 1).remove(0).filename.unwrap();
            json!({"axis":"block","target_kind":"predicate","predicate_json":json!({"node":"leaf","value":{"op":"eq","field":"filename","value":filename}}).to_string()})
        } else {
            json!({})
        };
        assert_eq!(c.post(&format!("/api/v1/{route}"), body).await.status, 200);
        // Include any unread bytes from before the acknowledgement in the upper bound.
        let mut tail = Vec::new();
        let result =
            tokio::time::timeout(Duration::from_millis(250), stream.read_to_end(&mut tail))
                .await
                .expect("stream exceeded revocation deadline");
        if let Err(err) = result {
            assert!(
                matches!(
                    err.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ),
                "{err}"
            );
        }
        assert!(
            tail.len() <= 65_536,
            "{route}: {} trailing bytes",
            tail.len()
        );
        assert!(tail.iter().all(|&b| b == 42));
        let status = c.get("/api/v1/media/1").await.status;
        assert_eq!(status, if route == "auth/logout" { 401 } else { 403 });
    }
}

#[tokio::test]
async fn concurrent_png_preview_thumbnail_download_and_purge() {
    let f = fixture().await;
    let c = &f.client;
    Coordinator(&f.state.catalog)
        .set_switch("offline_mode", true, None)
        .unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    ImageBuffer::from_fn(256, 256, |x, y| Rgb([x as u8, y as u8, 42u8]))
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    FilesystemIntentManager::new(&f.root, &f.state.catalog)
        .publish(
            FileId(1),
            DestinationRoot::Cache,
            "original.png",
            png.as_slice(),
        )
        .unwrap();
    let exe = std::env::current_exe().unwrap();
    let worker = exe.parent().unwrap().parent().unwrap().join(format!(
        "schmooze-media-worker{}",
        std::env::consts::EXE_SUFFIX
    ));
    let available = worker.is_file();
    if available {
        f.state
            .attach_thumbnail_decoder(Arc::new(WorkerBroker::new(&worker).unwrap()));
    }
    let (media, thumb, download, purge) = tokio::join!(
        c.get("/api/v1/media/1"),
        c.get("/api/v1/media/1/thumbnail?edge=128"),
        c.post(
            "/api/v1/downloads",
            json!({"file_id":"1","dest_rel_path":"result.png"})
        ),
        c.post("/api/v1/cache/purge", json!({}))
    );
    assert_eq!(media.status, 200);
    assert_eq!(media.body, png);
    assert_eq!(
        download.status,
        200,
        "{}",
        String::from_utf8_lossy(&download.body)
    );
    assert_eq!(purge.status, 200);
    assert_eq!(
        f.state
            .catalog
            .get_local_copy_for_path(FileId(1), "downloads/result.png")
            .unwrap()
            .as_deref(),
        Some("downloads/result.png")
    );
    assert_eq!(
        blake3::hash(&fs::read(f.root.path().join("downloads/result.png")).unwrap()),
        blake3::hash(&png)
    );
    let after = c.get("/api/v1/media/1").await;
    assert_eq!(after.status, 200);
    assert_eq!(after.body, png);
    if available {
        assert_eq!(
            thumb.status,
            200,
            "{}",
            String::from_utf8_lossy(&thumb.body)
        );
        let decoded = image::load_from_memory_with_format(&thumb.body, ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (128, 128));
    } else {
        assert_eq!(thumb.status, 503);
        eprintln!("Worker binary absent: thumbnail endpoint returned unavailable");
    }
}
