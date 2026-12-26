//! Phase 3 Browsing, Grouping, Corrections, Background Job Runner, and Pagination Gate.

use bindiggity_contracts::{
    AttributeKey, CURRENT_SEMANTIC_VERSION, ContentType, EpochId, FileId, MemberExpr, NullOrdering,
    Projection, QueryAst, QueryScope, SetGateExpr, SortDirection, SortKey,
};
use bindiggity_engine::catalog::{IngestRecord, SqliteCatalog};
use bindiggity_engine::storage::PrivateRootManager;
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, build_router, random_256bit_hex,
};
use serde_json::{Value, json};
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "bindiggity_phase3_gate_{label}_{}_{}",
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

fn base_ast(projection: Projection, page_size: u32) -> QueryAst {
    QueryAst {
        semantic_version: CURRENT_SEMANTIC_VERSION,
        content_type: ContentType::Photos,
        projection,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![
            AttributeKey::Sender,
            AttributeKey::Extension,
            AttributeKey::Completeness,
        ],
        sort_keys: vec![SortKey {
            field: AttributeKey::PostDateUtc,
            direction: SortDirection::Asc,
            null_ordering: NullOrdering::UnknownLast,
        }],
        include_singletons_in_sets: true,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_797_163_200,
        timezone_offset_secs: 0,
        page_size,
    }
}

