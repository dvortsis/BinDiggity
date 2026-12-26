//! HTTP integration gate for compacting the catalog (SRL-006, SRL-026).

#[path = "support/phase6_http.rs"]
mod http;

use bindiggity_contracts::EpochId;
use bindiggity_engine::catalog::{CatalogRuntimeConfig, SqliteCatalog, generate_synthetic_corpus};
use bindiggity_engine::storage::PrivateRootManager;
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router,
    random_256bit_hex, retention::Cleaner,
};
use http::{Client, TempDir, send_http};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::net::TcpListener;

const FILES: usize = 6_000;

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

impl Fixture {
    /// The older half of the catalog was removed, and any gain is worth compacting.
    async fn start(label: &str, min_bytes: u64) -> Self {
        let temp = TempDir::new(label);
        let root = Arc::new(PrivateRootManager::open(&temp.0.join("root")).unwrap());
        let config = CatalogRuntimeConfig {
            compact_min_bytes: min_bytes,
            ..Default::default()
        };
        let catalog =
            SqliteCatalog::open_with_config(&root.path().join("catalog"), config).unwrap();
        let (_, _, epoch) = catalog
            .ensure_provider_group_epoch("primary", "127.0.0.1", 563, "alt.binaries.photos")
            .unwrap();
        for batch in generate_synthetic_corpus(7, FILES).chunks_mut(2_000) {
            batch
                .iter_mut()
                .for_each(|row| row.epoch_id = EpochId(epoch.get()));
            catalog.ingest_batch(batch).unwrap();
        }
        catalog
            .execute_prune(Some(1_700_000_000 + FILES as i64 / 2), None, |_| true)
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
        let state = AppState::new(
            Arc::new(catalog),
            auth,
            EventBus::new(64),
            MediaRegistry::new(),
        )
        .unwrap();
        state.attach_storage_and_pools(root, vec![]).unwrap();
        state.start_job_runner();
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
        Self {
            client,
            state,
            server,
            _temp: temp,
        }
    }

    async fn api(&self, method: &str, path: &str, body: Option<Value>, status: u16) -> Value {
        let path = format!("/api/v1/{path}");
        let response = match (method, body) {
            ("GET", _) => self.client.get(&path).await,
            ("POST", Some(body)) => self.client.post(&path, body).await,
            (_, body) => self.client.request(method, &path, body, None).await,
        };
        let text = String::from_utf8_lossy(&response.body).into_owned();
        assert_eq!(response.status, status, "{method} {path}: {text}");
        response.json()
    }

    async fn compact_status(&self) -> Value {
        self.api("GET", "storage/compact", None, 200).await
    }

