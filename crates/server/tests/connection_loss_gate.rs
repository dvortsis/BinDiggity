//! Work goes on by itself after the connection to a provider was lost (AID-017). A small relay
//! stands between the application and each simulated provider, and can be cut.

#[path = "support/phase6_http.rs"]
mod http;

use bindiggity_contracts::{ContractError, EpochId, ProviderEndpointId};
use bindiggity_engine::catalog::SqliteCatalog;
use bindiggity_engine::nntp::{Endpoint, Pool};
use bindiggity_engine::storage::PrivateRootManager;
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
use http::{Client, TempDir, send_http};
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

const GROUP: &str = "alt.binaries.example";
const PARTS: u64 = 6;
const PART_BYTES: usize = 40_000;

/// Passes bytes on until it is cut. Then every connection breaks and no new one comes about.
struct Link {
    addr: SocketAddr,
    /// Bytes that may still come from the provider.
    left: watch::Sender<usize>,
    /// Bytes that may come through each new connection.
    each: watch::Sender<usize>,
}

const UP: usize = usize::MAX;

impl Link {
    async fn start(target: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (left, _) = watch::channel(UP);
        let (each, limit) = watch::channel(UP);
        let budget = left.clone();
        tokio::spawn(async move {
            loop {
                let (near, _) = listener.accept().await.unwrap();
                if *budget.borrow() > 0 {
                    tokio::spawn(relay(near, target, budget.clone(), *limit.borrow()));
                }
            }
        });
        Self { addr, left, each }
    }

    fn cut_after(&self, bytes: usize) {
        self.left.send_replace(bytes);
    }

    /// Connections come about, but none of them lasts.
    fn break_each_after(&self, bytes: usize) {
        self.each.send_replace(bytes);
    }

    fn restore(&self) {
        self.each.send_replace(UP);
        self.left.send_replace(UP);
    }
}

async fn relay(near: TcpStream, target: SocketAddr, left: watch::Sender<usize>, mut own: usize) {
    let far = TcpStream::connect(target).await.unwrap();
    let (mut near_in, mut near_out) = near.into_split();
    let (mut far_in, mut far_out) = far.into_split();
    let mut down = left.subscribe();
    let back = async {
        let mut chunk = vec![0; 16 * 1024];
        while let Ok(n @ 1..) = far_in.read(&mut chunk).await {
            let mut allowed = 0;
            left.send_modify(|left| {
                allowed = n.min(*left).min(own);
                if *left != UP {
                    *left -= allowed;
                }
            });
            own -= if own == UP { 0 } else { allowed };
            if near_out.write_all(&chunk[..allowed]).await.is_err() || allowed < n {
                return;
            }
        }
    };
    tokio::select! {
        _ = tokio::io::copy(&mut near_in, &mut far_out) => {}
        () = back => {}
        _ = down.wait_for(|left| *left == 0) => {}
    }
}

/// Files `first..first + files`, each posted in several parts.
fn articles(first: u64, files: u64) -> std::collections::BTreeMap<u64, SimArticle> {
    let mut all = std::collections::BTreeMap::new();
    for file in first..first + files {
        let name = format!("photo-{file}.jpg");
        let data: Vec<u8> = (0..PART_BYTES * PARTS as usize)
            // Encodes to plain characters, which is all that the simulator can send.
            .map(|i| 20 + ((i as u64 * 31 + file) % 64) as u8)
            .collect();
        for part in 1..=PARTS {
            let begin = (part as usize - 1) * PART_BYTES;
            let bytes = &data[begin..begin + PART_BYTES];
            let mut lines = vec![
                format!(
                    "=ybegin part={part} total={PARTS} line=128 size={} name={name}",
                    data.len()
                ),
                format!("=ypart begin={} end={}", begin + 1, begin + PART_BYTES),
            ];
            let encoded = bytes
                .chunks(128)
                .map(|line| line.iter().map(|b| char::from(b + 42)));
            lines.extend(encoded.map(String::from_iter));
            let crc = crc32fast::hash(bytes);
            lines.push(format!(
                "=yend size={PART_BYTES} part={part} pcrc32={crc:08x}"
            ));
            let number = (file - first) * PARTS + part;
            all.insert(
                number,
                SimArticle {
                    article_number: number,
                    message_id: format!("<{file}-{part}@test>"),
                    subject: format!("Example - \"{name}\" yEnc ({part}/{PARTS})"),
                    from: "poster@test".into(),
                    date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                    declared_bytes: 42_000,
                    raw_body_lines: lines,
                },
            );
        }
    }
    all
}

struct Provider {
    group_id: String,
    epoch: EpochId,
    endpoint: ProviderEndpointId,
    pool: Arc<Pool>,
    link: Link,
    _sim: SimHandle,
}

