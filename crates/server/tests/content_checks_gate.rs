//! Scrambled files get their type and name, also those that were saved before.
#[allow(dead_code)]
#[path = "support/phase6_http.rs"]
mod http;
#[allow(dead_code)]
#[path = "support/signed_in.rs"]
mod signed_in;

use serde_json::{Value, json};
use signed_in::Fixture;

const NZB: &str = r#"<?xml version="1.0"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
<head><meta type="title">Trip to Oslo</meta><meta type="category">Travel</meta>
<meta type="password">fjord-secret</meta></head>
<file poster="p" date="1700000000" subject="&quot;a.rar&quot; yEnc (1/1)">
<groups><group>alt.binaries.test</group></groups>
<segments><segment bytes="100" number="1">a@b</segment></segments></file></nzb>"#;

/// The first file has a random name, and was downloaded before anybody knew what it is.
async fn with_a_saved_file() -> Fixture {
    signed_in::fixture_after(|_, root| {
        let saved = "downloads/7c4a8d09ca3762af61e59520943dc264";
        std::fs::create_dir_all(root.path().join("downloads")).unwrap();
        std::fs::write(root.path().join(saved), NZB).unwrap();
        let hash = blake3::hash(NZB.as_bytes()).to_hex();
        let db = rusqlite::Connection::open(root.path().join("catalog/catalog.db")).unwrap();
        db.execute_batch(&format!(
            "UPDATE files SET content_type='unidentified',display_filename=NULL,extension=NULL
             WHERE file_id=1;
             INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,
                verified_at_utc) VALUES(1,'{saved}','{hash}',{},'finalized',0);",
            NZB.len()
        ))
        .unwrap();
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_was_saved_under_a_random_name_is_identified_without_a_provider() {
    let f = with_a_saved_file().await;
    let c = &f.client;
    let facts = c.get("/api/v1/files/1/content").await.json();
    assert_eq!(facts, json!({"content": null}));

    let checked = c
        .post("/api/v1/content-checks/files", json!({"file_ids": ["1"]}))
        .await;
    assert_eq!(checked.status, 200);
    let checked = checked.json();
    let result = &checked;
    assert_eq!(
        (&result["checked"], &result["nzb"], &result["named"]),
        (&json!(1), &json!(1), &json!(1)),
        "{result}"
    );
    let file = c.get("/api/v1/files/1").await.json();
    assert_eq!(
        (&file["content_type"], &file["display_filename"]),
        (&json!("nzb"), &json!("Trip to Oslo.nzb")),
        "{file}"
    );
    let facts = c.get("/api/v1/files/1/content").await.json()["content"].clone();
    assert_eq!(facts["renamed"], true, "{facts}");
    assert_eq!(facts["source"], "contents", "{facts}");
    assert_eq!(facts["details"]["category"], "Travel", "{facts}");
    assert_eq!(facts["details"]["has_password"], true, "{facts}");
    // Whether there is a password is told, but not which.
    let status = c.get("/api/v1/content-checks").await.json();
    assert!(!format!("{facts}{file}{status}").contains("fjord-secret"));
    assert_eq!(status["total"]["nzb"], 1, "{status}");
    assert_eq!(status["today"]["bytes"], 0, "{status}");
    let find = &status["recent"][0];
    assert_eq!(
        (&find["file_id"], &find["name"], &find["posted_name"]),
        (&json!("1"), &json!("Trip to Oslo.nzb"), &Value::Null),
        "{status}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_limit_is_kept_and_bad_requests_are_refused() {
    let f = signed_in::fixture().await;
    let c = &f.client;
    let before = c.get("/api/v1/content-checks").await.json();
    assert_eq!(before["enabled"], true, "{before}");
    assert_eq!(
        before["settings"],
        json!({"daily_bytes": 5_000_000_000_u64, "thorough": false})
    );
    let wanted = json!({"daily_bytes": null, "thorough": true});
    let saved = c
        .put("/api/v1/content-checks/settings", wanted.clone())
        .await;
    assert_eq!(saved.json()["settings"], wanted);
    let kept = c.get("/api/v1/content-checks").await.json();
    assert_eq!(kept["settings"], wanted);

    let tiny = json!({"daily_bytes": 1, "thorough": false});
    let refused = c.put("/api/v1/content-checks/settings", tiny).await;
    assert_eq!(refused.status, 400);
    for ids in [json!([]), json!((1..=10_001).collect::<Vec<u32>>())] {
        let refused = c
            .post("/api/v1/content-checks/files", json!({"file_ids": ids}))
            .await;
        assert!((400..500).contains(&refused.status), "{}", refused.status);
    }
    // Deleted files are passed over.
    let gone = c
        .post("/api/v1/content-checks/files", json!({"file_ids": ["99"]}))
        .await;
    assert_eq!(gone.json()["checked"], 0);
}
