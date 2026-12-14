//! Phase 5 HTTP integration gate with a TLS NNTP server and private storage.
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use schmooze_contracts::{FileId, ProviderEndpointId};
use schmooze_engine::{
    catalog::SqliteCatalog,
    nntp::{Endpoint, Pool},
    storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager},
};
use schmooze_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
use schmooze_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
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
            "schmooze_phase5_gate_{label}_{}_{}",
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

fn ast() -> Value {
    json!({"semantic_version":1,"content_type":"photos","projection":"files","scope":{"scope":"followed_groups"},"hierarchy_keys":[],"sort_keys":[],"include_singletons_in_sets":true,"hide_known_incomplete":false,"evaluated_at_utc_secs":1797163200,"timezone_offset_secs":0,"page_size":50})
}

impl Client {
    async fn api(&self, method: &str, path: &str, body: Option<Value>, status: u16) -> Value {
        let response = self
            .request(method, &format!("/api/v1/{path}"), body, None)
            .await;
        assert_eq!(
            response.status,
            status,
            "{method} {path}: {}",
            String::from_utf8_lossy(&response.body)
        );
        response.json()
    }
}

struct Fixture {
    client: Client,
    root: Arc<PrivateRootManager>,
    state: Arc<AppState>,
    crawl: Value,
    _sim: SimHandle,
    server: tokio::task::JoinHandle<()>,
    runner: tokio::task::JoinHandle<()>,
    _temp: TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        self.runner.abort();
    }
}

async fn fixture() -> Fixture {
    let tmp = TempDir::new("product");
    let root = Arc::new(PrivateRootManager::open(&tmp.0.join("root")).unwrap());
    let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
    let group_name = "alt.binaries.photos";
    let mut group = SimGroup {
        name: group_name.into(),
        articles: (1..=3)
            .map(|n| {
                let name = format!("photo{n}.jpg");
                let lines = vec![
                    format!("=ybegin line=128 size=3 name={name}"),
                    "klm".into(),
                    format!("=yend size=3 crc32={:08x}", crc32fast::hash(b"ABC")),
                ];
                (n, article(n, &name, 3, lines))
            })
            .collect(),
    };
    let zip = zip(&[("A", 0, b"A"), ("B", 1, b"B")]);
    let end = zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let header = &zip[..end];
    let encoded = String::from_utf8(header.iter().map(|byte| byte + 42).collect()).unwrap();
    group.articles.insert(
        4,
        article(
            4,
            "wire.zip",
            header.len(),
            vec![
                format!("=ybegin line=128 size={} name=wire.zip", header.len()),
                encoded,
                format!(
                    "=yend size={} crc32={:08x}",
                    header.len(),
                    crc32fast::hash(header)
                ),
            ],
        ),
    );
    let sim = SimServer::start(SimConfig {
        groups: [(group_name.into(), group)].into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let (endpoint, group_id, epoch_id) = catalog
        .ensure_provider_group_epoch("primary", "127.0.0.1", sim.addr.port(), group_name)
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

    state.attach_storage_and_pools(root.clone(), vec![pool(endpoint, &sim, sim.addr.port())]);
    let runner = state.start_job_runner();
    let crawl = json!({"kind":"header_crawl","payload":{"group_name":group_name,"group_id":group_id,"epoch_id":epoch_id,"chunk_size":3}});
    Fixture {
        client,
        root,
        state,
        crawl,
        _sim: sim,
        server,
        runner,
        _temp: tmp,
    }
}

#[tokio::test]
async fn authenticates_before_extracting_phase_five_requests() {
    let f = fixture().await;
    let host = f.client.addr.to_string();
    let origin = format!("http://{host}");
    for (method, path) in [
        ("GET", "policies"),
        ("POST", "policies"),
        ("POST", "policies/invalid/toggle"),
        ("POST", "policies/invalid/exceptions"),
        ("DELETE", "downloads/invalid"),
        ("DELETE", "files/invalid/metadata"),
        ("POST", "nzb/preview"),
        ("POST", "nzb/import"),
        ("POST", "nzb/export"),
        ("POST", "jobs/invalid/supplemental-nzb"),
        ("GET", "archives/invalid/entries"),
        ("POST", "archives/invalid/inspect"),
        ("GET", "saved-searches"),
        ("POST", "saved-searches"),
        ("DELETE", "saved-searches/invalid"),
        ("GET", "bookmarks"),
        ("POST", "bookmarks"),
        ("DELETE", "bookmarks/invalid"),
        ("GET", "virtual-scopes"),
        ("POST", "virtual-scopes"),
        ("POST", "virtual-scopes/invalid/mark-reviewed"),
        ("GET", "storage/diagnostics"),
        ("POST", "storage/prune/plan"),
        ("POST", "storage/prune/execute"),
        ("POST", "storage/maintenance"),
        ("GET", "backups"),
        ("POST", "backups"),
        ("POST", "backups/restore-tier-a"),
        ("GET", "settings/profile"),
        ("POST", "settings/profile"),
        ("GET", "automation/switches"),
        ("POST", "automation/switches/invalid"),
        ("GET", "providers/stats"),
        ("GET", "decision-evidence?limit=invalid"),
    ] {
        let response = send_http(
            f.client.addr,
            method,
            &format!("/api/v1/{path}"),
            &[("Host", &host), ("Origin", &origin)],
            Some(b"{"),
        )
        .await;
        assert_eq!(response.status, 401, "{method} {path}");
    }
    assert_eq!(
        send_http(
            f.client.addr,
            "POST",
            "/api/v1/policies",
            &[("Host", &host)],
            Some(b"{")
        )
        .await
        .status,
        401
    );
    let response = send_http(
        f.client.addr,
        "DELETE",
        "/api/v1/bookmarks/invalid",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &f.client.cookie),
        ],
        None,
    )
    .await;
    assert_eq!(response.status, 403);
}

