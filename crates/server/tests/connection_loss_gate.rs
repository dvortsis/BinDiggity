//! Work goes on by itself after the connection to a provider was lost (AID-017). A small relay
//! stands between the application and each simulated provider, and can be cut.

#[path = "support/linked_news.rs"]
mod linked_news;

use linked_news::{Fixture, PART_BYTES};
use serde_json::json;
use std::time::{Duration, Instant};

const SOON: Duration = Duration::from_secs(10);
/// The pauses between attempts grow, so that the next one may be this far away.
const BY_ITSELF: Duration = Duration::from_secs(40);

#[tokio::test(flavor = "multi_thread")]
async fn work_waits_for_the_connection_and_goes_on_without_help() {
    let f = Fixture::start("goes_on", &[8]).await;
    let first = f.start_crawl(0).await;
    f.succeeds(&first, SOON).await;
    assert!(!f.is_reported_lost(0).await);

    // It breaks in the middle of a file, with more files and a crawl behind it.
    f.providers[0].link.cut_after(PART_BYTES * 3);
    let mut jobs = Vec::new();
    for file in 1..=8 {
        jobs.push(f.start_download(&format!("photo-{file}.jpg")).await);
    }
    jobs.push(f.start_crawl(0).await);
    // Everything waits, however long it takes, because an outage uses up no attempts.
    tokio::time::sleep(Duration::from_secs(9)).await;
    for id in &jobs {
        let job = f.job(id).await;
        assert!(job["state"] == "queued" && job["attempts"] == 0, "{job}");
    }
    assert!(f.is_reported_lost(0).await);
    // The list says why the crawl does not begin. An earlier attempt had read 6 of 10 headers.
    let crawl = jobs.last().unwrap();
    let listed = f.client.get("/api/v1/jobs").await.json();
    let mut listed = listed["jobs"].as_array().unwrap().iter();
    let listed = listed.find(|job| job["job_id"] == **crawl).unwrap();
    assert_eq!(listed["waits"], json!({"for": "provider"}), "{listed}");
    rusqlite::Connection::open(f.catalog_file())
        .unwrap()
        .execute(
            "UPDATE durable_jobs SET progress_done=6,progress_total=10 WHERE job_id=?1",
            [crawl],
        )
        .unwrap();

    f.providers[0].link.restore();
    for id in &jobs {
        f.succeeds(id, BY_ITSELF).await;
    }
    // By now another crawl has read the rest, so the job is done with its 6.
    let job = f.job(crawl).await;
    let progress = (&job["progress_done"], &job["progress_total"]);
    assert_eq!(progress, (&json!(6), &json!(6)), "{job}");
    // One that finds nothing left to read says so.
    let idle = f.start_crawl(0).await;
    f.succeeds(&idle, SOON).await;
    let job = f.job(&idle).await;
    let progress = (&job["progress_done"], &job["progress_total"]);
    assert_eq!(progress, (&json!(0), &json!(0)), "{job}");
    assert!(!f.is_reported_lost(0).await);
}

/// The provider answers, so this is no outage, and yet nothing ever arrives in full.
#[tokio::test(flavor = "multi_thread")]
async fn connections_that_keep_breaking_never_end_a_job() {
    let f = Fixture::start("keeps_breaking", &[2]).await;
    let first = f.start_crawl(0).await;
    f.succeeds(&first, SOON).await;

    f.providers[0].link.break_each_after(PART_BYTES / 2);
    f.providers[0].pool.renew();
    let download = f.start_download("photo-1.jpg").await;
    // Long enough for more attempts than the three that a job starts with.
    tokio::time::sleep(Duration::from_secs(20)).await;
    let job = f.waits_again(&download).await;
    let text = job["last_error"].as_str().unwrap();
    assert!(text.contains("tried again by itself"), "{text}");
    assert!(!f.is_reported_lost(0).await);

    f.providers[0].link.restore();
    let reply = f.client.post("/api/v1/providers/refresh", json!({})).await;
    assert_eq!(reply.status, 200);
    f.succeeds(&download, SOON).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_answers_while_the_catalog_is_busy() {
    let f = Fixture::start("busy_catalog", &[2]).await;
    // Whoever has all connections keeps the crawl waiting.
    let mut hanging = Vec::new();
    for _ in 0..4 {
        let connection = f.providers[0].pool.for_viewer().acquire().await.unwrap();
        hanging.push(connection);
    }
    let crawl = f.start_crawl(0).await;
    while f.job(&crawl).await["state"] != "running" {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let mut other = rusqlite::Connection::open(f.catalog_file()).unwrap();
    let held = other
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let asked = Instant::now();
    // An impatient second click must not wait either.
    for _ in 0..2 {
        let reply = f.client.post("/api/v1/providers/refresh", json!({})).await;
        assert_eq!(reply.status, 202);
        assert_eq!(reply.json(), json!({"waiting": true}));
    }
    assert!(asked.elapsed() < Duration::from_secs(4));
    let jobs = f.client.get("/api/v1/jobs").await.json();
    assert!(jobs["writing_secs"].as_u64().unwrap() >= 1, "{jobs}");
    drop(held);
    f.succeeds(&crawl, SOON).await;
    let reply = f.client.post("/api/v1/providers/refresh", json!({})).await;
    assert_eq!(reply.status, 200);
}

/// One rule that nobody can read must not end the crawls, whose work is stored by then. Before,
/// each crawl ended with a list of all blocked files, for which it read the whole catalog.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_a_crawl_does_not_depend_on_the_block_rules() {
    let f = Fixture::start("block_rules", &[2]).await;
    rusqlite::Connection::open(f.catalog_file())
        .unwrap()
        .execute(
            "INSERT INTO policy_rules(axis,target_kind,predicate_json)
             VALUES('block','predicate','{}')",
            [],
        )
        .unwrap();
    let crawl = f.start_crawl(0).await;
    f.succeeds(&crawl, SOON).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_provider_holds_up_no_other_one() {
    let f = Fixture::start("other_goes_on", &[2, 2]).await;
    for provider in [0, 1] {
        let crawl = f.start_crawl(provider).await;
        f.succeeds(&crawl, SOON).await;
    }
    f.providers[0].link.cut_after(0);
    let waiting = [
        f.start_crawl(0).await,
        f.start_crawl(0).await,
        f.start_download("photo-1.jpg").await,
        f.start_download("photo-2.jpg").await,
    ];
    tokio::time::sleep(Duration::from_secs(3)).await;
    // The queue is served in order, and all of these came later.
    let crawl = f.start_crawl(1).await;
    f.succeeds(&crawl, Duration::from_secs(3)).await;
    for file in ["photo-3.jpg", "photo-4.jpg"] {
        let download = f.start_download(file).await;
        f.succeeds(&download, Duration::from_secs(3)).await;
    }
    assert!(f.is_reported_lost(0).await && !f.is_reported_lost(1).await);
    for id in &waiting {
        assert_eq!(f.job(id).await["state"], "queued");
    }

    // "Try now" does not wait for the next attempt.
    f.providers[0].link.restore();
    let reply = f
        .client
        .post("/api/v1/providers/reconnect", json!({}))
        .await;
    assert_eq!(reply.status, 200);
    for id in &waiting {
        f.succeeds(id, SOON).await;
    }
}
