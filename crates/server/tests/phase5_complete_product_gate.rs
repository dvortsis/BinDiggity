//! Phase 5 HTTP integration gate with a TLS NNTP server and private storage.
use bindiggity_contracts::{FileId, ProviderEndpointId};
use bindiggity_engine::{
    catalog::SqliteCatalog,
    nntp::{Endpoint, Pool},
    storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager},
};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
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
            "bindiggity_phase5_gate_{label}_{}_{}",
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
    fixture_with(&[]).await
}

/// `texts` are more articles on the server, with their number, file name and content. The
/// simulator sends lines of ASCII, so the content cannot have letters after `U`.
async fn fixture_with(texts: &[(u64, &str, &str)]) -> Fixture {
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
    for (number, name, text) in texts {
        let encoded = text.bytes().map(|b| char::from(b + 42)).collect();
        let lines = vec![
            format!("=ybegin line=128 size={} name={name}", text.len()),
            encoded,
            format!(
                "=yend size={} crc32={:08x}",
                text.len(),
                crc32fast::hash(text.as_bytes())
            ),
        ];
        group
            .articles
            .insert(*number, article(*number, name, text.len(), lines));
    }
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

    state
        .attach_storage_and_pools(root.clone(), vec![pool(endpoint, &sim, sim.addr.port())])
        .unwrap();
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
async fn sync_directory_over_tls_preserves_other_groups_on_wildmat_update() {
    let f = fixture().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert.cert.der().clone()).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.cert.der().clone()],
        rustls_pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
    )
    .unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut tls = tokio_rustls::TlsAcceptor::from(Arc::new(config))
            .accept(stream)
            .await
            .unwrap();
        tls.write_all(b"200 ready\r\n").await.unwrap();
        for (command, reply) in [
            ("CAPABILITIES", "101 ok\r\nVERSION 2\r\n.\r\n"),
            (
                "LIST ACTIVE",
                "215 ok\r\nalt.first 5 1 y\r\nalt.second 2 1 n\r\n.\r\n",
            ),
            (
                "LIST ACTIVE alt.first",
                "215 ok\r\nalt.first 9 1 m\r\n.\r\n",
            ),
            (
                "LIST NEWSGROUPS alt.first",
                "215 ok\r\nalt.first  Example Description\r\n.\r\n",
            ),
        ] {
            let expected = format!("{command}\r\n");
            let mut input = vec![0; expected.len()];
            tls.read_exact(&mut input).await.unwrap();
            assert_eq!(input, expected.as_bytes());
            tls.write_all(reply.as_bytes()).await.unwrap();
            tls.flush().await.unwrap();
        }
    });
    let endpoint = Endpoint {
        id: ProviderEndpointId(1),
        host: addr.ip().to_string(),
        port: addr.port(),
        server_name: "localhost".into(),
        roots,
        credentials: None,
        compress: false,
    };
    f.state
        .attach_storage_and_pools(
            f.root.clone(),
            vec![Arc::new(
                Pool::new(endpoint, 1.try_into().unwrap()).unwrap(),
            )],
        )
        .unwrap();
    let c = &f.client;
    let full = c
        .api("POST", "groups/directory/sync", Some(json!({})), 200)
        .await;
    assert_eq!(full["endpoints"][0]["total_groups"], 2);
    let partial = c
        .api(
            "POST",
            "groups/directory/sync",
            Some(json!({"endpoint_id":"1","wildmat":"alt.first","include_descriptions":true})),
            200,
        )
        .await;
    assert_eq!(partial["endpoints"][0]["descriptions_count"], 1);
    server.await.unwrap();
    let result = c
        .api("GET", "groups/directory?sort=name_asc", None, 200)
        .await;
    assert_eq!(result["total"], 2);
    assert_eq!(result["items"][0]["estimated_articles"], 9);
    assert_eq!(result["items"][0]["description"], "Example Description");
}

