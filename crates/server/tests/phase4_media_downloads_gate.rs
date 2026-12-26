//! Phase 4 HTTP/SSE gate with live TLS providers, private storage and an OS-sandboxed decoder.
use bindiggity_contracts::{EpochId, FileId, GroupId, ProviderEndpointId};
use bindiggity_desktop::worker_broker::WorkerBroker;
use bindiggity_engine::{
    catalog::SqliteCatalog,
    nntp::{Endpoint, Pool, Selector},
    reconstruction::{MimePayload, decode_mime},
    storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager},
};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimFault, SimGroup, SimHandle, SimServer};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
use image::{ImageBuffer, ImageFormat, Rgb};
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use serde_json::{Value, json};
use std::{fs, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "bindiggity_phase4_gate_{label}_{}_{}",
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
    async fn succeeded(&self, id: &Value) {
        let path = format!("/api/v1/jobs/{}", id.as_str().unwrap());
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let job = self.get(&path).await.json();
                match job["state"].as_str() {
                    Some("succeeded") => break,
                    Some("queued" | "running") => {
                        tokio::time::sleep(Duration::from_millis(15)).await
                    }
                    _ => panic!("unexpected job: {job}"),
                }
            }
        })
        .await
        .unwrap();
    }
}

fn pool(id: ProviderEndpointId, sim: &SimHandle, port: u16) -> Arc<Pool> {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(sim.cert_der.clone()))
        .unwrap();
    Arc::new(
        Pool::new(
            Endpoint {
                id,
                host: "127.0.0.1".into(),
                port,
                server_name: "localhost".into(),
                roots,
                credentials: None,
                compress: false,
            },
            2.try_into().unwrap(),
        )
        .unwrap(),
    )
}

fn article(number: u64, name: &str, len: usize, lines: Vec<String>) -> SimArticle {
    SimArticle {
        article_number: number,
        message_id: format!("<{number}@test>"),
        subject: format!("Collection - {name} [1/1]"),
        from: "poster@test".into(),
        date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
        declared_bytes: len as u64,
        raw_body_lines: lines,
    }
}

const DOWNLOAD_BYTES: &[u8] = b"0123456789-ABCDEFGHIJKLMNOPQRST";

struct Fixture {
    client: Client,
    state: Arc<AppState>,
    root: Arc<PrivateRootManager>,
    preview: FileId,
    download: FileId,
    png: Vec<u8>,
    primary: SimHandle,
    endpoint: ProviderEndpointId,
    group_id: GroupId,
    epoch_id: EpochId,
    _fill: SimHandle,
    runner: tokio::task::JoinHandle<()>,
    server: tokio::task::JoinHandle<()>,
    _temp: TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.runner.abort();
        self.server.abort();
    }
}

