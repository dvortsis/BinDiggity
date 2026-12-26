//! HTTP integration gate for provider accounts, tests, watches, duplicates, presets and the
//! automation switches (CFW-002, CFW-003, CFW-010, CFW-013, CFW-014, CFW-017, F-008).

#[path = "support/phase6_http.rs"]
mod http;

use bindiggity_contracts::FileId;
use bindiggity_contracts::ProviderEndpointId;
use bindiggity_engine::catalog::SqliteCatalog;
use bindiggity_engine::nntp::{Endpoint, Pool};
use bindiggity_engine::storage::PrivateRootManager;
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, automation, backups_api,
    build_router, random_256bit_hex, retention::Cleaner,
};
use http::{Client, TempDir, send_http};
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::net::TcpListener;

const GROUP: &str = "alt.binaries.photos";

/// A 320 x 200 bitmap header, padded so that a test has something to transfer. The simulator
/// sends text, and every byte here has a printable yEnc form.
fn bitmap(seed: u8) -> Vec<u8> {
    let mut bytes = b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
    bytes.extend(320u32.to_le_bytes());
    bytes.extend(200u32.to_le_bytes());
    bytes.extend([1, 0, 24, 0]);
    bytes.resize(20_000, seed);
    bytes
}

fn yenc(name: &str, data: &[u8]) -> Vec<String> {
    let mut lines = vec![format!("=ybegin line=128 size={} name={name}", data.len())];
    for chunk in data.chunks(64) {
        let mut line = String::new();
        for byte in chunk {
            let plain = byte.wrapping_add(42);
            let escaped = plain.wrapping_add(64);
            if (33..127).contains(&plain) && !b"=.".contains(&plain) {
                line.push(plain as char);
            } else {
                assert!((33..127).contains(&escaped), "byte {byte} is not printable");
                line.extend(['=', escaped as char]);
            }
        }
        lines.push(line);
    }
    lines.push(format!(
        "=yend size={} crc32={:08x}",
        data.len(),
        crc32fast::hash(data)
    ));
    lines
}

fn article(number: u64, name: &str, data: &[u8]) -> SimArticle {
    SimArticle {
        article_number: number,
        message_id: format!("<{number}@test>"),
        subject: format!("Collection - {name} [1/1]"),
        from: "poster@test".into(),
        date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
        declared_bytes: data.len() as u64,
        raw_body_lines: yenc(name, data),
    }
}

struct Fixture {
    client: Client,
    state: Arc<AppState>,
    root: Arc<PrivateRootManager>,
    endpoint: ProviderEndpointId,
    group_id: String,
    epoch_id: String,
    _sim: SimHandle,
    server: tokio::task::JoinHandle<()>,
    _temp: TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn start(label: &str) -> Self {
        let temp = TempDir::new(label);
        let root = Arc::new(PrivateRootManager::open(&temp.0.join("root")).unwrap());
        let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
        let group = SimGroup {
            name: GROUP.into(),
            articles: (1..=4u8)
                .map(|n| {
                    let name = format!("harbour-{n}.bmp");
                    (n.into(), article(n.into(), &name, &bitmap(n)))
                })
                .collect(),
        };
        let sim = SimServer::start(SimConfig {
            groups: [(GROUP.into(), group)].into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let (endpoint, group_id, epoch_id) = catalog
            .ensure_provider_group_epoch("primary", "127.0.0.1", sim.addr.port(), GROUP)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (host, origin) = (addr.to_string(), format!("http://{addr}"));
        let nonce = random_256bit_hex();
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: host.clone(),
            expected_origin: origin.clone(),
            bootstrap_nonce: nonce.clone(),
        });
        let state = AppState::new(catalog, auth, EventBus::new(64), MediaRegistry::new()).unwrap();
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
        let cookie = boot.header("set-cookie").unwrap();
        let client = Client {
            addr,
            cookie: cookie.split(';').next().unwrap().into(),
            csrf: boot.json()["csrf_token"].as_str().unwrap().into(),
        };
        let mut roots = RootCertStore::empty();
        let cert = CertificateDer::from(sim.cert_der.clone());
        roots.add(cert).unwrap();
        let provider = Endpoint {
            id: endpoint,
            host: "127.0.0.1".into(),
            port: sim.addr.port(),
            server_name: "localhost".into(),
            roots,
            credentials: None,
            compress: false,
        };
        let pool = Arc::new(Pool::new(provider, 4.try_into().unwrap()).unwrap());
        state
            .attach_storage_and_pools(root.clone(), vec![pool])
            .unwrap();
        state.start_job_runner();
        Self {
            client,
            state,
            root,
            endpoint,
            group_id: group_id.to_string(),
            epoch_id: epoch_id.to_string(),
            _sim: sim,
            server,
            _temp: temp,
        }
    }

