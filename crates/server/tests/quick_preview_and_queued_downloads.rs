//! Integration tests for quick preview, queued FromQuery downloads, and building manifests.
#[path = "support/linked_news.rs"]
mod linked_news;

use bindiggity_engine::catalog::CatalogReadRepository;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn photo_ast(page_size: u32) -> Value {
    json!({
        "semantic_version": 1,
        "content_type": "photos",
        "projection": "files",
        "scope": { "scope": "followed_groups" },
        "set_gate": null,
        "member_selector": null,
        "hierarchy_keys": [],
        "sort_keys": [{ "field": "post_date_utc", "direction": "desc", "null_ordering": "unknown_last" }],
        "include_singletons_in_sets": true,
        "hide_known_incomplete": false,
        "evaluated_at_utc_secs": 0,
        "timezone_offset_secs": 0,
        "page_size": page_size
    })
}

async fn wait_work_done(f: &linked_news::Fixture, work_id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let resp = f.client.get(&format!("/api/v1/work/{work_id}")).await;
        assert_eq!(resp.status, 200);
        let work = resp.json()["work"].clone();
        if matches!(work["state"].as_str(), Some("done" | "failed" | "stopped")) {
            return work;
        }
        assert!(Instant::now() < deadline, "work {work_id} did not finish");
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn quick_preview_enforces_auth_headers_and_returns_bounded_sample() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let f = linked_news::Fixture::start("quick_preview", &[10]).await;
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, Duration::from_secs(20)).await;
    let body = json!({
        "ast": photo_ast(20),
        "search_phrase": null,
        "branch": null,
        "group": [],
        "limit": 4
    });
    let host = f.client.addr.to_string();
    let origin = format!("http://{host}");
    let raw_body = body.to_string();
    let mut stream = tokio::net::TcpStream::connect(f.client.addr).await.unwrap();
    let req = format!(
        "POST /api/v1/query/quick-preview HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{raw_body}",
        raw_body.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.unwrap();
    let head = String::from_utf8_lossy(&resp);
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "expected 401 unauthorized, got: {}",
        head.lines().next().unwrap_or("")
    );

    let ok = f.client.post("/api/v1/query/quick-preview", body).await;
    assert_eq!(ok.status, 200, "{}", String::from_utf8_lossy(&ok.body));
    assert_eq!(ok.header("cache-control"), Some("private, no-store"));
    let data = ok.json();
    let files = data["files"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    assert_eq!(data["has_more"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn from_query_download_queues_and_enqueues_automatically() {
    let f = linked_news::Fixture::start("from_query", &[6]).await;
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, Duration::from_secs(20)).await;

    let payload = json!({
        "query": {
            "ast": photo_ast(50),
            "search_phrase": null,
            "branch": null
        },
        "options": {
            "levels": [],
            "within": [],
            "evaluated_at_utc_secs": 0,
            "timezone_offset_secs": 0
        },
        "group": [],
        "thread": {
            "scope": { "scope": "followed_groups" },
            "evaluated_at_utc_secs": 0,
            "timezone_offset_secs": 0,
            "levels": ["sender", "extension"],
            "starts": [{ "files": [], "at": 0, "label": "QuickGroup" }]
        },
        "label": "QuickGroup"
    });
    let resp = f.client.post("/api/v1/downloads", payload).await;
    assert!(
        matches!(resp.status, 201 | 202),
        "status={} body={}",
        resp.status,
        String::from_utf8_lossy(&resp.body)
    );
    let body = resp.json();
    let result = if resp.status == 202 {
        let work_id = body["work"]["id"].as_str().unwrap();
        let finished = wait_work_done(&f, work_id).await;
        assert_eq!(finished["state"], "done", "{finished}");
        finished["result"].clone()
    } else {
        body
    };
    assert_eq!(result["total_files"], 6, "{result}");
    let jobs = result["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 6, "{result}");
}

#[tokio::test(flavor = "multi_thread")]
async fn manifest_download_waits_for_building_manifest_instead_of_409() {
    let f = linked_news::Fixture::start("building_manifest", &[3]).await;
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, Duration::from_secs(20)).await;
    let ids: Vec<i64> = f
        .state
        .catalog
        .browse_files(
            bindiggity_engine::catalog::FileBrowseRequest {
                ast: &serde_json::from_value(photo_ast(10)).unwrap(),
                search_phrase: None,
                max_crosspost_groups: None,
                branch: None,
                cursor: None,
            },
            bindiggity_engine::catalog::AggregateWait::default(),
        )
        .unwrap()
        .items
        .into_iter()
        .map(|r| r.file_id.get())
        .collect();
    assert_eq!(ids.len(), 3);

    let meta = f.state.catalog.current_publication_meta().unwrap();
    let manifest_id = f
        .state
        .catalog
        .begin_staging_manifest(
            "download_matching",
            meta.catalog_revision,
            meta.policy_generation,
        )
        .unwrap();
    assert_eq!(
        f.state
            .catalog
            .append_manifest_batch(manifest_id, &ids)
            .unwrap(),
        3
    );

    let catalog = f.state.catalog.clone();
    let finalizer = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        catalog
            .finalize_staging_manifest(manifest_id, "digest-test", 3, None, None)
            .unwrap();
    });

    let resp = f
        .client
        .post(
            "/api/v1/downloads",
            json!({ "manifest_id": manifest_id.to_string() }),
        )
        .await;
    finalizer.await.unwrap();
    assert!(
        matches!(resp.status, 201 | 202),
        "expected building manifest to queue instead of 409, got {} {}",
        resp.status,
        String::from_utf8_lossy(&resp.body)
    );
    let body = resp.json();
    let result = if resp.status == 202 {
        let work_id = body["work"]["id"].as_str().unwrap();
        let finished = wait_work_done(&f, work_id).await;
        assert_eq!(finished["state"], "done", "{finished}");
        finished["result"].clone()
    } else {
        body
    };
    assert_eq!(result["total_files"], 3, "{result}");
}