async fn set_switch(c: &Client, key: &str, enabled: bool) {
    let result = c
        .api(
            "POST",
            &format!("automation/switches/{key}"),
            Some(json!({"enabled":enabled,"reason":"phase five gate"})),
            200,
        )
        .await;
    assert_eq!(result["switch"]["enabled"], enabled);
}

async fn files(c: &Client) -> Vec<Value> {
    c.api("POST", "query", Some(ast()), 200).await["items"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn policies_jobs_offline_storage_and_restore() {
    let f = fixture().await;
    let c = &f.client;
    let search = c
        .api(
            "POST",
            "saved-searches",
            Some(json!({"name":"photos","query_ast":ast(),"presentation":"list"})),
            201,
        )
        .await["search"]
        .clone();
    let scope = c
        .api(
            "POST",
            "virtual-scopes",
            Some(json!({"name":"photos","query_ast":ast()})),
            201,
        )
        .await["scope"]["scope_id"]
        .clone();
    set_switch(c, "pause_all", true).await;
    let crawl = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await["job_id"].clone();
    let grouping = c
        .api(
            "POST",
            "jobs",
            Some(json!({"kind":"grouping_refresh","payload":{}})),
            201,
        )
        .await["job_id"]
        .clone();
    let queued = |id: &Value| format!("jobs/{}", id.as_str().unwrap());
    assert_eq!(
        c.api("GET", &queued(&grouping), None, 200).await["state"],
        "queued"
    );
    set_switch(c, "offline_mode", true).await;
    set_switch(c, "pause_all", false).await;
    c.succeeded(&grouping).await;
    assert_eq!(
        c.api("GET", &queued(&crawl), None, 200).await["state"],
        "queued"
    );
    set_switch(c, "offline_mode", false).await;
    c.succeeded(&crawl).await;
    let mut archives_ast = ast();
    archives_ast["content_type"] = json!("archives");
    let archives = c.api("POST", "query", Some(archives_ast), 200).await;
    let wire = archives["items"][0]["file_id"].as_str().unwrap();
    let wire_path = format!("archives/{wire}/inspect");
    let inspection = c.api("POST", &wire_path, Some(json!({})), 200).await;
    assert_eq!(inspection["entries"][0]["member_path"], "A");
    assert_eq!(inspection["entries"][1]["encrypted"], true);
    let rows = files(c).await;
    assert_eq!(rows.len(), 3);
    let id = rows[0]["file_id"].as_str().unwrap();
    let other = rows[1]["file_id"].as_str().unwrap();
    assert!(
        c.api("GET", "virtual-scopes", None, 200).await["scopes"][0]["new_since_reviewed_count"]
            .as_i64()
            .unwrap()
            > 0
    );
    assert_eq!(
        c.api(
            "POST",
            &format!("virtual-scopes/{scope}/mark-reviewed"),
            Some(json!({})),
            200
        )
        .await["scope"]["new_since_reviewed_count"],
        0
    );
    let predicate = json!({"node":"leaf","value":{"op":"eq","field":"filename","value":rows[0]["display_filename"]}}).to_string();
    let hide = c.api("POST","policies",Some(json!({"axis":"hide","target_kind":"predicate","target_id":null,"predicate_json":predicate})),200).await["rule"]["rule_id"].clone();
    assert!(!files(c).await.iter().any(|r| r["file_id"] == id));
    c.api(
        "POST",
        &format!("policies/{hide}/exceptions"),
        Some(json!({"target_kind":"logical_file","target_id":id})),
        200,
    )
    .await;
    assert!(files(c).await.iter().any(|r| r["file_id"] == id));
    let job = c
        .api(
            "POST",
            "downloads",
            Some(json!({"file_id":id,"dest_rel_path":"kept.jpg"})),
            201,
        )
        .await;
    c.succeeded(&job["jobs"][0]["job_id"]).await;
    let local = c.api("GET", "downloads", None, 200).await["local_copies"][0]["local_copy_id"]
        .as_str()
        .unwrap()
        .to_owned();
    set_switch(c, "offline_mode", true).await;
    assert_eq!(c.get(&format!("/api/v1/media/{wire}")).await.status, 200);
    assert_eq!(
        c.api("POST", &wire_path, Some(json!({})), 200).await["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    assert_eq!(c.get(&format!("/api/v1/media/{id}")).await.status, 200);
    assert_eq!(c.get(&format!("/api/v1/media/{other}")).await.status, 503);
    c.api(
        "POST",
        "downloads",
        Some(json!({"file_id":id,"dest_rel_path":"kept.jpg"})),
        200,
    )
    .await;
    assert_eq!(
        c.get(&format!("/api/v1/media/{other}/thumbnail?edge=64"))
            .await
            .status,
        503
    );
    c.api(
        "POST",
        &format!("archives/{other}/inspect"),
        Some(json!({})),
        503,
    )
    .await;
    c.api("POST", "downloads", Some(json!({"file_id":other})), 503)
        .await;
    let offline_job = c
        .api(
            "POST",
            "jobs",
            Some(json!({"kind":"file_download","payload":{"file_id":other}})),
            201,
        )
        .await["job_id"]
        .clone();
    assert_eq!(
        c.api("GET", &queued(&offline_job), None, 200).await["state"],
        "queued"
    );
    c.api(
        "POST",
        &format!("{}/cancel", queued(&offline_job)),
        Some(json!({})),
        200,
    )
    .await;
    set_switch(c, "offline_mode", false).await;
    let protect = c
        .api(
            "POST",
            "policies",
            Some(json!({"axis":"protect","target_kind":"logical_file","target_id":id})),
            200,
        )
        .await["rule"]["rule_id"]
        .clone();
    let copy_path = format!("downloads/{local}");
    let metadata = format!("files/{id}/metadata");
    c.api("DELETE", &copy_path, None, 403).await;
    c.api("DELETE", &metadata, None, 403).await;
    c.api(
        "POST",
        &format!("policies/{protect}/toggle"),
        Some(json!({"enabled":false})),
        200,
    )
    .await;
    c.api("DELETE", &metadata, None, 409).await;
    c.api("DELETE", &copy_path, None, 200).await;
    assert!(!f.root.path().join("downloads/kept.jpg").exists());
    c.api("DELETE", &metadata, None, 200).await;
    let bookmark = c
        .api(
            "POST",
            "bookmarks",
            Some(json!({"target_kind":"file","target_id":other,"label":"test"})),
            201,
        )
        .await["bookmark"]
        .clone();
    assert_eq!(bookmark["target_id"], other);
    assert_eq!(
        c.api(
            "POST",
            "settings/profile",
            Some(json!({"profile_name":"crawl"})),
            200
        )
        .await["profile_name"],
        "crawl"
    );
    assert_eq!(
        c.api("GET", "settings/profile", None, 200).await["profile_name"],
        "crawl"
    );
    assert_eq!(
        c.api("GET", "decision-evidence?limit=1", None, 200).await["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        c.api("GET", "storage/diagnostics", None, 200).await["catalog_db_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    let receipt = c
        .api("POST", "backups", Some(json!({"tier":"tier_a"})), 200)
        .await["receipt"]
        .clone();
    let bundle = fs::read_to_string(
        f.root
            .path()
            .join("backups")
            .join(receipt["rel_path"].as_str().unwrap()),
    )
    .unwrap();
    let backup = c
        .api("POST", "backups", Some(json!({"tier":"tier_b"})), 200)
        .await["receipt"]
        .clone();
    let snapshot = rusqlite::Connection::open_with_flags(
        f.root
            .path()
            .join("backups")
            .join(backup["rel_path"].as_str().unwrap()),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        snapshot
            .query_row("SELECT name FROM saved_searches", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "photos"
    );
    assert_eq!(
        c.api("GET", "backups", None, 200).await["receipts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    c.api(
        "DELETE",
        &format!("saved-searches/{}", search["search_id"]),
        None,
        200,
    )
    .await;
    c.api(
        "DELETE",
        &format!("bookmarks/{}", bookmark["bookmark_id"]),
        None,
        200,
    )
    .await;
    c.api(
        "POST",
        "backups/restore-tier-a",
        Some(json!({"bundle_json":bundle})),
        200,
    )
    .await;
    assert_eq!(
        c.api("GET", "saved-searches", None, 200).await["searches"][0]["name"],
        "photos"
    );
    assert_eq!(
        c.api("GET", "bookmarks", None, 200).await["bookmarks"][0]["target_id"],
        other
    );
    let criteria = json!({"older_than_utc":2000000000,"group_id":f.crawl["payload"]["group_id"]});
    let plan = c
        .api("POST", "storage/prune/plan", Some(criteria.clone()), 200)
        .await;
    assert!(plan["eligible_files"].as_u64().unwrap() > 0);
    let mut criteria = criteria;
    c.api("POST", "storage/prune/execute", Some(criteria.clone()), 400)
        .await;
    criteria["confirmed"] = json!(false);
    c.api("POST", "storage/prune/execute", Some(criteria.clone()), 400)
        .await;
    criteria["confirmed"] = json!(true);
    let pruned = c
        .api("POST", "storage/prune/execute", Some(criteria), 200)
        .await;
    assert!(pruned["pruned_ranges"].as_u64().unwrap() > 0);
    assert!(
        c.api("GET", "providers/stats", None, 200).await["providers"][0]["pruned_ranges"]
            .as_i64()
            .unwrap()
            > 0
    );
    assert_eq!(
        c.api("POST", "storage/maintenance", Some(json!({})), 200)
            .await["integrity_ok"],
        true
    );
}
fn zip(members: &[(&str, u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, flags, data) in members {
        let offset = out.len() as u32;
        let size = (data.len() as u32).to_le_bytes();
        let name_len = (name.len() as u16).to_le_bytes();
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&[0; 10]); // method, time, date, crc
        out.extend_from_slice(&size);
        out.extend_from_slice(&size);
        out.extend_from_slice(&name_len);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&[0; 10]); // method, time, date, crc
        central.extend_from_slice(&size);
        central.extend_from_slice(&size);
        central.extend_from_slice(&name_len);
        central.extend_from_slice(&[0; 12]); // extra, comment, disk, attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    let n = (members.len() as u16).to_le_bytes();
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&n);
    out.extend_from_slice(&n);
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    out
}

fn tar(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in members {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.extend_from_slice(&[0; 1024]);
    out
}

#[tokio::test]
async fn nzb_reconciliation_and_archive_headers() {
    let f = fixture().await;
    let c = &f.client;
    let xml = |supplement: bool| {
        let extra = if supplement {
            r#"<segment number="2" bytes="10">missing@test</segment>"#
        } else {
            ""
        };
        format!(
            r#"<nzb><file subject="Collection - archive.zip [1/2]" poster="poster@test"><groups><group>alt.binaries.photos</group></groups><segments><segment number="1" bytes="20">archive@test</segment>{extra}</segments></file></nzb>"#
        )
    };
    let request = json!({"xml":xml(false)});
    let preview = c
        .api("POST", "nzb/preview", Some(request.clone()), 200)
        .await;
    assert_eq!(preview["file_count"], 1);
    assert_eq!(preview["files"][0]["segment_count"], 1);
    let imported = c.api("POST", "nzb/import", Some(request), 200).await;
    assert_eq!(imported["imported_files"], 1);
    assert_eq!(imported["imported_articles"], 1);
    let id = FileId(1);
    let exported = c
        .api("POST", "nzb/export", Some(json!({"file_ids":[id]})), 200)
        .await;
    assert!(exported["xml"].as_str().unwrap().contains("archive@test"));
    set_switch(c, "pause_all", true).await;
    let job = c
        .api(
            "POST",
            "jobs",
            Some(json!({"kind":"file_download","payload":{"file_id":id}})),
            201,
        )
        .await["job_id"]
        .clone();
    let added = c
        .api(
            "POST",
            &format!("jobs/{}/supplemental-nzb", job.as_str().unwrap()),
            Some(json!({"xml":xml(true)})),
            200,
        )
        .await;
    assert_eq!(added["job_id"], job);
    assert_eq!(added["added_segments"], 1);
    let second = json!({"xml":xml(false).replace("archive.zip","archive.tar").replace("archive@test","tar@test")});
    c.api("POST", "nzb/import", Some(second), 200).await;
    let copies = FilesystemIntentManager::new(&f.root, &f.state.catalog);
    copies
        .publish(
            id,
            DestinationRoot::Downloads,
            "archive.zip",
            zip(&[("clear", 0, b"a"), ("secret", 1, b"b")]).as_slice(),
        )
        .unwrap();
    copies
        .publish(
            FileId(2),
            DestinationRoot::Downloads,
            "archive.tar",
            tar(&[("folder/item", b"abc")]).as_slice(),
        )
        .unwrap();
    set_switch(c, "offline_mode", true).await;
    for (file, format, count) in [(1, "zip", 2), (2, "tar", 1)] {
        let inspected = c
            .api(
                "POST",
                &format!("archives/{file}/inspect"),
                Some(json!({})),
                200,
            )
            .await;
        assert_eq!(inspected["entries"].as_array().unwrap().len(), count);
        assert_eq!(inspected["entries"][0]["format"], format);
        let stored = c
            .api("GET", &format!("archives/{file}/entries"), None, 200)
            .await;
        assert_eq!(stored, inspected);
        if file == 1 {
            assert!(!stored["entries"][0]["encrypted"].as_bool().unwrap());
            assert_eq!(stored["entries"][1]["encrypted"], true);
        }
    }
    assert!(!f.root.path().join("downloads/clear").exists());
    c.api(
        "POST",
        "policies",
        Some(json!({"axis":"block","target_kind":"logical_file","target_id":"1"})),
        200,
    )
    .await;
    c.api("POST", "nzb/export", Some(json!({"file_ids":["1"]})), 403)
        .await;
}

#[tokio::test]
async fn effective_blocks_revoke_live_ranges_and_release_both_caches() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let f = fixture().await;
    let c = &f.client;
    let job = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await["job_id"].clone();
    c.succeeded(&job).await;
    let row = &files(c).await[0];
    let raw = row["file_id"].as_str().unwrap();
    let file = FileId(raw.parse().unwrap());
    let location: i64 = {
        let db = schmooze_engine::catalog::open_contained_catalog(&f.root.path().join("catalog"))
            .unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO sets(set_id,content_type,created_revision) VALUES(501,'photos',1);
            UPDATE article_locations SET location_id=location_id+1000;",
            )
            .unwrap();
        db.conn.execute("INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin) VALUES(601,501,?1,0,'inferred')",[file.get()]).unwrap();
        db.conn.query_row("SELECT l.location_id FROM file_segments s JOIN article_locations l ON l.article_id=s.article_id WHERE s.file_id=?1",[file.get()],|r|r.get(0)).unwrap()
    };
    let predicate = json!({"node":"leaf","value":{"op":"eq","field":"filename","value":row["display_filename"]}}).to_string();
    let path = format!("/api/v1/media/{raw}");
    for (kind, target, body) in [
        ("real_set", Some(501), None),
        ("membership", Some(601), None),
        ("source_observation", Some(location), None),
        ("predicate", None, Some(predicate)),
    ] {
        assert_eq!(c.get(&path).await.status, 200);
        assert!(f.state.media_coordinator.cache_stats().payload_entries > 0);
        let size = 1024 * 1024;
        f.state
            .media
            .insert_throttled(file, vec![42; size], Duration::from_millis(50));
        let mut socket = TcpStream::connect(c.addr).await.unwrap();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nRange: bytes=0-\r\nConnection: close\r\n\r\n",
            c.addr, c.cookie
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut stream = BufReader::new(socket);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.contains("206"), "{line}");
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        assert_eq!(stream.read_u8().await.unwrap(), 42);
        let rule=c.api("POST","policies",Some(json!({"axis":"block","target_kind":kind,"target_id":target.map(|i|i.to_string()),"predicate_json":body})),200).await["rule"]["rule_id"].clone();
        let mut tail = Vec::new();
        let result = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut tail))
            .await
            .unwrap();
        if let Err(e) = result {
            assert!(matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ));
        }
        assert!(tail.len() + 1 < size);
        assert!(f.state.media.get(file).is_none());
        assert_eq!(f.state.media_coordinator.cache_stats().payload_entries, 0);
        assert_eq!(c.get(&path).await.status, 403);
        assert!(matches!(
            schmooze_engine::downloads::download_and_publish(
                &f.root,
                &f.state.catalog,
                &[],
                file,
                DestinationRoot::Downloads,
                "denied.jpg"
            )
            .await,
            Err(schmooze_contracts::ContractError::Unauthorized(_))
        ));
        let toggle = format!("policies/{rule}/toggle");
        c.api("POST", &toggle, Some(json!({"enabled":false})), 200)
            .await;
        assert_eq!(c.get(&path).await.status, 200);
        c.api("POST", &toggle, Some(json!({"enabled":true})), 200)
            .await;
        assert_eq!(c.get(&path).await.status, 403);
        c.api("POST",&format!("policies/{rule}/exceptions"),Some(json!({"target_kind":if kind=="predicate" {"logical_file"} else {kind},"target_id":target.map(|i|i.to_string()).unwrap_or_else(||raw.to_string())})),200).await;
        assert_eq!(c.get(&path).await.status, 200);
    }
}

#[tokio::test]
async fn bulk_route_body_limits_and_unknown_switch_status() {
    let f = fixture().await;
    let c = &f.client;
    c.api(
        "POST",
        "automation/switches/unknown",
        Some(json!({"enabled":true})),
        400,
    )
    .await;
    let padding = " ".repeat(2 * 1024 * 1024);
    let xml = format!(
        r#"<nzb>{padding}<file subject="photo.jpg" poster="x"><groups><group>alt.test</group></groups><segments><segment number="1" bytes="3">a@test</segment></segments></file></nzb>"#
    );
    for route in ["nzb/preview", "nzb/import"] {
        c.api("POST", route, Some(json!({"xml":xml})), 200).await;
    }
    c.api(
        "POST",
        "jobs/999/supplemental-nzb",
        Some(json!({"xml":xml})),
        404,
    )
    .await;
    c.api(
        "POST",
        "backups/restore-tier-a",
        Some(json!({"bundle_json":padding})),
        400,
    )
    .await;
    assert_eq!(
        c.request(
            "POST",
            "/api/v1/policies",
            Some(json!({"axis":padding})),
            None
        )
        .await
        .status,
        413
    );
}
