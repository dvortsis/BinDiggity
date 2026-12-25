//! A crawl reads from the provider it is for. Two providers list the same posts under different
//! numbers, and the second one has a post that the first lacks.

#[path = "support/phase6_http.rs"]
mod http;

use bindiggity_contracts::{EpochId, ProviderEndpointId};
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
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

const GROUP: &str = "alt.binaries.pictures.trains";

fn article(number: u64, post: u64) -> SimArticle {
    SimArticle {
        article_number: number,
        message_id: format!("<post-{post}@test>"),
        subject: format!("Trains - \"engine-{post}.jpg\" yEnc (1/1)"),
        from: "poster@test".into(),
        date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
        declared_bytes: 90_000,
        raw_body_lines: Vec::new(),
    }
}

struct Provider {
    endpoint: ProviderEndpointId,
    group_id: String,
    epoch: EpochId,
    pool: Arc<Pool>,
    _sim: SimHandle,
}

impl Provider {
    /// Lists `posts` from article number `first` on.
    async fn start(catalog: &SqliteCatalog, name: &str, first: u64, posts: &[u64]) -> Self {
        let articles = (first..)
            .zip(posts)
            .map(|(number, &post)| (number, article(number, post)))
            .collect();
        let group = SimGroup {
            name: GROUP.into(),
            articles,
        };
        let sim = SimServer::start(SimConfig {
            groups: [(GROUP.into(), group)].into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let (endpoint, group_id, epoch) = catalog
            .ensure_provider_group_epoch(name, "127.0.0.1", sim.addr.port(), GROUP)
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(sim.cert_der.clone()))
            .unwrap();
        let pool = Pool::new(
            Endpoint {
                id: endpoint,
                host: "127.0.0.1".into(),
                port: sim.addr.port(),
                server_name: "localhost".into(),
                roots,
                credentials: None,
                compress: false,
            },
            4.try_into().unwrap(),
        );
        Self {
            endpoint,
            group_id: group_id.to_string(),
            epoch,
            pool: Arc::new(pool.unwrap()),
            _sim: sim,
        }
    }

    fn payload(&self) -> Value {
        json!({"group_name":GROUP,"group_id":self.group_id,"epoch_id":self.epoch.to_string(),
            "backfill":true,"initial_window":0})
    }
}

struct Fixture {
    client: Client,
    catalog: Arc<SqliteCatalog>,
    state: Arc<AppState>,
    first: Provider,
    second: Provider,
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
        let first = Provider::start(&catalog, "first", 1, &[1, 2, 3, 4]).await;
        let second = Provider::start(&catalog, "second", 3, &[1, 2, 3, 4, 5]).await;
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
        state
            .attach_storage_and_pools(root, vec![first.pool.clone(), second.pool.clone()])
            .unwrap();
        state.start_job_runner();
        Self {
            client,
            catalog,
            state,
            first,
            second,
            server,
            _temp: temp,
        }
    }

    async fn post(&self, path: &str, body: Value, status: u16) -> Value {
        let path = format!("/api/v1/{path}");
        let response = self.client.post(&path, body).await;
        let text = String::from_utf8_lossy(&response.body).into_owned();
        assert_eq!(response.status, status, "{path}: {text}");
        response.json()
    }

    /// Runs the crawl to its end and returns the job.
    async fn crawl(&self, payload: Value) -> Value {
        let body = json!({"kind":"header_crawl","payload":payload});
        let job = self.post("jobs", body, 201).await;
        let path = format!("/api/v1/jobs/{}", job["job_id"].as_str().unwrap());
        for _ in 0..1000 {
            let job = self.client.get(&path).await.json();
            match job["state"].as_str() {
                Some("queued" | "running") => tokio::time::sleep(Duration::from_millis(15)).await,
                _ => return job,
            }
        }
        panic!("job did not finish");
    }

    async fn headers_left(&self, payload: Value) -> u64 {
        self.post("crawls/estimate", payload, 200).await["headers"]
            .as_u64()
            .unwrap()
    }

    fn photos(&self) -> u64 {
        let groups = self.catalog.list_newsgroups_enriched().unwrap();
        groups[0].catalog_stats.as_ref().map_or(0, |s| s.photos)
    }

    /// Numbers and posts on record for the second provider.
    fn second_numbers(&self) -> Vec<(u64, String)> {
        let epoch = self
            .catalog
            .active_epoch(self.second.endpoint, GROUP)
            .unwrap()
            .unwrap();
        self.catalog.numbering_samples(epoch, (1, 100), 50).unwrap()
    }
}

