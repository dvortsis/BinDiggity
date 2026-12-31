//! HTTP boundaries of streamed thumbnails and flat listing jobs.
#[allow(dead_code)]
#[path = "support/phase6_http.rs"]
mod http;
#[allow(dead_code)]
#[path = "support/signed_in.rs"]
mod signed_in;

use serde_json::{Value, json};

const PATH: &str = "/api/v1/media/thumbnails/stream";

#[tokio::test(flavor = "multi_thread")]
async fn stream_auth_limits_headers_and_deduplication() {
    let fx = signed_in::fixture().await;
    let client = &fx.client;
    let item = json!({"file_id":"1","edge":256});
    let batch = json!({"items":[item,item]});
    let host = client.addr.to_string();
    let origin = format!("http://{host}");
    let mut headers = vec![("Host", host.as_str()), ("Origin", origin.as_str())];
    for expected in [401, 403] {
        let answer = http::send_http(
            client.addr,
            "POST",
            PATH,
            &headers,
            Some(batch.to_string().as_bytes()),
        )
        .await;
        assert_eq!(answer.status, expected);
        headers.push(("Cookie", &client.cookie));
    }
    for items in [
        json!([]),
        json!(vec![item; 65]),
        json!([{"file_id":"1","edge":15}]),
        json!([{"file_id":"1","edge":513}]),
    ] {
        assert_eq!(client.post(PATH, json!({"items":items})).await.status, 400);
    }
    fx.state
        .auth
        .block_file(bindiggity_contracts::FileId::new(1).unwrap());
    let answer = client.post(PATH, batch).await;
    assert_eq!(answer.status, 200);
    for (key, value) in [
        ("content-type", "application/octet-stream"),
        ("cache-control", "private, no-store"),
        ("x-content-type-options", "nosniff"),
        ("content-security-policy", "default-src 'none'; sandbox"),
    ] {
        assert_eq!(answer.header(key), Some(value));
    }
    // The fixture exposes the wire bytes including HTTP/1.1 chunk boundaries.
    let mut wire = &answer.body[..];
    let mut data = Vec::new();
    loop {
        let end = wire.windows(2).position(|w| w == b"\r\n").unwrap();
        let len = usize::from_str_radix(std::str::from_utf8(&wire[..end]).unwrap(), 16).unwrap();
        if len == 0 {
            break;
        }
        wire = &wire[end + 2..];
        data.extend_from_slice(&wire[..len]);
        wire = &wire[len + 2..];
    }
    assert_eq!(
        u32::from_be_bytes(data[..4].try_into().unwrap()) as usize,
        data.len() - 4
    );
    let frame: Value = serde_json::from_slice(&data[4..]).unwrap();
    assert_eq!(frame["file_id"], "1");
    assert_eq!(frame["code"], "forbidden");
    assert_eq!(frame["body_len"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn flat_page_and_summary_share_one_job() {
    let fx = signed_in::fixture_after(|catalog, _| {
        for part in bindiggity_engine::catalog::generate_synthetic_corpus(6, 21_000).chunks(7000) {
            catalog.ingest_batch(part).unwrap();
        }
        catalog.show_quick_list_jobs();
    })
    .await;
    let mut query = json!({"opens":true,"ast":{
        "semantic_version":1,"content_type":"photos","projection":"files",
        "scope":{"scope":"followed_groups"},"set_gate":null,"member_selector":null,
        "hierarchy_keys":["sender","extension"],
        "sort_keys":[{"field":"post_date_utc","direction":"desc","null_ordering":"unknown_last"}],
        "include_singletons_in_sets":true,"hide_known_incomplete":false,
        "evaluated_at_utc_secs":0,"timezone_offset_secs":0,"page_size":2
    }});
    let page = fx.client.post("/api/v1/query", query.clone()).await;
    assert_eq!(page.status, 200, "{}", String::from_utf8_lossy(&page.body));
    let page = page.json();
    assert_eq!(page["pending"], true, "{page}");
    assert!(page["job_id"].is_string(), "{page}");
    query["opens"] = json!(false);
    let summary = fx.client.post("/api/v1/query/summary", query).await.json();
    if summary["pending"] == true {
        assert_eq!(summary["job_id"], page["job_id"]);
    } else {
        assert_eq!(summary["total_distinct"], 21000, "{summary}");
    }
    let jobs = fx.client.get("/api/v1/list-jobs").await.json();
    assert_eq!(jobs["jobs"].as_array().unwrap().len(), 1, "{jobs}");
    assert_eq!(jobs["jobs"][0]["id"], page["job_id"]);
    assert_eq!(jobs["jobs"][0]["about"]["view"], "files");
}
