//! The controls of the download queue, on downloads that really run (CFW-015).

#[path = "support/linked_news.rs"]
mod linked_news;

use linked_news::Fixture;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const SOON: Duration = Duration::from_secs(20);

async fn queue(f: &Fixture, action: &str, body: Value) -> Value {
    let path = format!("/api/v1/downloads/queue/{action}");
    let reply = f.client.post(&path, body).await;
    let text = String::from_utf8_lossy(&reply.body).into_owned();
    assert_eq!(reply.status, 200, "{action}: {text}");
    reply.json()
}

async fn status(f: &Fixture) -> Value {
    f.client.get("/api/v1/downloads/queue").await.json()
}

async fn states(f: &Fixture, ids: &[String]) -> Vec<String> {
    let mut states = Vec::new();
    for id in ids {
        states.push(f.job(id).await["state"].as_str().unwrap().to_string());
    }
    states
}

async fn become_states(f: &Fixture, ids: &[String], wanted: &[&str]) {
    let started = Instant::now();
    loop {
        let now = states(f, ids).await;
        if now == wanted {
            return;
        }
        assert!(started.elapsed() < SOON, "{now:?} instead of {wanted:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Slow enough that each file takes about two seconds, or without a limit.
async fn limit_speed(f: &Fixture, bytes_per_sec: Option<u64>) {
    let body = json!({"bytes_per_sec": bytes_per_sec});
    let reply = f.client.put("/api/v1/bandwidth", body).await;
    assert_eq!(reply.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_user_decides_what_downloads_and_when() {
    let f = Fixture::start("queue", &[6]).await;
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, SOON).await;
    limit_speed(&f, Some(128 * 1024)).await;

    // Nothing starts while the queue is paused, and one download is also paused by hand.
    assert_eq!(status(&f).await["hold"], Value::Null);
    let paused = queue(&f, "pause", json!({"minutes": 30})).await;
    assert_eq!(
        (&paused["hold"], &paused["paused"]),
        (&json!("paused"), &json!(true))
    );
    let left = paused["paused_until_utc"].as_i64().unwrap() - paused["now_utc"].as_i64().unwrap();
    assert!((1_795..=1_800).contains(&left), "{paused}");
    let mut ids = Vec::new();
    for file in 1..=5 {
        ids.push(f.start_download(&format!("photo-{file}.jpg")).await);
    }
    queue(
        &f,
        "change",
        json!({"job_ids": [ids[1]], "action": "pause"}),
    )
    .await;
    queue(&f, "at-once", json!({"downloads": 1})).await;
    queue(&f, "move", json!({"job_ids": [ids[3]], "to": "first"})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    become_states(
        &f,
        &ids,
        &["queued", "paused", "queued", "queued", "queued"],
    )
    .await;

    // The one that was moved up comes first, and what is paused by hand stays paused.
    assert_eq!(queue(&f, "resume", json!({})).await["hold"], Value::Null);
    become_states(
        &f,
        &ids,
        &["queued", "paused", "queued", "running", "queued"],
    )
    .await;
    let started = Instant::now();
    let figures = loop {
        let now = status(&f).await;
        if now["jobs"][&ids[3]]["parts_total"] == 6 {
            break now;
        }
        assert!(started.elapsed() < SOON, "{now}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(figures["at_once"], 1);
    assert_eq!(figures["speed_limit"], 128 * 1024);
    assert_eq!(figures["connections"]["limit"], 4);

    // "Download now" takes the place of the running one, which loses neither place nor attempt.
    queue(&f, "start", json!({"job_id": ids[4]})).await;
    become_states(
        &f,
        &ids,
        &["queued", "paused", "queued", "queued", "running"],
    )
    .await;
    assert_eq!(f.job(&ids[3]).await["attempts"], 0);

    // A pause of the queue puts it back at once.
    queue(&f, "pause", json!({})).await;
    become_states(
        &f,
        &ids,
        &["queued", "paused", "queued", "queued", "queued"],
    )
    .await;

    limit_speed(&f, None).await;
    queue(&f, "resume", json!({})).await;
    for id in [&ids[0], &ids[2], &ids[3], &ids[4]] {
        f.succeeds(id, SOON).await;
        let job = f.job(id).await;
        assert_eq!(
            (&job["progress_done"], &job["progress_total"]),
            (&json!(240_000), &json!(240_000))
        );
    }
    assert_eq!(f.job(&ids[1]).await["state"], "paused");
    let figures = status(&f).await;
    assert_eq!(figures["jobs"], json!({}));
    assert!(
        figures["session_bytes"].as_u64().unwrap() >= 4 * 240_000,
        "{figures}"
    );

    // Ended ones leave the list when the user says so, and the others stay.
    let cleared = queue(&f, "clear", json!({"states": ["succeeded", "cancelled"]})).await;
    assert_eq!(cleared["cleared"], 4);
    let jobs = f.client.get("/api/v1/jobs").await.json();
    let left: Vec<&Value> = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|job| &job["job_id"])
        .collect();
    assert!(left.contains(&&json!(ids[1])) && left.contains(&&json!(crawl)));
    assert_eq!(left.len(), 2);
    queue(&f, "start", json!({"job_id": ids[1]})).await;
    f.succeeds(&ids[1], SOON).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_that_make_no_sense_are_refused() {
    let f = Fixture::start("queue_refusals", &[1]).await;
    for (action, body) in [
        ("pause", json!({"minutes": 0})),
        ("at-once", json!({"downloads": 0})),
        ("at-once", json!({"downloads": 17})),
        ("start", json!({"job_id": "999"})),
        ("clear", json!({"states": []})),
    ] {
        let path = format!("/api/v1/downloads/queue/{action}");
        let reply = f.client.post(&path, body.clone()).await;
        assert!(
            (400..500).contains(&reply.status),
            "{action} {body}: {}",
            reply.status
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn many_files_are_queued_behind_an_early_answer() {
    let f = Fixture::start("queue-later", &[6]).await;
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, SOON).await;
    queue(&f, "pause", json!({"minutes": 30})).await;
    f.state.works.answer_within(Duration::ZERO);
    let files = json!({"action_kind": "download_matching", "file_ids": ["1", "2", "3"]});
    let selection = f.client.post("/api/v1/selections", files).await.json();
    let request = json!({"manifest_id": selection["manifest_id"]});
    let answer = f.client.post("/api/v1/downloads", request).await;
    assert_eq!(answer.status, 202);
    let id = answer.json()["work"]["id"].as_str().unwrap().to_owned();
    let started = Instant::now();
    let work = loop {
        let work = f.client.get(&format!("/api/v1/work/{id}")).await.json()["work"].clone();
        if work["state"] != "running" {
            break work;
        }
        assert!(started.elapsed() < SOON, "{work}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(work["state"], "done", "{work}");
    assert_eq!([&work["done"], &work["total"]], [3, 3], "{work}");
    let jobs = work["result"]["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 3);
    assert!(jobs.iter().all(|job| job["state"] == "queued"), "{work}");
}

#[tokio::test(flavor = "multi_thread")]
async fn threaded_downloads_publish_under_the_chosen_branch() {
    let f = Fixture::start("threaded_paths", &[3]).await;
    f.succeeds(&f.start_crawl(0).await, SOON).await;
    let selection = f
        .client
        .post(
            "/api/v1/selections",
            json!({
                "action_kind": "download_matching", "file_ids": ["1","2"]
            }),
        )
        .await
        .json();
    let mut thread = json!({
        "scope":{"scope":"followed_groups"}, "evaluated_at_utc_secs":1700000000,
        "timezone_offset_secs":0, "levels":["sender","extension","set_number"],
        "starts":[{"at":0,"label":"A/B","files":["1"]},{"at":1,"label":"jpg","files":["2"]}]
    });
    let jobs = f
        .post(
            "/api/v1/downloads",
            json!({"manifest_id":selection["manifest_id"],"thread":thread}),
        )
        .await;
    for job in jobs["jobs"].as_array().unwrap() {
        f.succeeds(job["job_id"].as_str().unwrap(), SOON).await;
    }
    thread["starts"] = json!([{"at":2,"label":"Set 4","files":["3"]}]);
    let single = f
        .post("/api/v1/downloads", json!({"file_id":"3","thread":thread}))
        .await;
    f.succeeds(single["jobs"][0]["job_id"].as_str().unwrap(), SOON)
        .await;
    let root = f.catalog_file().parent().unwrap().join("../downloads");
    for path in ["A_B/jpg", "jpg", "Set 4"] {
        assert!(
            root.join(path)
                .read_dir()
                .unwrap()
                .any(|entry| entry.unwrap().path().is_file()),
            "{path}"
        );
    }
}

/// The numbers of the downloads in the list.
async fn listed(f: &Fixture) -> Vec<String> {
    let jobs = f.client.get("/api/v1/jobs").await.json();
    let downloads = (jobs["jobs"].as_array().unwrap().iter())
        .filter(|job| job["kind"] == "file_download")
        .map(|job| job["job_id"].as_str().unwrap().to_owned());
    downloads.collect()
}

async fn downloads(f: &Fixture) -> Value {
    f.client.get("/api/v1/downloads").await.json()
}

/// Waits until the download runs and has recorded or at least written something.
async fn gets_going(f: &Fixture, id: &str) {
    let started = Instant::now();
    while status(f).await["jobs"][id]["parts_done"].as_u64() < Some(2) {
        assert!(started.elapsed() < SOON);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn clearing_keeps_what_is_on_the_disk_and_deleting_does_not() {
    let f = Fixture::start("queue_delete", &[6]).await;
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, SOON).await;
    let mut ids = Vec::new();
    for file in 1..=4 {
        ids.push(f.start_download(&format!("photo-{file}.jpg")).await);
    }
    for id in &ids {
        f.succeeds(id, SOON).await;
    }
    let folder = f.catalog_file().parent().unwrap().join("../downloads");
    let inventory = downloads(&f).await;
    let jobs = inventory["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 4);
    assert!(jobs.iter().all(|job| job["kind"] == "file_download"));
    let copies = inventory["local_copies"].clone();
    let copy_of = |name: &str| {
        let copies = copies.as_array().unwrap().iter();
        let copy = (copies.clone())
            .find(|copy| copy["managed_rel_path"].as_str().unwrap().ends_with(name))
            .unwrap();
        let path = copy["managed_rel_path"].as_str().unwrap();
        let path = folder.join(path.strip_prefix("downloads/").unwrap());
        (copy["local_copy_id"].clone(), path)
    };
    let files: Vec<_> = (1..=4)
        .map(|n| copy_of(&format!("photo-{n}.jpg")).1)
        .collect();
    assert!(files.iter().all(|file| file.exists()));

    limit_speed(&f, Some(128 * 1024)).await;
    queue(&f, "at-once", json!({"downloads": 1})).await;
    ids.push(f.start_download("photo-5.jpg").await);
    ids.push(f.start_download("photo-6.jpg").await);
    gets_going(&f, &ids[4]).await;

    // Clearing stops what is not finished, and leaves everything on the disk.
    let states = json!(["succeeded", "running", "queued"]);
    let chosen = json!([ids[0], ids[4], ids[5]]);
    let cleared = queue(&f, "clear", json!({"states": states, "job_ids": chosen})).await;
    assert_eq!(cleared["cleared"], 3);
    assert_eq!(listed(&f).await, ids[1..4]);
    assert!(files.iter().all(|file| file.exists()));
    let parts = downloads(&f).await["partials"].clone();
    assert_eq!(parts.as_array().unwrap().len(), 1, "{parts}");
    assert!(parts[0]["bytes_done"].as_u64().unwrap() > 0, "{parts}");

    // The same download begins with what is there, and deleting it deletes that too.
    let again = f.start_download("photo-5.jpg").await;
    assert_ne!(again, ids[4]);
    gets_going(&f, &again).await;
    let path = "/api/v1/downloads/delete";
    let request = json!({"job_ids": [again], "confirmed": false});
    assert_eq!(f.client.post(path, request).await.status, 400);
    // Someone else wrote into the third file, so it is not ours to delete.
    std::fs::write(&files[2], b"mine").unwrap();
    let request = json!({"job_ids": [again, ids[1], ids[2]], "confirmed": true});
    let reply = f.client.post(path, request).await;
    assert_eq!(reply.status, 200);
    let deleted = reply.json();
    assert_eq!(
        (&deleted["changed"], &deleted["cleared"]),
        (&json!(1), &json!(2))
    );
    assert_eq!(deleted["failed_local_paths"].as_array().unwrap().len(), 1);
    let there: Vec<bool> = files.iter().map(|file| file.exists()).collect();
    assert_eq!(there, [true, false, true, true]);
    assert_eq!(listed(&f).await, ids[2..4]);
    assert_eq!(downloads(&f).await["partials"], json!([]));

    // Files can be named directly, also those that are in the queue no more.
    let request = json!({"local_copy_ids": [copy_of("photo-1.jpg").0], "confirmed": true});
    assert_eq!(f.client.post(path, request).await.json()["changed"], 1);
    assert!(!files[0].exists() && files[3].exists());
    let clear = "/api/v1/downloads/local-copies/clear";
    let id = copy_of("photo-4.jpg").0;
    let request = json!({"local_copy_ids": [id]});
    let db = rusqlite::Connection::open(f.catalog_file()).unwrap();
    let file: i64 = db
        .query_row(
            "SELECT file_id FROM local_copies WHERE local_copy_id=?",
            [id.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    let before = std::fs::read(&files[3]).unwrap();
    assert_eq!(
        f.client.post(clear, request.clone()).await.json(),
        json!({"cleared": 1})
    );
    assert_eq!(
        f.client.post(clear, request).await.json(),
        json!({"cleared": 0})
    );
    assert_eq!(std::fs::read(&files[3]).unwrap(), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM files WHERE file_id=?", [file], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM local_copies WHERE local_copy_id=?",
            [id.as_str().unwrap()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(
        downloads(&f).await["local_copies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["local_copy_id"] == copy_of("photo-3.jpg").0)
    );

    let nothing = json!({"confirmed": true});
    assert_eq!(f.client.post(path, nothing).await.status, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupted_download_leaves_the_list_with_or_without_its_parts() {
    let f = Fixture::start("queue_partials", &[6]).await;
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, SOON).await;
    limit_speed(&f, Some(128 * 1024)).await;
    queue(&f, "at-once", json!({"downloads": 1})).await;
    let everything = json!(["running", "queued", "paused"]);
    let mut files = Vec::new();
    for n in 1..=3 {
        let id = f.start_download(&format!("photo-{n}.jpg")).await;
        gets_going(&f, &id).await;
        queue(&f, "clear", json!({"states": everything})).await;
        let newest = downloads(&f).await["partials"][0]["file_id"].clone();
        assert!(!files.contains(&newest));
        files.push(newest);
    }
    let stages = f
        .catalog_file()
        .parent()
        .unwrap()
        .join("../downloads/.inflight");
    let on_disk = || std::fs::read_dir(&stages).unwrap().count();
    assert_eq!(on_disk(), 3);

    // Off the list, but not off the disk.
    let clear = "/api/v1/downloads/partials/clear";
    let reply = f.client.post(clear, json!({"file_ids": files[..2]})).await;
    assert_eq!(reply.json(), json!({"cleared": 2}));
    let left = downloads(&f).await["partials"].clone();
    assert_eq!(left.as_array().unwrap().len(), 1, "{left}");
    assert_eq!(left[0]["file_id"], files[2]);
    assert_eq!(on_disk(), 3);

    // Downloading one again goes on from its parts, and it is listed again.
    let again = f.start_download("photo-1.jpg").await;
    gets_going(&f, &again).await;
    queue(&f, "clear", json!({"states": everything})).await;
    let listed = downloads(&f).await["partials"].clone();
    let listed: Vec<_> = (listed.as_array().unwrap().iter())
        .map(|partial| partial["file_id"].clone())
        .collect();
    assert!(listed.contains(&files[0]) && !listed.contains(&files[1]));
    assert_eq!(on_disk(), 3);

    // Deleting takes those that are listed and those that are not.
    let delete = "/api/v1/downloads/delete";
    let request = json!({"partial_file_ids": files, "confirmed": true});
    let reply = f.client.post(delete, request).await.json();
    assert_eq!(
        (&reply["partials"], &reply["changed"]),
        (&json!(3), &json!(0))
    );
    assert_eq!(downloads(&f).await["partials"], json!([]));
    assert_eq!(on_disk(), 0);
}