fn numbers(first: u64, posts: std::ops::RangeInclusive<u64>) -> Vec<(u64, String)> {
    (first..)
        .zip(posts)
        .map(|(number, post)| (number, format!("<post-{post}@test>")))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_crawl_reads_from_its_own_provider() {
    let f = Fixture::start("own_provider").await;
    // Sized by name alone, as the page does before the group is followed there.
    let unknown = json!({"group_name":GROUP,"endpoint_id":f.second.endpoint,
        "backfill":true,"initial_window":0});
    assert_eq!(f.crawl(f.first.payload()).await["state"], "succeeded");
    assert_eq!(f.photos(), 4);
    assert_eq!(f.headers_left(f.first.payload()).await, 0);
    assert_eq!(f.headers_left(unknown).await, 5);

    assert_eq!(f.crawl(f.second.payload()).await["state"], "succeeded");
    assert_eq!(f.second_numbers(), numbers(3, 1..=5));
    assert_eq!(f.photos(), 5, "the post that only the second provider has");
    assert_eq!(f.headers_left(f.second.payload()).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn numbers_filed_under_the_wrong_provider_are_read_again() {
    let f = Fixture::start("wrong_numbers").await;
    assert_eq!(f.crawl(f.first.payload()).await["state"], "succeeded");
    // What earlier versions did: read from the first provider for the second one.
    bindiggity_engine::jobs::crawl::run_header_crawl(
        &f.catalog,
        &f.first.pool,
        GROUP,
        f.second.group_id.parse().unwrap(),
        f.second.epoch,
        100,
    )
    .await
    .unwrap();
    assert_eq!(f.second_numbers(), numbers(1, 1..=4));

    // The estimate finds out, and a job queued with the old numbers still works.
    assert_eq!(f.headers_left(f.second.payload()).await, 5);
    assert_eq!(f.crawl(f.second.payload()).await["state"], "succeeded");
    assert_eq!(f.second_numbers(), numbers(3, 1..=5));
    assert_eq!(f.photos(), 5);
    // Only once: the numbers are right now.
    let epoch = f.catalog.epoch_provider(f.second.epoch).unwrap().unwrap().1;
    assert_ne!(epoch, f.second.epoch);
    assert_eq!(f.headers_left(f.second.payload()).await, 0);
    assert_eq!(
        f.catalog.epoch_provider(epoch).unwrap(),
        Some((f.second.endpoint, epoch))
    );
    // The first provider's numbers were right all along.
    assert_eq!(
        f.catalog.epoch_provider(f.first.epoch).unwrap(),
        Some((f.first.endpoint, f.first.epoch))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crawl_for_a_provider_that_is_switched_off_says_so() {
    let f = Fixture::start("switched_off").await;
    f.state
        .media_coordinator
        .replace_pools(vec![f.first.pool.clone()]);
    let job = f.crawl(f.second.payload()).await;
    assert_eq!(job["state"], "failed");
    let error = job["last_error"].as_str().unwrap();
    assert!(error.contains("switched off"), "{error}");
    assert_eq!(f.photos(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recrawl_reports_its_finds_and_goes_on_where_it_stopped() {
    let f = Fixture::start("recrawl").await;
    let job = f.crawl(f.first.payload()).await;
    let outcome = |job: &Value| {
        let payload: Value = serde_json::from_str(job["payload_json"].as_str().unwrap()).unwrap();
        payload["outcome"].clone()
    };
    let first = outcome(&job);
    assert_eq!(
        (&first["headers"], &first["photos"]),
        (&json!(4), &json!(4))
    );

    // As a restart finds it: two of the five headers were read, with one find among them.
    let mut payload = f.second.payload();
    payload["recrawl"] = json!(true);
    payload["outcome"] = json!({"headers":2,"photos":1,"next_article":5});
    let job = f.crawl(payload).await;
    assert_eq!(job["state"], "succeeded", "{job}");
    let second = outcome(&job);
    assert_eq!(
        (
            &second["headers"],
            &second["photos"],
            &second["next_article"]
        ),
        (&json!(5), &json!(2), &json!(8))
    );
    assert_eq!(f.second_numbers(), numbers(5, 3..=5));

    let path = format!("/api/v1/groups/{}/coverage", f.second.group_id);
    let providers = f.client.get(&path).await.json()["providers"].clone();
    let part = |provider: &Provider| {
        let id = json!(provider.endpoint);
        let all = providers.as_array().unwrap();
        all.iter().find(|p| p["endpoint_id"] == id).unwrap().clone()
    };
    let (first, second) = (part(&f.first), part(&f.second));
    assert_eq!((&first["listed"], &first["read"]), (&json!(4), &json!(4)));
    assert_eq!(first["last_recrawl"], Value::Null);
    assert_eq!(
        (&second["listed"], &second["unread"]),
        (&json!(5), &json!(2))
    );
    assert_eq!(second["last_recrawl"]["state"], "succeeded");
    assert_eq!(second["last_recrawl"]["outcome"]["photos"], 2);
}
