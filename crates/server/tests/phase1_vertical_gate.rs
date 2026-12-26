//! Phase 1 Two-Target Vertical Integration Gate (Windows + Linux Docker).
//! Exercises the real multi-crate vertical slice end-to-end without mocks or weakened invariants.

use argon2::password_hash::{PasswordHasher, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use bindiggity_contracts::{
    AttributeKey, CURRENT_SEMANTIC_VERSION, ContentType, FieldPredicate, FileId, MemberExpr,
    MembershipId, Projection, QueryAst, QueryScope, SetGateExpr, SetId,
};
use bindiggity_desktop::allows_webview_request;
use bindiggity_desktop::worker_broker::WorkerBroker;
use bindiggity_engine::catalog::{CatalogReadRepository, IngestRecord, SqliteCatalog};
use bindiggity_engine::grouping::{Evidence, GroupKey, PreviousGroup, group};
use bindiggity_engine::nntp::{Endpoint, Pool, Selector};
use bindiggity_engine::reconstruction::{ExtentMap, YencDecoder};
use bindiggity_engine::storage::{
    FilesystemIntentManager, PrivateRootManager, publish_no_clobber_hardlink,
};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimServer};
use bindiggity_oracle::{AttrValue, OracleCatalog, OracleFile, OracleSet, evaluate_sets_oracle};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
use image::{ImageFormat, Rgba, RgbaImage};
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Cursor;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "bindiggity_phase1_gate_{label}_{}_{}",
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

fn worker_executable_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.parent().unwrap().parent().unwrap().join(format!(
        "bindiggity-media-worker{}",
        std::env::consts::EXE_SUFFIX
    ))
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