#[tokio::test]
async fn directory_offline_unfollow_retry_and_remove_group() {
    let f = fixture().await;
    let c = &f.client;
    let id = f.crawl["payload"]["group_id"].as_str().unwrap();
    let group = format!("groups/{id}");
    set_switch(c, "offline_mode", true).await;
    c.api(
        "POST",
        "groups/directory/sync",
        Some(json!({"endpoint_id":"1"})),
        503,
    )
    .await;
    let page = c
        .api(
            "GET",
            "groups/directory?endpoint_id=1&crawled_only=true",
            None,
            200,
        )
        .await;
    assert_eq!(page["total"], 0);
    let listed = c.api("GET", "groups", None, 200).await;
    assert_eq!(listed["groups"][0]["endpoint_ids"], json!(["1"]));
    assert!(listed["groups"][0]["catalog_stats"].is_null());
    assert_eq!(
        c.api("PATCH", &group, Some(json!({"followed":false})), 200)
            .await["followed"],
        false
    );
    let job = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    c.api("POST", &format!("jobs/{job}/cancel"), Some(json!({})), 200)
        .await;
    let retried = c
        .api("POST", &format!("jobs/{job}/retry"), Some(json!({})), 200)
        .await;
    assert_eq!(retried["job"]["state"], "queued");
    assert!(retried["job"]["failure_class"].is_null());
    assert_eq!(
        c.api(
            "POST",
            &format!("{group}/remove/plan"),
            Some(json!({})),
            200
        )
        .await["active_jobs"],
        1
    );
    c.api(
        "DELETE",
        &group,
        Some(json!({"confirmed":false,"delete_local_copies":false})),
        400,
    )
    .await;
    c.api(
        "DELETE",
        &group,
        Some(json!({"confirmed":true,"delete_local_copies":false})),
        200,
    )
    .await;
    assert_eq!(
        c.api("GET", &format!("jobs/{job}"), None, 200).await["state"],
        "cancelled"
    );
    assert_eq!(c.api("GET", "groups", None, 200).await["groups"], json!([]));
    let replacement = c
        .api(
            "POST",
            "groups",
            Some(json!({"endpoint_id":"1","group_name":"alt.replacement","followed":true})),
            200,
        )
        .await;
    assert_ne!(
        replacement["group"]["group_id"],
        f.crawl["payload"]["group_id"]
    );
    assert_ne!(replacement["epoch_id"], f.crawl["payload"]["epoch_id"]);
    c.api("POST", &format!("jobs/{job}/retry"), Some(json!({})), 400)
        .await;
    assert_eq!(
        c.api("GET", &format!("jobs/{job}"), None, 200).await["state"],
        "cancelled"
    );
}

#[tokio::test]
async fn confirmed_group_removal_evicts_media_and_deletes_managed_copies() {
    let f = fixture().await;
    let c = &f.client;
    let job = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await;
    c.succeeded(&job["job_id"]).await;
    let rows = files(c).await;
    let file = &rows[0]["file_id"];
    let id = FileId(file.as_str().unwrap().parse().unwrap());
    let download = c
        .api(
            "POST",
            "downloads",
            Some(json!({"file_id":file,"dest_rel_path":"album/local.jpg"})),
            201,
        )
        .await;
    c.succeeded(&download["jobs"][0]["job_id"]).await;
    let path = f.root.path().join("downloads/album/local.jpg");
    assert!(path.is_file());
    assert_eq!(c.get(&format!("/api/v1/media/{id}")).await.status, 200);
    f.state.media.insert_bytes(id, vec![1, 2, 3]);
    let group = format!(
        "groups/{}",
        f.crawl["payload"]["group_id"].as_str().unwrap()
    );
    let plan = c
        .api(
            "POST",
            &format!("{group}/remove/plan"),
            Some(json!({})),
            200,
        )
        .await;
    assert_eq!(plan["local_copies_count"], 1);
    let removed = c
        .api(
            "DELETE",
            &group,
            Some(json!({"confirmed":true,"delete_local_copies":true,"override_protections":true})),
            200,
        )
        .await;
    assert_eq!(removed["deleted_files"], 4);
    assert!(removed["failed_local_paths"].as_array().unwrap().is_empty());
    assert!(!path.exists());
    assert!(f.state.media.get(id).is_none());
    assert_eq!(f.state.media_coordinator.cache_stats().payload_entries, 0);
    c.api("GET", &format!("files/{id}"), None, 404).await;
}

