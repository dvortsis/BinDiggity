//! Phase 2 Two-Target Durable Core Engine Gate (Windows + Linux Docker).
//! Verifies ordered migrations, crash-resilient jobs, live TLS+COMPRESS header crawl,
//! FTS5 literal phrase search, primary+fill NNTP failover + verified download publication,
//! personal block enforcement, and job HTTP control endpoints.

use bindiggity_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, FileId, Projection, QueryAst, QueryScope,
};
use bindiggity_engine::catalog::{CatalogReadRepository, SqliteCatalog};
use bindiggity_engine::downloads::download_and_publish;
use bindiggity_engine::jobs::crawl::run_header_crawl;
use bindiggity_engine::jobs::{JobKind, JobState, JobStore};
use bindiggity_engine::nntp::{Endpoint, Pool};
use bindiggity_engine::query::{QueryInputs, compile_with_inputs};
use bindiggity_engine::storage::{DestinationRoot, PrivateRootManager};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "bindiggity_phase2_gate_{label}_{}_{}",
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

fn create_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
    }
    #[cfg(windows)]
    fs::create_dir_all(dir).unwrap();
}

fn encode_yenc_line(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 2);
    for &byte in data {
        let encoded = byte.wrapping_add(42);
        if matches!(encoded, 0 | b'\n' | b'\r' | b'=') {
            out.push(b'=');
            out.push(encoded.wrapping_add(64));
        } else {
            out.push(encoded);
        }
    }
    out
}

