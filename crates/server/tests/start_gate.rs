//! The server answers before it has listed all blocked files. The fixture never lists them, so
//! every request here comes before the list is there.

#[path = "support/phase6_http.rs"]
mod http;
#[path = "support/signed_in.rs"]
mod signed_in;

use bindiggity_contracts::FileId;
use bindiggity_engine::catalog::{SqliteCatalog, generate_synthetic_corpus};
use bindiggity_engine::jobs::{JobKind, JobStore};
use bindiggity_engine::nntp::{Endpoint, Pool};
use bindiggity_engine::policies::PolicyEngine;
use bindiggity_engine::storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager};
use bindiggity_nntp_sim::{SimConfig, SimHandle, SimServer};
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use serde_json::{Value, json};
use signed_in::{Fixture, fixture_after};
use std::sync::Arc;

const KINDS: [&str; 8] = [
    "file",
    "sender",
    "pattern",
    "set",
    "membership",
    "source",
    "category",
    "category files",
];

/// Blocks file 1 with a rule of this kind, and no other file.
fn block_first(catalog: &SqliteCatalog, kind: &str) {
    let rules = PolicyEngine(catalog);
    let sender = generate_synthetic_corpus(6, 3)[0].sender.clone().unwrap();
    let predicate = |op: &str, value: &str| json!({"node":"leaf","value":{"op":op,"field":"sender","value":value}});
    let rule = |target: &str, id: Option<i64>, predicate: Option<Value>| {
        let predicate = predicate.map(|p| p.to_string());
        rules
            .create_rule("block", target, id, predicate.as_deref())
            .unwrap();
    };
    let id = |sql: &str| {
        catalog
            .with_reader(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap()))
            .unwrap()
    };
    let set = || {
        catalog.create_set(&[FileId(1)], None, None).unwrap();
    };
    let category = |request: Value| {
        rules
            .apply_category_policy(&serde_json::from_value(request).unwrap())
            .unwrap();
    };
    match kind {
        "file" => rule("logical_file", Some(1), None),
        "sender" => rule("predicate", None, Some(predicate("eq", &sender))),
        "pattern" => {
            let start = sender.split('@').next().unwrap();
            rule(
                "predicate",
                None,
                Some(predicate("matches", &format!("{start}@*"))),
            );
        }
        "set" => {
            set();
            rule(
                "real_set",
                Some(id("SELECT set_id FROM set_members WHERE file_id=1")),
                None,
            );
        }
        "membership" => {
            set();
            rule(
                "membership",
                Some(id("SELECT membership_id FROM set_members WHERE file_id=1")),
                None,
            );
        }
        "source" => rule(
            "source_observation",
            Some(id("SELECT article_id FROM file_segments WHERE file_id=1")),
            None,
        ),
        "category" => category(json!({"action":"block","predicates":[predicate("eq", &sender)]})),
        "category files" => category(json!({"action":"block","file_ids":["1"]})),
        other => unreachable!("{other}"),
    }
}

fn save_copies(catalog: &SqliteCatalog, root: &PrivateRootManager, folder: DestinationRoot) {
    for id in 1..=3 {
        FilesystemIntentManager::new(root, catalog)
            .publish(
                FileId(id),
                folder,
                &format!("copy-{id}.jpg"),
                &b"\xff\xd8\xff\xe0 a picture"[..],
            )
            .unwrap();
    }
}

fn copy_of(f: &Fixture, file: i64) -> i64 {
    f.state
        .catalog
        .with_reader(|db| {
            Ok(db
                .query_row(
                    "SELECT local_copy_id FROM local_copies WHERE file_id=?",
                    [file],
                    |r| r.get(0),
                )
                .unwrap())
        })
        .unwrap()
}

fn has_copy(f: &Fixture, file: i64) -> bool {
    let name = format!("downloads/copy-{file}.jpg");
    f.root.path().join(name).exists()
}