async fn fixture() -> Fixture {
    let tmp = TempDir::new("media");
    let root = Arc::new(PrivateRootManager::open(&tmp.0.join("root")).unwrap());
    let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
    let mut encoded = std::io::Cursor::new(Vec::new());
    ImageBuffer::from_fn(128, 128, |x, y| Rgb([x as u8, y as u8, 42u8]))
        .write_to(&mut encoded, ImageFormat::Png)
        .unwrap();
    let png = encoded.into_inner();
    // SimArticle carries UTF-8 BODY lines. Post the binary PNG as MIME quoted-printable.
    let mut mime = vec![
        "Content-Type: image/png".into(),
        "Content-Transfer-Encoding: quoted-printable".into(),
        String::new(),
    ];
    for chunk in png.chunks(24) {
        use std::fmt::Write;
        let mut line = String::new();
        for b in chunk {
            write!(line, "={b:02X}").unwrap();
        }
        line.push('=');
        mime.push(line);
    }
    let bytes = DOWNLOAD_BYTES;
    let yenc = vec![
        format!("=ybegin line=128 size={} name=fill.jpg", bytes.len()),
        bytes.iter().map(|b| char::from(b + 42)).collect(),
        format!(
            "=yend size={} crc32={:08x}",
            bytes.len(),
            crc32fast::hash(bytes)
        ),
    ];
    let group_name = "alt.binaries.photos";
    let group = SimGroup {
        name: group_name.into(),
        articles: [
            (1, article(1, "preview.png", png.len(), mime)),
            (2, article(2, "fill.jpg", bytes.len(), yenc)),
        ]
        .into(),
    };
    let config = SimConfig {
        groups: [(group_name.into(), group)].into(),
        ..Default::default()
    };
    let primary = SimServer::start(SimConfig {
        fault: Some(SimFault::DropConnectionOnCommand("BODY".into())),
        ..config.clone()
    })
    .await
    .unwrap();
    let fill = SimServer::start(config).await.unwrap();
    let (endpoint, group_id, epoch_id) = catalog
        .ensure_provider_group_epoch("primary", "127.0.0.1", primary.addr.port(), group_name)
        .unwrap();
    let fill_pool = pool(ProviderEndpointId(2), &fill, fill.addr.port());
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
    // A slow machine must not turn the answers into work that goes on.
    state
        .works
        .answer_within(std::time::Duration::from_secs(60));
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
    let unavailable = client
        .post("/api/v1/downloads", json!({"file_id":"1"}))
        .await;
    assert_eq!(unavailable.status, 503);
    assert_eq!(
        unavailable.header("cache-control"),
        Some("private, no-store")
    );
    assert_eq!(
        unavailable.header("x-content-type-options"),
        Some("nosniff")
    );
    assert_eq!(
        client.get("/api/v1/media/1/thumbnail?edge=64").await.status,
        503
    );
    state
        .attach_storage_and_pools(
            root.clone(),
            vec![
                pool(endpoint, &primary, primary.addr.port()),
                fill_pool.clone(),
            ],
        )
        .unwrap();
    let runner = state.start_job_runner();
    let crawl = client.post("/api/v1/jobs",json!({"kind":"header_crawl","payload":{"group_name":group_name,"group_id":group_id,"epoch_id":epoch_id,"chunk_size":2}})).await;
    assert_eq!(crawl.status, 201);
    client.succeeded(&crawl.json()["job_id"]).await;
    let files = client
        .post(
            "/api/v1/query",
            json!({
                "ast": {
                    "semantic_version": 1,
                    "content_type": "photos",
                    "projection": "files",
                    "scope": {"scope":"followed_groups"},
                    "hierarchy_keys": [],
                    "sort_keys": [],
                    "include_singletons_in_sets": true,
                    "hide_known_incomplete": false,
                    "evaluated_at_utc_secs": 1797163200,
                    "timezone_offset_secs": 0,
                    "page_size": 10
                }
            }),
        )
        .await
        .json();
    let id = |name: &str| -> FileId {
        files["items"]
            .as_array()
            .unwrap_or_else(|| panic!("{files}"))
            .iter()
            .find(|f| f["display_filename"] == name)
            .unwrap()["file_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    };
    let preview = id("preview.png");
    let download = id("fill.jpg");

    // Reconstruct the posted MIME article into a verified local copy for the media coordinator.
    let mut conn = fill_pool.acquire().await.unwrap();
    let mut body = conn.body(Selector::MessageId("<1@test>")).await.unwrap();
    let mut raw = Vec::new();
    while let Some(line) = body.next_line().await.unwrap() {
        raw.extend(line);
        raw.extend(b"\r\n");
    }
    let MimePayload::Binary(decoded) = &decode_mime(&raw).unwrap()[0].payload else {
        panic!("expected binary MIME image")
    };
    assert_eq!(decoded, &png);
    FilesystemIntentManager::new(&root, &catalog)
        .publish(
            preview,
            DestinationRoot::Cache,
            "preview.png",
            decoded.as_slice(),
        )
        .unwrap();
    conn.quit().await.unwrap();
    Fixture {
        client,
        state,
        root,
        preview,
        download,
        png,
        primary,
        endpoint,
        group_id,
        epoch_id,
        _fill: fill,
        runner,
        server,
        _temp: tmp,
    }
}

#[tokio::test]
async fn sandboxed_thumbnail_range_and_cache_gate() {
    let fixture = fixture().await;
    let Fixture {
        client,
        state,
        preview,
        png,
        ..
    } = &fixture;
    let worker = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!(
            "bindiggity-media-worker{}",
            std::env::consts::EXE_SUFFIX
        ));
    state.attach_thumbnail_decoder(Arc::new(WorkerBroker::new(&worker).unwrap()));

    let path = format!("/api/v1/media/{preview}");
    let thumb = format!("{path}/thumbnail?edge=64");
    let stats = "/api/v1/cache/stats";
    let (a, b, c, d) = tokio::join!(
        client.get(&path),
        client.get(&path),
        client.get(&path),
        client.get(&path)
    );
    for r in [a, b, c, d] {
        assert_eq!(r.status, 200);
        assert_eq!(&r.body, png);
    }
    assert_eq!(client.get(stats).await.json()["payload_entries"], 1);
    let range = client.request("GET", &path, None, Some("bytes=0-15")).await;
    assert_eq!(range.status, 206);
    assert_eq!(range.body, &png[..16]);
    let thumbnail = client.get(&thumb).await;
    assert_eq!(
        thumbnail.status,
        200,
        "{}",
        String::from_utf8_lossy(&thumbnail.body)
    );
    assert_eq!(thumbnail.header("content-type"), Some("image/jpeg"));
    assert_eq!(thumbnail.header("cache-control"), Some("private, no-store"));
    assert_eq!(
        thumbnail.header("content-security-policy"),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(thumbnail.header("x-content-type-options"), Some("nosniff"));
    let im = image::load_from_memory_with_format(&thumbnail.body, ImageFormat::Jpeg).unwrap();
    assert!(im.width() <= 64 && im.height() <= 64);
    assert_eq!(
        client
            .get(&format!("{path}/thumbnail?edge=999"))
            .await
            .status,
        400
    );
    let populated = client.get(stats).await.json();
    assert_eq!(populated["thumbnail_entries"], 1);
    assert_eq!(populated["thumbnail_bytes"], thumbnail.body.len());
    assert_eq!(populated["thumbnail_disk_entries"], 1);
    assert_eq!(populated["thumbnail_disk_bytes"], thumbnail.body.len());
    assert_eq!(populated["payload_bytes"], png.len());
    let purge_resp = client.post("/api/v1/cache/purge", json!({})).await;
    assert_eq!(purge_resp.status, 200);
    assert_eq!(purge_resp.json()["stats"]["payload_bytes"], 0);
    assert_eq!(purge_resp.json()["stats"]["thumbnail_bytes"], 0);
    let empty = client.get(stats).await.json();
    for k in [
        "thumbnail_bytes",
        "payload_bytes",
        "thumbnail_entries",
        "thumbnail_disk_bytes",
        "thumbnail_disk_entries",
        "payload_entries",
    ] {
        assert_eq!(empty[k], 0);
    }
    assert_eq!(client.get(&thumb).await.status, 200);
    let block = client
        .post(&format!("/api/v1/files/{preview}/block"), json!({}))
        .await;
    assert_eq!(block.status, 200);
    assert_eq!(block.header("cache-control"), Some("private, no-store"));
    assert_eq!(block.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(client.get(stats).await.json(), empty);
    assert_eq!(client.get(&path).await.status, 403);
    assert_eq!(client.get(&thumb).await.status, 403);
    let downloads = "/api/v1/downloads";
    assert_eq!(
        client
            .post(downloads, json!({"file_id":preview}))
            .await
            .status,
        403
    );
}

#[tokio::test]
async fn primary_fill_download_and_events_gate() {
    let fixture = fixture().await;
    let Fixture {
        client,
        root,
        download,
        ..
    } = &fixture;
    let addr = client.addr;
    let host = addr.to_string();
    let bytes = DOWNLOAD_BYTES;
    let downloads = "/api/v1/downloads";
    // Exercise a cold HTTP payload retrieval directly through both providers.
    let path = format!("/api/v1/media/{download}");
    let retrieved = client.get(&path).await;
    assert_eq!(retrieved.status, 200);
    assert_eq!(retrieved.body, bytes);
    for invalid in ["../outside", "a/.inflight/b", "a\\b", "x/CON.txt", ""] {
        assert_eq!(
            client
                .post(
                    downloads,
                    json!({"file_id":download,"dest_rel_path":invalid})
                )
                .await
                .status,
            400
        );
    }
    let manifest = client
        .post(
            "/api/v1/selections",
            json!({"file_ids":[download],"action_kind":"download"}),
        )
        .await;
    assert_eq!(manifest.status, 201);
    // Distinct destinations exercise single-file and manifest publication without overwriting.
    for (request, rel) in [
        (
            json!({"file_id":download,"dest_rel_path":"album/2026/fill.jpg"}),
            "downloads/album/2026/fill.jpg",
        ),
        (
            json!({"manifest_id":manifest.json()["manifest_id"]}),
            "downloads/Collection/fill.jpg",
        ),
    ] {
        let job = client.post(downloads, request.clone()).await;
        assert_eq!(job.status, 201);
        client.succeeded(&job.json()["jobs"][0]["job_id"]).await;
        assert_eq!(fs::read(root.path().join(rel)).unwrap(), bytes);
        // Asked again, nothing is queued for a file that is already there.
        let again = client.post(downloads, request).await.json();
        assert_eq!(again["jobs"], json!([]));
        assert_eq!(
            again["already_downloaded"],
            json!([{"file_id":download,"managed_rel_path":rel}])
        );
        let listing = client.get(downloads).await.json();
        let row = listing["local_copies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["managed_rel_path"] == rel)
            .unwrap();
        assert!(
            row["local_copy_id"]
                .as_str()
                .unwrap()
                .parse::<i64>()
                .unwrap()
                > 0
        );
        assert_eq!(row["state"], "finalized");
        assert_eq!(row["blake3_hex"], blake3::hash(bytes).to_hex().as_str());
        assert_eq!(row["byte_size"], bytes.len());
        assert!(
            listing["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|j| j["kind"] == "file_download" && j["state"] == "succeeded")
        );
    }
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(format!("GET /api/v1/events HTTP/1.1\r\nHost: {host}\r\nCookie: {}\r\nLast-Event-ID: 0\r\n\r\n",client.cookie).as_bytes()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut received = Vec::new();
        loop {
            let mut buffer = [0u8; 4096];
            let n = stream.read(&mut buffer).await.unwrap();
            assert!(n > 0);
            received.extend_from_slice(&buffer[..n]);
            let text = String::from_utf8_lossy(&received);
            if text.contains("downloads/Collection/fill.jpg")
                && text.matches("event: download_completed").count() == 2
            {
                assert!(text.contains("event: catalog_updated"));
                assert!(text.contains("event: job_updated"));
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        client
            .post(&format!("/api/v1/files/{download}/block"), json!({}))
            .await
            .status,
        200
    );
    assert_eq!(client.get(&path).await.status, 403);
    assert_eq!(
        client.get("/api/v1/cache/stats").await.json()["payload_entries"],
        0
    );
    assert_eq!(
        client
            .post(
                downloads,
                json!({"manifest_id":manifest.json()["manifest_id"]})
            )
            .await
            .status,
        403
    );
}

#[tokio::test]
async fn cancelled_download_and_crawl_do_not_publish_or_finish() {
    let f = fixture().await;
    let hold = TcpListener::bind("127.0.0.1:0").await.unwrap();
    f.state
        .attach_storage_and_pools(
            f.root.clone(),
            vec![pool(
                f.endpoint,
                &f.primary,
                hold.local_addr().unwrap().port(),
            )],
        )
        .unwrap();
    let downloads = "/api/v1/downloads";
    for (path, request) in [
        (downloads, json!({"file_id": f.download})),
        (
            "/api/v1/jobs",
            json!({"kind":"header_crawl","payload":{
                "group_name":"alt.binaries.photos", "group_id": f.group_id, "epoch_id": f.epoch_id
            }}),
        ),
    ] {
        let response = f.client.post(path, request).await;
        assert_eq!(response.status, 201);
        let job = response.json();
        let id = if path == downloads {
            &job["jobs"][0]["job_id"]
        } else {
            &job["job_id"]
        };
        let job_path = format!("/api/v1/jobs/{}", id.as_str().unwrap());
        let limit = Duration::from_secs(5);
        let (mut stream, _) = tokio::time::timeout(limit, hold.accept())
            .await
            .unwrap()
            .unwrap();
        // Withhold the TLS handshake and verify the worker itself closes the socket.
        assert_eq!(f.client.get(&job_path).await.json()["state"], "running");
        let cancel = f
            .client
            .post(&format!("{job_path}/cancel"), json!({}))
            .await;
        assert_eq!(cancel.status, 200);
        assert_eq!(cancel.json()["changed"], true);
        tokio::time::timeout(limit, stream.read_to_end(&mut Vec::new()))
            .await
            .expect("worker kept the provider connection open after cancellation")
            .unwrap();
        let stopped = f.client.get(&job_path).await.json();
        assert_eq!(stopped["state"], "cancelled");
        assert_eq!(stopped["progress_done"], 0);
    }
    for path in ["downloads/fill.jpg", "downloads/Collection/fill.jpg"] {
        assert!(!f.root.path().join(path).try_exists().unwrap(), "{path}");
    }
    let listing = f.client.get(downloads).await.json();
    assert!(
        listing["local_copies"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["file_id"] != json!(f.download))
    );
}