#[tokio::test]
async fn phase3_pagination_hierarchy_grouping_corrections_hide_and_job_runner_gate() {
    let tmp = TempDir::new("phase3");
    let root_path = tmp.0.join("UsenetData");
    let _root = PrivateRootManager::open(&root_path).unwrap();
    let catalog = Arc::new(SqliteCatalog::open(&root_path.join("catalog")).unwrap());
    let (_, _, epoch_id) = catalog
        .ensure_provider_group_epoch("p1", "news.example", 563, "alt.binaries.photos")
        .unwrap();

    // Seed 5 photo files: 3 Alpine (two alice@example, one bob@example) + 2 Aurora (alice@example).
    let specs = [
        (1i64, "alpine_02.jpg", "Alpine [2/3]", "alice@example.test"),
        (2i64, "alpine_01.jpg", "Alpine [1/3]", "alice@example.test"),
        (3i64, "alpine_03.jpg", "Alpine [3/3]", "bob@example.test"),
        (4i64, "aurora_01.jpg", "Aurora [1/2]", "alice@example.test"),
        (5i64, "aurora_02.jpg", "Aurora [2/2]", "alice@example.test"),
    ];
    let records: Vec<IngestRecord> = specs
        .iter()
        .enumerate()
        .map(|(idx, (fid, fname, subj, sender))| IngestRecord {
            message_id: Some(format!("<p3-{fid}@example.test>")),
            subject: (*subj).into(),
            sender: Some((*sender).into()),
            post_date_utc: Some(1_797_163_200 + idx as i64),
            declared_bytes: Some(2048),
            epoch_id: EpochId(epoch_id.get()),
            article_number: (idx + 1) as i64,
            observed_at_utc: 1_797_163_200,
            file_id: FileId(*fid),
            filename: Some((*fname).into()),
            content_type: ContentType::Photos,
            known_bytes: Some(2048),
            part_number: 1,
            range_start: 0,
            range_end: 2048,
        })
        .collect();
    catalog.ingest_batch(&records).unwrap();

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
    let events = EventBus::new(64);
    let media = MediaRegistry::new();
    let state = AppState::new(catalog.clone(), auth, events.clone(), media).unwrap();
    let runner_handle = state.start_job_runner();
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
    let post_headers = [
        ("Host", host.as_str()),
        ("Origin", origin.as_str()),
        ("Cookie", cookie.as_str()),
        ("X-CSRF-Token", csrf.as_str()),
    ];
    let get_headers = [("Host", host.as_str()), ("Cookie", cookie.as_str())];

    // 1. True keyset/offset cursor pagination across 5 files (page_size = 2).
    let bad_cursor = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Files, 2), "cursor": "not-a-number" })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(bad_cursor.status, 400);

    let p1 = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Files, 2) })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(p1.status, 200);
    let p1_json = p1.json();
    assert_eq!(p1_json["total_distinct"], 5);
    let c1 = p1_json["next_cursor"].as_str().unwrap().to_string();
    assert!(c1.ends_with(":2"));
    assert_eq!(p1_json["items"].as_array().unwrap().len(), 2);
    // Hierarchy sender buckets reflect 4 alice + 1 bob, and completeness maps 'unknown' -> null (5).
    let sender_buckets = p1_json["hierarchy"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["key"] == "sender")
        .unwrap()["buckets"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(sender_buckets[0]["value"], "alice@example.test");
    assert_eq!(sender_buckets[0]["count"], 4);
    assert_eq!(sender_buckets[1]["value"], "bob@example.test");
    assert_eq!(sender_buckets[1]["count"], 1);
    let comp_buckets = p1_json["hierarchy"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["key"] == "completeness")
        .unwrap()["buckets"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(comp_buckets.len(), 1);
    assert!(comp_buckets[0]["value"].is_null());
    assert_eq!(comp_buckets[0]["count"], 5);

    // Clicking the null completeness bucket (`is_unknown`) returns the exact matching 5 files.
    let unknown_branch_resp = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({
                "ast": base_ast(Projection::Files, 10),
                "branch": { "node": "leaf", "value": { "op": "is_unknown", "field": "completeness" } }
            })
            .to_string()
            .as_bytes(),
        ),
    )
    .await;
    assert_eq!(unknown_branch_resp.status, 200);
    assert_eq!(unknown_branch_resp.json()["total_distinct"], 5);

    // Stale revision cursor returns 409 Conflict.
    let stale_cursor_resp = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Files, 2), "cursor": "9999:1:2" })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(stale_cursor_resp.status, 409);

    let p2 = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Files, 2), "cursor": c1 })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(p2.status, 200);
    let p2_json = p2.json();
    let c2 = p2_json["next_cursor"].as_str().unwrap().to_string();
    assert!(c2.ends_with(":4"));
    assert_eq!(p2_json["items"].as_array().unwrap().len(), 2);

    let p3 = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Files, 2), "cursor": c2 })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(p3.status, 200);
    let p3_json = p3.json();
    assert!(p3_json["next_cursor"].is_null());
    assert_eq!(p3_json["items"].as_array().unwrap().len(), 1);

    let mut seen_ids = Vec::new();
    for page in [&p1_json, &p2_json, &p3_json] {
        for item in page["items"].as_array().unwrap() {
            seen_ids.push(item["file_id"].as_str().unwrap().to_string());
        }
    }
    assert_eq!(seen_ids, vec!["1", "2", "3", "4", "5"]);

    // 2. Grouping refresh + set inspection + reorder + reject persistence + split + merge.
    let grp_resp = send_http(
        addr,
        "POST",
        "/api/v1/grouping/refresh",
        &post_headers,
        Some(
            json!({ "content_type": "photos", "block_cap": 500 })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(grp_resp.status, 200);
    assert_eq!(grp_resp.json()["sets_created"], 2);

    // Query sets with branch refinement on sender='bob@example.test' and AllMembersNonEmpty(extension=='jpg').
    // Even with branch restricting displayed witness to Bob, Alpine remains qualified on full E!
    let mut set_ast = base_ast(Projection::Sets, 10);
    set_ast.set_gate = Some(SetGateExpr::AllMembersNonEmpty(MemberExpr::Leaf(
        bindiggity_contracts::FieldPredicate::Eq {
            field: AttributeKey::Extension,
            value: "jpg".into(),
        },
    )));
    let branch_bob = MemberExpr::Leaf(bindiggity_contracts::FieldPredicate::Eq {
        field: AttributeKey::Sender,
        value: "bob@example.test".into(),
    });
    let sets_resp = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": set_ast, "branch": branch_bob })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(sets_resp.status, 200);
    let sets_items = sets_resp.json()["items"].as_array().unwrap().clone();
    assert_eq!(sets_items.len(), 1);
    let alpine_set_id = sets_items[0]["set_id"].as_str().unwrap().to_string();
    assert_eq!(sets_items[0]["eligible_count"], 3);
    assert_eq!(sets_items[0]["matching_count"], 1);

    // Inspect ordered members of Alpine set ([2, 1, 3]).
    let members_resp = send_http(
        addr,
        "GET",
        &format!("/api/v1/sets/{alpine_set_id}/members?content_type=photos"),
        &get_headers,
        None,
    )
    .await;
    assert_eq!(members_resp.status, 200);
    let members_json = members_resp.json();
    let member_ids: Vec<&str> = members_json["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["file_id"].as_str().unwrap())
        .collect();
    assert_eq!(member_ids, vec!["2", "1", "3"]);

    // Reject file "3" and verify refresh_grouping never brings it back.
    let rej_resp = send_http(
        addr,
        "POST",
        &format!("/api/v1/sets/{alpine_set_id}/reject-member"),
        &post_headers,
        Some(json!({ "file_id": "3" }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(rej_resp.status, 200);

    let re_grp = send_http(
        addr,
        "POST",
        "/api/v1/grouping/refresh",
        &post_headers,
        Some(json!({ "content_type": "photos" }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(re_grp.status, 200);

    // Reorder [1, 2] on Alpine.
    let reorder_resp = send_http(
        addr,
        "POST",
        &format!("/api/v1/sets/{alpine_set_id}/reorder"),
        &post_headers,
        Some(json!({ "file_ids": ["1", "2"] }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(reorder_resp.status, 200);
    let members_after = send_http(
        addr,
        "GET",
        &format!("/api/v1/sets/{alpine_set_id}/members?content_type=photos"),
        &get_headers,
        None,
    )
    .await;
    let members_after_json = members_after.json();
    let reordered_ids: Vec<&str> = members_after_json["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["file_id"].as_str().unwrap())
        .collect();
    assert_eq!(reordered_ids, vec!["1", "2"]);

    // Split "2" into a new set and merge it into Aurora.
    let split_resp = send_http(
        addr,
        "POST",
        &format!("/api/v1/sets/{alpine_set_id}/split"),
        &post_headers,
        Some(
            json!({ "file_ids": ["2"], "title": "Split Alpine Two" })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(split_resp.status, 201);
    let split_set_id = split_resp.json()["set_id"].as_str().unwrap().to_string();

    let all_sets = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Sets, 10) })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    let aurora_set_id = all_sets.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["title"].as_str() == Some("aurora"))
        .unwrap()["set_id"]
        .as_str()
        .unwrap()
        .to_string();

    let merge_resp = send_http(
        addr,
        "POST",
        "/api/v1/sets/merge",
        &post_headers,
        Some(
            json!({
                "target_set_id": aurora_set_id,
                "source_set_ids": [split_set_id],
                "title": "Aurora Combined"
            })
            .to_string()
            .as_bytes(),
        ),
    )
    .await;
    assert_eq!(merge_resp.status, 200);

    // Monotonic set_id check: splitting again after deleting `split_set_id` MUST allocate > `split_set_id`.
    let split_num: i64 = split_set_id.parse().unwrap();
    let resplit = send_http(
        addr,
        "POST",
        "/api/v1/sets/{aurora_set_id}/split"
            .replace("{aurora_set_id}", &aurora_set_id)
            .as_str(),
        &post_headers,
        Some(
            json!({ "file_ids": ["2"], "title": "Monotonic Check" })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(resplit.status, 201);
    let new_split_num: i64 = resplit.json()["set_id"].as_str().unwrap().parse().unwrap();
    assert!(
        new_split_num > split_num,
        "set_id reused after merge delete: {new_split_num} <= {split_num}"
    );
    // Merge it right back so Aurora has [4, 5, 2] again, and verify double-option null clears title.
    let remerge = send_http(
        addr,
        "POST",
        "/api/v1/sets/merge",
        &post_headers,
        Some(
            json!({
                "target_set_id": aurora_set_id,
                "source_set_ids": [new_split_num.to_string()]
            })
            .to_string()
            .as_bytes(),
        ),
    )
    .await;
    assert_eq!(remerge.status, 200);
    let clear_title = send_http(
        addr,
        "POST",
        &format!("/api/v1/sets/{aurora_set_id}/lock"),
        &post_headers,
        Some(json!({ "title": null }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(clear_title.status, 200);

    // 3. Reversible hide + GET /api/v1/files/hidden + eligible reorder while member is hidden + unhide.
    let hide_resp = send_http(
        addr,
        "POST",
        "/api/v1/files/5/hide",
        &post_headers,
        Some(b"{}"),
    )
    .await;
    assert_eq!(hide_resp.status, 200);
    let hidden_list = send_http(addr, "GET", "/api/v1/files/hidden", &get_headers, None).await;
    assert_eq!(hidden_list.status, 200);
    assert_eq!(hidden_list.json()["files"].as_array().unwrap().len(), 1);
    assert_eq!(hidden_list.json()["files"][0]["file_id"], "5");

    // Reorder Aurora's remaining eligible members ([2, 4]) even though file 5 is hidden!
    let hidden_reorder = send_http(
        addr,
        "POST",
        &format!("/api/v1/sets/{aurora_set_id}/reorder"),
        &post_headers,
        Some(json!({ "file_ids": ["2", "4"] }).to_string().as_bytes()),
    )
    .await;
    assert_eq!(hidden_reorder.status, 200);
    let aurora_members = send_http(
        addr,
        "GET",
        &format!("/api/v1/sets/{aurora_set_id}/members?content_type=photos"),
        &get_headers,
        None,
    )
    .await;
    let aurora_json = aurora_members.json();
    let aurora_ids: Vec<&str> = aurora_json["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["file_id"].as_str().unwrap())
        .collect();
    assert_eq!(aurora_ids, vec!["2", "4"]);

    let after_hide = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Files, 10) })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(after_hide.json()["total_distinct"], 4);

    let unhide_resp = send_http(
        addr,
        "POST",
        "/api/v1/files/5/unhide",
        &post_headers,
        Some(b"{}"),
    )
    .await;
    assert_eq!(unhide_resp.status, 200);
    let after_unhide = send_http(
        addr,
        "POST",
        "/api/v1/query",
        &post_headers,
        Some(
            json!({ "ast": base_ast(Projection::Files, 10) })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(after_unhide.json()["total_distinct"], 5);

    // Jobs enqueue rejects unsupported kind & unbounded max_attempts with 400.
    let bad_kind = send_http(
        addr,
        "POST",
        "/api/v1/jobs",
        &post_headers,
        Some(
            json!({ "kind": "header_crawl", "payload": {} })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(bad_kind.status, 400);
    let bad_attempts = send_http(
        addr,
        "POST",
        "/api/v1/jobs",
        &post_headers,
        Some(
            json!({ "kind": "grouping_refresh", "max_attempts": 99 })
                .to_string()
                .as_bytes(),
        ),
    )
    .await;
    assert_eq!(bad_attempts.status, 400);

    // 4. Open SSE stream and enqueue background `grouping_refresh` job; verify runner completes & emits SSE.
    let mut sse_stream = TcpStream::connect(addr).await.unwrap();
    let sse_req = format!(
        "GET /api/v1/events HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
    );
    sse_stream.write_all(sse_req.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(sse_stream);
    let mut line = String::new();
    // Consume SSE HTTP response headers.
    loop {
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }

    let enqueue_resp = send_http(
        addr,
        "POST",
        "/api/v1/jobs",
        &post_headers,
        Some(
            json!({
                "kind": "grouping_refresh",
                "payload": { "content_type": "photos", "block_cap": 500 },
                "dedupe_key": "p3:grouping:photos"
            })
            .to_string()
            .as_bytes(),
        ),
    )
    .await;
    assert_eq!(enqueue_resp.status, 201);
    let enqueued_job_id = enqueue_resp.json()["job_id"].as_str().unwrap().to_string();

    // Poll job completion briefly and verify SSE received job_updated succeeded event.
    let mut final_state = String::new();
    for _ in 0..40 {
        let j = send_http(
            addr,
            "GET",
            &format!("/api/v1/jobs/{enqueued_job_id}"),
            &get_headers,
            None,
        )
        .await;
        final_state = j.json()["state"].as_str().unwrap().to_string();
        if final_state == "succeeded" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(final_state, "succeeded");

    let mut saw_succeeded_sse = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        line.clear();
        match tokio::time::timeout(
            std::time::Duration::from_millis(200),
            reader.read_line(&mut line),
        )
        .await
        {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Ok(_)) => {
                if line.contains("\"succeeded\"") && line.contains(&enqueued_job_id) {
                    saw_succeeded_sse = true;
                    break;
                }
            }
            Ok(Err(_)) => break,
        }
    }
    assert!(
        saw_succeeded_sse,
        "expected job_updated succeeded SSE event"
    );

    runner_handle.abort();
}

#[tokio::test]
async fn grouped_lists_counts_and_hand_made_sets_over_http() {
    let tmp = TempDir::new("grouped");
    let root_path = tmp.0.join("UsenetData");
    let _root = PrivateRootManager::open(&root_path).unwrap();
    let catalog = Arc::new(SqliteCatalog::open(&root_path.join("catalog")).unwrap());
    let (_, _, epoch_id) = catalog
        .ensure_provider_group_epoch("p1", "news.example", 563, "alt.binaries.photos")
        .unwrap();
    let names = ["garden", "garden", "trains", "garden", "trains"];
    let records: Vec<IngestRecord> = (1i64..)
        .zip(names)
        .map(|(id, title)| IngestRecord {
            message_id: Some(format!("<g-{id}@example.test>")),
            subject: format!("{title} party - \"{id}.jpg\" yEnc (1/1)"),
            sender: Some(
                if id < 4 {
                    "alice@example.test"
                } else {
                    "bob@example.test"
                }
                .into(),
            ),
            post_date_utc: Some(1_797_163_200 + id),
            declared_bytes: Some(2048),
            epoch_id,
            article_number: id,
            observed_at_utc: 1_797_163_200,
            file_id: FileId(id),
            filename: Some(format!("{id}.jpg")),
            content_type: ContentType::Photos,
            known_bytes: Some(2048),
            part_number: 1,
            range_start: 0,
            range_end: 2048,
        })
        .collect();
    catalog.ingest_batch(&records).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let host = format!("127.0.0.1:{}", addr.port());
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
    let app = build_router(state);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let visitor = [("Host", host.as_str()), ("Origin", origin.as_str())];
    let nonce = json!({ "nonce": nonce }).to_string();
    let boot = send_http(
        addr,
        "POST",
        "/api/v1/auth/bootstrap",
        &visitor,
        Some(nonce.as_bytes()),
    )
    .await;
    let cookie = boot
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let boot_json = boot.json();
    let user = [
        visitor[0],
        visitor[1],
        ("Cookie", cookie),
        ("X-CSRF-Token", boot_json["csrf_token"].as_str().unwrap()),
    ];
    let without_token = [visitor[0], visitor[1], ("Cookie", cookie)];

    let ast = QueryAst {
        hierarchy_keys: vec![],
        ..base_ast(Projection::Files, 10)
    };
    let levels = json!([
        { "key": "sender", "sort_by": "count", "direction": "desc" },
        { "key": "subject_pattern", "sort_by": "count", "direction": "desc" }
    ]);
    let grouped = json!({
        "query": { "ast": ast }, "levels": levels,
        "evaluated_at_utc_secs": 1_797_163_300, "timezone_offset_secs": 0
    });
    let mut group = grouped.clone();
    group["group"] = json!(["=alice@example.test", "=garden party"]);
    let subjects = json!({
        "scope": ast.scope, "content_type": "photos", "hide_known_incomplete": false,
        "evaluated_at_utc_secs": 0, "timezone_offset_secs": 0,
        "dimensions": ["subject_pattern"], "limit": 1, "containing": "PARTY"
    });
    let requests = [
        ("POST", "/api/v1/query/grouped", Some(grouped)),
        ("POST", "/api/v1/query/grouped/files", Some(group)),
        ("POST", "/api/v1/query/facets", Some(subjects)),
        (
            "POST",
            "/api/v1/sets",
            Some(json!({ "file_ids": ["5", "1"], "title": "Mine" })),
        ),
        ("GET", "/api/v1/files/5/sets", None),
    ];
    let mut answers = Vec::new();
    for (method, path, body) in &requests {
        let body = body.as_ref().map(Value::to_string);
        let body = body.as_deref().map(str::as_bytes);
        assert_eq!(
            send_http(addr, method, path, &visitor, body).await.status,
            401,
            "{path}"
        );
        if *method == "POST" {
            let refused = send_http(addr, method, path, &without_token, body).await;
            assert_eq!(refused.status, 403, "{path}");
        }
        let answer = send_http(addr, method, path, &user, body).await;
        assert!(answer.status < 300, "{path} {}", answer.json());
        answers.push(answer.json());
    }
    let [page, files, counts, made, sets] = &answers[..] else {
        unreachable!()
    };
    assert_eq!(page["total_distinct"], 5);
    assert_eq!(page["total_groups"], 2);
    let headings: Vec<_> = (page["headings"].as_array().unwrap().iter())
        .map(|h| {
            (
                h["label"].as_str().unwrap(),
                h["file_count"].as_u64().unwrap(),
                h["at"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        headings,
        [
            ("alice@example.test", 3, 0),
            ("garden party", 2, 0),
            ("Only one file each", 1, 2),
            ("bob@example.test", 2, 3),
        ]
    );
    assert_eq!(files["file_ids"], json!(["1", "2"]));
    assert_eq!(page["items"][0]["subject_pattern"], "garden party");
    assert_eq!(page["items"][0]["subject_title"], "garden party");
    assert_eq!(counts["facets"][0]["total_values"], 2);
    assert_eq!(counts["facets"][0]["buckets"].as_array().unwrap().len(), 1);
    assert_eq!(counts["facets"][0]["buckets"][0]["file_count"], 3);
    let set = made["set_id"].as_str().unwrap();
    assert_eq!(sets["sets"][0]["set_id"], set);
    assert_eq!(sets["sets"][0]["position"], 2);
    assert_eq!(sets["sets"][0]["hand_made"], true);

    let add = json!({ "file_ids": ["2", "1"] }).to_string();
    let add = Some(add.as_bytes());
    let path = format!("/api/v1/sets/{set}/add-members");
    assert_eq!(
        send_http(addr, "POST", &path, &visitor, add).await.status,
        401
    );
    assert_eq!(
        send_http(addr, "POST", &path, &user, add).await.json()["added"],
        1
    );
    let part = format!("/api/v1/sets/{set}/members?offset=1&limit=1");
    let part = send_http(addr, "GET", &part, &user, None).await.json();
    assert_eq!(part["members"].as_array().unwrap().len(), 1);
    assert_eq!(part["members"][0]["file_id"], "2");
    let end = format!("/api/v1/sets/{set}/dissolve");
    assert_eq!(
        send_http(addr, "POST", &end, &visitor, Some(b"{}"))
            .await
            .status,
        401
    );
    assert_eq!(
        send_http(addr, "POST", &end, &user, Some(b"{}"))
            .await
            .status,
        200
    );
    let after = send_http(addr, "GET", "/api/v1/files/5/sets", &user, None).await;
    assert_eq!(after.json()["sets"], json!([]));
}
