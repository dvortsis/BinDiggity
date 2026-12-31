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

fn archive_ast() -> Value {
    json!({
        "semantic_version": 1,
        "scope": {"scope": "followed_groups"},
        "content_type": "archives",
        "projection": "files",
        "include_singletons_in_sets": true,
        "hide_known_incomplete": false,
        "sort_keys": [],
        "hierarchy_keys": [],
        "evaluated_at_utc_secs": 0,
        "timezone_offset_secs": 0,
        "page_size": 50
    })
}

/// The same sender posts two volumes with identical names on each of two days.
async fn archive_fixture(titles: [&str; 2]) -> signed_in::Fixture {
    signed_in::fixture_after(|catalog, _| {
        let mut records = generate_synthetic_corpus(42, 4);
        for (i, record) in records.iter_mut().enumerate() {
            let day = i / 2;
            let part = i % 2 + 1;
            let name = format!("Shared.part{part:02}.rar");
            record.file_id = bindiggity_contracts::FileId(9_100 + i as i64);
            record.article_number = record.file_id.get();
            record.post_date_utc = Some(1_700_000_000 + day as i64 * 86_400);
            record.sender = Some("Alice <alice@example.com>".into());
            record.subject = format!("{} [{part:02}/02] - \"{name}\" yEnc", titles[day]);
            record.filename = Some(name);
            record.content_type = bindiggity_contracts::ContentType::Archives;
        }
        catalog.ingest_batch(&records).unwrap();
    })
    .await
}