/// A provider that has none of the articles.
async fn connect_provider(f: &Fixture) -> SimHandle {
    let sim = SimServer::start(SimConfig::default()).await.unwrap();
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(sim.cert_der.clone()))
        .unwrap();
    let (id, ..) = f
        .state
        .catalog
        .ensure_provider_group_epoch("sim", "localhost", 563, "alt.test")
        .unwrap();
    let endpoint = Endpoint {
        id,
        host: "127.0.0.1".into(),
        port: sim.addr.port(),
        server_name: "localhost".into(),
        roots,
        credentials: None,
        compress: false,
    };
    let pool = Arc::new(Pool::new(endpoint, 2.try_into().unwrap()).unwrap());
    f.state
        .attach_storage_and_pools(f.root.clone(), vec![pool])
        .unwrap();
    sim
}

/// Everything that sends the file, reads it from the provider or puts it in the queue.
async fn answers(f: &Fixture, file: i64) -> Vec<(String, u16)> {
    let c = &f.client;
    let copy = copy_of(f, file);
    let mut answers = Vec::new();
    for path in [
        format!("media/{file}"),
        format!("media/{file}/thumbnail"),
        format!("media/{file}/thumbnail?stored=true"),
        format!("playback/{file}/stream?codecs=h264,aac"),
        format!("playback/{file}/seek?codecs=h264,aac&t_ms=1"),
        format!("playback/{file}/subtitles"),
        format!("playback/{file}/subtitles/s0.vtt"),
        format!("downloads/{copy}/content"),
        format!("archives/{file}/entries"),
        format!("files/{file}/passwords"),
        format!("files/{file}/repair-plan"),
    ] {
        let status = c.get(&format!("/api/v1/{path}")).await.status;
        answers.push((path, status));
    }
    let id = file.to_string();
    for (path, body) in [
        ("downloads".to_owned(), json!({"file_id":id})),
        (
            "downloads".to_owned(),
            json!({"file_id":id,"dest_rel_path":"a.jpg"}),
        ),
        ("nzb/export".to_owned(), json!({"file_ids":[id]})),
        (format!("archives/{file}/inspect"), json!({})),
        (format!("files/{file}/passwords/search"), json!({})),
    ] {
        let status = c.post(&format!("/api/v1/{path}"), body).await.status;
        answers.push((path, status));
    }
    answers
}

#[tokio::test]
async fn each_kind_of_block_is_in_force_from_the_first_request() {
    for kind in KINDS {
        let f = fixture_after(|catalog, root| {
            save_copies(catalog, root, DestinationRoot::Downloads);
            block_first(catalog, kind);
        })
        .await;
        let _provider = connect_provider(&f).await;
        for (path, status) in answers(&f, 1).await {
            assert_eq!(status, 403, "{path} with a rule for a {kind}");
        }
        let plan = f.client.get("/api/v1/playback/1?codecs=h264,aac").await;
        assert_eq!(plan.json()["status"], "blocked", "{kind}");
        // The same requests are not refused for the other files.
        for (path, status) in answers(&f, 2).await {
            assert_ne!(status, 403, "{path} with a rule for a {kind}");
        }
        assert!(f.state.auth.is_file_blocked(FileId(1)), "{kind}");
        assert!(!f.state.auth.is_file_blocked(FileId(2)), "{kind}");
    }
}

#[tokio::test]
async fn a_picture_in_memory_is_refused_too() {
    let f = fixture_after(|catalog, _| block_first(catalog, "sender")).await;
    for id in [1, 2] {
        f.state.media.insert_bytes(FileId(id), vec![42; 64]);
    }
    assert_eq!(f.client.get("/api/v1/media/1").await.status, 403);
    assert_eq!(f.client.get("/api/v1/media/2").await.status, 200);
}

