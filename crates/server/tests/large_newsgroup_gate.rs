//! Browsing over HTTP by position: pages, their counts, and files named by a selection.
#[allow(dead_code)]
#[path = "support/phase6_http.rs"]
mod http;
#[allow(dead_code)]
#[path = "support/signed_in.rs"]
mod signed_in;

use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread")]
async fn pages_counts_and_named_files_agree_and_require_a_session() {
    let fx = signed_in::fixture().await;
    let ast = json!({
        "semantic_version": 1, "content_type": "photos", "projection": "files",
        "scope": {"scope": "group", "value": "1"}, "set_gate": null, "member_selector": null,
        "hierarchy_keys": [], "sort_keys": [{"field": "post_date_utc", "direction": "desc", "null_ordering": "unknown_last"}],
        "include_singletons_in_sets": true, "hide_known_incomplete": false,
        "evaluated_at_utc_secs": 0, "timezone_offset_secs": 0, "page_size": 2
    });
    let mut seen: Vec<Value> = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let body = json!({"ast": ast, "search_phrase": null, "branch": null, "cursor": cursor});
        let page = fx.client.post("/api/v1/query", body).await;
        assert_eq!(page.status, 200, "{}", String::from_utf8_lossy(&page.body));
        let page = page.json();
        seen.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["file_id"].clone()),
        );
        cursor = page["next_cursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    assert_eq!(seen.len(), 3);

    let query = json!({"ast": ast, "search_phrase": null, "branch": null});
    let summary = fx.client.post("/api/v1/query/summary", query.clone()).await;
    assert_eq!(summary.status, 200);
    let summary = summary.json();
    assert_eq!(summary["total_distinct"].as_u64(), Some(3), "{summary}");
    assert_eq!(summary["total_is_exact"], true);

    let mut named = seen.clone();
    named.push(json!("999"));
    let matches = json!({"query": query, "file_ids": named});
    let found = fx
        .client
        .post("/api/v1/query/matches", matches.clone())
        .await;
    assert_eq!(found.status, 200);
    assert_eq!(found.json()["file_ids"].as_array().unwrap().len(), 3);
    let many: Vec<_> = (1..=1001).map(|id| id.to_string()).collect();
    let refused = json!({"query": query, "file_ids": many});
    let refused = fx.client.post("/api/v1/query/matches", refused).await;
    assert_eq!(refused.status, 400);

    let host = fx.client.addr.to_string();
    for (path, body) in [
        ("/api/v1/query/summary", &query),
        ("/api/v1/query/matches", &matches),
    ] {
        let headers = [("Host", host.as_str())];
        let body = body.to_string();
        let denied = http::send_http(
            fx.client.addr,
            "POST",
            path,
            &headers,
            Some(body.as_bytes()),
        )
        .await;
        assert!([401, 403].contains(&denied.status), "{path}");
    }
}
