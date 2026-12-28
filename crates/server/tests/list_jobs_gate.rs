//! Long lists as jobs: their state over HTTP, how pages name them, and the setting.
#[allow(dead_code)]
#[path = "support/phase6_http.rs"]
mod http;
#[allow(dead_code)]
#[path = "support/signed_in.rs"]
mod signed_in;

use bindiggity_engine::catalog::generate_synthetic_corpus;
use http::Client;
use serde_json::{Value, json};
use std::time::Duration;

/// More files than a list is made of at once, without a job.
const FILES: usize = 21_000;

async fn fixture() -> signed_in::Fixture {
    let fx = signed_in::fixture_after(|catalog, _| {
        let corpus = generate_synthetic_corpus(6, FILES);
        for part in corpus.chunks(7_000) {
            catalog.ingest_batch(part).unwrap();
        }
        catalog.show_quick_list_jobs();
    });
    fx.await
}

fn thread(opens: Option<bool>, key: &str) -> Value {
    let mut request = json!({
        "scope": {"scope": "followed_groups"}, "content_type": "photos", "member_selector": null,
        "hide_known_incomplete": false, "search_phrase": null, "evaluated_at_utc_secs": 0,
        "timezone_offset_secs": 0, "path": [], "leaf_sort_keys": [], "page_size": 50,
        "levels": [{"key": key, "sort_by": "count", "direction": "desc"}],
    });
    if let Some(opens) = opens {
        request["opens"] = json!(opens);
    }
    request
}