#[tokio::test]
async fn partial_group_removal_preserves_replaced_copy_and_retry_group() {
    let f = fixture().await;
    let c = &f.client;
    let crawl = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await;
    c.succeeded(&crawl["job_id"]).await;
    let files = files(c).await;
    let id = &files[0]["file_id"];
    for dest in ["changed.jpg", "verified.jpg"] {
        let download = c
            .api(
                "POST",
                "downloads",
                Some(json!({"file_id":id,"dest_rel_path":dest})),
                201,
            )
            .await;
        c.succeeded(&download["jobs"][0]["job_id"]).await;
    }
    let path = f.root.path().join("downloads/changed.jpg");
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"new").unwrap();
    let group = format!(
        "groups/{}",
        f.crawl["payload"]["group_id"].as_str().unwrap()
    );
    let request = json!({"confirmed":true,"override_protections":true,"delete_local_copies":true});
    let partial = c.api("DELETE", &group, Some(request.clone()), 200).await;
    assert_eq!(partial["deleted_files"], 3);
    assert_eq!(
        partial["failed_local_paths"],
        json!(["downloads/changed.jpg"])
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    assert!(!f.root.path().join("downloads/verified.jpg").exists());
    let copies = f.state.catalog.list_local_copies().unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].managed_rel_path, "downloads/changed.jpg");
    let plan = c
        .api(
            "POST",
            &format!("{group}/remove/plan"),
            Some(json!({})),
            200,
        )
        .await;
    assert_eq!(plan["exclusive_files"], 1);
    std::fs::write(&path, original).unwrap();
    let completed = c.api("DELETE", &group, Some(request), 200).await;
    assert_eq!(completed["failed_local_paths"], json!([]));
    assert_eq!(completed["deleted_files"], 1);
    assert!(!path.exists());
    assert!(f.state.catalog.list_local_copies().unwrap().is_empty());
    assert_eq!(c.api("GET", "groups", None, 200).await["groups"], json!([]));
}

#[tokio::test]
async fn browse_singletons_permissions_and_execute_manifest() {
    use bindiggity_contracts::{ContentType, MembershipId, SetId};
    let f = fixture().await;
    let c = &f.client;
    let job = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await;
    c.succeeded(&job["job_id"]).await;
    let rows = files(c).await;
    assert_eq!(rows.len(), 3);
    let raw = rows[0]["file_id"].as_str().unwrap();
    let id = FileId(raw.parse().unwrap());
    f.state
        .catalog
        .upsert_set_with_members(
            SetId(77),
            "Test",
            ContentType::Photos,
            &[(MembershipId(101), id, 0)],
        )
        .unwrap();
    let mut query = ast();
    query["projection"] = json!("sets");
    query["page_size"] = json!(1);
    let first = c.api("POST", "query", Some(query.clone()), 200).await;
    assert_eq!(first["total_distinct"], 3);
    assert_eq!(first["items"][0]["set_id"], "77");
    for key in ["user_confirmed", "sequence_locked", "membership_locked"] {
        assert!(first["items"][0][key].is_boolean());
    }
    let second = c
        .api(
            "POST",
            "query",
            Some(json!({"ast":query,"cursor":first["next_cursor"]})),
            200,
        )
        .await;
    assert_eq!(second["items"][0]["is_singleton"], true);
    assert_ne!(second["items"][0]["file_id"], id.to_string());
    let path = format!("files/{raw}");
    assert_eq!(c.api("GET", &path, None, 200).await["file_id"], raw);
    c.api("GET", "files/999999", None, 404).await;
    let hidden = rows[1]["file_id"].as_str().unwrap();
    let blocked = rows[2]["file_id"].as_str().unwrap();
    for (axis, target) in [("hide", hidden), ("block", blocked)] {
        c.api(
            "POST",
            "policies",
            Some(json!({"axis":axis,"target_kind":"logical_file","target_id":target})),
            200,
        )
        .await;
        c.api("GET", &format!("files/{target}"), None, 403).await;
    }
    let selection = c
        .api(
            "POST",
            "selections",
            Some(json!({"action_kind":"remove_from_set","file_ids":[raw,hidden,blocked,raw]})),
            201,
        )
        .await;
    assert_eq!(selection["excluded_hidden_count"], 1);
    assert_eq!(selection["excluded_blocked_count"], 1);
    assert_eq!(selection["known_bytes"], rows[0]["known_bytes"]);
    assert_eq!(selection["unknown_size_count"], 0);
    let execute = format!(
        "selections/{}/execute",
        selection["manifest_id"].as_str().unwrap()
    );
    c.api("POST", &execute, Some(json!({"confirmed":false})), 400)
        .await;
    assert_eq!(
        c.api("POST", &execute, Some(json!({"confirmed":true})), 200)
            .await["changed"],
        1
    );
    let set_page = c.api("POST", "query", Some(query), 200).await;
    assert_eq!(set_page["items"][0]["file_id"], raw);
    let rules = c.api("GET", "policies", None, 200).await;
    for rule in rules["rules"].as_array().unwrap() {
        c.api(
            "DELETE",
            &format!("policies/{}", rule["rule_id"]),
            None,
            200,
        )
        .await;
    }
    assert_eq!(files(c).await.len(), 3);
    let scope = c
        .api(
            "POST",
            "virtual-scopes",
            Some(json!({"name":"browse","query_ast":ast()})),
            201,
        )
        .await;
    let scope = &scope["scope"]["scope_id"];
    c.api("DELETE", &format!("virtual-scopes/{scope}"), None, 200)
        .await;
    assert_eq!(
        c.api("GET", "virtual-scopes", None, 200).await["scopes"],
        json!([])
    );
    for (limit, status) in [(1, 200), (16, 200), (17, 400), (0, 400)] {
        c.api("POST","settings/profile",Some(json!({"profile_name":"custom","custom_limits":{"max_connections_per_provider":2,"prefetch_window":2,"batch_size":100,"max_concurrent_downloads":limit}})),status).await;
    }
    assert_eq!(
        c.api("GET", "settings/profile", None, 200).await["effective_limits"]["max_concurrent_downloads"],
        16
    );
    let job = c
        .api(
            "POST",
            "downloads",
            Some(json!({"file_id":raw,"dest_rel_path":"manifest.jpg"})),
            201,
        )
        .await;
    c.succeeded(&job["jobs"][0]["job_id"]).await;
    let manifest = c
        .api(
            "POST",
            "selections",
            Some(json!({"file_ids":[raw],"action_kind":"delete_local_copy"})),
            201,
        )
        .await;
    c.api(
        "POST",
        &format!(
            "selections/{}/execute",
            manifest["manifest_id"].as_str().unwrap()
        ),
        Some(json!({"confirmed":true})),
        200,
    )
    .await;
    assert!(!f.root.path().join("downloads/manifest.jpg").exists());
}