    async fn api(&self, method: &str, path: &str, body: Option<Value>, status: u16) -> Value {
        let path = format!("/api/v1/{path}");
        let response = self.client.request(method, &path, body, None).await;
        let text = String::from_utf8_lossy(&response.body).into_owned();
        assert_eq!(response.status, status, "{method} {path}: {text}");
        response.json()
    }

    async fn get(&self, path: &str) -> Value {
        let response = self.client.get(&format!("/api/v1/{path}")).await;
        assert_eq!(response.status, 200, "{path}");
        response.json()
    }

    async fn finish(&self, job: &Value) {
        let path = format!("jobs/{}", job["job_id"].as_str().unwrap());
        for _ in 0..1000 {
            let job = self.get(&path).await;
            match job["state"].as_str() {
                Some("succeeded") => return,
                Some("queued" | "running") => tokio::time::sleep(Duration::from_millis(15)).await,
                _ => panic!("unexpected job {job}"),
            }
        }
        panic!("job did not finish");
    }

    async fn crawl(&self) {
        let payload = json!({"group_name":GROUP,"group_id":self.group_id,"epoch_id":self.epoch_id});
        let body = json!({"kind":"header_crawl","payload":payload});
        let job = self.api("POST", "jobs", Some(body), 201).await;
        self.finish(&job).await;
    }

    /// File IDs in filename order.
    async fn files(&self) -> Vec<String> {
        let result = self.api("POST", "query", Some(photos()), 200).await;
        let mut files: Vec<_> = result["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let name = f["display_filename"].as_str().unwrap().to_owned();
                (name, f["file_id"].as_str().unwrap().to_owned())
            })
            .collect();
        files.sort();
        files.into_iter().map(|(_, id)| id).collect()
    }

    async fn switch(&self, key: &str, enabled: bool) {
        let path = format!("automation/switches/{key}");
        let body = json!({"enabled":enabled});
        self.api("POST", &path, Some(body), 200).await;
    }

    /// Follow-up work on a download runs beside the job, so wait for its effect.
    async fn eventually(&self, path: &str, done: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..400 {
            let value = self.get(path).await;
            if done(&value) {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        panic!("{path} never reached the expected state");
    }

    fn tick(&self) {
        automation::tick(&self.state, now(), &mut None);
    }
}

fn now() -> i64 {
    let elapsed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    elapsed.unwrap().as_secs() as i64
}

fn photos() -> Value {
    json!({"semantic_version":1,"content_type":"photos","projection":"files",
        "scope":{"scope":"followed_groups"},"set_gate":null,"member_selector":null,
        "hierarchy_keys":[],"sort_keys":[],"include_singletons_in_sets":true,
        "hide_known_incomplete":false,"evaluated_at_utc_secs":1797163200,
        "timezone_offset_secs":0,"page_size":50})
}

fn stage<'a>(report: &'a Value, name: &str) -> &'a Value {
    let stages = report["report"]["stages"].as_array().unwrap();
    stages.iter().find(|s| s["stage"] == name).unwrap()
}

