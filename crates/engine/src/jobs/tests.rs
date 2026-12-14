use super::crawl::{parse_binary_subject, parse_rfc5322_date_utc};
use super::*;
use crate::catalog::CrawlCandidate;
use crate::catalog::test_support::unique_temp_dir;
use schmooze_contracts::{ContentType, FileId};

#[test]
fn durable_job_lifecycle_crash_reconciliation_and_dedupe() {
    let dir = unique_temp_dir("jobs");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&catalog);

    // Enqueue with dedupe_key prevents duplicate active jobs.
    let j1 = store
        .enqueue(
            JobKind::HeaderCrawl,
            r#"{"group":"test"}"#,
            Some("crawl:1"),
            3,
        )
        .unwrap();
    let j1_dup = store
        .enqueue(
            JobKind::HeaderCrawl,
            r#"{"group":"test"}"#,
            Some("crawl:1"),
            3,
        )
        .unwrap();
    assert_eq!(j1, j1_dup);

    let claimed = store.claim_next().unwrap().expect("queued job");
    assert_eq!(claimed.job_id, j1);
    assert_eq!(claimed.state, JobState::Running);
    assert_eq!(claimed.attempts, 1);

    // Simulated crash while `running`: `reconcile_interrupted_jobs` recovers cleanly back to `queued`.
    let recovered = store.reconcile_interrupted_jobs().unwrap();
    assert_eq!(recovered, 1);
    let after_crash = store.get(j1).unwrap().unwrap();
    assert_eq!(after_crash.state, JobState::Queued);
    assert_eq!(
        after_crash.failure_class,
        Some(FailureClass::InternalPersistence)
    );
    let serialized = serde_json::to_value(&after_crash).unwrap();
    assert_eq!(serialized["job_id"].as_str(), Some("1"));

    // Re-claim, pause, resume, update progress, and complete.
    let reclaimed = store.claim_next().unwrap().unwrap();
    assert_eq!(reclaimed.attempts, 2);
    assert!(store.pause(j1).unwrap());
    assert_eq!(store.get(j1).unwrap().unwrap().state, JobState::Paused);
    assert!(store.resume(j1).unwrap());
    let claimed_again = store.claim_next().unwrap().unwrap();
    assert_eq!(claimed_again.attempts, 3);
    store.update_progress(j1, 50, Some(100)).unwrap();
    assert!(store.complete(j1).unwrap());
    assert_eq!(store.get(j1).unwrap().unwrap().state, JobState::Succeeded);

    // Terminal job no longer blocks re-enqueuing same dedupe_key.
    let j2 = store
        .enqueue(
            JobKind::HeaderCrawl,
            r#"{"group":"test"}"#,
            Some("crawl:1"),
            2,
        )
        .unwrap();
    assert_ne!(j2, j1);
    let _c2 = store.claim_next().unwrap().unwrap();
    assert_eq!(
        store
            .fail(j2, FailureClass::TransientRemote, "timeout")
            .unwrap(),
        JobState::Queued
    );
    let _c2b = store.claim_next().unwrap().unwrap();
    assert_eq!(
        store
            .fail(j2, FailureClass::TransientRemote, "timeout2")
            .unwrap(),
        JobState::Failed
    );

    let j3 = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":1}"#, None, 1)
        .unwrap();
    assert!(store.cancel(j3).unwrap());
    assert_eq!(
        store.get(j3).unwrap().unwrap().failure_class,
        Some(FailureClass::UserCancelled)
    );
    // Late worker fail() after user cancel() must not overwrite Cancelled state.
    assert_eq!(
        store
            .fail(j3, FailureClass::TransientRemote, "late failure")
            .unwrap(),
        JobState::Cancelled
    );
    assert_eq!(
        store.get(j3).unwrap().unwrap().failure_class,
        Some(FailureClass::UserCancelled)
    );

    drop(catalog);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn binary_subject_parser_extracts_parts_filename_and_content_type() {
    let p1 = parse_binary_subject("Holiday Album - \"vacation_01.jpg\" yEnc [1/2]");
    assert_eq!(p1.filename.as_deref(), Some("vacation_01.jpg"));
    assert_eq!(p1.part_number, 1);
    assert_eq!(p1.total_parts, 2);
    assert_eq!(p1.content_type, ContentType::Photos);

    let p2 = parse_binary_subject("Holiday Album - vacation_01.jpg (2/2)");
    assert_eq!(p2.filename.as_deref(), Some("vacation_01.jpg"));
    assert_eq!(p2.part_number, 2);
    assert_eq!(p2.total_parts, 2);
    assert_eq!(p2.content_type, ContentType::Photos);
}