impl Provider {
    async fn start(catalog: &SqliteCatalog, name: &str, first_file: u64, files: u64) -> Self {
        let group = SimGroup {
            name: GROUP.into(),
            articles: articles(first_file, files),
        };
        let sim = SimServer::start(SimConfig {
            groups: [(GROUP.into(), group)].into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let link = Link::start(sim.addr).await;
        let (endpoint, group_id, epoch) = catalog
            .ensure_provider_group_epoch(name, "127.0.0.1", link.addr.port(), GROUP)
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(sim.cert_der.clone()))
            .unwrap();
        let endpoint_config = Endpoint {
            id: endpoint,
            host: "127.0.0.1".into(),
            port: link.addr.port(),
            server_name: "localhost".into(),
            roots,
            credentials: None,
            compress: false,
        };
        Self {
            group_id: group_id.to_string(),
            epoch,
            endpoint,
            pool: Arc::new(Pool::new(endpoint_config, 4.try_into().unwrap()).unwrap()),
            link,
            _sim: sim,
        }
    }
}

struct Fixture {
    client: Client,
    catalog: Arc<SqliteCatalog>,
    providers: Vec<Provider>,
    server: tokio::task::JoinHandle<()>,
    temp: TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    /// Each provider lists its own files.
    async fn start(label: &str, files: &[u64]) -> Self {
        let temp = TempDir::new(label);
        let root = Arc::new(PrivateRootManager::open(&temp.0.join("root")).unwrap());
        let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
        let mut providers = Vec::new();
        let mut first = 1;
        for (i, &files) in files.iter().enumerate() {
            providers.push(Provider::start(&catalog, &format!("p{i}"), first, files).await);
            first += files;
        }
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
        let cookie = boot.header("set-cookie").unwrap();
        let client = Client {
            addr,
            cookie: cookie.split(';').next().unwrap().into(),
            csrf: boot.json()["csrf_token"].as_str().unwrap().into(),
        };
        let pools = providers.iter().map(|p| p.pool.clone()).collect();
        state.attach_storage_and_pools(root, pools).unwrap();
        state.start_job_runner();
        Self {
            client,
            catalog,
            providers,
            server,
            temp,
        }
    }

    fn catalog_file(&self) -> std::path::PathBuf {
        self.temp.0.join("root/catalog/catalog.db")
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let response = self.client.post(path, body).await;
        let text = String::from_utf8_lossy(&response.body).into_owned();
        assert_eq!(response.status, 201, "{path}: {text}");
        response.json()
    }

    async fn start_crawl(&self, provider: usize) -> String {
        let p = &self.providers[provider];
        let payload = json!({"group_name":GROUP,"group_id":p.group_id,"epoch_id":p.epoch,
            "backfill":true,"initial_window":0});
        let body = json!({"kind":"header_crawl","payload":payload});
        let job = self.post("/api/v1/jobs", body).await;
        job["job_id"].as_str().unwrap().into()
    }

    async fn start_download(&self, name: &str) -> String {
        let id = self
            .catalog
            .with_reader(|db| {
                let sql = "SELECT file_id FROM files WHERE display_filename=?1";
                db.query_row(sql, [name], |r| r.get::<_, i64>(0))
                    .map_err(|err| ContractError::Persistence(err.to_string()))
            })
            .unwrap();
        let body = json!({"file_id": id.to_string()});
        let reply = self.post("/api/v1/downloads", body).await;
        reply["jobs"][0]["job_id"].as_str().unwrap().into()
    }

    async fn job(&self, id: &str) -> Value {
        self.client.get(&format!("/api/v1/jobs/{id}")).await.json()
    }

