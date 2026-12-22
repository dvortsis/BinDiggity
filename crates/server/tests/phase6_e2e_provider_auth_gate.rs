//! HTTP through the shipped application, persisted credentials, live TLS pools and real worker.
#[path = "support/phase6_binary_fill.rs"]
mod binary_fill;
#[path = "support/phase6_http.rs"]
mod http;

use bindiggity_engine::{catalog::SqliteCatalog, storage::PrivateRootManager};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimFault, SimGroup, SimHandle, SimServer};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router,
};
use http::{Client, HttpResponse, TempDir, send_http};
use image::{ImageBuffer, ImageFormat, Rgb};
use serde_json::{Value, json};
use std::{
    fs,
    io::Cursor,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::Arc,
    time::Duration,
};
use tokio::time::{sleep, timeout};

const STATUS: &str = "/api/v1/auth/status";
const PROVIDERS: &str = "/api/v1/providers";
const USER: &str = "qualification-user";
const PASSWORD: &str = "qualification-password-42";

fn binary(name: &str) -> PathBuf {
    let path = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "missing {}: run cargo build --workspace --bins",
        path.display()
    );
    path
}

struct RunningApp(Child);

impl Drop for RunningApp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl RunningApp {
    async fn start(
        dir: &Path,
        bind: &str,
        ca: Option<&Path>,
        secret: Option<&Path>,
    ) -> (Self, Client) {
        let root = dir.join("root");
        let dist = dir.join("dist");
        fs::create_dir_all(&dist).unwrap();
        fs::write(dist.join("index.html"), "qualification UI").unwrap();
        let mut cmd = Command::new(binary("bindiggity-app"));
        cmd.env("BINDIGGITY_MODE", "loopback")
            .env("BINDIGGITY_BIND", bind)
            .env("BINDIGGITY_DATA_ROOT", &root)
            .env("BINDIGGITY_STATIC_DIR", &dist)
            .env("BINDIGGITY_MEDIA_WORKER", binary("bindiggity-media-worker"))
            .env_remove("BINDIGGITY_PROVIDER_CREDENTIALS_FILE")
            .env_remove("BINDIGGITY_CA_CERT_FILE");
        if let Some(ca) = ca {
            cmd.env("BINDIGGITY_CA_CERT_FILE", ca);
        }
        if let Some(secret) = secret {
            cmd.env("BINDIGGITY_PROVIDER_CREDENTIALS_FILE", secret);
        }
        let mut app = Self(cmd.spawn().unwrap());
        let addr: SocketAddr = timeout(Duration::from_secs(30), async {
            loop {
                if let Some(status) = app.0.try_wait().unwrap() {
                    panic!("bindiggity-app exited during startup: {status}");
                }
                if let Ok(url) = fs::read_to_string(root.join("runtime/bootstrap.url")) {
                    break url.trim().strip_prefix("http://").unwrap().parse().unwrap();
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bindiggity-app did not publish the bound address");
        assert!(addr.ip().is_loopback() && addr.port() != 0);
        let client = Client {
            addr,
            cookie: String::new(),
            csrf: String::new(),
        };
        let health = client.get("/api/v1/health").await;
        assert_eq!(health.status, 200);
        assert_eq!(health.json()["status"], "ok");
        (app, client)
    }

    async fn stop(mut self) {
        #[cfg(unix)]
        assert!(
            Command::new("kill")
                .args(["-TERM", &self.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        #[cfg(windows)]
        self.0.kill().unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(status) = self.0.try_wait().unwrap() {
                    #[cfg(unix)]
                    assert!(status.success(), "{status}");
                    #[cfg(windows)]
                    let _ = status;
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bindiggity-app failed to exit");
    }
}

fn assert_status(response: &HttpResponse, token: Option<&str>) {
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("private, no-store"));
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert!(response.header("set-cookie").is_none());
    assert_eq!(
        response.json(),
        json!({"authenticated": token.is_some(), "mode": "loopback", "csrf_token": token})
    );
}

async fn unlock(client: &mut Client, root: &Path) {
    assert_status(&client.get(STATUS).await, None);
    let path = root.join("runtime/bootstrap.nonce");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let nonce = fs::read_to_string(path).unwrap();
    bootstrap(client, &nonce).await;
}

async fn bootstrap(client: &mut Client, nonce: &str) {
    let boot = client
        .post("/api/v1/auth/bootstrap", json!({"nonce":nonce}))
        .await;
    assert_eq!(boot.status, 200);
    client.cookie = boot
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into();
    client.csrf = boot.json()["csrf_token"].as_str().unwrap().into();
    assert!(!client.csrf.is_empty());
    assert_status(&client.get(STATUS).await, Some(&client.csrf));
}

#[tokio::test]
async fn loopback_binary_bootstrap_and_healthcheck() {
    let tmp = TempDir::new("binary_smoke");
    let (app, mut client) = RunningApp::start(&tmp.0, "127.0.0.1:0", None, None).await;
    assert_eq!(client.get("/").await.body, b"qualification UI");
    unlock(&mut client, &tmp.0.join("root")).await;
    let status = Command::new(binary("bindiggity-app"))
        .arg("--healthcheck")
        .env("BINDIGGITY_MODE", "loopback")
        .env("BINDIGGITY_BIND", client.addr.to_string())
        .status()
        .unwrap();
    assert!(status.success(), "healthcheck failed: {status}");
    app.stop().await;
}

#[tokio::test]
async fn ipv6_healthcheck_uses_bracketed_loopback_authority() {
    let tmp = TempDir::new("ipv6_health");
    let (app, client) = RunningApp::start(&tmp.0, "[::1]:0", None, None).await;
    for bind in [
        client.addr.to_string(),
        format!("[::]:{}", client.addr.port()),
    ] {
        let status = Command::new(binary("bindiggity-app"))
            .arg("--healthcheck")
            .env("BINDIGGITY_MODE", "loopback")
            .env("BINDIGGITY_BIND", bind)
            .status()
            .unwrap();
        assert!(status.success());
    }
    app.stop().await;
}

fn sim_cert_pem(der: &[u8]) -> String {
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in der.chunks(48) {
        let mut buf = [0; 64];
        let line = argon2::password_hash::Encoding::B64
            .encode(chunk, &mut buf)
            .unwrap();
        pem.push_str(line);
        pem.extend(std::iter::repeat_n('=', (4 - line.len() % 4) % 4));
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

fn success_json(response: &HttpResponse) -> Value {
    assert!(
        (200..300).contains(&response.status),
        "HTTP {}: {}",
        response.status,
        String::from_utf8_lossy(&response.body)
    );
    response.json()
}

async fn wait_for_job(client: &Client, id: &Value) {
    let path = format!("/api/v1/jobs/{}", id.as_str().unwrap());
    timeout(Duration::from_secs(30), async {
        loop {
            let job = success_json(&client.get(&path).await);
            match job["state"].as_str() {
                Some("succeeded") => break,
                Some("queued" | "running") => sleep(Duration::from_millis(25)).await,
                _ => panic!("unexpected job state: {job}"),
            }
        }
    })
    .await
    .expect("job did not finish before deadline");
}

fn assert_redacted(response: &HttpResponse) {
    for secret in [USER, PASSWORD] {
        assert!(
            !response
                .body
                .windows(secret.len())
                .any(|window| window == secret.as_bytes()),
            "provider response leaked credentials"
        );
    }
}

// The original peer accepts the saved pair. The other peer terminates the
// session on any AUTHINFO command, including an attempted username alone.
async fn tls_peers(dir: &Path) -> (SimHandle, SimHandle, PathBuf) {
    let config = SimConfig {
        require_auth: true,
        expected_user: USER.into(),
        expected_pass: PASSWORD.into(),
        ..Default::default()
    };
    let original = SimServer::start(config.clone()).await.unwrap();
    let other = SimServer::start(SimConfig {
        fault: Some(SimFault::DropConnectionOnCommand("AUTHINFO".into())),
        ..config
    })
    .await
    .unwrap();
    let ca = dir.join("peers.pem");
    fs::write(
        &ca,
        sim_cert_pem(&original.cert_der) + &sim_cert_pem(&other.cert_der),
    )
    .unwrap();
    (original, other, ca)
}

fn provider_config(name: &str, host: &str, port: u16) -> Value {
    json!({"name":name,"host":host,"port":port,"tls_mode":"implicit_tls","role":"primary","max_connections":1})
}

async fn assert_pool_auth(state: &AppState, authenticated: bool) {
    let pools = state.media_coordinator.pools();
    assert_eq!(pools.len(), 1);
    let session = pools[0].acquire().await.unwrap();
    // The simulator advertises AUTHINFO only until a successful login.
    assert_eq!(
        !session.capabilities().contains_key("AUTHINFO"),
        authenticated
    );
    session.quit().await.unwrap();
}

#[tokio::test]
async fn partial_update_preserves_login_and_host_change_clears_it() {
    let tmp = TempDir::new("host_change");
    let (original, other, ca) = tls_peers(&tmp.0).await;
    let (state, client, server) = provider_api(&tmp, Some(ca), None).await;
    let config = provider_config("original", "localhost", original.addr.port());
    let mut with_credentials = config.clone();
    with_credentials["username"] = json!(USER);
    with_credentials["password"] = json!(PASSWORD);
    let created = success_json(&client.post(PROVIDERS, with_credentials).await);
    let id = created["provider"]["endpoint_id"].as_str().unwrap();
    let path = format!("{PROVIDERS}/{id}");

    let mut partial = config.clone();
    partial["username"] = json!("only-user");
    partial["name"] = json!("rejected change");
    let rejected = client.request("PUT", &path, Some(partial), None).await;
    assert_eq!(rejected.status, 400);
    assert!(!String::from_utf8_lossy(&rejected.body).contains("only-user"));
    assert_eq!(
        success_json(&client.get(PROVIDERS).await)["providers"],
        json!([created["provider"]])
    );
    assert_eq!(created["provider"]["has_credentials"], true);
    assert_pool_auth(&state, true).await;

    let changed = provider_config("original", "127.0.0.1", other.addr.port());
    let result = success_json(&client.request("PUT", &path, Some(changed), None).await);
    assert_eq!(result["provider"]["has_credentials"], false);
    assert_pool_auth(&state, false).await;
    let restored = success_json(&client.request("PUT", &path, Some(config), None).await);
    assert_eq!(restored["provider"]["has_credentials"], false);
    assert_pool_auth(&state, false).await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn unsaved_settings_can_be_tested_without_storing_or_redirecting_a_login() {
    let tmp = TempDir::new("draft_test");
    let (original, other, ca) = tls_peers(&tmp.0).await;
    let (state, client, server) = provider_api(&tmp, Some(ca), None).await;
    let test = format!("{PROVIDERS}/test");
    let target = |port: u16| json!({"host":"localhost","port":port,"tls_mode":"implicit_tls"});
    let login = |mut draft: Value, password: &str| {
        draft["username"] = json!(USER);
        draft["password"] = json!(password);
        draft
    };
    let sign_in = |result: &Value| {
        let stages = result["report"]["stages"].as_array().unwrap();
        let stage = stages.iter().find(|s| s["stage"] == "sign_in").unwrap();
        stage["status"].clone()
    };

    // Adding: the typed login is tried, and neither the provider nor the login is kept.
    let draft = login(target(original.addr.port()), PASSWORD);
    let response = client.post(&test, draft).await;
    assert_redacted(&response);
    let result = success_json(&response);
    assert_eq!(result["report"]["ok"], true, "{result}");
    assert_eq!(result["credentials"], "entered");
    let refused = login(target(original.addr.port()), "wrong");
    let result = success_json(&client.post(&test, refused).await);
    assert_eq!(result["report"]["ok"], false);
    assert_eq!(sign_in(&result), "failed");
    let anonymous = success_json(&client.post(&test, target(original.addr.port())).await);
    assert_eq!(anonymous["credentials"], "none");
    assert_eq!(
        success_json(&client.get(PROVIDERS).await)["providers"],
        json!([])
    );
    assert!(state.media_coordinator.pools().is_empty());

    // Bad input is refused without quoting it.
    for bad in [
        json!({"host":"localhost","port":563,"tls_mode":"none"}),
        json!({"host":"not a host","port":563,"tls_mode":"implicit_tls"}),
        json!({"host":"localhost","port":563,"tls_mode":"implicit_tls","username":USER}),
        json!({"host":"localhost","port":PASSWORD,"tls_mode":"implicit_tls"}),
    ] {
        let response = client.post(&test, bad).await;
        assert_eq!(response.status, 400);
        assert_redacted(&response);
    }

    // Editing: the stored login is used for the saved target only.
    let saved = provider_config("saved", "localhost", original.addr.port());
    let created = success_json(&client.post(PROVIDERS, login(saved, PASSWORD)).await);
    let id = created["provider"]["endpoint_id"].clone();
    let editing = |port: u16| {
        let mut draft = target(port);
        draft["endpoint_id"] = id.clone();
        draft
    };
    let result = success_json(&client.post(&test, editing(original.addr.port())).await);
    assert_eq!(result["credentials"], "stored");
    assert_eq!(result["report"]["ok"], true, "{result}");
    // This peer drops the session on any AUTHINFO, so success proves that none was sent.
    let result = success_json(&client.post(&test, editing(other.addr.port())).await);
    assert_eq!(result["credentials"], "none");
    assert_eq!(result["report"]["ok"], true, "{result}");
    let mut cleared = editing(original.addr.port());
    cleared["clear_credentials"] = json!(true);
    let result = success_json(&client.post(&test, cleared).await);
    assert_eq!(result["credentials"], "none");
    assert_pool_auth(&state, true).await;

    let offline = "/api/v1/automation/switches/offline_mode";
    success_json(&client.post(offline, json!({"enabled":true})).await);
    let response = client.post(&test, target(original.addr.port())).await;
    assert_eq!(response.status, 503);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn deleting_unused_provider_and_reusing_id_drops_private_login() {
    let tmp = TempDir::new("private_id_reuse");
    let (_, client, server) = provider_api(&tmp, None, None).await;
    let mut config = provider_config("first", "one.example", 563);
    config["username"] = json!(USER);
    config["password"] = json!(PASSWORD);
    let created = success_json(&client.post(PROVIDERS, config).await);
    assert_eq!(created["provider"]["has_credentials"], true);
    let id = created["provider"]["endpoint_id"].as_str().unwrap();
    let removed = success_json(
        &client
            .request("DELETE", &format!("{PROVIDERS}/{id}"), None, None)
            .await,
    );
    assert_eq!(removed["status"], "deleted");
    let reused = success_json(
        &client
            .post(PROVIDERS, provider_config("second", "two.example", 563))
            .await,
    );
    assert_eq!(reused["provider"]["endpoint_id"], id);
    assert_eq!(reused["provider"]["has_credentials"], false);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn mounted_logins_require_matching_targets_after_id_reuse_and_renaming() {
    let tmp = TempDir::new("mounted_pins");
    let (original, other, ca) = tls_peers(&tmp.0).await;
    let pin = json!({"host":"localhost","port":original.addr.port(),"tls_mode":"implicit_tls","username":USER,"password":PASSWORD});
    let secret = tmp.0.join("mounted.json");
    fs::write(
        &secret,
        json!({"version":1,"entries":{"1":pin},"name_entries":{"by-name":pin}}).to_string(),
    )
    .unwrap();
    let (state, client, server) = provider_api(&tmp, Some(ca), Some(secret)).await;
    let matching = provider_config("by-id", "localhost", original.addr.port());
    let created = success_json(&client.post(PROVIDERS, matching).await);
    assert_eq!(created["provider"]["endpoint_id"], "1");
    assert_eq!(created["provider"]["has_credentials"], true);
    let path = format!("{PROVIDERS}/1");
    let mut partial = provider_config("by-id", "localhost", original.addr.port());
    partial["username"] = json!("only-user");
    let rejected = client.request("PUT", &path, Some(partial), None).await;
    assert_eq!(rejected.status, 400);
    assert_eq!(
        rejected.json()["message"],
        "invalid query AST: both username and password are required to update provider credentials"
    );
    assert_pool_auth(&state, true).await;
    assert_eq!(
        success_json(&client.request("DELETE", &path, None, None).await)["status"],
        "deleted"
    );

    let mut mismatched = provider_config("reused", "127.0.0.1", other.addr.port());
    let reused = success_json(&client.post(PROVIDERS, mismatched.clone()).await);
    assert_eq!(reused["provider"]["endpoint_id"], "1");
    assert_eq!(reused["provider"]["has_credentials"], false);
    assert_pool_auth(&state, false).await;
    // Retain ID 1 so the following provider can only find the mounted name entry.
    mismatched["role"] = json!("disabled");
    success_json(&client.request("PUT", &path, Some(mismatched), None).await);
    let mut renamed = provider_config("unrelated", "127.0.0.1", other.addr.port());
    let second = success_json(&client.post(PROVIDERS, renamed.clone()).await);
    let id = second["provider"]["endpoint_id"].as_str().unwrap();
    assert_ne!(id, "1");
    let path = format!("{PROVIDERS}/{id}");
    renamed["name"] = json!("by-name");
    let changed = success_json(&client.request("PUT", &path, Some(renamed), None).await);
    assert_eq!(changed["provider"]["has_credentials"], false);
    assert_pool_auth(&state, false).await;
    let matching = provider_config("by-name", "localhost", original.addr.port());
    let updated = success_json(&client.request("PUT", &path, Some(matching), None).await);
    assert_eq!(updated["provider"]["has_credentials"], true);
    assert_pool_auth(&state, true).await;
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_crawl_thumbnail_download_and_revocation() {
    let tmp = TempDir::new("e2e_provider");
    let root = tmp.0.join("root");
    let mut encoded = Cursor::new(Vec::new());
    ImageBuffer::from_fn(256, 256, |x, y| Rgb([x as u8, y as u8, 42u8]))
        .write_to(&mut encoded, ImageFormat::Png)
        .unwrap();
    let png = encoded.into_inner();
    let group = SimGroup {
        name: "alt.test".into(),
        articles: [(
            1,
            SimArticle {
                article_number: 1,
                message_id: "<picture@test>".into(),
                subject: "Collection - picture.png [1/1]".into(),
                from: "poster@test".into(),
                date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                declared_bytes: png.len() as u64,
                raw_body_lines: vec![],
            },
        )]
        .into(),
    };
    let sim = SimServer::start(SimConfig {
        require_auth: true,
        expected_user: USER.into(),
        expected_pass: PASSWORD.into(),
        groups: [(group.name.clone(), group)].into(),
        fault: Some(SimFault::DropConnectionOnCommand("BODY".into())),
        ..Default::default()
    })
    .await
    .unwrap();
    let fill = binary_fill::BinaryFill::start(&png).await;
    let ca = tmp.0.join("providers.pem");
    fs::write(&ca, sim_cert_pem(&sim.cert_der) + binary_fill::CERT).unwrap();
    let (app, mut client) = RunningApp::start(&tmp.0, "127.0.0.1:0", Some(&ca), None).await;
    unlock(&mut client, &root).await;
    let provider = json!({"name":"sim","host":"127.0.0.1","port":sim.addr.port(),"tls_mode":"implicit_tls",
        "role":"primary","max_connections":2,"username":USER,"password":PASSWORD});
    let created = client.post(PROVIDERS, provider).await;
    assert_redacted(&created);
    let created = success_json(&created);
    assert_eq!(created["credentials_locked"], false);
    let id = created["provider"]["endpoint_id"].as_str().unwrap();
    let list = client.get(PROVIDERS).await;
    assert_redacted(&list);
    let listed = &success_json(&list)["providers"][0];
    assert_eq!(listed["endpoint_id"], id);
    assert_eq!(listed["has_credentials"], true);
    assert_eq!(listed["credentials_locked"], false);
    let fill_config = json!({"name":"binary-fill","host":"127.0.0.1","port":fill.addr.port(),
        "tls_mode":"implicit_tls", "role":"fill", "max_connections":1});
    let fill_result = success_json(&client.post(PROVIDERS, fill_config.clone()).await);
    let fill_path = format!(
        "{PROVIDERS}/{}",
        fill_result["provider"]["endpoint_id"].as_str().unwrap()
    );

    let followed = success_json(
        &client
            .post(
                "/api/v1/groups",
                json!({"endpoint_id":id,"group_name":"alt.test"}),
            )
            .await,
    );
    assert_eq!(followed["group"]["followed"], true);
    assert_eq!(followed["group"]["group_name"], "alt.test");
    let payload = json!({
        "group_name":"alt.test","group_id":followed["group"]["group_id"],"epoch_id":followed["epoch_id"]
    });
    let estimate = success_json(
        &client
            .post("/api/v1/crawls/estimate", payload.clone())
            .await,
    );
    assert!(estimate["headers"].as_u64().unwrap() > 0);
    assert_eq!(estimate["confirmation_required"], false);
    assert!(estimate["catalog_total_bytes"].as_u64().unwrap() > 0);
    assert!(estimate["volume_free_bytes"].as_u64().unwrap() > 0);
    // A group can be sized before it has any IDs.
    let unfollowed = success_json(
        &client
            .post(
                "/api/v1/crawls/estimate",
                json!({"group_name":"alt.test","since_utc":0}),
            )
            .await,
    );
    assert_eq!(unfollowed["headers"], estimate["headers"]);
    let crawl = success_json(
        &client
            .post(
                "/api/v1/jobs",
                json!({"kind":"header_crawl","payload":payload}),
            )
            .await,
    );
    wait_for_job(&client, &crawl["job_id"]).await;
    let matches = success_json(
        &client
            .post(
                "/api/v1/query",
                json!({"ast":{
                    "semantic_version":1,"content_type":"photos","projection":"files",
                    "scope":{"scope":"followed_groups"},"hierarchy_keys":[],"sort_keys":[],
                    "include_singletons_in_sets":true,"hide_known_incomplete":false,
                    "evaluated_at_utc_secs":1797163200,"timezone_offset_secs":0,"page_size":10
                }}),
            )
            .await,
    );
    let items = matches["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["display_filename"], "picture.png");
    let file_id = items[0]["file_id"].as_str().unwrap();
    // Previews spend a fill account's data only after the user allows it (CFW-002).
    let refused = client
        .get(&format!("/api/v1/media/{file_id}/thumbnail?edge=128"))
        .await;
    assert_eq!(refused.status, 503);
    let allowance = json!({"allowance_bytes":null,"reset_at_utc":null,"reset_timezone":null,
        "allow_optional":true,"reported_remaining_bytes":null});
    let usage_path = fill_path.replace("/providers/", "/provider-usage/");
    success_json(
        &client
            .request("PUT", &usage_path, Some(allowance), None)
            .await,
    );
    let thumbnail = client
        .get(&format!("/api/v1/media/{file_id}/thumbnail?edge=128"))
        .await;
    assert_eq!(
        thumbnail.status,
        200,
        "{}",
        String::from_utf8_lossy(&thumbnail.body)
    );
    let decoded = image::load_from_memory_with_format(&thumbnail.body, ImageFormat::Png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (128, 128));

    let download = success_json(
        &client
            .post(
                "/api/v1/downloads",
                json!({"file_id":file_id,"dest_rel_path":"result.png"}),
            )
            .await,
    );
    wait_for_job(&client, &download["jobs"][0]["job_id"]).await;
    assert_eq!(fs::read(root.join("downloads/result.png")).unwrap(), png);

    let put = success_json(
        &client
            .request("PUT", &fill_path, Some(fill_config), None)
            .await,
    );
    assert_eq!(put["provider"]["role"], "fill");
    let removed = success_json(&client.request("DELETE", &fill_path, None, None).await);
    assert_eq!(removed["status"], "deleted");
    let disabled = success_json(
        &client
            .request("DELETE", &format!("{PROVIDERS}/{id}"), None, None)
            .await,
    );
    assert_eq!(disabled["status"], "disabled_in_use");
    assert_eq!(
        client
            .request("DELETE", &fill_path, None, None)
            .await
            .status,
        404
    );
    assert_eq!(
        client.post("/api/v1/auth/logout", json!({})).await.status,
        200
    );
    assert_status(&client.get(STATUS).await, None);
    app.stop().await;
}

async fn provider_api(
    tmp: &TempDir,
    ca: Option<PathBuf>,
    secret: Option<PathBuf>,
) -> (Arc<AppState>, Client, tokio::task::JoinHandle<()>) {
    let root = Arc::new(PrivateRootManager::open(&tmp.0.join("root")).unwrap());
    let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let nonce = bindiggity_server::random_256bit_hex();
    let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
        expected_host: addr.to_string(),
        expected_origin: format!("http://{addr}"),
        bootstrap_nonce: nonce.clone(),
    });
    let state = AppState::new(catalog, auth, EventBus::new(32), MediaRegistry::new()).unwrap();
    state.attach_storage_and_pools(root, vec![]).unwrap();
    state.configure_provider_runtime(ca, secret);
    state.reload_provider_pools().unwrap();
    let app = build_router(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut client = Client {
        addr,
        cookie: String::new(),
        csrf: String::new(),
    };
    bootstrap(&mut client, &nonce).await;
    (state, client, server)
}

#[tokio::test]
async fn authenticated_provider_crud_with_mounted_secret() {
    let tmp = TempDir::new("mounted_secret");
    let secret = tmp.0.join("mounted.json");
    let contents = json!({"version":1,"entries":{},"name_entries":{"mounted":{
        "host":"localhost","port":563,"tls_mode":"implicit_tls","username":USER,"password":PASSWORD
    }}})
    .to_string();
    fs::write(&secret, &contents).unwrap();
    let (app, mut client) = RunningApp::start(&tmp.0, "127.0.0.1:0", None, Some(&secret)).await;
    let addr = client.addr;
    for (path, method) in [
        (PROVIDERS, "POST"),
        ("/api/v1/providers/1", "PUT"),
        ("/api/v1/groups", "POST"),
    ] {
        let host = client.addr.to_string();
        let origin = format!("http://{host}");
        let response = send_http(
            client.addr,
            method,
            path,
            &[("Host", &host), ("Origin", &origin)],
            Some(b"{"),
        )
        .await;
        assert_eq!(response.status, 401, "{method} {path}");
    }
    let foreign = send_http(
        client.addr,
        "GET",
        STATUS,
        &[("Host", "foreign.example")],
        None,
    )
    .await;
    assert_eq!(foreign.status, 403);
    assert!(foreign.header("set-cookie").is_none());

    let host = addr.to_string();
    let response = send_http(
        addr,
        "GET",
        STATUS,
        &[("Host", &host), ("Origin", "https://foreign.example")],
        None,
    )
    .await;
    assert_eq!(response.status, 403);
    assert!(response.header("set-cookie").is_none());
    assert_status(&client.get(STATUS).await, None);
    unlock(&mut client, &tmp.0.join("root")).await;
    let response = send_http(
        addr,
        "POST",
        PROVIDERS,
        &[
            ("Host", &host),
            ("Origin", &format!("http://{addr}")),
            ("Cookie", &client.cookie),
        ],
        Some(b"{"),
    )
    .await;
    assert_eq!(response.status, 403);
    let mut config = json!({"name":"mounted","role":"primary","host":"localhost","port":563,"max_connections":1,"tls_mode":"implicit_tls"});
    let created = client.post(PROVIDERS, config.clone()).await;
    assert_redacted(&created);
    let created = success_json(&created);
    let id = created["provider"]["endpoint_id"].as_str().unwrap();
    assert_eq!(created["provider"]["has_credentials"], true);
    assert_eq!(created["credentials_locked"], false);
    let path = format!("{PROVIDERS}/{id}");
    let mut invalid = config.clone();
    invalid["username"] = json!("bad\nuser");
    invalid["name"] = json!("invalid");
    assert_eq!(client.post(PROVIDERS, invalid.clone()).await.status, 400);
    assert_eq!(
        client
            .request("PUT", &path, Some(invalid), None)
            .await
            .status,
        400
    );
    let listed = client.get(PROVIDERS).await;
    assert_redacted(&listed);
    assert_eq!(
        success_json(&listed)["providers"],
        json!([created["provider"]])
    );
    config["max_connections"] = json!(2);
    assert_eq!(
        success_json(
            &client
                .request("PUT", &path, Some(config.clone()), None)
                .await
        )["provider"]["max_connections"],
        2
    );
    let group = success_json(
        &client
            .post(
                "/api/v1/groups",
                json!({"endpoint_id":id,"group_name":"alt.test"}),
            )
            .await,
    );
    assert_eq!(group["group"]["followed"], true);
    let unfollowed = success_json(
        &client
            .post(
                "/api/v1/groups",
                json!({"endpoint_id":id,"group_name":"alt.test","followed":false}),
            )
            .await,
    );
    assert_eq!(unfollowed["group"]["group_id"], group["group"]["group_id"]);
    assert_eq!(unfollowed["group"]["followed"], false);
    assert_eq!(
        success_json(&client.request("DELETE", &path, None, None).await)["status"],
        "disabled_in_use"
    );
    config["name"] = json!("disposable");
    let extra = success_json(&client.post(PROVIDERS, config.clone()).await);
    let extra_path = format!(
        "{PROVIDERS}/{}",
        extra["provider"]["endpoint_id"].as_str().unwrap()
    );
    assert_eq!(extra["provider"]["has_credentials"], false);
    assert_eq!(
        success_json(&client.request("DELETE", &extra_path, None, None).await)["status"],
        "deleted"
    );
    assert_eq!(
        client
            .request("PUT", &extra_path, Some(config), None)
            .await
            .status,
        404
    );
    assert_eq!(
        client
            .request("DELETE", &extra_path, None, None)
            .await
            .status,
        404
    );
    assert_eq!(fs::read_to_string(secret).unwrap(), contents);
    assert_eq!(
        client.post("/api/v1/auth/logout", json!({})).await.status,
        200
    );
    assert_status(&client.get(STATUS).await, None);
    app.stop().await;
}