#[derive(Debug)]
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

    fn has_header(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(name))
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

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_status_and_headers(raw_head: &[u8]) -> (u16, Vec<(String, String)>) {
    let text = String::from_utf8_lossy(raw_head);
    let mut lines = text.split("\r\n");
    let status_line = lines.next().expect("HTTP status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("HTTP status code")
        .parse()
        .expect("numeric status");
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    (status, headers)
}

async fn send_raw_http(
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
    let head_end = find_header_end(&raw).expect("HTTP header separator");
    let (status, headers) = parse_status_and_headers(&raw[..head_end]);
    let raw_body = &raw[head_end + 4..];
    let body = if headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"))
    {
        decode_chunked_body(raw_body)
    } else {
        raw_body.to_vec()
    };
    HttpResponse {
        status,
        headers,
        body,
    }
}

fn decode_chunked_body(mut raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = raw.windows(2).position(|w| w == b"\r\n") {
        let size_hex = std::str::from_utf8(&raw[..pos])
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let Ok(len) = usize::from_str_radix(size_hex.trim(), 16) else {
            break;
        };
        raw = &raw[pos + 2..];
        if len == 0 {
            break;
        }
        let take = len.min(raw.len());
        out.extend_from_slice(&raw[..take]);
        raw = &raw[take..];
        if raw.starts_with(b"\r\n") {
            raw = &raw[2..];
        } else {
            break;
        }
    }
    out
}

fn extract_session_cookie_pair(resp: &HttpResponse, cookie_name: &str) -> String {
    let set_cookie = resp
        .header("set-cookie")
        .expect("expected Set-Cookie header");
    let first_segment = set_cookie.split(';').next().unwrap().trim();
    assert!(
        first_segment.starts_with(&format!("{cookie_name}=")),
        "unexpected cookie {set_cookie}"
    );
    first_segment.to_string()
}

async fn spawn_server(state: std::sync::Arc<AppState>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn argon2_hash(password: &str) -> String {
    let salt = SaltString::from_b64("c2FsdHlzYWx0eXNhbHQ").unwrap();
    let params = Params::new(4096, 1, 1, None).unwrap();
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    argon2
        .hash_password(password.as_bytes(), &salt)
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn phase1_vertical_slice_end_to_end_gate() {
    let tmp = TempDir::new("e2e");
    let root_path = tmp.0.join("UsenetData");
    let root = PrivateRootManager::open(&root_path).unwrap();
    let catalog = std::sync::Arc::new(SqliteCatalog::open(&root_path.join("catalog")).unwrap());

    // 1. NNTP TLS + COMPRESS DEFLATE -> yEnc/ExtentMap reconstruction -> SqliteCatalog ingest
    let media_bytes = b"0123456789-ABCDEFGHIJKLMNOPQRST-0123456789-ABCDEFGHIJ".to_vec();
    let split = 26;
    let mut articles = BTreeMap::new();
    articles.insert(
        5_000_000_001_u64,
        SimArticle {
            article_number: 5_000_000_001_u64,
            message_id: "<gate-p1@example.test>".to_string(),
            subject: "Holiday Photos - vacation_01.jpg [1/2]".to_string(),
            from: "alice@example.test".to_string(),
            date: "Sun, 13 Dec 2026 12:00:00 +0000".to_string(),
            declared_bytes: split as u64,
            raw_body_lines: make_yenc_part_lines(
                "vacation_01.jpg",
                1,
                2,
                media_bytes.len(),
                1,
                &media_bytes[..split],
            ),
        },
    );
    articles.insert(
        5_000_000_002_u64,
        SimArticle {
            article_number: 5_000_000_002_u64,
            message_id: "<gate-p2@example.test>".to_string(),
            subject: "Holiday Photos - vacation_01.jpg [2/2]".to_string(),
            from: "alice@example.test".to_string(),
            date: "Sun, 13 Dec 2026 12:00:01 +0000".to_string(),
            declared_bytes: (media_bytes.len() - split) as u64,
            raw_body_lines: make_yenc_part_lines(
                "vacation_01.jpg",
                2,
                2,
                media_bytes.len(),
                split + 1,
                &media_bytes[split..],
            ),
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

    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(sim.cert_der.clone()))
        .unwrap();
    let pool = Pool::new(
        Endpoint {
            id: endpoint_id,
            host: "127.0.0.1".to_string(),
            port: sim.addr.port(),
            server_name: "localhost".to_string(),
            roots,
            credentials: Some(("testuser".to_string(), "testpass".to_string())),
            compress: true,
        },
        NonZeroUsize::new(2).unwrap(),
    )
    .unwrap();
    let mut client = pool.acquire().await.unwrap();
    let info = client
        .group("alt.binaries.photos", group_id, epoch_id)
        .await
        .unwrap();
    let ov = client.overview(info.low, info.high).await.unwrap();
    assert_eq!(ov.records.len(), 2);

    let mut map = ExtentMap::new(media_bytes.len() as u64);
    let mut ingest_rows = Vec::new();
    let file1 = FileId::new(101).unwrap();
    for (idx, row) in ov.records.iter().enumerate() {
        let block = client
            .body(Selector::MessageId(&row.message_id))
            .await
            .unwrap();
        let (part, decoded) = block
            .decode_yenc(YencDecoder::new(Vec::new()))
            .await
            .unwrap();
        map.insert(0, &row.message_id, &part, &decoded).unwrap();
        ingest_rows.push(IngestRecord {
            message_id: Some(row.message_id.clone()),
            subject: String::from_utf8_lossy(&row.subject).into_owned(),
            sender: Some(String::from_utf8_lossy(&row.from).into_owned()),
            post_date_utc: Some(1_765_627_200 + idx as i64),
            declared_bytes: row.bytes.map(|n| n as i64),
            epoch_id,
            article_number: row.number.article_number as i64,
            observed_at_utc: 1_765_627_210,
            file_id: file1,
            filename: Some("vacation_01.jpg".to_string()),
            content_type: ContentType::Photos,
            known_bytes: Some(media_bytes.len() as i64),
            part_number: (idx + 1) as i64,
            range_start: part.range.start as i64,
            range_end: part.range.end as i64,
        });
    }
    assert!(map.is_structurally_complete());
    let mut reconstructed = Vec::new();
    map.write_variant(0, &mut reconstructed).unwrap();
    assert_eq!(reconstructed, media_bytes);
    client.quit().await.unwrap();

    // Seed second and third photo files for query/oracle, grouping, and revocation tests.
    let file2 = FileId::new(102).unwrap();
    let file3 = FileId::new(103).unwrap();
    ingest_rows.push(IngestRecord {
        message_id: Some("<gate-f2@example.test>".into()),
        subject: "Holiday Photos - vacation_02.jpg [1/1]".into(),
        sender: Some("alice@example.test".into()),
        post_date_utc: Some(1_765_627_205),
        declared_bytes: Some(1024),
        epoch_id,
        article_number: 5_000_000_003,
        observed_at_utc: 1_765_627_210,
        file_id: file2,
        filename: Some("vacation_02.jpg".into()),
        content_type: ContentType::Photos,
        known_bytes: Some(1024),
        part_number: 1,
        range_start: 0,
        range_end: 1024,
    });
    ingest_rows.push(IngestRecord {
        message_id: Some("<gate-f3@example.test>".into()),
        subject: "Holiday Photos - vacation_03.png [1/1]".into(),
        sender: Some("bob@example.test".into()),
        post_date_utc: Some(1_765_627_206),
        declared_bytes: Some(2048),
        epoch_id,
        article_number: 5_000_000_004,
        observed_at_utc: 1_765_627_210,
        file_id: file3,
        filename: Some("vacation_03.png".into()),
        content_type: ContentType::Photos,
        known_bytes: Some(2048),
        part_number: 1,
        range_start: 0,
        range_end: 2048,
    });
    catalog.ingest_batch(&ingest_rows).unwrap();

    // Deterministic grouping verification over the ingested files.
    let mut evidence_map = BTreeMap::new();
    evidence_map.insert(
        file1,
        Evidence {
            collection_id: Some("holiday-2026".into()),
            filename: Some("vacation_01.jpg".into()),
            subject: Some("Holiday Photos".into()),
            sender: Some("alice@example.test".into()),
        },
    );
    evidence_map.insert(
        file2,
        Evidence {
            collection_id: Some("holiday-2026".into()),
            filename: Some("vacation_02.jpg".into()),
            subject: Some("Holiday Photos".into()),
            sender: Some("alice@example.test".into()),
        },
    );
    evidence_map.insert(
        file3,
        Evidence {
            collection_id: Some("holiday-2026".into()),
            filename: Some("vacation_03.png".into()),
            subject: Some("Holiday Photos".into()),
            sender: Some("bob@example.test".into()),
        },
    );
    let grouping = group(&evidence_map, &BTreeMap::new(), usize::MAX);
    assert_eq!(
        grouping
            .groups
            .get(&GroupKey::Collection("holiday-2026".into())),
        Some(&vec![file1, file2, file3])
    );
    let _prev = PreviousGroup::default();

    // Enroll set 1 directly so QueryAst (`Projection::Sets`) matches `bindiggity_oracle`.
    catalog
        .upsert_set_with_members(
            SetId(1),
            "Holiday",
            ContentType::Photos,
            &[
                (MembershipId::new(1).unwrap(), file1, 0),
                (MembershipId::new(2).unwrap(), file2, 1),
                (MembershipId::new(3).unwrap(), file3, 2),
            ],
        )
        .unwrap();

    // 2. Start WindowsLoopback server + second unrelated listener for RFC 6265 / origin boundary tests.
    let rogue_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rogue_port = rogue_listener.local_addr().unwrap().port();
    assert!(!allows_webview_request(
        &format!("http://127.0.0.1:{rogue_port}/"),
        0
    ));

    let server_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = server_listener.local_addr().unwrap();
    let port = addr.port();
    assert!(allows_webview_request(
        &format!("http://127.0.0.1:{port}/index.html"),
        port
    ));
    assert!(!allows_webview_request(
        &format!("http://127.0.0.1:{rogue_port}/index.html"),
        port
    ));

    let host = format!("127.0.0.1:{port}");
    let origin = format!("http://127.0.0.1:{port}");
    let rogue_host = format!("127.0.0.1:{rogue_port}");
    let rogue_origin = format!("http://127.0.0.1:{rogue_port}");
    let nonce = random_256bit_hex();

    let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
        expected_host: host.clone(),
        expected_origin: origin.clone(),
        bootstrap_nonce: nonce.clone(),
    });
    let events = EventBus::new(4);
    let media = MediaRegistry::new();
    media.insert_bytes(file1, reconstructed.clone());
    // 4 MiB throttled stream (25 ms per 16 KiB chunk) to measure mid-stream revocation latency/bytes.
    media.insert_throttled(
        file2,
        vec![0xAB; 4 * 1024 * 1024],
        Duration::from_millis(25),
    );
    media.insert_unavailable(file3);

    let state = AppState::new(catalog.clone(), auth, events.clone(), media).unwrap();
    // A slow machine must not turn the answers into work that goes on.
    state
        .works
        .answer_within(std::time::Duration::from_secs(60));
    let app = build_router(state);
    let (shut_tx, shut_rx) = tokio::sync::oneshot::channel::<()>();
    let server_task = tokio::spawn(async move {
        axum::serve(server_listener, app)
            .with_graceful_shutdown(async {
                let _ = shut_rx.await;
            })
            .await
            .unwrap();
    });

    // Reject foreign Host and missing/foreign Origin on bootstrap.
    let bad_host_resp = send_raw_http(
        addr,
        "GET",
        "/api/v1/health",
        &[("Host", &rogue_host)],
        None,
    )
    .await;
    assert_eq!(bad_host_resp.status, 403);

    let health = send_raw_http(addr, "GET", "/api/v1/health", &[("Host", &host)], None).await;
    assert_eq!(health.status, 200);
    let health_json = health.json();
    assert!(health_json["sqlite_version_number"].as_i64().unwrap() >= 3_051_003);

    let boot_bad_origin = send_raw_http(
        addr,
        "POST",
        "/api/v1/auth/bootstrap",
        &[("Host", &host), ("Origin", &rogue_origin)],
        Some(json!({ "nonce": nonce }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(boot_bad_origin.status, 403);
    assert!(!boot_bad_origin.has_header("set-cookie"));

    // Valid one-time bootstrap nonce succeeds; replay fails closed.
    let boot = send_raw_http(
        addr,
        "POST",
        "/api/v1/auth/bootstrap",
        &[("Host", &host), ("Origin", &origin)],
        Some(json!({ "nonce": nonce }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(boot.status, 200);
    let set_cookie_hdr = boot.header("set-cookie").unwrap();
    assert!(set_cookie_hdr.contains("HttpOnly"));
    assert!(set_cookie_hdr.contains("SameSite=Strict"));
    assert!(set_cookie_hdr.contains("Path=/"));
    let cookie_pair = extract_session_cookie_pair(&boot, "bindiggity_session");
    let csrf = boot.json()["csrf_token"].as_str().unwrap().to_string();

    let boot_replay = send_raw_http(
        addr,
        "POST",
        "/api/v1/auth/bootstrap",
        &[("Host", &host), ("Origin", &origin)],
        Some(json!({ "nonce": nonce }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(boot_replay.status, 401);
    assert!(!boot_replay.has_header("set-cookie"));

    // 3. QueryAst over HTTP compared against `bindiggity_oracle` + frozen selection manifest stability.
    let query_ast = QueryAst {
        semantic_version: CURRENT_SEMANTIC_VERSION,
        content_type: ContentType::Photos,
        projection: Projection::Sets,
        scope: QueryScope::FollowedGroups,
        set_gate: Some(SetGateExpr::AnyMember(MemberExpr::Leaf(
            FieldPredicate::Eq {
                field: AttributeKey::Sender,
                value: "alice@example.test".into(),
            },
        ))),
        member_selector: Some(MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Extension,
            value: "jpg".into(),
        })),
        hierarchy_keys: Vec::new(),
        sort_keys: Vec::new(),
        include_singletons_in_sets: false,
        hide_known_incomplete: true,
        evaluated_at_utc_secs: 1_765_627_250,
        timezone_offset_secs: 0,
        page_size: 50,
    };

    // Missing CSRF on mutation fails closed.
    let no_csrf_query = send_raw_http(
        addr,
        "POST",
        "/api/v1/query",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie_pair),
        ],
        Some(&serde_json::to_vec(&query_ast).unwrap()),
    )
    .await;
    assert_eq!(no_csrf_query.status, 403);

    let q_resp = send_raw_http(
        addr,
        "POST",
        "/api/v1/query",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie_pair),
            ("X-CSRF-Token", &csrf),
        ],
        Some(&serde_json::to_vec(&query_ast).unwrap()),
    )
    .await;
    assert_eq!(q_resp.status, 200);
    let q_json = q_resp.json();
    let oracle_cat = OracleCatalog {
        files: vec![
            OracleFile {
                file_id: file1,
                content_type: ContentType::Photos,
                sender: AttrValue::Known("alice@example.test".into()),
                extension: AttrValue::Known("jpg".into()),
                size_bytes: Some(media_bytes.len() as i64),
                tags: None,
                hidden: false,
                blocked: false,
            },
            OracleFile {
                file_id: file2,
                content_type: ContentType::Photos,
                sender: AttrValue::Known("alice@example.test".into()),
                extension: AttrValue::Known("jpg".into()),
                size_bytes: Some(1024),
                tags: None,
                hidden: false,
                blocked: false,
            },
            OracleFile {
                file_id: file3,
                content_type: ContentType::Photos,
                sender: AttrValue::Known("bob@example.test".into()),
                extension: AttrValue::Known("png".into()),
                size_bytes: Some(2048),
                tags: None,
                hidden: false,
                blocked: false,
            },
        ],
        sets: vec![OracleSet {
            set_id: SetId(1),
            content_type: ContentType::Photos,
            tags: Vec::new(),
            member_file_ids: vec![file1, file2, file3],
        }],
    };
    let oracle_matches = evaluate_sets_oracle(&oracle_cat, &query_ast);
    assert_eq!(oracle_matches.len(), 1);
    assert_eq!(q_json["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        q_json["items"][0]["matching_count"].as_u64().unwrap() as usize,
        oracle_matches[0].matching_ids.len()
    );

    // Freeze selection manifest & prove catalog_revision bump does NOT alter frozen manifest items.
    let sel_resp = send_raw_http(
        addr,
        "POST",
        "/api/v1/selections",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie_pair),
            ("X-CSRF-Token", &csrf),
        ],
        Some(
            json!({ "action_kind": "download_selection", "file_ids": [file2, file1] })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(sel_resp.status, 201);
    let manifest_id: i64 = sel_resp.json()["manifest_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let rev_before = catalog.current_publication_meta().unwrap().catalog_revision;
    let file4 = FileId::new(104).unwrap();
    catalog
        .ingest_batch(&[IngestRecord {
            message_id: Some("<gate-f4@example.test>".into()),
            subject: "Later photo.jpg".into(),
            sender: Some("alice@example.test".into()),
            post_date_utc: Some(1_765_627_300),
            declared_bytes: Some(512),
            epoch_id,
            article_number: 5_000_000_005,
            observed_at_utc: 1_765_627_310,
            file_id: file4,
            filename: Some("later.jpg".into()),
            content_type: ContentType::Photos,
            known_bytes: Some(512),
            part_number: 1,
            range_start: 0,
            range_end: 512,
        }])
        .unwrap();
    assert!(catalog.current_publication_meta().unwrap().catalog_revision > rev_before);
    assert_eq!(
        catalog.list_selection_manifest_items(manifest_id).unwrap(),
        vec![file1, file2]
    );

    // 4. Sandboxed `bindiggity-media-worker` thumbnail generation on a real PNG.
    let mut img = RgbaImage::new(32, 16);
    for px in img.pixels_mut() {
        *px = Rgba([200, 120, 40, 255]);
    }
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .unwrap();
    let broker = WorkerBroker::new(&worker_executable_path()).unwrap();
    let thumb = broker
        .thumbnail(&png_bytes, 16, Duration::from_secs(10))
        .unwrap();
    // Opaque pictures become JPEG, which is a fraction of the size.
    let decoded = image::load_from_memory_with_format(&thumb, ImageFormat::Jpeg).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (16, 8));

    // 5. Authenticated GET allows absent Origin, rejects foreign Origin.
    let foreign_get = send_raw_http(
        addr,
        "GET",
        "/api/v1/media/101",
        &[
            ("Host", &host),
            ("Origin", &rogue_origin),
            ("Cookie", &cookie_pair),
        ],
        None,
    )
    .await;
    assert_eq!(foreign_get.status, 403);

    // RFC 9110 Range `206`, `416`, `503`, and mandatory untrusted-origin response headers.
    let r206 = send_raw_http(
        addr,
        "GET",
        "/api/v1/media/101",
        &[
            ("Host", &host),
            ("Cookie", &cookie_pair),
            ("Range", "bytes=10-19"),
        ],
        None,
    )
    .await;
    assert_eq!(r206.status, 206);
    assert_eq!(r206.body, &media_bytes[10..20]);
    assert_eq!(
        r206.header("content-range"),
        Some(format!("bytes 10-19/{}", media_bytes.len()).as_str())
    );
    assert_eq!(r206.header("cache-control"), Some("private, no-store"));
    assert_eq!(r206.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(r206.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(
        r206.header("content-security-policy"),
        Some("default-src 'none'; sandbox")
    );
    assert!(
        r206.header("content-disposition")
            .unwrap()
            .contains("attachment")
    );

    let r416 = send_raw_http(
        addr,
        "GET",
        "/api/v1/media/101",
        &[
            ("Host", &host),
            ("Cookie", &cookie_pair),
            ("Range", "bytes=999999-"),
        ],
        None,
    )
    .await;
    assert_eq!(r416.status, 416);

    let r503 = send_raw_http(
        addr,
        "GET",
        "/api/v1/media/103",
        &[("Host", &host), ("Cookie", &cookie_pair)],
        None,
    )
    .await;
    assert_eq!(r503.status, 503);
    assert_eq!(r503.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(
        r503.header("content-security-policy"),
        Some("default-src 'none'; sandbox")
    );

    // RFC 9110 §14.2 unknown range unit is ignored cleanly with `200 OK` full payload.
    let r_unknown_unit = send_raw_http(
        addr,
        "GET",
        "/api/v1/media/101",
        &[
            ("Host", &host),
            ("Cookie", &cookie_pair),
            ("Range", "items=0-2"),
        ],
        None,
    )
    .await;
    assert_eq!(r_unknown_unit.status, 200);
    assert_eq!(r_unknown_unit.body, media_bytes);

    // 6. SSE monotonic IDs, `Last-Event-ID` replay, and `resync_required` eviction.
    let id1 = events.publish("test_event", json!({ "seq": 1 }));
    let id2 = events.publish("test_event", json!({ "seq": 2 }));
    assert!(id2 > id1);

    let mut sse_stream = TcpStream::connect(addr).await.unwrap();
    let sse_req = format!(
        "GET /api/v1/events HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie_pair}\r\nLast-Event-ID: {id1}\r\nConnection: close\r\n\r\n"
    );
    sse_stream.write_all(sse_req.as_bytes()).await.unwrap();
    let mut sse_buf = vec![0u8; 4096];
    let mut sse_collected = String::new();
    let sse_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < sse_deadline && !sse_collected.contains("\"seq\":2") {
        let n = tokio::time::timeout(Duration::from_secs(1), sse_stream.read(&mut sse_buf))
            .await
            .unwrap()
            .unwrap();
        assert!(n > 0, "SSE stream closed unexpectedly");
        sse_collected.push_str(&String::from_utf8_lossy(&sse_buf[..n]));
    }
    assert!(sse_collected.contains(&format!("id: {id2}\nevent: test_event")));
    drop(sse_stream);

    // Overrun the 4-event ring buffer and verify `Last-Event-ID: id1` yields `resync_required`.
    for seq in 3..=8 {
        events.publish("test_event", json!({ "seq": seq }));
    }
    let mut sse_resync = TcpStream::connect(addr).await.unwrap();
    let resync_req = format!(
        "GET /api/v1/events HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie_pair}\r\nLast-Event-ID: {id1}\r\nConnection: close\r\n\r\n"
    );
    sse_resync.write_all(resync_req.as_bytes()).await.unwrap();
    let mut resync_text = String::new();
    let resync_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < resync_deadline && !resync_text.contains("resync_required") {
        let n = tokio::time::timeout(Duration::from_secs(1), sse_resync.read(&mut sse_buf))
            .await
            .unwrap()
            .unwrap();
        assert!(n > 0);
        resync_text.push_str(&String::from_utf8_lossy(&sse_buf[..n]));
    }
    assert!(resync_text.contains("event: resync_required"));

    // 7. Mid-stream revocation on personal block: server halts writes within <= 64 KiB and <= 250 ms.
    let mut media_stream = TcpStream::connect(addr).await.unwrap();
    let media_req = format!(
        "GET /api/v1/media/102 HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie_pair}\r\nConnection: close\r\n\r\n"
    );
    media_stream.write_all(media_req.as_bytes()).await.unwrap();

    let mut received = Vec::new();
    let mut read_tmp = [0u8; 32 * 1024];
    let head_end;
    loop {
        let n = media_stream.read(&mut read_tmp).await.unwrap();
        assert!(n > 0, "media stream ended prematurely");
        received.extend_from_slice(&read_tmp[..n]);
        if let Some(pos) = find_header_end(&received)
            && received.len() > pos + 4
        {
            head_end = pos;
            break;
        }
    }
    let (stream_status, _) = parse_status_and_headers(&received[..head_end]);
    assert_eq!(stream_status, 200);
    let bytes_before_block = received.len();

    let revoked_at = Instant::now();
    let blk_resp = send_raw_http(
        addr,
        "POST",
        "/api/v1/files/102/block",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie_pair),
            ("X-CSRF-Token", &csrf),
        ],
        None,
    )
    .await;
    assert_eq!(blk_resp.status, 200);

    let mut rest_after_block = Vec::new();
    let _ = tokio::time::timeout(
        Duration::from_millis(500),
        media_stream.read_to_end(&mut rest_after_block),
    )
    .await
    .expect("media stream did not stop after revocation");
    let elapsed = revoked_at.elapsed();
    let total_stream_len = bytes_before_block + rest_after_block.len();
    assert!(
        rest_after_block.len() <= 65_536,
        "post-revocation bytes exceeded 64 KiB: {} (total {total_stream_len})",
        rest_after_block.len()
    );
    assert!(
        elapsed <= Duration::from_millis(250),
        "revocation stop took too long: {elapsed:?}"
    );
    // Subsequent request for personally blocked file fails with 403.
    let blocked_after = send_raw_http(
        addr,
        "GET",
        "/api/v1/media/102",
        &[("Host", &host), ("Cookie", &cookie_pair)],
        None,
    )
    .await;
    assert_eq!(blocked_after.status, 403);

    // Logout triggers immediate SSE `revoked` + closes session.
    let logout_resp = send_raw_http(
        addr,
        "POST",
        "/api/v1/auth/logout",
        &[
            ("Host", &host),
            ("Origin", &origin),
            ("Cookie", &cookie_pair),
            ("X-CSRF-Token", &csrf),
        ],
        None,
    )
    .await;
    assert_eq!(logout_resp.status, 200);
    let mut sse_tail = Vec::new();
    let _ = tokio::time::timeout(
        Duration::from_millis(500),
        sse_resync.read_to_end(&mut sse_tail),
    )
    .await
    .expect("SSE did not close after logout");
    let sse_tail_str = String::from_utf8_lossy(&sse_tail);
    assert!(sse_tail_str.contains("event: revoked"));

    // 8. Crash-recovery reconciliation preserving unrelated byte-identical file unowned.
    let create_private_dir = |dir: &Path| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
        }
        #[cfg(windows)]
        fs::create_dir_all(dir).unwrap();
    };
    let photos_dir = root_path.join("downloads").join("photos");
    create_private_dir(&photos_dir);
    let unowned_path = photos_dir.join("external_copy.jpg");
    fs::write(&unowned_path, &reconstructed).unwrap();
    let stage_dir = root_path.join("downloads").join(".inflight");
    create_private_dir(&stage_dir);
    fs::write(stage_dir.join("op-live"), &reconstructed).unwrap();
    let live_id = publish_no_clobber_hardlink(
        &stage_dir,
        "op-live",
        &root_path.join("downloads"),
        Path::new("photos"),
        "recovered.jpg",
    )
    .unwrap();
    catalog
        .record_publishing_intent(
            "op-missing",
            file1,
            "photos/external_copy.jpg",
            &reconstructed,
            "v",
            "i",
        )
        .unwrap();
    catalog
        .record_publishing_intent(
            "op-live",
            file1,
            "photos/recovered.jpg",
            &reconstructed,
            &live_id.volume_or_dev,
            &live_id.file_id_or_ino,
        )
        .unwrap();
    let intents = FilesystemIntentManager::new(&root, &catalog);
    let rec = intents.reconcile_intents().unwrap();
    assert_eq!(rec.finalized, 1);
    assert_eq!(rec.conflicts, 1);
    assert_eq!(rec.residuals_removed, 1);
    assert_eq!(
        fs::read(
            root_path
                .join("downloads")
                .join("photos")
                .join("recovered.jpg")
        )
        .unwrap(),
        reconstructed
    );
    assert_eq!(fs::read(&unowned_path).unwrap(), reconstructed);
    let unowned_count = catalog
        .count_local_copies_matching("%external_copy.jpg%")
        .unwrap();
    assert_eq!(unowned_count, 0);

    // 9. Shutdown server, reopen fresh `SqliteCatalog`, and prove personal block persists across cold restart.
    let _ = shut_tx.send(());
    server_task.await.unwrap();
    drop(catalog);
    let reopened_catalog =
        std::sync::Arc::new(SqliteCatalog::open(&root_path.join("catalog")).unwrap());
    let nonce2 = random_256bit_hex();
    let restart_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let restart_addr = restart_listener.local_addr().unwrap();
    let restart_host = format!("127.0.0.1:{}", restart_addr.port());
    let restart_origin = format!("http://127.0.0.1:{}", restart_addr.port());
    let restart_media = MediaRegistry::new();
    restart_media.insert_bytes(file2, vec![0xAB; 1024]);
    let restart_state = AppState::new(
        reopened_catalog,
        AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: restart_host.clone(),
            expected_origin: restart_origin.clone(),
            bootstrap_nonce: nonce2.clone(),
        }),
        EventBus::new(4),
        restart_media,
    )
    .unwrap();
    let restart_app = build_router(restart_state);
    tokio::spawn(async move {
        axum::serve(restart_listener, restart_app).await.unwrap();
    });
    let boot2 = send_raw_http(
        restart_addr,
        "POST",
        "/api/v1/auth/bootstrap",
        &[("Host", &restart_host), ("Origin", &restart_origin)],
        Some(json!({ "nonce": nonce2 }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(boot2.status, 200);
    let cookie2 = extract_session_cookie_pair(&boot2, "bindiggity_session");
    let still_blocked = send_raw_http(
        restart_addr,
        "GET",
        "/api/v1/media/102",
        &[("Host", &restart_host), ("Cookie", &cookie2)],
        None,
    )
    .await;
    assert_eq!(still_blocked.status, 403);
    assert_eq!(
        still_blocked.header("x-content-type-options"),
        Some("nosniff")
    );
    assert_eq!(
        still_blocked.header("content-security-policy"),
        Some("default-src 'none'; sandbox")
    );
}

#[tokio::test]
async fn docker_remote_auth_fails_closed_without_dedicated_hostname_and_issues_host_cookie_when_configured()
 {
    let tmp = TempDir::new("docker_auth");
    let catalog = std::sync::Arc::new(SqliteCatalog::open(&tmp.0.join("catalog")).unwrap());
    let pw_hash = argon2_hash("s3cr3t-bindiggity-pw");

    // 1. Missing dedicated_hostname fails closed with 403 and zero Set-Cookie.
    let no_host_state = AppState::new(
        catalog.clone(),
        AuthManager::new(DeploymentMode::DockerRemote {
            dedicated_hostname: None,
            hostname_is_dedicated: true,
            expected_port: None,
            admin_password_hash: pw_hash.clone(),
        }),
        EventBus::new(8),
        MediaRegistry::new(),
    )
    .unwrap();
    let no_host_addr = spawn_server(no_host_state).await;
    let r1 = send_raw_http(
        no_host_addr,
        "POST",
        "/api/v1/auth/login",
        &[
            ("Host", "bindiggity.home.arpa"),
            ("Origin", "https://bindiggity.home.arpa"),
        ],
        Some(
            json!({ "password": "s3cr3t-bindiggity-pw" })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(r1.status, 403);
    assert!(!r1.has_header("set-cookie"));

    // 2. Shared/non-dedicated hostname (`hostname_is_dedicated = false`) fails closed with 403 and zero Set-Cookie.
    let shared_state = AppState::new(
        catalog.clone(),
        AuthManager::new(DeploymentMode::DockerRemote {
            dedicated_hostname: Some("bindiggity.home.arpa".into()),
            hostname_is_dedicated: false,
            expected_port: None,
            admin_password_hash: pw_hash.clone(),
        }),
        EventBus::new(8),
        MediaRegistry::new(),
    )
    .unwrap();
    let shared_addr = spawn_server(shared_state).await;
    let r2 = send_raw_http(
        shared_addr,
        "POST",
        "/api/v1/auth/login",
        &[
            ("Host", "bindiggity.home.arpa"),
            ("Origin", "https://bindiggity.home.arpa"),
        ],
        Some(
            json!({ "password": "s3cr3t-bindiggity-pw" })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(r2.status, 403);
    assert!(!r2.has_header("set-cookie"));

    // 3. Dedicated hostname issues `__Host-bindiggity_session; Secure; HttpOnly; SameSite=Strict; Path=/`.
    let ok_state = AppState::new(
        catalog,
        AuthManager::new(DeploymentMode::DockerRemote {
            dedicated_hostname: Some("bindiggity.home.arpa".into()),
            hostname_is_dedicated: true,
            expected_port: None,
            admin_password_hash: pw_hash,
        }),
        EventBus::new(8),
        MediaRegistry::new(),
    )
    .unwrap();
    let ok_addr = spawn_server(ok_state).await;

    let wrong_pw = send_raw_http(
        ok_addr,
        "POST",
        "/api/v1/auth/login",
        &[
            ("Host", "bindiggity.home.arpa"),
            ("Origin", "https://bindiggity.home.arpa"),
        ],
        Some(json!({ "password": "wrong" }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(wrong_pw.status, 401);
    assert!(!wrong_pw.has_header("set-cookie"));

    let ok_login = send_raw_http(
        ok_addr,
        "POST",
        "/api/v1/auth/login",
        &[
            ("Host", "bindiggity.home.arpa"),
            ("Origin", "https://bindiggity.home.arpa"),
        ],
        Some(
            json!({ "password": "s3cr3t-bindiggity-pw" })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(ok_login.status, 200);
    let sc = ok_login.header("set-cookie").unwrap();
    assert!(sc.starts_with("__Host-bindiggity_session="));
    assert!(sc.contains("Secure"));
    assert!(sc.contains("HttpOnly"));
    assert!(sc.contains("SameSite=Strict"));
    assert!(sc.contains("Path=/"));
    let cookie = extract_session_cookie_pair(&ok_login, "__Host-bindiggity_session");

    // Foreign Origin on authenticated GET is rejected; absent Origin on authenticated GET succeeds.
    let bad_origin = send_raw_http(
        ok_addr,
        "GET",
        "/api/v1/health",
        &[
            ("Host", "bindiggity.home.arpa"),
            ("Origin", "https://evil.example"),
            ("Cookie", &cookie),
        ],
        None,
    )
    .await;
    assert_eq!(bad_origin.status, 403);

    let ok_health = send_raw_http(
        ok_addr,
        "GET",
        "/api/v1/health",
        &[("Host", "bindiggity.home.arpa"), ("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(ok_health.status, 200);
}