    async fn succeeds(&self, id: &str, limit: Duration) {
        let started = Instant::now();
        loop {
            let job = self.job(id).await;
            match job["state"].as_str().unwrap() {
                "succeeded" => return,
                "queued" | "running" => assert!(started.elapsed() < limit, "too late: {job}"),
                _ => panic!("{job}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The job once it is back in the queue. It must not have ended.
    async fn waits_again(&self, id: &str) -> Value {
        loop {
            let job = self.job(id).await;
            match job["state"].as_str().unwrap() {
                "queued" => return job,
                "running" => tokio::time::sleep(Duration::from_millis(50)).await,
                _ => panic!("{job}"),
            }
        }
    }

    /// Whether the page is told that the provider cannot be reached.
    async fn is_reported_lost(&self, provider: usize) -> bool {
        let id = json!(self.providers[provider].endpoint);
        let reply = self.client.get("/api/v1/providers").await.json();
        let all = reply["providers"].as_array().unwrap();
        let provider = all.iter().find(|p| p["endpoint_id"] == id).unwrap();
        provider["unreachable_since_utc"].is_i64()
    }
}

const SOON: Duration = Duration::from_secs(10);
/// The pauses between attempts grow, so that the next one may be this far away.
const BY_ITSELF: Duration = Duration::from_secs(40);

#[tokio::test(flavor = "multi_thread")]
async fn work_waits_for_the_connection_and_goes_on_without_help() {
    let f = Fixture::start("goes_on", &[8]).await;
    let first = f.start_crawl(0).await;
    f.succeeds(&first, SOON).await;
    assert!(!f.is_reported_lost(0).await);

    // It breaks in the middle of a file, with more files and a crawl behind it.
    f.providers[0].link.cut_after(PART_BYTES * 3);
    let mut jobs = Vec::new();
    for file in 1..=8 {
        jobs.push(f.start_download(&format!("photo-{file}.jpg")).await);
    }
    jobs.push(f.start_crawl(0).await);
    // Everything waits, however long it takes, because an outage uses up no attempts.
    tokio::time::sleep(Duration::from_secs(9)).await;
    for id in &jobs {
        let job = f.job(id).await;
        assert!(job["state"] == "queued" && job["attempts"] == 0, "{job}");
    }
    assert!(f.is_reported_lost(0).await);

    f.providers[0].link.restore();
    for id in &jobs {
        f.succeeds(id, BY_ITSELF).await;
    }
    assert!(!f.is_reported_lost(0).await);
}

/// The provider answers, so this is no outage, and yet nothing ever arrives in full.
#[tokio::test(flavor = "multi_thread")]
async fn connections_that_keep_breaking_never_end_a_job() {
    let f = Fixture::start("keeps_breaking", &[2]).await;
    let first = f.start_crawl(0).await;
    f.succeeds(&first, SOON).await;

    f.providers[0].link.break_each_after(PART_BYTES / 2);
    f.providers[0].pool.renew();
    let download = f.start_download("photo-1.jpg").await;
    // Long enough for more attempts than the three that a job starts with.
    tokio::time::sleep(Duration::from_secs(20)).await;
    let job = f.waits_again(&download).await;
    let text = job["last_error"].as_str().unwrap();
    assert!(text.contains("tried again by itself"), "{text}");
    assert!(!f.is_reported_lost(0).await);

    f.providers[0].link.restore();
    let reply = f.client.post("/api/v1/providers/refresh", json!({})).await;
    assert_eq!(reply.status, 200);
    f.succeeds(&download, SOON).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_answers_while_the_catalog_is_busy() {
    let f = Fixture::start("busy_catalog", &[2]).await;
    // Whoever has all connections keeps the crawl waiting.
    let mut hanging = Vec::new();
    for _ in 0..4 {
        let connection = f.providers[0].pool.for_viewer().acquire().await.unwrap();
        hanging.push(connection);
    }
    let crawl = f.start_crawl(0).await;
    while f.job(&crawl).await["state"] != "running" {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let mut other = rusqlite::Connection::open(f.catalog_file()).unwrap();
    let held = other
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let asked = Instant::now();
    // An impatient second click must not wait either.
    for _ in 0..2 {
        let reply = f.client.post("/api/v1/providers/refresh", json!({})).await;
        assert_eq!(reply.status, 202);
        assert_eq!(reply.json(), json!({"waiting": true}));
    }
    assert!(asked.elapsed() < Duration::from_secs(4));
    let jobs = f.client.get("/api/v1/jobs").await.json();
    assert!(jobs["writing_secs"].as_u64().unwrap() >= 1, "{jobs}");
    drop(held);
    f.succeeds(&crawl, SOON).await;
    let reply = f.client.post("/api/v1/providers/refresh", json!({})).await;
    assert_eq!(reply.status, 200);
}

/// One rule that nobody can read must not end the crawls, whose work is stored by then. Before,
/// each crawl ended with a list of all blocked files, for which it read the whole catalog.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_a_crawl_does_not_depend_on_the_block_rules() {
    let f = Fixture::start("block_rules", &[2]).await;
    rusqlite::Connection::open(f.catalog_file())
        .unwrap()
        .execute(
            "INSERT INTO policy_rules(axis,target_kind,predicate_json)
             VALUES('block','predicate','{}')",
            [],
        )
        .unwrap();
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, SOON).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_provider_holds_up_no_other_one() {
    let f = Fixture::start("other_goes_on", &[2, 2]).await;
    for provider in [0, 1] {
        let crawl = f.start_crawl(provider).await;
        f.succeeds(&crawl, SOON).await;
    }
    f.providers[0].link.cut_after(0);
    let waiting = [
        f.start_crawl(0).await,
        f.start_crawl(0).await,
        f.start_download("photo-1.jpg").await,
        f.start_download("photo-2.jpg").await,
    ];
    tokio::time::sleep(Duration::from_secs(3)).await;
    // The queue is served in order, and all of these came later.
    let crawl = f.start_crawl(1).await;
    f.succeeds(&crawl, Duration::from_secs(3)).await;
    for file in ["photo-3.jpg", "photo-4.jpg"] {
        let download = f.start_download(file).await;
        f.succeeds(&download, Duration::from_secs(3)).await;
    }
    assert!(f.is_reported_lost(0).await && !f.is_reported_lost(1).await);
    for id in &waiting {
        assert_eq!(f.job(id).await["state"], "queued");
    }

    // "Try now" does not wait for the next attempt.
    f.providers[0].link.restore();
    let reply = f
        .client
        .post("/api/v1/providers/reconnect", json!({}))
        .await;
    assert_eq!(reply.status, 200);
    for id in &waiting {
        f.succeeds(id, SOON).await;
    }
}