#[tokio::test]
async fn rules_that_change_before_the_list_is_there_count_at_once() {
    let f = fixture_after(|catalog, _| block_first(catalog, "sender")).await;
    let c = &f.client;
    let blocked = |id| f.state.auth.is_file_blocked(FileId(id));
    // Asked before, so that an answer that is kept too long shows.
    assert!(blocked(1) && !blocked(2));
    assert_eq!(c.post("/api/v1/files/2/block", json!({})).await.status, 200);
    assert!(blocked(1) && blocked(2) && !blocked(3));

    let f = fixture_after(|catalog, _| block_first(catalog, "sender")).await;
    let c = &f.client;
    let blocked = |id| f.state.auth.is_file_blocked(FileId(id));
    assert!(blocked(1));
    let excepted = c
        .post(
            "/api/v1/policies/1/exceptions",
            json!({"target_kind":"logical_file","target_id":"1"}),
        )
        .await;
    assert_eq!(excepted.status, 200);
    assert!(!blocked(1));

    let f = fixture_after(|catalog, _| block_first(catalog, "sender")).await;
    let c = &f.client;
    let blocked = |id| f.state.auth.is_file_blocked(FileId(id));
    assert!(blocked(1));
    let off = c
        .post("/api/v1/policies/1/toggle", json!({"enabled":false}))
        .await;
    assert_eq!(off.status, 200);
    assert!(!blocked(1));
}

#[tokio::test]
async fn deleting_copies_of_blocked_files_follows_all_rules() {
    // File 3 was blocked in an earlier run, so its copy is not the business of a new rule.
    let block_third = |catalog: &SqliteCatalog, root: &PrivateRootManager| {
        save_copies(catalog, root, DestinationRoot::Downloads);
        PolicyEngine(catalog)
            .create_rule("block", "logical_file", Some(3), None)
            .unwrap();
    };
    let f = fixture_after(block_third).await;
    let c = &f.client;
    let switched = c
        .post(
            "/api/v1/automation/switches/auto_delete_on_block",
            json!({"enabled":true}),
        )
        .await;
    assert_eq!(switched.status, 200);
    assert_eq!(c.post("/api/v1/files/1/block", json!({})).await.status, 200);
    assert!(!has_copy(&f, 1) && has_copy(&f, 2) && has_copy(&f, 3));

    // Whoever answers no keeps the copies, although the switch is on. Without an answer it decides.
    let request = json!({"action":"block","file_ids":["2"],"delete_local_copies":false});
    let kept = c.post("/api/v1/categories/policy", request).await;
    assert_eq!(kept.status, 200);
    assert!(has_copy(&f, 2) && has_copy(&f, 3));

    let f = fixture_after(block_third).await;
    let request = json!({"action":"block","file_ids":["1"],"delete_local_copies":true});
    let result = f
        .client
        .post("/api/v1/categories/policy", request)
        .await
        .json();
    assert_eq!(result["deleted_copies"], 1, "{result}");
    assert_eq!(result["kept_copies"], 0, "{result}");
    assert!(!has_copy(&f, 1) && has_copy(&f, 2) && has_copy(&f, 3));
}

#[tokio::test]
async fn a_download_from_an_earlier_run_stops_at_a_block() {
    for kind in KINDS {
        let mut jobs = Vec::new();
        let f = fixture_after(|catalog, _| {
            for id in 1..=2 {
                let request = json!({"file_id":id.to_string(),
                    "dest_rel_path":format!("copy-{id}.jpg")});
                let job = JobStore(catalog)
                    .enqueue(JobKind::FileDownload, &request.to_string(), None, 1)
                    .unwrap();
                jobs.push(job);
            }
            block_first(catalog, kind);
        })
        .await;
        let _provider = connect_provider(&f).await;
        let runner = f.state.start_job_runner();
        let error = async |n: usize| {
            for _ in 0..500 {
                let path = format!("/api/v1/jobs/{}", jobs[n]);
                let job = f.client.get(&path).await.json();
                if job["state"] != "queued" && job["state"] != "running" {
                    return job.to_string();
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("download {n} did not end");
        };
        let first = error(0).await;
        assert!(first.contains("blocks this file"), "{kind}: {first}");
        assert!(!has_copy(&f, 1), "{kind}");
        let second = error(1).await;
        assert!(!second.contains("blocks this file"), "{kind}: {second}");
        runner.abort();
    }
}