async fn ok(answer: http::HttpResponse) -> Value {
    assert_eq!(
        answer.status,
        200,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    answer.json()
}

/// Asks until the list is complete.
async fn complete(client: &Client, request: Value) -> Value {
    for _ in 0..300 {
        let answer = ok(client
            .post("/api/v1/query/thread-nodes", request.clone())
            .await)
        .await;
        if answer["pending"] != true {
            assert!(answer.get("job_id").is_none(), "{answer}");
            return answer;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the list was not made");
}

async fn jobs(client: &Client) -> Vec<Value> {
    let state = ok(client.get("/api/v1/list-jobs").await).await;
    state["jobs"].as_array().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_list_that_the_user_opens_is_a_job_that_can_be_opened_again() {
    let fx = fixture().await;
    let client = &fx.client;

    // A page that does not say so makes no job.
    complete(client, thread(None, "sender")).await;
    assert_eq!(jobs(client).await, Vec::<Value>::new());

    // The newsgroups are known at once. That their sizes follow is nothing to wait for.
    complete(client, thread(Some(true), "group_name")).await;
    assert_eq!(jobs(client).await, Vec::<Value>::new());

    let opened = thread(Some(true), "extension");
    ok(client
        .post("/api/v1/query/thread-nodes", opened.clone())
        .await)
    .await;
    let answer = complete(client, thread(Some(false), "extension")).await;
    assert_eq!(answer["branches"][0]["file_count"], json!(FILES));
    let found = jobs(client).await;
    assert_eq!(found.len(), 1, "{found:?}");
    let job = &found[0];
    assert_eq!(job["state"], "done");
    assert_eq!(job["done"], json!(FILES));
    assert_eq!(job["total"], json!(FILES));
    assert_eq!(job["about"]["view"], "threaded");
    assert_eq!(job["about"]["content_type"], "photos");
    assert_eq!(job["about"]["filtered"], false);
    assert_eq!(job["about"]["levels"][0]["key"], "extension");

    let path = format!("/api/v1/list-jobs/{}", job["id"].as_str().unwrap());
    let again = ok(client.get(&path).await).await;
    assert_eq!(again["request"]["levels"], opened["levels"]);
    assert_eq!(again["request"]["scope"], opened["scope"]);

    // It has ended, so there is nothing to put first or to cancel.
    for action in ["run-now", "cancel"] {
        let refused = client.post(&format!("{path}/{action}"), json!({})).await;
        assert_eq!(refused.status, 404, "{action}");
    }
    let left = ok(client.request("DELETE", &path, Some(json!({})), None).await).await;
    assert_eq!(left["jobs"], json!([]));
    assert_eq!(client.get(&path).await.status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_inside_an_opened_newsgroup_is_a_job_too() {
    let fx = fixture().await;
    let client = &fx.client;
    let mut request = thread(Some(true), "group_name");
    let level = |key: &str| json!({"key": key, "sort_by": "count", "direction": "desc"});
    request["levels"] = json!([level("group_name"), level("extension"), level("sender")]);
    let first = complete(client, request.clone()).await;
    let group = &first["branches"][0];
    assert_eq!(jobs(client).await, Vec::<Value>::new());

    // The page is left at once, and the newsgroup goes on.
    let newsgroup = json!({"key": group["key"], "value": group["value"], "set_id": null});
    request["path"] = json!([newsgroup]);
    let path = "/api/v1/query/thread-nodes";
    ok(client.post(path, request.clone()).await).await;
    request["opens"] = json!(false);
    let inside = complete(client, request.clone()).await;
    let found = jobs(client).await;
    assert_eq!(found.len(), 1, "{found:?}");
    let job = &found[0];
    assert_eq!(job["state"], "done");
    assert_eq!(job["about"]["path"], json!([newsgroup]));
    assert_eq!(job["total"], group["file_count"], "known beforehand");
    assert_eq!(job["done"], job["total"]);
    assert_eq!(job["preparing"], Value::Null);

    // The catalog does not say beforehand how many files are deeper inside.
    let deeper = &inside["branches"][0];
    let extension = json!({"key": "extension", "value": deeper["value"], "set_id": null});
    request["path"] = json!([newsgroup, extension]);
    request["opens"] = json!(true);
    ok(client.post(path, request.clone()).await).await;
    request["opens"] = json!(false);
    complete(client, request.clone()).await;
    let found = jobs(client).await;
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0]["about"]["path"], json!([newsgroup, extension]));
    assert_eq!(found[0]["total"], Value::Null);
    let id = found[0]["id"].as_str().unwrap();
    let again = ok(client.get(&format!("/api/v1/list-jobs/{id}")).await).await;
    assert_eq!(again["request"]["path"], request["path"]);

    let sender = &complete(client, request.clone()).await["branches"][0];
    request["path"].as_array_mut().unwrap().push(json!({
        "key":"sender", "value":sender["value"], "set_id":null
    }));
    request["opens"] = json!(true);
    let first = ok(client.post(path, request.clone()).await).await;
    if first["pending"] == true && first["files"] == json!([]) {
        assert!(first["job_id"].is_string());
    }
    request["opens"] = json!(false);
    let page = complete(client, request.clone()).await;
    assert!(!page["files"].as_array().unwrap().is_empty());
    let found = jobs(client).await;
    assert_eq!(found[0]["about"]["path"], request["path"]);
    assert_eq!(found[0]["about"]["sort"], request["leaf_sort_keys"]);
    assert_eq!(found[0]["state"], "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_setting_is_kept_and_the_routes_need_a_session() {
    let fx = signed_in::fixture().await;
    let client = &fx.client;
    let path = "/api/v1/list-jobs/setting";
    let state = ok(client.get("/api/v1/list-jobs").await).await;
    assert_eq!(state["when_another_starts"], "finish");
    for choice in ["queue", "cancel", "finish"] {
        let body = json!({"when_another_starts": choice});
        let state = ok(client.put(path, body).await).await;
        assert_eq!(state["when_another_starts"], choice);
    }
    let unknown = json!({"when_another_starts": "restart"});
    assert_eq!(client.put(path, unknown).await.status, 422);

    let host = fx.client.addr.to_string();
    for (method, path) in [
        ("GET", "/api/v1/list-jobs"),
        ("PUT", path),
        ("GET", "/api/v1/list-jobs/1"),
        ("DELETE", "/api/v1/list-jobs/1"),
        ("POST", "/api/v1/list-jobs/1/run-now"),
        ("POST", "/api/v1/list-jobs/1/cancel"),
        ("POST", "/api/v1/list-jobs/clear"),
    ] {
        let headers = [("Host", host.as_str())];
        let denied = http::send_http(fx.client.addr, method, path, &headers, Some(b"{}")).await;
        assert!([401, 403].contains(&denied.status), "{method} {path}");
    }
}
