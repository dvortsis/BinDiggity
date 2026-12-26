//! An application with simulated providers whose connections can be cut or broken.
#![allow(dead_code)]

#[path = "phase6_http.rs"]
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

pub const GROUP: &str = "alt.binaries.example";
pub const PARTS: u64 = 6;
pub const PART_BYTES: usize = 40_000;

/// Passes bytes on until it is cut. Then every connection breaks and no new one comes about.
pub struct Link {
    pub addr: SocketAddr,
    /// Bytes that may still come from the provider.
    pub left: watch::Sender<usize>,
    /// Bytes that may come through each new connection.
    pub each: watch::Sender<usize>,
}

pub const UP: usize = usize::MAX;

impl Link {
    pub async fn start(target: SocketAddr) -> Self {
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

    pub fn cut_after(&self, bytes: usize) {
        self.left.send_replace(bytes);
    }

    /// Connections come about, but none of them lasts.
    pub fn break_each_after(&self, bytes: usize) {
        self.each.send_replace(bytes);
    }

    pub fn restore(&self) {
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

pub struct Provider {
    pub group_id: String,
    pub epoch: EpochId,
    pub endpoint: ProviderEndpointId,
    pub pool: Arc<Pool>,
    pub link: Link,
    pub _sim: SimHandle,
}

impl Provider {
    pub async fn start(catalog: &SqliteCatalog, name: &str, first_file: u64, files: u64) -> Self {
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

pub struct Fixture {
    pub client: Client,
    pub catalog: Arc<SqliteCatalog>,
    #[allow(dead_code)]
    pub state: Arc<AppState>,
    pub providers: Vec<Provider>,
    pub server: tokio::task::JoinHandle<()>,
    pub temp: TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    /// Each provider lists its own files.
    pub async fn start(label: &str, files: &[u64]) -> Self {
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
        let pools = providers.iter().map(|p| p.pool.clone()).collect();
        state.attach_storage_and_pools(root, pools).unwrap();
        state.start_job_runner();
        Self {
            client,
            catalog,
            state,
            providers,
            server,
            temp,
        }
    }

    pub fn catalog_file(&self) -> std::path::PathBuf {
        self.temp.0.join("root/catalog/catalog.db")
    }

    pub async fn post(&self, path: &str, body: Value) -> Value {
        let response = self.client.post(path, body).await;
        let text = String::from_utf8_lossy(&response.body).into_owned();
        assert_eq!(response.status, 201, "{path}: {text}");
        response.json()
    }

    pub async fn start_crawl(&self, provider: usize) -> String {
        let p = &self.providers[provider];
        let payload = json!({"group_name":GROUP,"group_id":p.group_id,"epoch_id":p.epoch,
            "backfill":true,"initial_window":0});
        let body = json!({"kind":"header_crawl","payload":payload});
        let job = self.post("/api/v1/jobs", body).await;
        job["job_id"].as_str().unwrap().into()
    }

    pub async fn start_download(&self, name: &str) -> String {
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

    pub async fn job(&self, id: &str) -> Value {
        self.client.get(&format!("/api/v1/jobs/{id}")).await.json()
    }

    pub async fn succeeds(&self, id: &str, limit: Duration) {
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
    pub async fn waits_again(&self, id: &str) -> Value {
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
    pub async fn is_reported_lost(&self, provider: usize) -> bool {
        let id = json!(self.providers[provider].endpoint);
        let reply = self.client.get("/api/v1/providers").await.json();
        let all = reply["providers"].as_array().unwrap();
        let provider = all.iter().find(|p| p["endpoint_id"] == id).unwrap();
        provider["unreachable_since_utc"].is_i64()
    }
}
