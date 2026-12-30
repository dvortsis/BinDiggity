//! Long work is answered at once, goes on by itself and can be stopped.
#[allow(dead_code)]
#[path = "support/phase6_http.rs"]
mod http;
#[allow(dead_code)]
#[path = "support/signed_in.rs"]
mod signed_in;

use serde_json::{Value, json};
use signed_in::Fixture;
use std::time::Duration;

/// Follows accepted work to its end, as the page does.
async fn finished(f: &Fixture, accepted: http::HttpResponse) -> Value {
    assert_eq!(accepted.status, 202, "{}", accepted.json());
    let id = accepted.json()["work"]["id"].as_str().unwrap().to_owned();
    for _ in 0..1_000 {
        let work = f.client.get(&format!("/api/v1/work/{id}")).await.json()["work"].clone();
        if work["state"] != "running" && work["state"] != "queued" {
            return work;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the work does not end");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_long_action_goes_on_behind_an_early_answer() {
    let f = signed_in::fixture().await;
    let c = &f.client;
    let photos = json!([{"node":"leaf","value":
        {"op": "eq", "field": "content_type", "value": "photos"}}]);
    let category = json!({"label": "Photos", "scope": {"scope": "group", "value": "1"},
        "predicates": photos});
    f.state.works.answer_within(Duration::ZERO);

    let counted = finished(&f, c.post("/api/v1/categories/delete/plan", category).await).await;
    assert_eq!(counted["state"], "done", "{counted}");
    assert_eq!(counted["result"]["matching_files"], 3, "{counted}");
    assert_eq!(counted["result"]["eligible_files"], 3, "{counted}");
    let block = json!({"action": "block", "predicates": photos});
    let counted = finished(&f, c.post("/api/v1/categories/policy/plan", block).await).await;
    assert_eq!(counted["result"]["affected_files"], 3, "{counted}");
    let old = json!({"older_than_utc": 4_000_000_000_i64});
    let counted = finished(&f, c.post("/api/v1/storage/prune/plan", old).await).await;
    assert_eq!(counted["result"]["eligible_files"], 3, "{counted}");
    let checked = finished(&f, c.post("/api/v1/storage/maintenance", json!({})).await).await;
    assert_eq!(checked["result"]["integrity_ok"], true, "{checked}");

    for tier in ["tier_a", "tier_b"] {
        let accepted = c.post("/api/v1/backups", json!({"tier": tier})).await;
        let made = finished(&f, accepted).await;
        assert_eq!(made["state"], "done", "{made}");
        assert_eq!(made["result"]["receipt"]["tier"], tier, "{made}");
    }
    // What takes longer to measure may come with a later answer.
    let mut sizes = c.get("/api/v1/storage/diagnostics").await.json();
    while sizes["measuring"] == true {
        assert!(sizes["catalog_db_bytes"].as_u64().unwrap() > 0);
        let follow = "/api/v1/storage/diagnostics?follow=true";
        sizes = c.get(follow).await.json();
    }
    assert_eq!(sizes["file_count"], 3, "{sizes}");
    assert!(sizes["backups_bytes"].as_u64().unwrap() > 0, "{sizes}");

    // The rule itself is there at once. Only the downloads go afterwards.
    let block = json!({"action": "block", "file_ids": ["2"], "delete_local_copies": true});
    let blocked = c.post("/api/v1/categories/policy", block).await;
    assert_eq!(blocked.status, 200);
    let blocked = blocked.json();
    assert_eq!(blocked["rule_ids"].as_array().unwrap().len(), 1);
    assert_eq!(
        blocked["work"]["kind"], "delete_blocked_copies",
        "{blocked}"
    );

    let prune = json!({"older_than_utc": 4_000_000_000_i64, "confirmed": true});
    let removed = finished(&f, c.post("/api/v1/storage/prune/execute", prune).await).await;
    assert_eq!(removed["state"], "done", "{removed}");
    assert_eq!(removed["result"]["deleted_files"], 3, "{removed}");

    let list = c.get("/api/v1/work").await.json();
    let list = list["work"].as_array().unwrap().clone();
    assert!(list.len() == 8, "{list:?}");
    for work in list {
        let path = format!("/api/v1/work/{}", work["id"].as_str().unwrap());
        assert_eq!(c.request("DELETE", &path, None, None).await.status, 200);
        assert_eq!(c.get(&path).await.status, 404);
    }
    assert_eq!(c.get("/api/v1/work").await.json(), json!({"work": []}));
}