#[tokio::test]
async fn authenticates_before_extracting_phase_five_requests() {
    let f = fixture().await;
    let host = f.client.addr.to_string();
    let origin = format!("http://{host}");
    for (method, path) in [
        ("GET", "policies"),
        ("POST", "policies"),
        ("PUT", "policies/invalid"),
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
        ("POST", "query/facets"),
        ("POST", "query/thread-nodes"),
        ("POST", "categories/policy"),
        ("POST", "categories/policy/plan"),
        ("POST", "categories/policy/undo"),
        ("POST", "categories/delete/plan"),
        ("POST", "categories/delete/execute"),
        ("GET", "work"),
        ("GET", "work/invalid"),
        ("DELETE", "work/invalid"),
        ("POST", "work/invalid/stop"),
        ("GET", "settings/ui-preferences"),
        ("POST", "settings/ui-preferences"),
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
    c.api(
        "POST",
        "bookmarks",
        Some(json!({"target_kind":"group","target_id":other,"label":"test"})),
        400,
    )
    .await;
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
    assert!(exported["xml"].is_null());
    assert_eq!(exported["report"]["missing_parts"], 1);
    let exported = c
        .api(
            "POST",
            "nzb/export",
            Some(json!({"file_ids":[id],"allow_incomplete":true})),
            200,
        )
        .await;
    assert!(exported["xml"].as_str().unwrap().contains("archive@test"));
    let plan = c
        .api("GET", &format!("files/{id}/repair-plan"), None, 200)
        .await;
    assert_eq!(plan["verdict"], "no_recovery_files");
    c.api("DELETE", &format!("downloads/partials/{id}"), None, 404)
        .await;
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
    let proposal = c
        .api(
            "POST",
            &format!("jobs/{}/supplemental-nzb/preview", job.as_str().unwrap()),
            Some(json!({"xml":xml(true)})),
            200,
        )
        .await;
    assert_eq!(proposal["matches"][0]["new_parts"], json!([2]));
    assert_eq!(proposal["missing_parts_after"], 0);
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
            zip(&[("clear", 0, b"a"), ("secret.EXE", 1, b"b")]).as_slice(),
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
        assert_eq!(stored["has_dangerous_entries"], file == 1);
        if file == 1 {
            assert_eq!(stored["dangerous_entries"], json!(["secret.EXE"]));
            assert!(!stored["entries"][0]["encrypted"].as_bool().unwrap());
            assert_eq!(stored["entries"][1]["encrypted"], true);
        }
    }
    c.api(
        "PUT",
        "settings/usenet-qol",
        Some(json!({"archive_trap_warnings":{"enabled":false}})),
        200,
    )
    .await;
    let off = c.api("GET", "archives/1/entries", None, 200).await;
    assert_eq!(off["has_dangerous_entries"], false);
    assert_eq!(off["dangerous_entries"], json!([]));
    assert_eq!(off["entries"].as_array().unwrap().len(), 2);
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
async fn set_members_report_gaps_only_for_visible_volumes_when_enabled() {
    use bindiggity_contracts::{ContentType, MembershipId, SetId};
    let f = fixture().await;
    let c = &f.client;
    let mut xml = String::from("<nzb>");
    for part in [1, 3] {
        xml.push_str(&format!(r#"<file subject="Post - &quot;Trip.part0{part}.rar&quot; yEnc (1/1)" poster="poster@test"><groups><group>alt.binaries.photos</group></groups><segments><segment number="1" bytes="35">vol{part}@test</segment></segments></file>"#));
    }
    xml.push_str("</nzb>");
    c.api("POST", "nzb/import", Some(json!({"xml":xml})), 200)
        .await;
    f.state
        .catalog
        .upsert_set_with_members(
            SetId(77),
            "Trip",
            ContentType::Archives,
            &[
                (MembershipId(101), FileId(1), 0),
                (MembershipId(102), FileId(2), 1),
            ],
        )
        .unwrap();
    let path = "sets/77/members?content_type=archives";
    let all = c.api("GET", path, None, 200).await;
    assert_eq!(all["volume_gaps"]["gaps"][0]["missing_parts"], json!([2]));
    let one = c.api("GET", &format!("{path}&limit=1"), None, 200).await;
    assert_eq!(one["volume_gaps"]["gaps"][0]["missing_parts"], json!([2]));
    let page2 = c
        .api("GET", &format!("{path}&offset=1&limit=1"), None, 200)
        .await;
    assert_eq!(page2.get("volume_gaps"), Some(&Value::Null));
    c.api(
        "PUT",
        "settings/usenet-qol",
        Some(json!({"volume_gap_detection":{"enabled":false}})),
        200,
    )
    .await;
    let disabled = c.api("GET", path, None, 200).await;
    assert_eq!(disabled.get("volume_gaps"), Some(&Value::Null));
    assert_eq!(disabled["members"], all["members"]);
}

#[tokio::test]
async fn archive_passwords_are_kept_found_and_removed() {
    let f = fixture_with(&[(9, "secret.nfo", "NOTES / PASS: IN-FILE")]).await;
    let c = &f.client;
    let file = |name: &str, article: &str| {
        format!(
            r#"<file subject="Post - &quot;{name}&quot; yEnc (1/1)" poster="poster@test"><groups><group>alt.binaries.photos</group></groups><segments><segment number="1" bytes="35">{article}</segment></segments></file>"#
        )
    };
    let archive = file("secret.rar", "archive@test");
    let xml = format!(
        r#"<nzb><head><meta type="password">from-nzb</meta></head>{archive}{}</nzb>"#,
        file("secret.nfo", "9@test")
    );
    let request = json!({"xml":xml,"file_name":"Post{{from-name}}.nzb"});
    let preview = c
        .api("POST", "nzb/preview", Some(request.clone()), 200)
        .await;
    assert_eq!(preview["has_password"], true);
    assert!(!preview.to_string().contains("from-"));
    let imported = c
        .api("POST", "nzb/import", Some(request.clone()), 200)
        .await;
    assert_eq!(imported["stored_passwords"], 2);
    assert_eq!(imported["newsgroup"]["group_name"], "alt.binaries.photos");
    let again = c.api("POST", "nzb/import", Some(request), 200).await;
    assert_eq!(again["stored_passwords"], 0);

    let known = |listing: &Value| -> Vec<(String, String)> {
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        listing["passwords"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (text(&p["value"]), text(&p["source"])))
            .collect()
    };
    let pair = |value: &str, source: &str| (value.to_owned(), source.to_owned());
    let path = "files/1/passwords";
    let listing = c.api("GET", path, None, 200).await;
    let from_nzb = [pair("from-nzb", "nzb"), pair("from-name", "nzb_name")];
    assert_eq!(known(&listing), from_nzb);
    assert_eq!(listing["encrypted"], false);

    let found = c.api("POST", "files/1/passwords/search", None, 200).await;
    assert_eq!(found["searched"], json!(["secret.nfo"]));
    assert_eq!(known(&found)[2], pair("IN-FILE", "text_file"));
    assert_eq!(found["passwords"][2]["source_name"], "secret.nfo");

    let added = c
        .api("POST", path, Some(json!({"value":" typed "})), 200)
        .await;
    assert_eq!(known(&added)[3], pair("typed", "user"));
    c.api("POST", path, Some(json!({"value":"  "})), 400).await;
    c.api("GET", "files/999/passwords", None, 400).await;

    // The NZB carries a password only when the files have exactly one.
    let export = json!({"file_ids":["1"]});
    let out = c.api("POST", "nzb/export", Some(export.clone()), 200).await;
    assert_eq!(out["report"]["includes_password"], false);
    for password in &added["passwords"].as_array().unwrap()[..3] {
        let one = format!("{path}/{}", password["password_id"]);
        c.api("DELETE", &one, None, 200).await;
        c.api("DELETE", &one, None, 404).await;
    }
    let out = c.api("POST", "nzb/export", Some(export), 200).await;
    assert_eq!(out["report"]["includes_password"], true);
    assert!(
        out["xml"]
            .as_str()
            .unwrap()
            .contains(r#"<meta type="password">typed</meta>"#)
    );

    let block = json!({"axis":"block","target_kind":"logical_file","target_id":"1"});
    c.api("POST", "policies", Some(block), 200).await;
    c.api("GET", path, None, 403).await;
}

#[tokio::test]
async fn a_changed_rule_never_deletes_the_download_that_it_leaves_out() {
    let f = fixture().await;
    let c = &f.client;
    let job = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await["job_id"].clone();
    c.succeeded(&job).await;
    let id = files(c).await[0]["file_id"].clone();
    let download = json!({"file_id":id,"dest_rel_path":"kept.jpg"});
    let job = c.api("POST", "downloads", Some(download), 201).await;
    c.succeeded(&job["jobs"][0]["job_id"]).await;
    set_switch(c, "auto_delete_on_block", true).await;
    let kept = f.root.path().join("downloads/kept.jpg");
    let shown = async || files(c).await.iter().any(|r| r["file_id"] == id);

    // Everything is blocked, except this file.
    let everything = json!({"node":"and","value":[]}).to_string();
    let mut rule = json!({"axis":"block","target_kind":"predicate","target_id":null,"predicate_json":everything,
        "exceptions":[{"target_kind":"logical_file","target_id":id}]});
    let made = c.api("POST", "policies", Some(rule.clone()), 200).await["rule"].clone();
    assert!(shown().await && files(c).await.len() == 1 && kept.exists());

    // A change leaves the exceptions out of account unless it lists them.
    let path = format!("policies/{}", made["rule_id"]);
    rule.as_object_mut().unwrap().remove("exceptions");
    rule["axis"] = json!("hide");
    rule["rule_revision"] = made["rule_revision"].clone();
    let changed = c.api("PUT", &path, Some(rule.clone()), 200).await["rule"].clone();
    assert_eq!(
        (
            &changed["rule_id"],
            &changed["axis"],
            &changed["rule_revision"]
        ),
        (&made["rule_id"], &json!("hide"), &json!(2))
    );
    assert!(shown().await && kept.exists());

    // Another window has changed the rule since.
    c.api("PUT", &path, Some(rule.clone()), 409).await;
    rule["rule_revision"] = json!(2);
    rule["axis"] = json!("block");
    rule["exceptions"] = json!([]);
    c.api("PUT", &path, Some(rule), 200).await;
    assert!(!shown().await && !kept.exists());
    let rules = c.api("GET", "policies", None, 200).await;
    assert_eq!(rules["rules"].as_array().unwrap().len(), 1);
    assert!(rules["exceptions"].as_array().unwrap().is_empty());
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
        let db = bindiggity_engine::catalog::open_contained_catalog(&f.root.path().join("catalog"))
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
            bindiggity_engine::downloads::download_and_publish(
                &f.root,
                &f.state.catalog,
                &[],
                file,
                DestinationRoot::Downloads,
                "denied.jpg"
            )
            .await,
            Err(bindiggity_contracts::ContractError::Unauthorized(_))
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

#[tokio::test]
async fn contextual_facets_thread_pages_and_bulk_category_actions() {
    let f = fixture().await;
    let c = &f.client;
    let job = c.api("POST", "jobs", Some(f.crawl.clone()), 201).await;
    c.succeeded(&job["job_id"]).await;

    let scope = json!({"scope":"followed_groups"});
    let base = json!({"scope":scope,"hide_known_incomplete":false,"evaluated_at_utc_secs":1797163200,"timezone_offset_secs":3600});
    let mut facets = base.clone();
    facets["dimensions"] = json!(["content_type", "extension", "group_name"]);
    facets["content_type"] = json!("photos");
    for limit in [0, 1, 51] {
        let mut bad = facets.clone();
        bad["max_crosspost_groups"] = json!(limit);
        c.api("POST", "query/facets", Some(bad), 400).await;
        c.api(
            "POST",
            "query",
            Some(json!({"ast":ast(),"max_crosspost_groups":limit})),
            400,
        )
        .await;
        c.api(
            "POST",
            "query/grouped",
            Some(json!({"query":ast(),"max_crosspost_groups":limit,
            "evaluated_at_utc_secs":1797163200,"timezone_offset_secs":3600})),
            400,
        )
        .await;
    }
    let grouped = c.api("POST", "query/facets", Some(facets), 200).await;
    assert_eq!(grouped["total_matching"], 3);
    let types = grouped["facets"][0]["buckets"].as_array().unwrap();
    let archive = &types.iter().find(|b| b["value"] == "archives").unwrap()["predicate"];
    assert_eq!(grouped["facets"][1]["buckets"][0]["file_count"], 3);
    assert_eq!(
        grouped["facets"][2]["buckets"][0]["value"],
        "alt.binaries.photos"
    );
    let levels = json!([{"key":"content_type","sort_by":"count","direction":"desc"},{"key":"extension","sort_by":"label","direction":"asc"}]);
    let mut thread = base.clone();
    thread["levels"] = levels.clone();
    thread["path"] = json!([]);
    thread["leaf_sort_keys"] = json!([]);
    thread["page_size"] = json!(1);
    let mut bad = thread.clone();
    bad["max_crosspost_groups"] = json!(1);
    c.api("POST", "query/thread-nodes", Some(bad), 400).await;
    let page = c
        .api("POST", "query/thread-nodes", Some(thread.clone()), 200)
        .await;
    assert_eq!(page["branches"][0]["value"], "photos");
    let cursor = page["next_cursor"].as_str().unwrap().to_owned();
    thread["cursor"] = json!(cursor);
    let page = c
        .api("POST", "query/thread-nodes", Some(thread.clone()), 200)
        .await;
    assert_eq!(page["branches"][0]["value"], "archives");
    let group = json!({"group_name":"alt.binaries.photos","endpoint_id":"1","followed":false});
    c.api("POST", "groups", Some(group.clone()), 200).await;
    assert_eq!(
        c.api("POST", "query/thread-nodes", Some(thread.clone()), 409)
            .await["error"],
        "stale_revision"
    );
    let mut group = group;
    group["followed"] = json!(true);
    c.api("POST", "groups", Some(group.clone()), 200).await;
    thread["cursor"] = Value::Null;
    let page = c
        .api("POST", "query/thread-nodes", Some(thread.clone()), 200)
        .await;
    thread["cursor"] = page["next_cursor"].clone();
    // An idempotent follow preserves the current snapshot.
    c.api("POST", "groups", Some(group), 200).await;
    c.api("POST", "query/thread-nodes", Some(thread.clone()), 200)
        .await;
    let stale = thread.clone();
    thread["cursor"] = Value::Null;
    thread["path"] =
        json!([{"key":"content_type","value":"photos"},{"key":"extension","value":"jpg"}]);
    let leaf = c.api("POST", "query/thread-nodes", Some(thread), 200).await;
    assert_eq!(leaf["total_distinct"], 3);
    let file = &leaf["files"][0];
    assert_eq!(file["group_names"], json!(["alt.binaries.photos"]));
    let name = file["display_filename"].as_str().unwrap();
    let id = FileId(file["file_id"].as_str().unwrap().parse().unwrap());
    let prefs = json!({"threaded_view_levels":levels,"show_sizes":true});
    assert_eq!(
        c.api("GET", "settings/ui-preferences", None, 200).await,
        json!({})
    );
    c.api("POST", "settings/ui-preferences", Some(prefs.clone()), 200)
        .await;
    assert_eq!(
        c.api("GET", "settings/ui-preferences", None, 200).await,
        prefs
    );
    let config = levels.to_string();
    let saved=c.api("POST","saved-searches",Some(json!({"name":"Releases","presentation":"threaded","query_ast":ast(),"thread_config_json":config})),201).await;
    assert_eq!(saved["search"]["thread_config_json"], config);
    assert_eq!(
        c.api("GET", "saved-searches", None, 200).await["searches"][0]["thread_config_json"],
        config
    );

    let mut archive_query = ast();
    archive_query["content_type"] = json!("archives");
    let archive_rows = c.api("POST", "query", Some(archive_query), 200).await;
    let archive_id = FileId(
        archive_rows["items"][0]["file_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
    );
    f.state.media.insert_bytes(archive_id, vec![1, 2, 3]);
    let blocked = c
        .api(
            "POST",
            "categories/policy",
            Some(json!({"action":"block","predicates":[archive,archive],"mode":"combined"})),
            200,
        )
        .await;
    assert!(f.state.media.get(archive_id).is_none());
    assert_eq!(
        c.get(&format!("/api/v1/media/{archive_id}")).await.status,
        403
    );
    assert_eq!(blocked["affected_files"], 1);
    assert_eq!(blocked["rule_ids"].as_array().unwrap().len(), 1);
    assert_eq!(
        c.api("POST", "query/thread-nodes", Some(stale), 409).await["error"],
        "stale_revision"
    );
    c.api(
        "POST",
        "categories/policy",
        Some(json!({"action":"protect","predicates":[archive]})),
        400,
    )
    .await;
    c.api(
        "POST",
        "categories/policy",
        Some(json!({"action":"hide","predicates":[]})),
        400,
    )
    .await;

    let download = c
        .api(
            "POST",
            "downloads",
            Some(json!({"file_id":file["file_id"],"dest_rel_path":"category/one.jpg"})),
            201,
        )
        .await;
    c.succeeded(&download["jobs"][0]["job_id"]).await;
    assert_eq!(c.get(&format!("/api/v1/media/{id}")).await.status, 200);
    let block = json!({"action":"block","file_ids":[file["file_id"]],"delete_local_copies":true});
    let plan = c
        .api("POST", "categories/policy/plan", Some(block.clone()), 200)
        .await;
    assert_eq!(
        plan,
        json!({"affected_files":1,"local_copies_count":1,"local_copies_bytes":3,"protected_copies":0})
    );
    let copy = f.root.path().join("downloads/category/one.jpg");
    assert!(copy.is_file());
    let made = c.api("POST", "categories/policy", Some(block), 200).await;
    assert_eq!(
        (&made["deleted_copies"], &made["kept_copies"]),
        (&json!(1), &json!(0))
    );
    assert!(!copy.exists());
    assert_eq!(c.get(&format!("/api/v1/media/{id}")).await.status, 403);
    let rules = json!({"rule_ids": made["rule_ids"]});
    let undone = c
        .api("POST", "categories/policy/undo", Some(rules), 200)
        .await;
    assert_eq!(undone["deleted"], 1);
    let download = c
        .api(
            "POST",
            "downloads",
            Some(json!({"file_id":file["file_id"],"dest_rel_path":"category/one.jpg"})),
            201,
        )
        .await;
    c.succeeded(&download["jobs"][0]["job_id"]).await;
    f.state.media.insert_bytes(id, vec![1, 2, 3]);
    let mut delete = json!({"scope":scope,"content_type":"photos","predicates":[{"node":"leaf","value":{"op":"eq","field":"filename","value":name}}]});
    let plan = c
        .api("POST", "categories/delete/plan", Some(delete.clone()), 200)
        .await;
    assert_eq!(plan["matching_files"], 1);
    assert_eq!(plan["eligible_files"], 0);
    assert_eq!(plan["local_copies_count"], 1);
    assert_eq!(plan["local_copies_bytes"], 3);
    c.api(
        "POST",
        "categories/delete/execute",
        Some(delete.clone()),
        400,
    )
    .await;
    assert!(f.root.path().join("downloads/category/one.jpg").is_file());
    delete["confirmed"] = json!(true);
    delete["delete_local_copies"] = json!(true);
    let path = f.root.path().join("downloads/category/one.jpg");
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"new").unwrap();
    let partial = c
        .api(
            "POST",
            "categories/delete/execute",
            Some(delete.clone()),
            200,
        )
        .await;
    assert_eq!(partial["deleted_files"], 0);
    assert_eq!(
        partial["failed_local_paths"],
        json!(["downloads/category/one.jpg"])
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    assert_eq!(f.state.catalog.list_local_copies().unwrap().len(), 1);
    assert!(f.state.media.get(id).is_some());
    std::fs::write(&path, original).unwrap();
    let result = c
        .api("POST", "categories/delete/execute", Some(delete), 200)
        .await;
    assert_eq!(result["deleted_files"], 1);
    assert_eq!(result["skipped_protected_files"], 0);
    assert!(f.state.media.get(id).is_none());
    assert!(!f.root.path().join("downloads/category/one.jpg").exists());
    c.api("GET", &format!("files/{id}"), None, 404).await;
}