#[test]
fn rfc5322_date_parser_handles_offsets_names_leap_days_and_invalid_inputs() {
    assert_eq!(
        parse_rfc5322_date_utc("Sun, 13 Dec 2026 12:00:00 +0000"),
        Some(1_797_163_200)
    );
    assert_eq!(
        parse_rfc5322_date_utc("Sun, 13 Dec 2026 07:00:00 -0500 (EST)"),
        Some(1_797_163_200)
    );
    assert_eq!(
        parse_rfc5322_date_utc("13 Dec 2026 12:00:00 GMT"),
        Some(1_797_163_200)
    );
    assert_eq!(
        parse_rfc5322_date_utc("Thu, 29 Feb 2024 00:00:00 UTC"),
        Some(1_709_164_800)
    );
    assert_eq!(parse_rfc5322_date_utc("29 Feb 2025 00:00:00 +0000"), None);
    assert_eq!(parse_rfc5322_date_utc("32 Jan 2026 00:00:00 +0000"), None);
    assert_eq!(parse_rfc5322_date_utc("not a valid date"), None);
}

#[test]
fn crawl_batch_handles_duplicate_filenames_filename_less_parts_unresolved_retry_and_replay() {
    let dir = unique_temp_dir("crawl_batch");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let (_, _, epoch_id) = catalog
        .ensure_provider_group_epoch("primary", "news.example", 563, "alt.binaries.photos")
        .unwrap();

    // Two distinct single-part posts sharing display_filename="cover.jpg" across separate runs.
    let first_cover = CrawlCandidate {
        message_id: Some("<cover-1@example.test>".into()),
        raw_subject: "Album One - cover.jpg [1/1]".into(),
        base_subject: "Album One - cover.jpg".into(),
        sender: Some("alice@example.test".into()),
        post_date_utc: Some(1_797_163_200),
        declared_bytes: Some(128),
        article_number: 1,
        observed_at_utc: 1_797_163_200,
        filename: Some("cover.jpg".into()),
        content_type: ContentType::Photos,
        part_number: 1,
        total_parts: 1,
        range_start: 0,
        range_end: 128,
    };
    let c1 = catalog
        .ingest_crawl_batch(
            epoch_id,
            1,
            1,
            "processed",
            std::slice::from_ref(&first_cover),
        )
        .unwrap();
    assert_eq!(c1.inserted, 1);
    assert_eq!(c1.ignored, 0);

    // Exact replay (SRL-003) inserts 0 rows cleanly.
    let replay = catalog
        .ingest_crawl_batch(epoch_id, 1, 1, "processed", &[first_cover])
        .unwrap();
    assert_eq!(replay.inserted, 0);
    assert_eq!(replay.ignored, 1);

    // Second single-part cover.jpg on a later run gets its own fresh file_id instead of colliding.
    let second_cover = CrawlCandidate {
        message_id: Some("<cover-2@example.test>".into()),
        raw_subject: "Album Two - cover.jpg [1/1]".into(),
        base_subject: "Album Two - cover.jpg".into(),
        sender: Some("bob@example.test".into()),
        post_date_utc: Some(1_797_163_205),
        declared_bytes: Some(256),
        article_number: 2,
        observed_at_utc: 1_797_163_205,
        filename: Some("cover.jpg".into()),
        content_type: ContentType::Photos,
        part_number: 1,
        total_parts: 1,
        range_start: 0,
        range_end: 256,
    };
    let c2 = catalog
        .ingest_crawl_batch(epoch_id, 2, 2, "unresolved", &[second_cover])
        .unwrap();
    assert_eq!(c2.inserted, 1);

    // Unresolved range is queued for targeted retry while forward crawl resumes past recorded range_end.
    assert_eq!(
        catalog.list_unresolved_ranges(epoch_id, 8).unwrap(),
        vec![(2, 2)]
    );
    assert_eq!(catalog.next_new_crawl_start(epoch_id).unwrap(), Some(3));

    // Filename-less multi-part post coalesces across separate ingest_crawl_batch calls via base_subject.
    let anon_p1 = CrawlCandidate {
        message_id: Some("<anon-1@example.test>".into()),
        raw_subject: "Mystery Post Without Ext yEnc [1/2]".into(),
        base_subject: "Mystery Post Without Ext".into(),
        sender: Some("anon@example.test".into()),
        post_date_utc: Some(1_797_163_210),
        declared_bytes: Some(64),
        article_number: 2,
        observed_at_utc: 1_797_163_210,
        filename: None,
        content_type: ContentType::Unidentified,
        part_number: 1,
        total_parts: 2,
        range_start: 0,
        range_end: 64,
    };
    // Article 2 already processed; test coalescing using articles 3 & 4 across two runs.
    let anon_p1 = CrawlCandidate {
        article_number: 3,
        ..anon_p1
    };
    catalog
        .ingest_crawl_batch(epoch_id, 2, 3, "processed", &[anon_p1])
        .unwrap();
    assert!(
        catalog
            .list_unresolved_ranges(epoch_id, 8)
            .unwrap()
            .is_empty()
    );
    assert_eq!(catalog.next_new_crawl_start(epoch_id).unwrap(), Some(4));

    let anon_p2 = CrawlCandidate {
        message_id: Some("<anon-2@example.test>".into()),
        raw_subject: "Mystery Post Without Ext yEnc [2/2]".into(),
        base_subject: "Mystery Post Without Ext".into(),
        sender: Some("anon@example.test".into()),
        post_date_utc: Some(1_797_163_211),
        declared_bytes: Some(64),
        article_number: 4,
        observed_at_utc: 1_797_163_211,
        filename: None,
        content_type: ContentType::Unidentified,
        part_number: 2,
        total_parts: 2,
        range_start: 0,
        range_end: 64,
    };
    catalog
        .ingest_crawl_batch(epoch_id, 4, 4, "processed", &[anon_p2])
        .unwrap();

    let joined_file_id: i64 = catalog
        .lock()
        .unwrap()
        .conn
        .query_row(
            "SELECT fs.file_id FROM file_segments fs
             JOIN article_locations al ON al.article_id = fs.article_id
             WHERE al.epoch_id = ?1 AND al.article_number = 4",
            [epoch_id.get()],
            |r| r.get(0),
        )
        .unwrap();
    let seg_count: i64 = catalog
        .lock()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM file_segments WHERE file_id = ?1",
            [joined_file_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seg_count, 2);

    // `mark_file_reconstructed` rejects conflicting BLAKE3 digest for a structurally_complete file.
    let fid = FileId::new(joined_file_id).unwrap();
    catalog
        .mark_file_reconstructed(fid, "aaaa", 128, "structurally_complete", "available")
        .unwrap();
    assert!(
        catalog
            .mark_file_reconstructed(fid, "bbbb", 128, "structurally_complete", "available")
            .is_err()
    );

    // Reopening a DB with schema_migrations version > 2 must fail closed.
    catalog
        .lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO schema_migrations VALUES (99, 'future_schema', unixepoch())",
            [],
        )
        .unwrap();
    drop(catalog);
    assert!(SqliteCatalog::open(&dir).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}