    async fn ended(&self) -> Value {
        for _ in 0..1_500 {
            let status = self.compact_status().await;
            if status["running"].is_null() {
                return status["last"].clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("compacting did not end");
    }
}

fn photos() -> Value {
    json!({"semantic_version":1,"content_type":"photos","projection":"files",
        "scope":{"scope":"followed_groups"},"set_gate":null,"member_selector":null,
        "hierarchy_keys":[],"sort_keys":[],"include_singletons_in_sets":true,
        "hide_known_incomplete":false,"evaluated_at_utc_secs":1797163200,
        "timezone_offset_secs":0,"page_size":50})
}

#[tokio::test(flavor = "multi_thread")]
async fn compacting_runs_beside_browsing_and_refuses_changes() {
    let fx = Fixture::start("compact", 0).await;
    let plan = fx.compact_status().await["plan"].clone();
    assert!(plan["refusal"].is_null(), "{plan}");
    assert!(plan["reclaimable_bytes"].as_u64().unwrap() > 1_000_000);

    let group = fx.api("GET", "groups", None, 200).await["groups"][0]["group_id"].clone();
    let rule = json!({"group_id":group,"keep_days":1,"confirmed":true});
    fx.api("PUT", "storage/retention", Some(rule), 200).await;
    let clean = || {
        Cleaner::default()
            .run_due(&fx.state, || 1_900_000_000, &AtomicBool::new(false))
            .unwrap();
    };

    // An open reader keeps the files from changing places, so the run stays at this point.
    let catalog = fx.state.catalog.clone();
    let reader = catalog.open_dedicated_read_connection().unwrap();
    let started = fx.api("POST", "storage/compact", None, 200).await;
    assert!(started["running"].is_object(), "{started}");
    fx.api("POST", "storage/compact", None, 400).await;
    while !catalog.is_compacting() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let file = fx.api("POST", "query", Some(photos()), 200).await["items"][0]["file_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for path in [
        "health",
        "groups",
        "groups/directory",
        "files/hidden",
        &format!("files/{file}"),
        &format!("files/{file}/duplicates"),
        "jobs",
        "providers",
        "providers/stats",
        "provider-usage",
        "bandwidth",
        "downloads",
        "cache/stats",
        "policies",
        "bookmarks",
        "saved-searches",
        "virtual-scopes",
        "settings/ui-preferences",
        "settings/profile",
        "storage/diagnostics",
        "automation/switches",
        "automation/schedule",
        "decision-evidence",
        "backups",
        "watches",
        "review-items",
        "destination-presets",
        "download-history",
        &format!("files/{file}/media-facts"),
        "settings/playback",
        "storage/retention",
    ] {
        fx.api("GET", path, None, 200).await;
    }
    let switch = json!({"enabled":true});
    for (method, path, body) in [
        ("POST", "settings/ui-preferences", json!({"a":1})),
        ("POST", "automation/switches/pause_all", switch),
        ("POST", "jobs", json!({"kind":"grouping_refresh"})),
    ] {
        let refused = fx.api(method, path, Some(body), 503).await;
        assert_eq!(refused["error"], "catalog_busy", "{refused}");
        let text = refused["message"].as_str().unwrap();
        assert!(text.contains("being compacted"), "{text}");
    }

    // The daily cleanup of old posts waits instead of failing.
    clean();
    let cleanup = fx.api("GET", "storage/retention", None, 200).await;
    assert_eq!(cleanup["hold"], "compacting");
    assert!(cleanup["rules"][0]["last_error"].is_null(), "{cleanup}");

    drop(reader);
    let last = fx.ended().await;
    assert_eq!(last["result"], "done", "{last}");
    assert!(last["after_bytes"].as_u64() < last["before_bytes"].as_u64());
    assert_eq!(
        fx.compact_status().await["plan"]["refusal"],
        "little_to_gain"
    );
    // Changes are accepted and jobs run again.
    clean();
    let cleanup = fx.api("GET", "storage/retention", None, 200).await;
    assert_eq!(
        cleanup["rules"][0]["last_run_utc"], 1_900_000_000,
        "{cleanup}"
    );
    let job = fx
        .api(
            "POST",
            "jobs",
            Some(json!({"kind":"grouping_refresh"})),
            201,
        )
        .await;
    let path = format!("jobs/{}", job["job_id"].as_str().unwrap());
    for _ in 0..500 {
        if fx.api("GET", &path, None, 200).await["state"] == "succeeded" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the job did not run after compacting");
}

#[tokio::test(flavor = "multi_thread")]
async fn compacting_can_be_cancelled_and_a_small_gain_is_refused() {
    let fx = Fixture::start("compact_cancel", 0).await;
    let catalog = fx.state.catalog.clone();
    let before = fx.compact_status().await["plan"]["catalog_bytes"].clone();
    let reader = catalog.open_dedicated_read_connection().unwrap();
    fx.api("POST", "storage/compact", None, 200).await;
    fx.api("POST", "storage/compact/cancel", None, 200).await;
    drop(reader);
    assert_eq!(fx.ended().await["result"], "cancelled");
    assert_eq!(fx.compact_status().await["plan"]["catalog_bytes"], before);
    fx.api("POST", "settings/ui-preferences", Some(json!({"a":1})), 200)
        .await;

    let fx = Fixture::start("compact_small", 1 << 30).await;
    let refused = fx.api("POST", "storage/compact", None, 400).await;
    let text = refused["message"].as_str().unwrap();
    assert!(text.contains("too little space"), "{text}");
}