fn archive_ids(row: &Value) -> Vec<&str> {
    let archive = &row["collapsed_archive"];
    assert_eq!(archive["present_count"], 2, "{row}");
    let mut ids: Vec<_> = archive["member_file_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();
    ids.sort_unstable();
    ids
}

#[tokio::test(flavor = "multi_thread")]
async fn threaded_archive_parts_stay_with_their_subject_release() {
    let fx = archive_fixture(["Ocean Passage", "Forest Trails"]).await;
    let mut request = thread(Some(false), "extension");
    request["content_type"] = json!("archives");
    request["path"] = json!([{"key": "extension", "value": "rar", "set_id": null}]);
    request["collapse_archives"] = json!(true);
    let page = complete(&fx.client, request).await;
    assert_eq!(page["kind"], "files");
    let mut releases: Vec<_> = page["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(archive_ids)
        .collect();
    releases.sort_unstable();
    assert_eq!(releases, [vec!["9100", "9101"], vec!["9102", "9103"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn grouped_archive_offsets_follow_collapsed_rows_without_crossing_headings() {
    let fx = archive_fixture(["Ocean Passage", "Ocean Passage"]).await;
    let request = json!({
        "query": {"ast": archive_ast(), "collapse_archives": true},
        "levels": [
            {"key": "sender", "sort_by": "label", "direction": "asc"},
            {"key": "date_day", "sort_by": "label", "direction": "asc"}
        ],
        "evaluated_at_utc_secs": 0, "timezone_offset_secs": 0
    });
    let page = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let page = ok(fx
                .client
                .post("/api/v1/query/grouped", request.clone())
                .await)
            .await;
            if page["pending"] != true {
                break page;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    let headings = page["headings"].as_array().unwrap();
    let rows = page["items"].as_array().unwrap();
    assert_eq!(page["total_distinct"], 4);
    assert_eq!(rows.len(), 2, "{page}");
    assert_eq!(headings.len(), 3, "{page}");
    assert_eq!(headings[0]["at"], 0);
    for (index, expected) in [["9100", "9101"], ["9102", "9103"]].iter().enumerate() {
        let heading = &headings[index + 1];
        assert_eq!(heading["key"], "date_day");
        assert_eq!(heading["at"], index);
        assert_eq!(heading["file_count"], 2);
        assert_eq!(archive_ids(&rows[index]), *expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_manifests_validate_before_queueing_and_publish_cached_files_as_work() {
    let fx = signed_in::fixture().await;
    let catalog = &fx.state.catalog;
    bindiggity_engine::jobs::coordinator::Coordinator(catalog)
        .set_switch("offline_mode", true, None)
        .unwrap();
    let path = "/api/v1/downloads";
    let staging = catalog
        .begin_staging_manifest("download_matching", 0, 0)
        .unwrap();
    let request = json!({"manifest_id": staging.to_string()});
    let pending = fx.client.post(path, request.clone()).await;
    assert_eq!(pending.status, 409);
    assert_eq!(pending.json()["error"], "manifest_not_ready");
    catalog
        .finalize_staging_manifest(staging, "empty", 0, None, None)
        .unwrap();
    let empty = fx.client.post(path, request).await;
    assert_eq!(empty.status, 404);
    assert_eq!(empty.json()["error"], "manifest_not_found");

    let file = bindiggity_contracts::FileId(1);
    let (id, ..) = catalog
        .create_selection_summary("download_matching", &[file])
        .unwrap();
    let repair = fx
        .client
        .post(path, json!({"manifest_id":id.to_string(), "repair":true}))
        .await;
    assert_eq!(repair.status, 400);
    assert_eq!(repair.json()["error"], "invalid_request");
    let request = json!({"manifest_id":id.to_string()});
    let unavailable = fx.client.post(path, request.clone()).await;
    assert_eq!(unavailable.status, 503);
    assert_eq!(unavailable.json()["error"], "media_unavailable");

    fx.state.media.insert_bytes(file, b"cached photo".to_vec());
    fx.state.works.answer_within(Duration::ZERO);
    let accepted = fx.client.post(path, request).await;
    assert_eq!(accepted.status, 202);
    let work = &accepted.json()["work"];
    assert_eq!(work["kind"], "queue_downloads");
    let path = format!("/api/v1/work/{}", work["id"].as_str().unwrap());
    let work = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let work = ok(fx.client.get(&path).await).await["work"].clone();
            if work["state"] != "running" && work["state"] != "queued" {
                break work;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(work["state"], "done", "{work}");
    assert_eq!(work["result"]["jobs"], json!([]));
    assert_eq!(work["done"], 1);
    assert_eq!(catalog.local_copies_of(file).unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn aliases_from_query_stale_409_and_collapse_archives_over_http() {
    let fx = signed_in::fixture_after(|catalog, _| {
        let mut batch = generate_synthetic_corpus(1, 3);
        for (i, (rec, name)) in batch
            .iter_mut()
            .zip([
                "Release.part01.rar",
                "Release.part02.rar",
                "Release.part04.rar",
            ])
            .enumerate()
        {
            rec.file_id = bindiggity_contracts::FileId(9_000 + i as i64);
            rec.article_number = 9_000 + i as i64;
            rec.message_id = Some(format!("<rar-collapse-{i}@example.com>"));
            rec.subject = format!("Release [0{}/04] - \"{name}\" yEnc", i + 1);
            rec.sender = Some("Alice <alice@example.com>".into());
            rec.filename = Some(name.into());
            rec.content_type = bindiggity_contracts::ContentType::Archives;
            rec.known_bytes = Some(1024);
        }
        catalog.ingest_batch(&batch).unwrap();
    })
    .await;
    let client = &fx.client;

    // 1. Group aliases round-trip over HTTP.
    let combined = ok(client
        .post(
            "/api/v1/group-aliases/combine",
            json!({
                "group_key": "sender",
                "members": ["Alice <alice@example.com>", "Bob <bob@example.com>"],
                "canonical_key": "alice <alice@example.com>",
                "display_label": "Alice & Bob"
            }),
        )
        .await)
    .await;
    assert_eq!(combined["alias_generation"], 1);
    let listed = ok(client.get("/api/v1/group-aliases?group_key=sender").await).await;
    assert_eq!(listed["groups"].as_array().unwrap().len(), 1);
    assert_eq!(listed["groups"][0]["display_label"], "Alice & Bob");

    // 2. selection-manifests/from-query rejects stale alias generation with HTTP 409.
    let ast = archive_ast();
    let stale = client
        .post(
            "/api/v1/selection-manifests/from-query",
            json!({
                "action_kind": "download_matching",
                "query": {"ast": ast},
                "expected_alias_generation": 999
            }),
        )
        .await;
    assert_eq!(
        stale.status,
        409,
        "{}",
        String::from_utf8_lossy(&stale.body)
    );

    // Succeeds when alias generation matches.
    let created = client
        .post(
            "/api/v1/selection-manifests/from-query",
            json!({
                "action_kind": "download_matching",
                "query": {"ast": ast},
                "expected_alias_generation": 1
            }),
        )
        .await;
    assert!(
        created.status == 201 || created.status == 202,
        "unexpected status {}: {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    if created.status == 201 {
        let body = created.json();
        assert_eq!(body["total_files"], 3);
        let status_path = format!(
            "/api/v1/selection-manifests/{}/status",
            body["manifest_id"].as_str().unwrap()
        );
        let st = ok(client.get(&status_path).await).await;
        assert_eq!(st["state"], "ready");
        assert_eq!(st["total_files"], 3);
    }

    // 3. collapse_archives=true collapses multi-volume .partNN.rar files and flags missing part 3.
    let mut tree_req = thread(Some(false), "extension");
    tree_req["content_type"] = json!("archives");
    tree_req["path"] = json!([{"key": "extension", "value": "rar", "set_id": null}]);
    tree_req["collapse_archives"] = json!(true);
    let page = ok(client.post("/api/v1/query/thread-nodes", tree_req).await).await;
    assert_eq!(page["kind"], "files");
    let files = page["files"].as_array().unwrap();
    assert_eq!(
        files.len(),
        1,
        "expected 1 collapsed archive row: {files:?}"
    );
    let arch = &files[0]["collapsed_archive"];
    assert_eq!(arch["present_count"], 3);
    assert_eq!(arch["missing_count"], 1);
    assert_eq!(arch["missing_parts"], json!([3]));
    assert_eq!(arch["member_file_ids"].as_array().unwrap().len(), 3);

    // Uncombine cleanup.
    let removed = ok(client
        .post(
            "/api/v1/group-aliases/uncombine",
            json!({"group_key": "sender", "canonical_key": "alice <alice@example.com>"}),
        )
        .await)
    .await;
    assert_eq!(removed["removed"], 1);
}