fn make_yenc_part_lines(
    filename: &str,
    part: u64,
    total: u64,
    total_size: usize,
    begin_1based: usize,
    slice: &[u8],
) -> Vec<String> {
    let end_1based = begin_1based + slice.len() - 1;
    let crc = crc32fast::hash(slice);
    vec![
        format!("=ybegin part={part} total={total} line=128 size={total_size} name={filename}"),
        format!("=ypart begin={begin_1based} end={end_1based}"),
        String::from_utf8(encode_yenc_line(slice)).unwrap(),
        format!("=yend size={} part={part} pcrc32={crc:08x}", slice.len()),
    ]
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

#[tokio::test]
async fn phase2_durable_core_crawl_search_failover_download_and_jobs_gate() {
    let tmp = TempDir::new("phase2");
    let root_path = tmp.0.join("UsenetData");
    let root = PrivateRootManager::open(&root_path).unwrap();
    let catalog = std::sync::Arc::new(SqliteCatalog::open(&root_path.join("catalog")).unwrap());

    // Prepare 7-bit-ASCII-yEnc-friendly photo payloads.
    let alpha_bytes = b"0123456789-ABCDEFGHIJKLMNOPQRST-ALPHA-0123456789".to_vec();
    let beta_bytes = b"0123456789-ABCDEFGHIJKLMNOPQRST-BETA-98765432100".to_vec();
    let alpha_split = alpha_bytes.len() / 2;

    // Primary SimServer: serves overview for all 3 articles, but lacks `<alpha-p2@example.test>` BODY (returns 430).
    let mut primary_articles = BTreeMap::new();
    primary_articles.insert(
        101,
        SimArticle {
            article_number: 101,
            message_id: "<alpha-p1@example.test>".into(),
            subject: "Summer Collection - holiday_alpha.jpg [1/2]".into(),
            from: "photographer@example.test".into(),
            date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
            declared_bytes: alpha_split as u64,
            raw_body_lines: make_yenc_part_lines(
                "holiday_alpha.jpg",
                1,
                2,
                alpha_bytes.len(),
                1,
                &alpha_bytes[..alpha_split],
            ),
        },
    );
    primary_articles.insert(
        102,
        SimArticle {
            article_number: 102,
            message_id: "<alpha-p2@example.test>".into(),
            subject: "Summer Collection - holiday_alpha.jpg [2/2]".into(),
            from: "photographer@example.test".into(),
            date: "Sun, 13 Dec 2026 12:00:01 +0000".into(),
            declared_bytes: (alpha_bytes.len() - alpha_split) as u64,
            raw_body_lines: vec!["not stored on primary".into()],
        },
    );
    primary_articles.insert(
        103,
        SimArticle {
            article_number: 103,
            message_id: "<beta-p1@example.test>".into(),
            subject: "Mountain Sunset - sunset_beta.jpg [1/1]".into(),
            from: "hiker@example.test".into(),
            date: "Sun, 13 Dec 2026 12:00:02 +0000".into(),
            declared_bytes: beta_bytes.len() as u64,
            raw_body_lines: make_yenc_part_lines(
                "sunset_beta.jpg",
                1,
                1,
                beta_bytes.len(),
                1,
                &beta_bytes,
            ),
        },
    );

    // Build primary overview cleanly (including `<alpha-p2>`), while BODY `<alpha-p2>` uses Fill!
    // SimServer serves any article present in `articles` map; to force 430 on primary for `<alpha-p2>` body while keeping overview complete,
    // wait: SimServer `OVER` reads `articles`, so keep `<alpha-p2>` OUT of `primary_articles`? No, if out of `primary`, `OVER` wouldn't list it unless fill/crawler saw it.
    // Instead: put corrupted yEnc (`bad checksum`) or drop? No, wait: retrieval falls back on `SourceAbsent` (`430`) -> put `102` in `primary` WITH `<alpha-p2>`? Wait: `lookup_article` finds it!
    // What if primary's `raw_body_lines` for `102` is invalid CRC (`SourceAbsent` vs `IntegrityOrSecurity`) OR use Fill server holding `102` and ingesting `102` from Fill's overview?
    // Even simpler: Crawl `101..=103` from a catalog-authoritative `SimServer` or test `primary` WITHOUT `102`? Wait: if Primary has `101`, `103` in `alt.binaries.photos`, and Primary drops connection on `BODY`? No, `SimFault::DropConnectionOnCommand("BODY")` drops ALL `BODY` commands — AND `retrieve_verified_file` tries Primary first (`TransientRemote`!), THEN Fill (`<alpha-p1>` and `<alpha-p2>` both present on Fill!)!!
    let mut all_articles = primary_articles.clone();
    all_articles.insert(
        102,
        SimArticle {
            article_number: 102,
            message_id: "<alpha-p2@example.test>".into(),
            subject: "Summer Collection - holiday_alpha.jpg [2/2]".into(),
            from: "photographer@example.test".into(),
            date: "Sun, 13 Dec 2026 12:00:01 +0000".into(),
            declared_bytes: (alpha_bytes.len() - alpha_split) as u64,
            raw_body_lines: make_yenc_part_lines(
                "holiday_alpha.jpg",
                2,
                2,
                alpha_bytes.len(),
                alpha_split + 1,
                &alpha_bytes[alpha_split..],
            ),
        },
    );

    let mut groups_all = HashMap::new();
    groups_all.insert(
        "alt.binaries.photos".to_string(),
        SimGroup {
            name: "alt.binaries.photos".to_string(),
            articles: all_articles,
        },
    );
    let sim_crawl = SimServer::start(SimConfig {
        require_auth: true,
        supports_compress_deflate: true,
        groups: groups_all.clone(),
        ..Default::default()
    })
    .await
    .unwrap();

    // Failover primary: drops connection on BODY (`TransientRemote`) while Fill serves complete articles cleanly.
    let sim_flaky_primary = SimServer::start(SimConfig {
        require_auth: true,
        supports_compress_deflate: true,
        groups: groups_all,
        fault: Some(bindiggity_nntp_sim::SimFault::DropConnectionOnCommand(
            "BODY".into(),
        )),
        ..Default::default()
    })
    .await
    .unwrap();

    let (endpoint_id, group_id, epoch_id) = catalog
        .ensure_provider_group_epoch(
            "sim-primary",
            "127.0.0.1",
            sim_crawl.addr.port(),
            "alt.binaries.photos",
        )
        .unwrap();

    let make_pool = |id: i64, sim: &SimHandle| {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(sim.cert_der.clone()))
            .unwrap();
        Pool::new(
            Endpoint {
                id: bindiggity_contracts::ProviderEndpointId::new(id).unwrap(),
                host: "127.0.0.1".into(),
                port: sim.addr.port(),
                server_name: "localhost".into(),
                roots,
                credentials: Some(("testuser".into(), "testpass".into())),
                compress: true,
            },
            NonZeroUsize::new(2).unwrap(),
        )
        .unwrap()
    };

    let crawl_pool = make_pool(endpoint_id.get(), &sim_crawl);
    let flaky_primary_pool = make_pool(99, &sim_flaky_primary);

    // 1. Live header crawl + SRL-003 idempotent re-crawl check.
    let crawl1 = run_header_crawl(
        &catalog,
        &crawl_pool,
        "alt.binaries.photos",
        group_id,
        epoch_id,
        2,
    )
    .await
    .unwrap();
    assert_eq!(crawl1.scanned_articles, 3);
    assert_eq!(crawl1.inserted, 3);
    assert_eq!(crawl1.high_water, Some(103));
    let rev_after_crawl1 = catalog.current_publication_meta().unwrap().catalog_revision;

    let crawl2 = run_header_crawl(
        &catalog,
        &crawl_pool,
        "alt.binaries.photos",
        group_id,
        epoch_id,
        2,
    )
    .await
    .unwrap();
    assert_eq!(crawl2.scanned_articles, 0);
    assert_eq!(crawl2.inserted, 0);
    assert_eq!(
        catalog.current_publication_meta().unwrap().catalog_revision,
        rev_after_crawl1
    );

    // 2. Seed an interrupted `running` job and verify AppState::new reconciles it fail-closed on startup.
    let store = JobStore(&catalog);
    let crashed_job_id = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":"1"}"#, Some("dl:1"), 3)
        .unwrap();
    let claimed = store.claim_next().unwrap().unwrap();
    assert_eq!(claimed.state, JobState::Running);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let host = format!("127.0.0.1:{}", addr.port());
    let origin = format!("http://127.0.0.1:{}", addr.port());
    let nonce = random_256bit_hex();
    let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
        expected_host: host.clone(),
        expected_origin: origin.clone(),
        bootstrap_nonce: nonce.clone(),
    });
    let events = EventBus::new(16);
    let media = MediaRegistry::new();
    let state = AppState::new(catalog.clone(), auth, events.clone(), media.clone()).unwrap();
    let reconciled = store.get(crashed_job_id).unwrap().unwrap();
    assert_eq!(reconciled.state, JobState::Queued);
    assert_eq!(
        reconciled.failure_class,
        Some(bindiggity_contracts::FailureClass::InternalPersistence)
    );
    let app = build_router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let boot = send_http(
        addr,
        "POST",
        "/api/v1/auth/bootstrap",
        &[("Host", &host), ("Origin", &origin)],
        Some(json!({ "nonce": nonce }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(boot.status, 200);
    let cookie = boot
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let csrf = boot.json()["csrf_token"].as_str().unwrap().to_string();

    // Providers, groups, and jobs endpoints work cleanly.
    let provs = send_http(
        addr,
        "GET",
        "/api/v1/providers",
        &[("Host", &host), ("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(provs.status, 200);
    assert_eq!(provs.json()["providers"].as_array().unwrap().len(), 1);

    let grps = send_http(
        addr,
        "GET",
        "/api/v1/groups",
        &[("Host", &host), ("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(grps.status, 200);
    assert_eq!(
        grps.json()["groups"][0]["group_name"],
        "alt.binaries.photos"
    );

    let bad_job = send_http(
        addr,
        "GET",
        "/api/v1/jobs/0",
        &[("Host", &host), ("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(bad_job.status, 400);

    let get_job = send_http(
        addr,
        "GET",
        &format!("/api/v1/jobs/{}", crashed_job_id.get()),
        &[("Host", &host), ("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(get_job.status, 200);
    assert_eq!(
        get_job.json()["job_id"].as_str(),
        Some(crashed_job_id.get().to_string().as_str())
    );
    assert_eq!(get_job.json()["failure_class"], "internal_persistence");

    let pause_res = send_http(
        addr,
        "POST",
        &format!("/api/v1/jobs/{}/pause", crashed_job_id.get()),
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        None,
    )
    .await;
    assert_eq!(pause_res.status, 200);
    assert_eq!(pause_res.json()["job"]["state"], "paused");
    assert_eq!(
        pause_res.json()["job"]["job_id"].as_str(),
        Some(crashed_job_id.get().to_string().as_str())
    );

    let resume_res = send_http(
        addr,
        "POST",
        &format!("/api/v1/jobs/{}/resume", crashed_job_id.get()),
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        None,
    )
    .await;
    assert_eq!(resume_res.status, 200);
    assert_eq!(resume_res.json()["job"]["state"], "queued");

    // 3. FTS5 search query over HTTP returns ONLY `holiday_alpha.jpg` and excludes `sunset_beta.jpg`.
    let ast = QueryAst {
        semantic_version: CURRENT_SEMANTIC_VERSION,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: Vec::new(),
        sort_keys: Vec::new(),
        include_singletons_in_sets: true,
        hide_known_incomplete: true,
        evaluated_at_utc_secs: 1_765_627_250,
        timezone_offset_secs: 0,
        page_size: 20,
    };
    let search_req = json!({ "ast": ast, "search_phrase": "holiday_alpha" });
    let search_resp = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        Some(search_req.to_string().as_bytes()),
    )
    .await;
    assert_eq!(search_resp.status, 200);
    let items = search_resp.json()["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["display_filename"], "holiday_alpha.jpg");
    assert_eq!(items[0]["post_date_utc"].as_i64(), Some(1_797_163_200));
    let alpha_id = FileId::new(items[0]["file_id"].as_str().unwrap().parse().unwrap()).unwrap();

    let all_resp = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        Some(&serde_json::to_vec(&ast).unwrap()),
    )
    .await;
    let beta_item = all_resp.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["display_filename"] == "sunset_beta.jpg")
        .unwrap()
        .clone();
    let beta_id = FileId::new(beta_item["file_id"].as_str().unwrap().parse().unwrap()).unwrap();

    // 4. Verified primary + fill NNTP failover download + atomic publication into <root>/downloads/photos.
    create_private_dir(&root_path.join("downloads").join("photos"));
    let outcome = download_and_publish(
        &root,
        &catalog,
        &[&flaky_primary_pool, &crawl_pool],
        alpha_id,
        DestinationRoot::Downloads,
        "photos/holiday_alpha.jpg",
    )
    .await
    .unwrap();
    assert_eq!(
        outcome.managed_rel_path,
        "downloads/photos/holiday_alpha.jpg"
    );
    assert_eq!(outcome.byte_size, alpha_bytes.len() as u64);
    assert_eq!(
        fs::read(
            root_path
                .join("downloads")
                .join("photos")
                .join("holiday_alpha.jpg")
        )
        .unwrap(),
        alpha_bytes
    );

    // Register verified downloaded payload and serve RFC 9110 Range `206` over HTTP.
    let verified_bytes = fs::read(
        root_path
            .join("downloads")
            .join("photos")
            .join("holiday_alpha.jpg"),
    )
    .unwrap();
    media.insert_bytes(alpha_id, verified_bytes.clone());
    let range_resp = send_http(
        addr,
        "GET",
        &format!("/api/v1/media/{}", alpha_id.get()),
        &[
            ("Host", &host),
            ("Cookie", &cookie),
            ("Range", "bytes=5-19"),
        ],
        None,
    )
    .await;
    assert_eq!(range_resp.status, 206);
    assert_eq!(range_resp.body, &alpha_bytes[5..20]);

    // 5. Blocked file refused fail-closed before touching NNTP or filesystem.
    let blk = send_http(
        addr,
        "POST",
        &format!("/api/v1/files/{}/block", beta_id.get()),
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        None,
    )
    .await;
    assert_eq!(blk.status, 200);
    let dl_err = download_and_publish(
        &root,
        &catalog,
        &[&crawl_pool],
        beta_id,
        DestinationRoot::Downloads,
        "photos/sunset_beta.jpg",
    )
    .await
    .unwrap_err();
    assert!(matches!(dl_err, ContractError::Unauthorized(_)));
    assert!(
        !root_path
            .join("downloads")
            .join("photos")
            .join("sunset_beta.jpg")
            .exists()
    );

    // 6. SSE disconnect cleanup check: connect and immediately drop socket cleanly.
    let mut sse_conn = TcpStream::connect(addr).await.unwrap();
    let sse_req = format!(
        "GET /api/v1/events HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
    );
    sse_conn.write_all(sse_req.as_bytes()).await.unwrap();
    drop(sse_conn);
    tokio::task::yield_now().await;
}

#[tokio::test]
async fn phase2_duplicate_filenames_across_crawls_and_mid_retrieval_block_toctou() {
    let tmp = TempDir::new("phase2_extra");
    let root_path = tmp.0.join("UsenetData");
    let root = PrivateRootManager::open(&root_path).unwrap();
    let catalog = std::sync::Arc::new(SqliteCatalog::open(&root_path.join("catalog")).unwrap());

    let cover_a = b"0123456789-AAAAA-11111-ABCDEFGH".to_vec();
    let cover_b = b"0123456789-BBBBB-22222-ABCDEFGH".to_vec();
    let mut articles = BTreeMap::new();
    articles.insert(
        1,
        SimArticle {
            article_number: 1,
            message_id: "<cover-a@example.test>".into(),
            subject: "Album A - cover.jpg [1/1]".into(),
            from: "poster-a@example.test".into(),
            date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
            declared_bytes: cover_a.len() as u64,
            raw_body_lines: make_yenc_part_lines("cover.jpg", 1, 1, cover_a.len(), 1, &cover_a),
        },
    );
    articles.insert(
        2,
        SimArticle {
            article_number: 2,
            message_id: "<cover-b@example.test>".into(),
            subject: "Album B - cover.jpg [1/1]".into(),
            from: "poster-b@example.test".into(),
            date: "Sun, 13 Dec 2026 13:00:00 +0000".into(),
            declared_bytes: cover_b.len() as u64,
            raw_body_lines: make_yenc_part_lines("cover.jpg", 1, 1, cover_b.len(), 1, &cover_b),
        },
    );

    let mut groups = HashMap::new();
    groups.insert(
        "alt.binaries.photos".to_string(),
        SimGroup {
            name: "alt.binaries.photos".to_string(),
            articles,
        },
    );
    let sim = SimServer::start(SimConfig {
        require_auth: true,
        supports_compress_deflate: true,
        groups,
        ..Default::default()
    })
    .await
    .unwrap();

    let (endpoint_id, group_id, epoch_id) = catalog
        .ensure_provider_group_epoch(
            "sim-primary",
            "127.0.0.1",
            sim.addr.port(),
            "alt.binaries.photos",
        )
        .unwrap();

    let make_pool = |port: u16| {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(sim.cert_der.clone()))
            .unwrap();
        Pool::new(
            Endpoint {
                id: endpoint_id,
                host: "127.0.0.1".into(),
                port,
                server_name: "localhost".into(),
                roots,
                credentials: Some(("testuser".into(), "testpass".into())),
                compress: true,
            },
            NonZeroUsize::new(2).unwrap(),
        )
        .unwrap()
    };

    let crawl_pool = make_pool(sim.addr.port());
    // chunk_size = 1 forces two sequential ingest_crawl_batch transactions both named `cover.jpg [1/1]`.
    let crawl = run_header_crawl(
        &catalog,
        &crawl_pool,
        "alt.binaries.photos",
        group_id,
        epoch_id,
        1,
    )
    .await
    .unwrap();
    assert_eq!(crawl.scanned_articles, 2);
    assert_eq!(crawl.inserted, 2);

    let query_ast = QueryAst {
        semantic_version: CURRENT_SEMANTIC_VERSION,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: Vec::new(),
        sort_keys: Vec::new(),
        include_singletons_in_sets: true,
        hide_known_incomplete: true,
        evaluated_at_utc_secs: 1_797_166_800,
        timezone_offset_secs: 0,
        page_size: 20,
    };
    let compiled = compile_with_inputs(&query_ast, &QueryInputs::default()).unwrap();
    let page = catalog.execute_file_query(&compiled).unwrap();
    assert_eq!(page.items.len(), 2);
    let target_file_id = page.items[0].file_id;

    // Proxy listener records personal block AFTER `download_and_publish` begins NNTP retrieval,
    // exercising the post-retrieval pre-publish TOCTOU guard.
    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_port = proxy_listener.local_addr().unwrap().port();
    let sim_addr = sim.addr;
    let cat_clone = catalog.clone();
    tokio::spawn(async move {
        if let Ok((mut client_stream, _)) = proxy_listener.accept().await {
            cat_clone.record_personal_block(target_file_id).unwrap();
            if let Ok(mut server_stream) = TcpStream::connect(sim_addr).await {
                let _ = tokio::io::copy_bidirectional(&mut client_stream, &mut server_stream).await;
            }
        }
    });

    create_private_dir(&root_path.join("downloads").join("photos"));
    let toctou_pool = make_pool(proxy_port);
    let err = download_and_publish(
        &root,
        &catalog,
        &[&toctou_pool],
        target_file_id,
        DestinationRoot::Downloads,
        "photos/blocked_midflight.jpg",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ContractError::Unauthorized(_)));
    assert!(
        !root_path
            .join("downloads")
            .join("photos")
            .join("blocked_midflight.jpg")
            .exists()
    );
}

#[tokio::test]
async fn phase2_unresolved_range_retries_without_rescanning_processed_ranges() {
    let tmp = TempDir::new("phase2_unresolved");
    let root_path = tmp.0.join("UsenetData");
    let _root = PrivateRootManager::open(&root_path).unwrap();
    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();

    let payload = b"0123456789-AAAAA-11111".to_vec();
    let mut articles = BTreeMap::new();
    for num in 1u64..=6 {
        articles.insert(
            num,
            SimArticle {
                article_number: num,
                message_id: format!("<u-{num}@example.test>"),
                subject: format!("Set {num} - photo_{num}.jpg [1/1]"),
                from: "poster@example.test".into(),
                date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                declared_bytes: payload.len() as u64,
                raw_body_lines: make_yenc_part_lines(
                    &format!("photo_{num}.jpg"),
                    1,
                    1,
                    payload.len(),
                    1,
                    &payload,
                ),
            },
        );
    }
    let mut groups = HashMap::new();
    groups.insert(
        "alt.binaries.photos".to_string(),
        SimGroup {
            name: "alt.binaries.photos".to_string(),
            articles,
        },
    );
    let sim_perm_unresolved = SimServer::start(SimConfig {
        require_auth: true,
        supports_compress_deflate: true,
        groups,
        fault: Some(bindiggity_nntp_sim::SimFault::InvalidLineInOverviewAtIndex(
            0,
        )),
        ..Default::default()
    })
    .await
    .unwrap();

    let (endpoint_id, group_id, epoch_id) = catalog
        .ensure_provider_group_epoch(
            "sim-primary",
            "127.0.0.1",
            sim_perm_unresolved.addr.port(),
            "alt.binaries.photos",
        )
        .unwrap();

    let make_cand = |num: i64| bindiggity_engine::catalog::CrawlCandidate {
        message_id: Some(format!("<u-{num}@example.test>")),
        raw_subject: format!("Set {num} - photo_{num}.jpg [1/1]"),
        base_subject: format!("Set {num} - photo_{num}.jpg"),
        sender: Some("poster@example.test".into()),
        post_date_utc: Some(1_797_163_200),
        declared_bytes: Some(payload.len() as i64),
        article_number: num,
        observed_at_utc: 1_797_163_200,
        filename: Some(format!("photo_{num}.jpg")),
        content_type: ContentType::Photos,
        part_number: 1,
        total_parts: 1,
        range_start: 0,
        range_end: payload.len() as i64,
    };

    // Prior state: [1..=2] has a permanently unresolved entry, [3..=4] is already processed.
    catalog
        .ingest_crawl_batch(epoch_id, 1, 2, "unresolved", &[make_cand(2)])
        .unwrap();
    catalog
        .ingest_crawl_batch(epoch_id, 3, 4, "processed", &[make_cand(3), make_cand(4)])
        .unwrap();

    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(sim_perm_unresolved.cert_der.clone()))
        .unwrap();
    let pool = Pool::new(
        Endpoint {
            id: endpoint_id,
            host: "127.0.0.1".into(),
            port: sim_perm_unresolved.addr.port(),
            server_name: "localhost".into(),
            roots,
            credentials: Some(("testuser".into(), "testpass".into())),
            compress: true,
        },
        NonZeroUsize::new(2).unwrap(),
    )
    .unwrap();

    // Subsequent incremental crawl with chunk_size = 2 retries only [1..=2] and scans new [5..=6],
    // without rescanning already-processed [3..=4].
    let summary = run_header_crawl(
        &catalog,
        &pool,
        "alt.binaries.photos",
        group_id,
        epoch_id,
        2,
    )
    .await
    .unwrap();
    assert_eq!(summary.scanned_articles, 2);
    assert_eq!(summary.unresolved, 2);
    assert_eq!(summary.inserted, 1);
    assert_eq!(summary.ignored, 1);
    assert_eq!(summary.high_water, Some(6));
}

#[tokio::test]
async fn phase2_unresolved_range_retry_never_rescans_processed_chunks() {
    let tmp = TempDir::new("phase2_unresolved");
    let root_path = tmp.0.join("UsenetData");
    let _root = PrivateRootManager::open(&root_path).unwrap();
    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();

    let payload = b"0123456789-AAAAA-11111-ABCDEFGH".to_vec();
    let mut articles = BTreeMap::new();
    for num in 1..=4u64 {
        articles.insert(
            num,
            SimArticle {
                article_number: num,
                message_id: format!("<unres-{num}@example.test>"),
                subject: format!("Series - item_{num}.jpg [1/1]"),
                from: "poster@example.test".into(),
                date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                declared_bytes: payload.len() as u64,
                raw_body_lines: make_yenc_part_lines(
                    &format!("item_{num}.jpg"),
                    1,
                    1,
                    payload.len(),
                    1,
                    &payload,
                ),
            },
        );
    }

    let mut groups = HashMap::new();
    groups.insert(
        "alt.binaries.photos".to_string(),
        SimGroup {
            name: "alt.binaries.photos".to_string(),
            articles,
        },
    );
    // Corrupts overview index 1 (`article 2`) in chunk 1..=3 while single-article chunk 4..=4 is clean.
    let sim = SimServer::start(SimConfig {
        require_auth: true,
        supports_compress_deflate: true,
        groups,
        fault: Some(bindiggity_nntp_sim::SimFault::InvalidLineInOverviewAtIndex(
            1,
        )),
        ..Default::default()
    })
    .await
    .unwrap();

    let (endpoint_id, group_id, epoch_id) = catalog
        .ensure_provider_group_epoch(
            "sim-primary",
            "127.0.0.1",
            sim.addr.port(),
            "alt.binaries.photos",
        )
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(sim.cert_der.clone()))
        .unwrap();
    let pool = Pool::new(
        Endpoint {
            id: endpoint_id,
            host: "127.0.0.1".into(),
            port: sim.addr.port(),
            server_name: "localhost".into(),
            roots,
            credentials: Some(("testuser".into(), "testpass".into())),
            compress: true,
        },
        NonZeroUsize::new(2).unwrap(),
    )
    .unwrap();

    let run1 = run_header_crawl(
        &catalog,
        &pool,
        "alt.binaries.photos",
        group_id,
        epoch_id,
        3,
    )
    .await
    .unwrap();
    assert_eq!(run1.scanned_articles, 3);
    assert_eq!(run1.inserted, 3);
    assert_eq!(run1.unresolved, 1);
    assert_eq!(
        catalog.list_unresolved_ranges(epoch_id, 8).unwrap(),
        vec![(1, 3)]
    );
    assert_eq!(catalog.next_new_crawl_start(epoch_id).unwrap(), Some(5));

    // Second crawl retries ONLY unresolved range [1, 3] and must NOT rescan processed [4, 4].
    let run2 = run_header_crawl(
        &catalog,
        &pool,
        "alt.binaries.photos",
        group_id,
        epoch_id,
        3,
    )
    .await
    .unwrap();
    assert_eq!(run2.scanned_articles, 2);
    assert_eq!(run2.inserted, 0);
    assert_eq!(run2.ignored, 2);
    assert_eq!(run2.unresolved, 1);
}
