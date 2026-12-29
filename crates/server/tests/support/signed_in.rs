//! A running server with three synthetic files, private storage and one signed-in client.
use super::http::{Client, TempDir, send_http};
use bindiggity_engine::{
    catalog::{SqliteCatalog, generate_synthetic_corpus},
    storage::PrivateRootManager,
};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
use serde_json::json;
use std::sync::Arc;
use tokio::net::TcpListener;

pub struct Fixture {
    pub client: Client,
    pub state: Arc<AppState>,
    pub root: Arc<PrivateRootManager>,
    server: tokio::task::JoinHandle<()>,
    _temp: TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
#[allow(dead_code)]
pub async fn fixture() -> Fixture {
    fixture_after(|_, _| {}).await
}
/// With what `before` did to the catalog and the data folder before the server started.
pub async fn fixture_after(before: impl FnOnce(&SqliteCatalog, &PrivateRootManager)) -> Fixture {
    let tmp = TempDir::new("transport");
    let mut root = Arc::new(PrivateRootManager::open(&tmp.0.join("root")).unwrap());
    let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
    catalog
        .ensure_provider_group_epoch("sim", "localhost", 563, "alt.test")
        .unwrap();
    catalog
        .ingest_batch(&generate_synthetic_corpus(6, 3))
        .unwrap();
    before(&catalog, &root);
    root.apply_locations(&catalog).unwrap();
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
        .attach_storage_and_pools(root.clone(), Vec::new())
        .unwrap();
    Fixture {
        client,
        state,
        root,
        server,
        _temp: tmp,
    }
}