#[tokio::test]
async fn usage_is_measured_and_an_exhausted_allowance_stops_the_account() {
    let f = Fixture::start("usage").await;
    f.crawl().await;
    let path = format!("provider-usage/{}", f.endpoint);
    let used = f.get("provider-usage").await["providers"][0]["observed_bytes"].clone();
    assert!(used.as_u64().unwrap() > 500, "{used}");

    // Usage survives a restart, because the tick saves it.
    f.tick();
    let saved = f.state.catalog.with_reader(|db| {
        Ok(db
            .query_row("SELECT observed_bytes FROM provider_usage", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap())
    });
    assert_eq!(saved.unwrap(), used.as_i64().unwrap());

    let allowance = json!({"allowance_bytes":100,"reset_at_utc":null,"reset_timezone":null,
        "reported_remaining_bytes":5000});
    let row = f.api("PUT", &path, Some(allowance), 200).await["providers"][0].clone();
    assert_eq!(row["exhausted"], true);
    assert_eq!(row["reported_remaining_bytes"], 5000);
    let test = format!("providers/{}/test", f.endpoint);
    let report = f.api("POST", &test, Some(json!({})), 200).await;
    assert_eq!(report["report"]["ok"], false);
    assert_eq!(stage(&report, "local_limits")["status"], "failed");

    // Only the user's own reset starts a new period.
    f.tick();
    assert_eq!(
        f.get("provider-usage").await["providers"][0]["exhausted"],
        true
    );
    let row = f
        .api("POST", &format!("{path}/reset"), Some(json!({})), 200)
        .await;
    assert_eq!(row["providers"][0]["observed_bytes"], 0);
    assert_eq!(row["providers"][0]["exhausted"], false);
    let allowance = json!({"allowance_bytes":10_000_000,"reset_at_utc":null,
        "reset_timezone":null,"reported_remaining_bytes":null});
    f.api("PUT", &path, Some(allowance), 200).await;
    let report = f.api("POST", &test, Some(json!({})), 200).await;
    assert_eq!(report["report"]["ok"], true);
}

#[tokio::test]
async fn provider_tests_are_explicit_bounded_and_respect_offline_mode() {
    let f = Fixture::start("provider_test").await;
    f.crawl().await;
    let file = f.files().await[0].clone();
    let test = format!("providers/{}/test", f.endpoint);
    let report = f
        .api("POST", &test, Some(json!({"file_id":file})), 200)
        .await;
    assert_eq!(report["report"]["ok"], true, "{report}");
    assert_eq!(report["group_name"], GROUP);
    for name in ["local_limits", "tls", "overview", "body"] {
        assert_eq!(stage(&report, name)["status"], "passed", "{name}");
    }

    let speed = format!("providers/{}/test-throughput", f.endpoint);
    let mut request = json!({"max_bytes":30_000,"max_seconds":10,"connections":1});
    f.api("POST", &speed, Some(request.clone()), 400).await;
    request["confirmed"] = json!(true);
    let result = f.api("POST", &speed, Some(request.clone()), 200).await;
    let received = result["report"]["received_bytes"].as_u64().unwrap();
    // One article is about 21 kB, so the byte limit ends the test inside the second.
    assert!((30_000..60_000).contains(&received), "{result}");
    assert_eq!(result["report"]["ended_by"], "bytes");

    f.switch("offline_mode", true).await;
    f.api("POST", &speed, Some(request), 503).await;
    f.api("POST", &test, Some(json!({})), 503).await;
    // Estimating a crawl asks the provider too.
    let crawl = json!({"group_name":GROUP,"group_id":f.group_id,"epoch_id":f.epoch_id});
    f.api("POST", "crawls/estimate", Some(crawl.clone()), 503)
        .await;
    f.switch("offline_mode", false).await;
    f.api("POST", "crawls/estimate", Some(crawl), 200).await;
}

#[tokio::test]
async fn bandwidth_cap_and_connection_limit_apply_without_a_restart() {
    let f = Fixture::start("limits").await;
    let policy = json!({"bytes_per_sec":1_000_000,"until_utc":now()+3600});
    let saved = f.api("PUT", "bandwidth", Some(policy), 200).await;
    assert_eq!(saved["effective_bytes_per_sec"], 1_000_000);
    let governor = f.state.media_coordinator.governor();
    assert_eq!(governor.bandwidth(), Some(1_000_000));
    automation::tick(&f.state, now(), &mut None);
    assert_eq!(governor.bandwidth(), Some(1_000_000));
    f.api("PUT", "bandwidth", Some(json!({"bytes_per_sec":1})), 400)
        .await;

    let limits = json!({"max_connections_per_provider":2,"prefetch_window":2,"batch_size":100,
        "max_concurrent_downloads":1});
    let body = json!({"profile_name":"custom","custom_limits":limits});
    f.api("POST", "settings/profile", Some(body), 200).await;
    let usage = f.get("provider-usage").await;
    let connections = &usage["connections"][f.endpoint.to_string()];
    assert_eq!(connections["connection_limit"], 2);
    assert_eq!(connections["connection_cap"], 4);
}

#[tokio::test]
async fn a_watch_reports_a_crawl_once_and_never_downloads() {
    let f = Fixture::start("watch").await;
    let input = json!({"name":"Harbour","query_ast":photos(),"search_phrase":"harbour"});
    let watch = f.api("POST", "watches", Some(input.clone()), 201).await["watch"].clone();
    f.api("POST", "watches", Some(input), 400).await;
    f.tick();
    f.crawl().await;
    f.tick();
    f.crawl().await;
    f.tick();
    let inbox = f.get("review-items").await;
    let items = inbox["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "{inbox}");
    assert!(items.iter().all(|i| i["reason"] == "new_file"));
    let downloads = f.get("downloads").await;
    assert_eq!(downloads["jobs"].as_array().unwrap().len(), 0);

    let first = items[0]["item_id"].clone();
    let body = json!({"item_ids":[first]});
    f.api("POST", "review-items/reviewed", Some(body), 200)
        .await;
    assert_eq!(f.get("watches").await["watches"][0]["new_items"], 3);
    let path = format!("watches/{}", watch["watch_id"]);
    f.api("DELETE", &path, None, 200).await;
    assert_eq!(f.get("review-items").await["items"], json!([]));
}

#[tokio::test]
async fn preset_downloads_use_the_previewed_paths_and_leave_facts_behind() {
    let f = Fixture::start("preset").await;
    f.crawl().await;
    let files = f.files().await;
    f.api(
        "PUT",
        "download-history",
        Some(json!({"enabled":true})),
        200,
    )
    .await;
    let preset = json!({"name":"By group","path_template":"{group}/{year}","collision":"rename",
        "priority":1});
    let bad = json!({"name":"Bad","path_template":"../out","collision":"rename","priority":0});
    f.api("POST", "destination-presets", Some(bad), 400).await;
    let id = f
        .api("POST", "destination-presets", Some(preset), 201)
        .await["preset"]["preset_id"]
        .clone();
    let request = json!({"preset_id":id,"file_ids":[files[0]]});
    let plan = f
        .api("POST", "destination-presets/preview", Some(request), 200)
        .await;
    let path = format!("{GROUP}/2026/harbour-1.bmp");
    assert_eq!(plan["items"][0]["dest_rel_path"], path.as_str());

    // A path that was never previewed is refused, and nothing is queued.
    let changed =
        json!({"preset_id":id,"items":[{"file_id":files[0],"dest_rel_path":"other.bmp"}]});
    let conflict = f.api("POST", "downloads/preset", Some(changed), 409).await;
    assert_eq!(conflict["error"], "preset_plan_changed");
    assert_eq!(f.get("downloads").await["jobs"], json!([]));

    let confirmed = json!({"preset_id":id,"items":[{"file_id":files[0],"dest_rel_path":path}]});
    let queued = f
        .api("POST", "downloads/preset", Some(confirmed), 201)
        .await;
    assert_eq!(queued["jobs"][0]["priority"], 1);
    f.finish(&queued["jobs"][0]).await;
    let on_disk = f.root.path().join("downloads").join(&path);
    assert_eq!(std::fs::read(on_disk).unwrap(), bitmap(1));

    let report = format!("files/{}/duplicates", files[0]);
    let status = f
        .eventually(&report, |r| r["status"]["history"]["state"] == "completed")
        .await;
    assert_eq!(status["status"]["local_copy"], "present");
    let facts = f
        .eventually(&format!("files/{}/media-facts", files[0]), |r| {
            r["facts"] != Value::Null
        })
        .await;
    assert_eq!(facts["facts"]["width"], 320);

    // The same field works as a filter, and files that were not read stay unknown.
    let mut query = photos();
    query["member_selector"] =
        json!({"node":"leaf","value":{"op":"gte_i64","field":"width","value":300}});
    let found = f.api("POST", "query", Some(query), 200).await;
    assert_eq!(found["total_distinct"], 1);

    let body = json!({"file_ids":[files[0],files[1]]});
    let response = f.client.post("/api/v1/files/export", body.clone()).await;
    let csv = String::from_utf8(response.body).unwrap();
    assert!(csv.lines().nth(1).unwrap().contains(",320,200,"), "{csv}");
    assert!(csv.lines().nth(2).unwrap().ends_with(",,,,,,,,,,"), "{csv}");
    let statuses = f.api("POST", "files/status", Some(body), 200).await;
    assert_eq!(statuses["files"][1]["local_copy"], Value::Null);
    assert_eq!(statuses["files"][1]["history"]["state"], "no_record");
}

/// Remembers what it was asked for in place of opening it.
#[derive(Default)]
struct RecordingOpener(std::sync::Mutex<Vec<(&'static str, std::path::PathBuf)>>);

impl bindiggity_server::saved_files_api::FileOpener for RecordingOpener {
    fn open(&self, file: &std::path::Path) -> std::io::Result<()> {
        self.0.lock().unwrap().push(("open", file.into()));
        Ok(())
    }
    fn show(&self, path: &std::path::Path) -> std::io::Result<()> {
        self.0.lock().unwrap().push(("show", path.into()));
        Ok(())
    }
}

#[tokio::test]
async fn downloaded_files_are_opened_by_number_and_only_when_they_cannot_run() {
    let f = Fixture::start("open").await;
    f.crawl().await;
    let files = f.files().await;
    for (file, name) in [(&files[0], "photo.bmp"), (&files[1], "setup.exe")] {
        let request = json!({"file_id":file,"dest_rel_path":name});
        let queued = f.api("POST", "downloads", Some(request), 201).await;
        f.finish(&queued["jobs"][0]).await;
    }
    let listed = f.get("downloads").await["local_copies"].clone();
    let copy = |name: &str| {
        let path = format!("downloads/{name}");
        let copies = listed.as_array().unwrap();
        copies
            .iter()
            .find(|c| c["managed_rel_path"] == path.as_str())
            .unwrap()
            .clone()
    };
    let (photo, program) = (copy("photo.bmp"), copy("setup.exe"));
    assert_eq!(photo["openable"], true);
    assert_eq!(program["openable"], false);
    let status = f
        .api(
            "POST",
            "files/status",
            Some(json!({"file_ids":[files[0],files[2]]})),
            200,
        )
        .await;
    let saved = &status["files"][0]["saved"];
    assert_eq!(saved["local_copy_id"], photo["local_copy_id"]);
    assert_eq!(saved["openable"], true);
    assert_eq!(status["files"][1]["saved"], Value::Null);
    let route = |copy: &Value, action: &str| {
        format!(
            "downloads/{}/{action}",
            copy["local_copy_id"].as_str().unwrap()
        )
    };

    // Without a desktop, as in Docker, nothing opens and the browser gets a copy to save.
    assert_eq!(f.get("downloads/location").await["opens_files"], false);
    let refused = f
        .api("POST", &route(&photo, "open"), Some(json!({})), 400)
        .await;
    assert!(refused["message"].as_str().unwrap().contains("Windows app"));
    f.api("POST", "downloads/location/show", None, 400).await;
    let content = format!("/api/v1/{}", route(&program, "content"));
    let sent = f.client.get(&content).await;
    assert_eq!(sent.status, 200);
    assert_eq!(sent.body, bitmap(2));
    assert_eq!(
        sent.header("content-disposition").unwrap(),
        "attachment; filename*=UTF-8''setup.exe"
    );
    assert_eq!(
        sent.header("content-type").unwrap(),
        "application/octet-stream"
    );

    let opener = Arc::new(RecordingOpener::default());
    f.state.attach_file_opener(opener.clone());
    assert_eq!(f.get("downloads/location").await["opens_files"], true);
    f.api("POST", &route(&photo, "open"), Some(json!({})), 200)
        .await;
    let in_folder = || Some(json!({"in_folder":true}));
    f.api("POST", &route(&program, "open"), in_folder(), 200)
        .await;
    f.api("POST", "downloads/location/show", None, 200).await;
    let folder = f.root.path().join("downloads");
    let expected = [
        ("open", folder.join("photo.bmp")),
        ("show", folder.join("setup.exe")),
        ("show", folder.clone()),
    ];
    let without_prefix = |path: &std::path::Path| {
        let text = path
            .to_string_lossy()
            .replace('/', std::path::MAIN_SEPARATOR_STR);
        text.trim_start_matches(r"\\?\").to_owned()
    };
    for (asked, expected) in opener.0.lock().unwrap().iter().zip(&expected) {
        assert_eq!(asked.0, expected.0);
        assert_eq!(without_prefix(&asked.1), without_prefix(&expected.1));
    }

    // A program is never started, and neither a path nor an unknown number opens anything.
    let refused = f
        .api("POST", &route(&program, "open"), Some(json!({})), 400)
        .await;
    assert!(refused["message"].as_str().unwrap().contains("could run"));
    f.api("POST", "downloads/photo.bmp/open", Some(json!({})), 400)
        .await;
    f.api("POST", "downloads/999999/open", Some(json!({})), 404)
        .await;
    let path = Some(json!({"path":"setup.exe"}));
    let extra = f
        .client
        .request(
            "POST",
            &format!("/api/v1/{}", route(&photo, "open")),
            path,
            None,
        )
        .await;
    assert_eq!(extra.status, 422);
    std::fs::remove_file(folder.join("photo.bmp")).unwrap();
    f.api("POST", &route(&photo, "open"), in_folder(), 404)
        .await;
    f.api(
        "POST",
        &format!("files/{}/block", files[1].as_str()),
        None,
        200,
    )
    .await;
    f.api("POST", &route(&program, "open"), in_folder(), 403)
        .await;
    assert_eq!(f.client.get(&content).await.status, 403);
    assert_eq!(opener.0.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn about_names_the_build_only_to_a_signed_in_reader() {
    use bindiggity_server::about_api::{Build, is_link};
    let f = Fixture::start("about").await;
    let unknown = f.get("about").await;
    assert_eq!(unknown["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(unknown["build"], json!(null));

    let recorded = "77ffd84c0de77ffd84c0de77ffd84c0de77ffd84 2026-12-25T10:49:03+01:00";
    f.state.attach_build(Build::parse(recorded).unwrap());
    let about = f.get("about").await;
    let (commit, time) = recorded.split_once(' ').unwrap();
    assert_eq!(
        about["build"],
        json!({"commit": commit, "committed_at": time})
    );
    // The app window opens exactly the addresses that the page gets.
    for link in about["links"].as_object().unwrap().values() {
        assert!(is_link(link.as_str().unwrap()), "{link}");
    }

    let stranger = Client {
        addr: f.client.addr,
        cookie: String::new(),
        csrf: String::new(),
    };
    assert_eq!(stranger.get("/api/v1/about").await.status, 401);
}

#[tokio::test]
async fn files_with_a_common_subject_are_saved_in_one_folder() {
    let f = Fixture::start("subject_folder").await;
    f.crawl().await;
    let files = f.files().await;
    let saved = |path: &str| std::fs::read(f.root.path().join("downloads").join(path));

    // A copy at a place the user chose stays there, and is not fetched again.
    let body = json!({"file_id":files[3],"dest_rel_path":"harbour-4.bmp"});
    let queued = f.api("POST", "downloads", Some(body), 201).await;
    f.finish(&queued["jobs"][0]).await;
    let again = f
        .api("POST", "downloads", Some(json!({"file_id":files[3]})), 201)
        .await;
    assert_eq!(again["jobs"], json!([]));
    assert_eq!(
        again["already_downloaded"][0]["managed_rel_path"],
        "downloads/harbour-4.bmp"
    );

    // One file alone, then the others as a selection.
    let queued = f
        .api("POST", "downloads", Some(json!({"file_id":files[0]})), 201)
        .await;
    f.finish(&queued["jobs"][0]).await;
    let ids: Vec<_> = files[..3]
        .iter()
        .map(|id| FileId(id.parse().unwrap()))
        .collect();
    let created = f.state.catalog.create_selection_manifest("download", &ids);
    let manifest = created.unwrap().0.to_string();
    let queued = f
        .api(
            "POST",
            "downloads",
            Some(json!({"manifest_id":manifest})),
            201,
        )
        .await;
    assert_eq!(queued["already_downloaded"].as_array().unwrap().len(), 1);
    for job in queued["jobs"].as_array().unwrap() {
        f.finish(job).await;
    }
    for n in 1..=3 {
        let path = format!("Collection/harbour-{n}.bmp");
        assert_eq!(saved(&path).unwrap(), bitmap(n), "{path}");
    }
    assert_eq!(saved("harbour-4.bmp").unwrap(), bitmap(4));
}

#[tokio::test]
async fn blocking_deletes_the_local_copy_only_with_its_switch_on() {
    let f = Fixture::start("block").await;
    f.crawl().await;
    let files = f.files().await;
    for id in &files[..3] {
        let queued = f
            .api("POST", "downloads", Some(json!({"file_id":id})), 201)
            .await;
        f.finish(&queued["jobs"][0]).await;
    }
    let exists = |n: usize| {
        let name = format!("downloads/Collection/harbour-{n}.bmp");
        f.root.path().join(name).exists()
    };
    let block = |n: usize| format!("files/{}/block", files[n]);
    f.api("POST", &block(0), Some(json!({})), 200).await;
    assert!(exists(1));
    f.switch("auto_delete_on_block", true).await;
    f.api("POST", &block(1), Some(json!({})), 200).await;
    assert!(!exists(2));
    // The file blocked before the switch was on, and the file that is not blocked, are kept.
    assert!(exists(1) && exists(3));
    f.switch("optional_automation", false).await;
    f.api("POST", &block(2), Some(json!({})), 200).await;
    assert!(exists(3));
}

#[tokio::test]
async fn automatic_backup_runs_once_a_day_behind_both_switches() {
    let f = Fixture::start("backup").await;
    let count = |v: Value| v["receipts"].as_array().unwrap().len();
    f.tick();
    assert_eq!(count(f.get("backups").await), 0);
    f.switch("auto_backup", true).await;
    f.tick();
    f.tick();
    assert_eq!(count(f.get("backups").await), 1);
    automation::tick(&f.state, now() + 90_000, &mut None);
    assert_eq!(count(f.get("backups").await), 2);
}

#[tokio::test]
async fn old_automatic_backups_are_removed_and_backups_made_by_hand_stay() {
    let f = Fixture::start("backup_rotation").await;
    let day = |n: i64| automation::tick(&f.state, now() + n * 90_000, &mut None);
    let by_hand = f
        .api("POST", "backups", Some(json!({"tier":"tier_a"})), 200)
        .await["receipt"]
        .clone();
    assert_eq!(by_hand["origin"], "manual");
    f.switch("auto_backup", true).await;
    f.api(
        "PUT",
        "backups/policy",
        Some(json!({"keep_settings":0,"keep_full":2})),
        400,
    )
    .await;
    let policy = json!({"keep_settings":2,"keep_full":2});
    let view = f
        .api("PUT", "backups/policy", Some(policy.clone()), 200)
        .await;
    assert_eq!(view["policy"], policy);
    (1..=4).for_each(day);
    let origins = |v: &Value| -> Vec<String> {
        let rows = v["receipts"].as_array().unwrap().iter();
        assert!(rows.clone().all(|r| r["file_present"] == true));
        rows.map(|r| r["origin"].as_str().unwrap().to_owned())
            .collect()
    };
    let view = f.get("backups").await;
    assert_eq!(origins(&view), ["auto", "auto", "manual"]);
    assert!(view["status"]["settings"]["last_auto_utc"].is_i64());
    let files = || {
        std::fs::read_dir(f.root.path().join("backups"))
            .unwrap()
            .count()
    };
    assert_eq!(files(), 3);

    f.switch("auto_backup_cleanup", false).await;
    (5..=6).for_each(day);
    assert_eq!(files(), 5, "with the switch off, all of them stay");

    let path = format!("backups/{}", by_hand["receipt_id"]);
    let restored = f
        .api("POST", &format!("{path}/restore"), Some(json!({})), 200)
        .await;
    assert!(restored["restored_rows"].as_u64().unwrap() > 0);
    let switches = f.get("automation/switches").await;
    let backup = switches["switches"].as_array().unwrap().iter();
    let backup = backup.clone().find(|s| s["switch_key"] == "auto_backup");
    assert_eq!(
        backup.unwrap()["enabled"],
        false,
        "as it was when backed up"
    );

    let left = f.api("DELETE", &path, None, 200).await;
    assert_eq!(origins(&left), ["auto"; 4]);
    f.api("DELETE", &path, None, 404).await;
    f.api("POST", &format!("{path}/restore"), Some(json!({})), 404)
        .await;
}

#[tokio::test]
async fn a_full_backup_is_made_weekly_only_when_asked_for_and_no_job_runs() {
    let f = Fixture::start("backup_full").await;
    let run = |days: i64| backups_api::back_up_catalog(&f.state, now() + days * 86_400).unwrap();
    let state = |v: Value| {
        (
            v["receipts"].as_array().unwrap().len(),
            v["status"]["full"].clone(),
        )
    };
    run(0);
    let (count, status) = state(f.get("backups").await);
    assert_eq!(
        (count, &status["problem"]),
        (0, &Value::Null),
        "off by default"
    );

    f.switch("auto_backup_full", true).await;
    let running = |running: bool| {
        let job = if running {
            "INSERT INTO durable_jobs(job_id,kind,state,payload_json,created_at_utc,updated_at_utc)
             VALUES(900,'header_crawl','running','{}',0,0)"
        } else {
            "DELETE FROM durable_jobs WHERE job_id=900"
        };
        let db = rusqlite::Connection::open(f.root.path().join("catalog/catalog.db")).unwrap();
        db.execute(job, []).unwrap();
    };
    running(true);
    run(0);
    let (count, status) = state(f.get("backups").await);
    assert_eq!((count, &status["problem"]), (0, &json!("jobs_running")));
    running(false);
    run(0);
    run(6);
    let view = f.get("backups").await;
    assert_eq!(view["receipts"][0]["tier"], "tier_b");
    assert_eq!(view["receipts"][0]["origin"], "auto");
    assert_eq!(view["running"], Value::Null);
    let (count, status) = state(view);
    assert_eq!((count, &status["problem"]), (1, &Value::Null));
    (1..=3).for_each(|week| run(week * 8));
    let (count, _) = state(f.get("backups").await);
    assert_eq!(count, 2, "the newest two are kept");
}

#[tokio::test]
async fn the_new_routes_need_a_session() {
    let f = Fixture::start("auth").await;
    let host = f.client.addr.to_string();
    for (method, path) in [
        ("GET", "provider-usage"),
        ("GET", "watches"),
        ("GET", "review-items"),
        ("GET", "download-history"),
        ("GET", "destination-presets"),
        ("POST", "files/export"),
        ("POST", "downloads/preset"),
    ] {
        let path = format!("/api/v1/{path}");
        let headers = [("Host", host.as_str())];
        let response = send_http(f.client.addr, method, &path, &headers, None).await;
        assert!(
            matches!(response.status, 401 | 403),
            "{path}: {}",
            response.status
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn old_posts_are_removed_daily_only_where_the_user_asked() {
    let f = Fixture::start("retention").await;
    f.crawl().await;
    let files = f.files().await;
    let clean = |clock: i64, stop: bool| {
        Cleaner::default()
            .run_due(&f.state, || clock, &AtomicBool::new(stop))
            .unwrap();
    };
    clean(now(), false);
    assert_eq!(f.files().await, files, "nothing is removed by default");
    assert_eq!(
        f.get("storage/retention").await,
        json!({"rules":[],"hold":null})
    );

    let rule = json!({"group_id":f.group_id,"keep_days":1});
    let plan = f
        .api("POST", "storage/retention/plan", Some(rule.clone()), 200)
        .await;
    assert_eq!(plan["expired_files"], 4);
    f.api("PUT", "storage/retention", Some(rule), 400).await;
    let bookmark = json!({"target_kind":"file","target_id":files[0],"label":"keep"});
    f.api("POST", "bookmarks", Some(bookmark), 201).await;
    let set = |days: Value| json!({"group_id":f.group_id,"keep_days":days,"confirmed":true});
    f.api("PUT", "storage/retention", Some(set(json!(0))), 400)
        .await;
    let view = f
        .api("PUT", "storage/retention", Some(set(json!(1))), 200)
        .await;
    assert_eq!(view["rules"][0]["group_name"], GROUP);
    assert_eq!(view["rules"][0]["last_run_utc"], Value::Null);

    f.switch("optional_automation", false).await;
    clean(now(), false);
    assert_eq!(f.files().await, files, "all automatic work is off");
    assert_eq!(f.get("storage/retention").await["hold"], "switched_off");
    f.switch("optional_automation", true).await;

    // Neither a shutdown nor a pause of automatic work loses the run; it stays due.
    clean(now(), true);
    let pause = json!({"scope":"optional","minutes":null});
    f.api("POST", "automation/pause", Some(pause), 200).await;
    clean(now(), false);
    assert_eq!(f.files().await, files);
    assert_eq!(f.get("storage/retention").await["hold"], "optional_paused");
    let resume = json!({"scope":"optional"});
    f.api("POST", "automation/resume", Some(resume), 200).await;

    let ran = now();
    clean(ran, false);
    assert_eq!(f.files().await, files[..1], "the bookmarked file stays");
    let rule = &f.get("storage/retention").await["rules"][0];
    assert_eq!(rule["last_run_utc"], ran);
    assert_eq!(rule["last_removed_files"], 3);
    assert_eq!(rule["last_kept_files"], 1);

    f.crawl().await;
    assert_eq!(
        f.files().await,
        files[..1],
        "a crawl does not bring them back"
    );

    f.api("DELETE", "bookmarks/1", None, 200).await;
    clean(ran + 86_399, false);
    assert_eq!(f.files().await.len(), 1, "once a day");
    let off = f
        .api("PUT", "storage/retention", Some(set(Value::Null)), 200)
        .await;
    assert_eq!(off["rules"], json!([]));
    clean(ran + 90_000, false);
    assert_eq!(f.files().await.len(), 1, "off again");
}
