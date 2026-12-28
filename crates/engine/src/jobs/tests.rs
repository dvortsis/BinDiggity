use super::crawl::{parse_binary_subject, parse_rfc5322_date_utc};
use super::*;
use crate::catalog::CrawlCandidate;
use crate::catalog::test_support::unique_temp_dir;
use bindiggity_contracts::{ContentType, FileId};

#[test]
fn durable_job_lifecycle_crash_reconciliation_and_dedupe() {
    let dir = unique_temp_dir("jobs");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&catalog);

    crate::catalog::test_support::seed_epoch(&catalog);
    catalog
        .ingest_batch(&crate::catalog::generate_synthetic_corpus(0, 1))
        .unwrap();

    // Enqueue with dedupe_key prevents duplicate active jobs.
    let j1 = store
        .enqueue(
            JobKind::HeaderCrawl,
            r#"{"group_name":"alt.binaries.test","group_id":"1","epoch_id":"1"}"#,
            Some("crawl:1"),
            3,
        )
        .unwrap();
    let j1_dup = store
        .enqueue(
            JobKind::HeaderCrawl,
            r#"{"group_name":"alt.binaries.test","group_id":"1","epoch_id":"1"}"#,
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
            r#"{"group_name":"alt.binaries.test","group_id":"1","epoch_id":"1"}"#,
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

    assert!(!store.retry(j1).unwrap());
    assert!(store.retry(j2).unwrap());
    let retry = store.get(j2).unwrap().unwrap();
    assert_eq!(retry.state, JobState::Queued);
    assert_eq!((retry.attempts, retry.progress_done), (0, 0));
    assert!(retry.failure_class.is_none() && retry.last_error.is_none());
    assert!(!store.retry(j2).unwrap());
    assert!(store.retry(j3).unwrap());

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

/// F-006: only the `(part/total)` after the filename counts article parts. File
/// indexes stay in the base subject, where grouping reads them.
#[test]
fn binary_subject_parser_separates_file_index_from_part_marker() {
    // (subject, part/total, filename, base subject)
    let cases = [
        (
            r#"Trip [03/12] - "beach.jpg" yEnc (2/5)"#,
            (2, 5),
            Some("beach.jpg"),
            r#"Trip [03/12] - "beach.jpg""#,
        ),
        // Marker glued to the filename, and a size after the marker.
        (
            r#"[3/12] "beach.jpg"(2/5)"#,
            (2, 5),
            Some("beach.jpg"),
            r#"[3/12] "beach.jpg""#,
        ),
        (
            r#""beach.jpg" yEnc (02/05) 734003"#,
            (2, 5),
            Some("beach.jpg"),
            r#""beach.jpg" 734003"#,
        ),
        // Parenthesised file index before the name; single-part post without a marker.
        (
            r#"Trip (3/12) "beach.jpg" yEnc (2/5)"#,
            (2, 5),
            Some("beach.jpg"),
            r#"Trip (3/12) "beach.jpg""#,
        ),
        (
            r#"Trip (3/12) "beach.jpg" yEnc"#,
            (1, 1),
            Some("beach.jpg"),
            r#"Trip (3/12) "beach.jpg""#,
        ),
        (
            r#"Trip "beach.jpg" yEnc (2/5) [3/12]"#,
            (2, 5),
            Some("beach.jpg"),
            r#"Trip "beach.jpg" [3/12]"#,
        ),
        (
            "Trip [3/12] beach.jpg",
            (1, 1),
            Some("beach.jpg"),
            "Trip [3/12] beach.jpg",
        ),
        // Pre-yEnc posts close with the part marker.
        (
            "Trip beach.jpg [2/5]",
            (2, 5),
            Some("beach.jpg"),
            "Trip beach.jpg",
        ),
        ("Trip [2/5]", (1, 1), None, "Trip [2/5]"),
        // Bracketed parts directly after the keyword.
        (
            "Trip beach.jpg yEnc [2/5]",
            (2, 5),
            Some("beach.jpg"),
            "Trip beach.jpg",
        ),
        (
            "[3/12] beach.jpg yEnc [2/5]",
            (2, 5),
            Some("beach.jpg"),
            "[3/12] beach.jpg",
        ),
        // Obfuscated name: the index must survive to keep the files apart.
        (
            "[03/12] - a8f3 yEnc (1/50)",
            (1, 50),
            None,
            "[03/12] - a8f3",
        ),
        // Parts between the quoted name and the keyword.
        (
            r#"topgun1080p [01/01]  "7cb2.mp4" (3/3475) yEnc 2084455281 Bytes"#,
            (3, 3475),
            Some("7cb2.mp4"),
            r#"topgun1080p [01/01] "7cb2.mp4" 2084455281 Bytes"#,
        ),
        (
            r#"Trip (3/12) "beach.jpg"(2/5) - yEnc"#,
            (2, 5),
            Some("beach.jpg"),
            r#"Trip (3/12) "beach.jpg" -"#,
        ),
        (
            r#""NABNABNAB.7z.023" (3/140) yEnc"#,
            (3, 140),
            Some("NABNABNAB.7z.023"),
            r#""NABNABNAB.7z.023""#,
        ),
        (
            r#"x "DVD_09.ISO.055" (7/68) yEnc 48 Bytes"#,
            (7, 68),
            Some("DVD_09.ISO.055"),
            r#"x "DVD_09.ISO.055" 48 Bytes"#,
        ),
        // Without an extension, only if the subject gives the size of the whole file.
        (
            r#"a1a2 "a1a2" (3/1076) yEnc 739169567 Bytes"#,
            (3, 1076),
            None,
            r#"a1a2 "a1a2" 739169567 Bytes"#,
        ),
        (
            r#""Holiday 2009" (3/12) yEnc"#,
            (1, 1),
            None,
            r#""Holiday 2009" (3/12)"#,
        ),
        (
            r#""Holiday 2009" (3/12) yEnc 12 photos"#,
            (1, 1),
            None,
            r#""Holiday 2009" (3/12) 12 photos"#,
        ),
        // A counter after the keyword still wins, in either form.
        (
            r#""beach.jpg" (3/12) yEnc (2/5)"#,
            (2, 5),
            Some("beach.jpg"),
            r#""beach.jpg" (3/12)"#,
        ),
        (
            r#""beach.jpg" (3/12) yEnc [2/5]"#,
            (2, 5),
            Some("beach.jpg"),
            r#""beach.jpg" (3/12)"#,
        ),
        // Not directly after the name, not a counter, or no quoted name.
        (
            r#""beach.jpg" set (3/12) yEnc"#,
            (1, 1),
            Some("beach.jpg"),
            r#""beach.jpg" set (3/12)"#,
        ),
        (
            r#""beach.jpg" (new) (3/12) yEnc"#,
            (1, 1),
            Some("beach.jpg"),
            r#""beach.jpg" (new) (3/12)"#,
        ),
        (
            "beach.jpg (3/12) yEnc",
            (1, 1),
            Some("beach.jpg"),
            "beach.jpg (3/12)",
        ),
        // Part 0 is a description post, not a segment.
        ("Trip info (0/5)", (1, 1), None, "Trip info (0/5)"),
        ("Café (1/2", (1, 1), None, "Café (1/2"),
        (
            r#""film.r07" yEnc (1/9)"#,
            (1, 9),
            Some("film.r07"),
            r#""film.r07""#,
        ),
    ];
    for (subject, parts, filename, base) in cases {
        check(subject, parts, filename, base);
    }
}

/// The quoted text before `yEnc` is the filename also when the app does not know its type.
#[test]
fn binary_subject_parser_keeps_names_of_any_type_before_yenc() {
    for (subject, parts, filename, base) in [
        (
            r#"[5/6] - "a.jpg.sfv" yEnc (1/1)"#,
            (1, 1),
            Some("a.jpg.sfv"),
            r#"[5/6] - "a.jpg.sfv""#,
        ),
        (
            r#"Info "read me.nfo" - 1,2 KB - yEnc (1/3)"#,
            (1, 3),
            Some("read me.nfo"),
            r#"Info "read me.nfo" - 1,2 KB -"#,
        ),
        (
            r#""My Album" "track.mp3" yEnc (2/3)"#,
            (2, 3),
            Some("track.mp3"),
            r#""My Album" "track.mp3""#,
        ),
        (
            r#""film.mkv.001" yEnc"#,
            (1, 1),
            Some("film.mkv.001"),
            r#""film.mkv.001""#,
        ),
        // The type of the quoted file counts, not that of a file mentioned earlier.
        (
            r#"For film.mkv: "film.srt" yEnc (1/1)"#,
            (1, 1),
            Some("film.srt"),
            r#"For film.mkv: "film.srt""#,
        ),
        // Quoted, but not a filename.
        (
            r#""Some.Title" photo.jpg yEnc (1/2)"#,
            (1, 2),
            Some("photo.jpg"),
            r#""Some.Title" photo.jpg"#,
        ),
        (r#""a8f3b2" yEnc (1/50)"#, (1, 50), None, r#""a8f3b2""#),
        (r#""Vol. 2" yEnc (1/2)"#, (1, 2), None, r#""Vol. 2""#),
        (r#""...what?" yEnc (1/2)"#, (1, 2), None, r#""...what?""#),
        // Without the keyword a quotation can be anything.
        (
            r#"Re: "readme.txt" (1/2)"#,
            (1, 2),
            None,
            r#"Re: "readme.txt""#,
        ),
    ] {
        check(subject, parts, filename, base);
    }
    for name in ["show.ts", "show.m2ts", "clip.FLV", "clip.mpg", "disc.vob"] {
        let parsed = parse_binary_subject(&format!(r#"[2/9] - "{name}" yEnc (3/40)"#));
        assert_eq!(parsed.filename.as_deref(), Some(name));
        assert_eq!(parsed.content_type, ContentType::Videos, "{name}");
    }
    for (name, kind) in [
        ("Show.7z.001", ContentType::Archives),
        ("Show.7Z.1000", ContentType::Archives),
        ("Show.zip.002", ContentType::Archives),
        ("Show.7z.01", ContentType::Unidentified),
        ("Show.mkv.001", ContentType::Unidentified),
    ] {
        let parsed = parse_binary_subject(&format!(r#"[2/9] - "{name}" yEnc (3/40)"#));
        assert_eq!(parsed.filename.as_deref(), Some(name));
        assert_eq!(parsed.content_type, kind, "{name}");
    }
    let subtitles = parse_binary_subject(r#"For film.mkv: "film.srt" yEnc (1/1)"#);
    assert_eq!(subtitles.content_type, ContentType::Unidentified);
}

fn check(subject: &str, parts: (u32, u32), filename: Option<&str>, base: &str) {
    let parsed = parse_binary_subject(subject);
    assert_eq!((parsed.part_number, parsed.total_parts), parts, "{subject}");
    assert_eq!(parsed.filename.as_deref(), filename, "{subject}");
    assert_eq!(parsed.base_subject, base, "{subject}");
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

async fn crawl_sim(
    last: u64,
    connections: usize,
    invalid_ids: &[u64],
    fault: Option<bindiggity_nntp_sim::SimFault>,
) -> (bindiggity_nntp_sim::SimHandle, crate::nntp::Pool) {
    crawl_sim_of(1..=last, connections, invalid_ids, fault).await
}

const SIM_DATE: fn(u64) -> String = |_| "Sun, 13 Dec 2026 12:00:00 +0000".into();

async fn crawl_sim_of(
    numbers: impl IntoIterator<Item = u64>,
    connections: usize,
    invalid_ids: &[u64],
    fault: Option<bindiggity_nntp_sim::SimFault>,
) -> (bindiggity_nntp_sim::SimHandle, crate::nntp::Pool) {
    crawl_sim_dated(numbers, connections, invalid_ids, fault, SIM_DATE).await
}

async fn crawl_sim_dated(
    numbers: impl IntoIterator<Item = u64>,
    connections: usize,
    invalid_ids: &[u64],
    fault: Option<bindiggity_nntp_sim::SimFault>,
    date: fn(u64) -> String,
) -> (bindiggity_nntp_sim::SimHandle, crate::nntp::Pool) {
    use bindiggity_nntp_sim::{SimArticle, SimGroup};
    let name = "alt.binaries.test";
    let group = SimGroup {
        name: name.into(),
        articles: numbers
            .into_iter()
            .map(|n| {
                let article = SimArticle {
                    article_number: n,
                    message_id: if invalid_ids.contains(&n) {
                        "invalid".into()
                    } else {
                        format!("<{n}@example.org>")
                    },
                    subject: format!("photo-{n}.jpg"),
                    from: "poster".into(),
                    date: date(n),
                    declared_bytes: 100,
                    raw_body_lines: Vec::new(),
                };
                (n, article)
            })
            .collect(),
    };
    serve_sim(group, connections, fault).await
}

async fn serve_sim(
    group: bindiggity_nntp_sim::SimGroup,
    connections: usize,
    fault: Option<bindiggity_nntp_sim::SimFault>,
) -> (bindiggity_nntp_sim::SimHandle, crate::nntp::Pool) {
    use bindiggity_nntp_sim::{SimConfig, SimServer};
    let sim = SimServer::start(SimConfig {
        groups: [(group.name.clone(), group)].into(),
        fault,
        ..Default::default()
    })
    .await
    .unwrap();
    let pool = sim_pool(&sim, sim.addr.port(), connections);
    (sim, pool)
}

fn sim_pool(
    sim: &bindiggity_nntp_sim::SimHandle,
    port: u16,
    connections: usize,
) -> crate::nntp::Pool {
    use crate::nntp::{Endpoint, Pool};
    use bindiggity_contracts::ProviderEndpointId;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(sim.cert_der.clone().into()).unwrap();
    Pool::new(
        Endpoint {
            id: ProviderEndpointId(1),
            host: "127.0.0.1".into(),
            port,
            server_name: "localhost".into(),
            credentials: None,
            compress: false,
            roots,
        },
        std::num::NonZeroUsize::new(connections).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn initial_crawl_window_clamps_to_group_and_reports_each_chunk() {
    use super::crawl::{CrawlOptions, CrawlProgress, run_header_crawl_with_progress};
    use bindiggity_contracts::{EpochId, GroupId};
    let name = "alt.binaries.test";
    let (_sim, pool) = crawl_sim(10, 1, &[], None).await;
    let epoch = EpochId(1);
    for (window, first) in [(3, 8), (50_000, 1)] {
        let dir = unique_temp_dir("crawl_window");
        let catalog = SqliteCatalog::open(&dir).unwrap();
        crate::catalog::test_support::seed_epoch(&catalog);
        let mut events = Vec::new();
        let total = 11 - first;
        let summary = run_header_crawl_with_progress(
            &catalog,
            &pool,
            name,
            GroupId(1),
            epoch,
            2,
            None,
            CrawlOptions {
                initial_window: Some(window),
                ..Default::default()
            },
            |progress| events.push(progress),
        )
        .await
        .unwrap();

        let mut expected = vec![CrawlProgress {
            total,
            ..Default::default()
        }];
        for lo in (first..=10).step_by(2) {
            let hi = (lo + 1).min(10);
            let done = hi - first + 1;
            expected.push(CrawlProgress {
                done,
                total,
                scanned_articles: done as usize,
                inserted: done as usize,
                high_water: Some(hi),
                found: crate::catalog::Found {
                    posts: done,
                    unidentified: done,
                    ..Default::default()
                },
            });
        }
        assert_eq!(events, expected);
        assert_eq!(summary.inserted, total as usize);
        assert_eq!(catalog.next_new_crawl_start(epoch).unwrap(), Some(11));
        let stored_articles = catalog.lock().unwrap().conn
            .prepare("SELECT article_number FROM article_locations WHERE epoch_id = 1 ORDER BY article_number")
            .unwrap()
            .query_map([], |row| row.get::<_, i64>(0).map(|n| n as u64))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(stored_articles, (first..=10).collect::<Vec<_>>());
        drop(catalog);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cancelled_crawl_requires_original_group_name_and_active_epoch() {
    let dir = unique_temp_dir("crawl_retry_identity");
    let db = SqliteCatalog::open(&dir).unwrap();
    let (endpoint, group, epoch) = db
        .ensure_provider_group_epoch("one", "news.example", 563, "alt.original")
        .unwrap();
    // An older allocator may have left its settings behind the live rows.
    db.lock().unwrap().conn.execute("UPDATE settings SET effective_value_json='1' WHERE key IN ('monotonic_group_id_floor','monotonic_epoch_id_floor')",[]).unwrap();
    let store = JobStore(&db);
    let enqueue = |name: &str, epoch_id| {
        let payload = serde_json::json!({"group_id":group,"group_name":name,"epoch_id":epoch_id});
        let job = store
            .enqueue(JobKind::HeaderCrawl, &payload.to_string(), None, 1)
            .unwrap();
        store.cancel(job).unwrap();
        job
    };
    let wrong_name = enqueue("alt.different", epoch);
    assert!(matches!(
        store.retry(wrong_name),
        Err(ContractError::InvalidQuery(_))
    ));
    let old = enqueue("alt.original", epoch);
    db.lock()
        .unwrap()
        .conn
        .execute(
            "UPDATE numbering_epochs SET status='obsolete' WHERE epoch_id=?",
            [epoch.get()],
        )
        .unwrap();
    assert!(matches!(
        store.retry(old),
        Err(ContractError::InvalidQuery(_))
    ));
    let (_, active) = db
        .ensure_followed_newsgroup(endpoint, "alt.original", true)
        .unwrap();
    assert!(active.get() > epoch.get());
    let cancelled = enqueue("alt.original", active);
    db.execute_group_removal(group, false, false).unwrap();
    let (new_group, new_epoch) = db
        .ensure_followed_newsgroup(endpoint, "alt.original", true)
        .unwrap();
    assert!(new_group.get() > group.get() && new_epoch.get() > active.get());
    assert!(matches!(
        store.retry(cancelled),
        Err(ContractError::InvalidQuery(_))
    ));
    assert_eq!(
        store.get(cancelled).unwrap().unwrap().state,
        JobState::Cancelled
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn legacy_file_jobs_cannot_retry_against_reused_v4_file_ids() {
    let dir = unique_temp_dir("v4_reused_file");
    {
        let h = crate::catalog::test_support::open_v4_catalog(&dir);
        h.conn.execute_batch(r#"INSERT INTO files(file_id,display_filename,content_type,completeness,availability,created_revision)
            VALUES(1,'original.jpg','photos','unknown','unknown',1);
            INSERT INTO durable_jobs(kind,state,payload_json,created_at_utc,updated_at_utc) VALUES
            ('file_download','cancelled','{"file_id":"1"}',0,0),('file_retrieve','failed','{"file_id":"1"}',0,0);
            DELETE FROM files WHERE file_id=1;
            INSERT INTO files(file_id,display_filename,content_type,completeness,availability,created_revision)
            VALUES(1,'replacement.jpg','photos','unknown','unknown',2);"#).unwrap();
    }
    let db = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&db);
    for id in [JobId(1), JobId(2)] {
        assert!(
            matches!(store.retry(id),Err(ContractError::InvalidQuery(message)) if message=="legacy download job cannot be retried after upgrade; re-queue from Browse")
        );
    }
    let current = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":"1"}"#, None, 2)
        .unwrap();
    store.cancel(current).unwrap();
    drop(db);
    let db = SqliteCatalog::open(&dir).unwrap();
    assert!(JobStore(&db).retry(current).unwrap());
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unresolved_subranges_isolate_single_articles_and_clusters() {
    use super::crawl::isolate_unresolved_subranges as split;
    assert_eq!(split(100, 250, &[]), [(100, 250, "processed")]);
    assert_eq!(
        split(1, 3, &[2]),
        [
            (1, 1, "processed"),
            (2, 2, "unresolved"),
            (3, 3, "processed")
        ]
    );
    assert_eq!(
        split(1, 3, &[1, 2]),
        [(1, 2, "unresolved"), (3, 3, "processed")]
    );
    assert_eq!(
        split(100, 250, &[200, 151, 150, 150]),
        [
            (100, 149, "processed"),
            (150, 151, "unresolved"),
            (152, 199, "processed"),
            (200, 200, "unresolved"),
            (201, 250, "processed"),
        ]
    );
    assert_eq!(split(5, 10, &[6, 11]), [(5, 10, "unresolved")]);
    assert_eq!(
        split(u64::MAX, u64::MAX, &[u64::MAX]),
        [(u64::MAX, u64::MAX, "unresolved")]
    );
}

async fn crawl_options(
    db: &std::sync::Arc<SqliteCatalog>,
    pool: &crate::nntp::Pool,
    options: super::crawl::CrawlOptions,
) -> Result<super::crawl::CrawlSummary, ContractError> {
    super::crawl::run_header_crawl_with_progress(
        db,
        pool,
        "alt.binaries.test",
        bindiggity_contracts::GroupId(1),
        bindiggity_contracts::EpochId(1),
        4,
        None,
        options,
        |_| {},
    )
    .await
}

#[tokio::test]
async fn newest_posts_missing_from_a_server_are_read_once_more_later() {
    use super::crawl::CrawlOptions;
    let ranges = |db: &SqliteCatalog| -> Vec<(u64, u64, String)> {
        let db = db.lock().unwrap();
        db.conn
            .prepare("SELECT range_start,range_end,state FROM crawl_ranges ORDER BY range_start")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, i64>(1)? as u64,
                    r.get(2)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let later = |db: &SqliteCatalog| {
        db.lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE crawl_ranges SET updated_at_utc=updated_at_utc-3600",
                [],
            )
            .unwrap();
    };
    let dir = unique_temp_dir("newest-missing");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    // Lacks 2001-2100 for now. 3000 never existed.
    let behind = (1..=2_000).chain(2_101..=2_999).chain(3_001..=4_000);
    let (_behind, pool) = crawl_sim_of(behind, 2, &[], None).await;
    let first = crawl_options(&db, &pool, CrawlOptions::default())
        .await
        .unwrap();
    assert_eq!(first.inserted, 3_899);
    let state = |lo, hi, state: &str| (lo, hi, state.to_owned());
    assert_eq!(
        ranges(&db),
        [
            state(1, 2_000, "processed"),
            state(2_001, 2_100, "partial"),
            state(2_101, 2_999, "processed"),
            state(3_000, 3_000, "partial"),
            state(3_001, 4_000, "processed"),
        ]
    );

    let (_level, pool) = crawl_sim_of((1..=2_999).chain(3_001..=4_000), 2, &[], None).await;
    // Too early to ask again.
    let soon = crawl_options(&db, &pool, CrawlOptions::default())
        .await
        .unwrap();
    assert_eq!(soon.scanned_articles, 0);
    later(&db);
    let second = crawl_options(&db, &pool, CrawlOptions::default())
        .await
        .unwrap();
    assert_eq!((second.scanned_articles, second.inserted), (100, 100));
    assert!(ranges(&db).iter().all(|r| r.2 == "processed"));
    later(&db);
    let third = crawl_options(&db, &pool, CrawlOptions::default())
        .await
        .unwrap();
    assert_eq!(third.scanned_articles, 0);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn repeated_refreshes_cover_the_whole_group_within_their_limit() {
    use super::crawl::{CrawlOptions, Reached, UNCONFIRMED_CRAWL_LIMIT};
    let (sim, pool) = crawl_sim(100, 4, &[], None).await;
    let dir = unique_temp_dir("refresh");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    let refresh = CrawlOptions {
        initial_window: Some(10),
        catch_up: true,
        max_articles: Some(30),
        then_older: true,
        refuse_above: Some(UNCONFIRMED_CRAWL_LIMIT),
        ..Default::default()
    };
    // The newest posts first, then older ones with what is left of the limit.
    for (floor, reached) in [
        (71, Reached::More),
        (41, Reached::More),
        (11, Reached::More),
    ] {
        let done = crawl_options(&db, &pool, refresh).await.unwrap();
        assert_eq!(done.inserted, 30);
        assert_eq!(db.covered_ranges(epoch, 1, 100).unwrap(), [(floor, 100)]);
        let read = done.read_back.unwrap();
        assert_eq!(
            (read.reached, read.covered, read.articles),
            (reached, 101 - floor, 100)
        );
        assert!(read.oldest_post_utc.is_some());
    }
    drop((sim, pool));
    // New posts have arrived in the meantime. They come out of the same limit.
    let (_sim, pool) = crawl_sim(125, 4, &[], None).await;
    let done = crawl_options(&db, &pool, refresh).await.unwrap();
    assert_eq!(done.inserted, 30);
    assert_eq!(db.covered_ranges(epoch, 1, 125).unwrap(), [(6, 125)]);
    let done = crawl_options(&db, &pool, refresh).await.unwrap();
    assert_eq!(
        (done.inserted, done.read_back.unwrap().reached),
        (5, Reached::Start)
    );
    let done = crawl_options(&db, &pool, refresh).await.unwrap();
    assert_eq!(
        (done.scanned_articles, done.read_back.unwrap().reached),
        (0, Reached::Start)
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn reading_older_posts_fills_gaps_and_stops_at_the_keep_limit() {
    use super::crawl::{CrawlOptions, Reached, parse_rfc5322_date_utc};
    // One post a day from article 1 on, and one with a wrong date among the newest.
    let date = |n: u64| match n {
        390 => "Sun, 13 Dec 1998 12:00:00 +0000".to_owned(),
        n => format!("{} Jan {} 12:00:00 +0000", n % 28 + 1, 2000 + n / 28),
    };
    let (_sim, pool) = crawl_sim_dated(1..=400, 2, &[], None, date).await;
    let dir = unique_temp_dir("keep-limit");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    db.ingest_crawl_batch(epoch, 350, 370, "processed", &[])
        .unwrap();
    db.ingest_crawl_batch(epoch, 396, 400, "processed", &[])
        .unwrap();
    let limit = date(300);
    let refresh = CrawlOptions {
        initial_window: Some(10),
        catch_up: true,
        max_articles: Some(1_000),
        then_older: true,
        oldest_utc: parse_rfc5322_date_utc(&limit),
        ..Default::default()
    };
    let done = crawl_options(&db, &pool, refresh).await.unwrap();
    let read = done.read_back.unwrap();
    assert_eq!(read.reached, Reached::KeepLimit);
    let known = db.covered_ranges(epoch, 1, 400).unwrap();
    // Requests under way when the limit is reached are still stored.
    assert!(known.len() == 1 && known[0].1 == 400, "{known:?}");
    assert!((200..=300).contains(&known[0].0), "{known:?}");
    let all = CrawlOptions {
        oldest_utc: None,
        ..refresh
    };
    let done = crawl_options(&db, &pool, all).await.unwrap();
    assert_eq!(done.read_back.unwrap().reached, Reached::Start);
    assert_eq!(db.covered_ranges(epoch, 1, 400).unwrap(), [(1, 400)]);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn posts_removed_by_a_keep_limit_are_read_again_once_it_is_raised() {
    use super::crawl::{CrawlOptions, Reached};
    use crate::catalog::{RetentionCursor, RetentionStep, StepLimit};
    let (_sim, pool) = crawl_sim(100, 2, &[], None).await;
    let dir = unique_temp_dir("keep-raised");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let group = bindiggity_contracts::GroupId(1);
    let refresh = CrawlOptions {
        initial_window: Some(10),
        catch_up: true,
        max_articles: Some(1_000),
        then_older: true,
        ..Default::default()
    };
    let read = async || crawl_options(&db, &pool, refresh).await.unwrap();
    assert_eq!(read().await.inserted, 100);
    // Far enough ahead that every post is too old.
    let now = 4_000_000_000;
    for longer in [None, Some(20)] {
        db.set_retention(group, Some(10)).unwrap();
        let step = db
            .retention_step(group, RetentionCursor::default(), now, StepLimit::default())
            .unwrap();
        assert!(
            matches!(step, RetentionStep::Removed { articles: 100, .. }),
            "{step:?}"
        );
        // While the limit stands, and when it gets shorter, they stay away.
        db.set_retention(group, Some(5)).unwrap();
        assert_eq!(read().await.scanned_articles, 0);
        db.set_retention(group, longer).unwrap();
        let again = read().await;
        assert_eq!(again.inserted, 100);
        assert_eq!(again.read_back.unwrap().reached, Reached::Start);
    }
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_recrawl_adds_what_is_missing_and_leaves_removed_posts_alone() {
    use super::crawl::{CrawlOptions, CrawlSizing, estimate_header_crawl};
    use crate::catalog::Found;
    use bindiggity_contracts::{EpochId, GroupId};
    use bindiggity_nntp_sim::{SimArticle, SimGroup};
    let article = |n| SimArticle {
        article_number: n,
        message_id: format!("<{n}@example.org>"),
        subject: format!("photo-{n}.jpg"),
        from: "poster".into(),
        date: SIM_DATE(n),
        declared_bytes: 100_000,
        raw_body_lines: Vec::new(),
    };
    let group = SimGroup {
        name: "alt.binaries.test".into(),
        articles: (1..=100).map(|n| (n, article(n))).collect(),
    };
    let (_sim, pool) = serve_sim(group, 2, None).await;
    let dir = unique_temp_dir("recrawl");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let (group, epoch) = (GroupId(1), EpochId(1));
    // Posts removed on purpose, ones that are on record as read but were never stored, and one
    // whose type an earlier version did not know.
    db.ingest_crawl_batch(epoch, 1, 20, "pruned", &[]).unwrap();
    db.ingest_crawl_batch(epoch, 40, 49, "processed", &[])
        .unwrap();
    let untyped = CrawlCandidate {
        message_id: Some("<60@example.org>".into()),
        raw_subject: "photo-60.jpg".into(),
        base_subject: "photo-60.jpg".into(),
        sender: Some("poster".into()),
        post_date_utc: Some(1_797_163_200),
        declared_bytes: Some(100_000),
        article_number: 60,
        observed_at_utc: 1_797_163_200,
        filename: None,
        content_type: ContentType::Unidentified,
        part_number: 1,
        total_parts: 1,
        range_start: 0,
        range_end: 100,
    };
    db.ingest_crawl_batch(epoch, 60, 60, "processed", &[untyped])
        .unwrap();
    let photos = || {
        let groups = db.list_newsgroups_enriched().unwrap();
        let stats = groups[0].catalog_stats.clone().unwrap();
        (stats.photos, stats.unidentified)
    };

    let first = crawl_options(&db, &pool, CrawlOptions::default())
        .await
        .unwrap();
    let fresh = |photos| Found {
        posts: photos,
        photos,
        ..Default::default()
    };
    assert_eq!((first.scanned_articles, first.found), (69, fresh(69)));
    assert_eq!(photos(), (69, 1));
    let again = crawl_options(&db, &pool, CrawlOptions::default())
        .await
        .unwrap();
    assert_eq!(again.scanned_articles, 0, "everything counts as read");
    let part = &db.group_coverage(group).unwrap()[0];
    assert_eq!(
        (part.first_article, part.last_article, part.listed),
        (Some(1), Some(100), 100)
    );
    assert_eq!((part.read, part.unread, part.removed), (80, 0, 20));

    let recrawl = CrawlOptions {
        recrawl: true,
        ..Default::default()
    };
    let newest = CrawlOptions {
        initial_window: Some(15),
        ..recrawl
    };
    let done = crawl_options(&db, &pool, newest).await.unwrap();
    assert_eq!((done.scanned_articles, done.found), (15, Found::default()));
    let budget = std::time::Duration::from_secs(5);
    let size = estimate_header_crawl(
        &db,
        &pool,
        "alt.binaries.test",
        group,
        epoch,
        recrawl,
        budget,
    );
    let CrawlSizing::Done(size) = size.await.unwrap() else {
        panic!("no date to search");
    };
    assert_eq!((size.headers, size.catalog_bytes), (80, 0));
    let done = crawl_options(&db, &pool, recrawl).await.unwrap();
    assert_eq!(done.scanned_articles, 80);
    let found = Found {
        identified: 1,
        ..fresh(10)
    };
    assert_eq!(done.found, found);
    assert_eq!(photos(), (80, 0));
    let named: i64 = db
        .lock()
        .unwrap()
        .conn
        .query_row(
            "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'display_filename:\"photo-60.jpg\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(named, 1);

    // From where it stopped, and with nothing left to find.
    let rest = CrawlOptions {
        range_start: Some(91),
        ..recrawl
    };
    let done = crawl_options(&db, &pool, rest).await.unwrap();
    assert_eq!((done.scanned_articles, done.found), (10, Found::default()));
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn explicit_window_and_successive_backward_crawls() {
    use super::crawl::{CrawlDirection, CrawlOptions};
    let (_sim, pool) = crawl_sim(24, 4, &[], None).await;
    let dir = unique_temp_dir("backfill");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    db.ingest_crawl_batch(epoch, 19, 19, "processed", &[])
        .unwrap();
    let explicit = CrawlOptions {
        range_start: Some(17),
        range_end: Some(100),
        ..Default::default()
    };
    assert_eq!(
        crawl_options(&db, &pool, explicit).await.unwrap().inserted,
        7
    );
    assert_eq!(
        crawl_options(&db, &pool, explicit)
            .await
            .unwrap()
            .scanned_articles,
        0
    );
    let backward = CrawlOptions {
        direction: CrawlDirection::Backward,
        backfill_count: Some(5),
        ..Default::default()
    };
    for floor in [12, 7] {
        assert_eq!(
            crawl_options(&db, &pool, backward).await.unwrap().inserted,
            5
        );
        assert_eq!(db.covered_ranges(epoch, 1, 24).unwrap(), [(floor, 24)]);
    }
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn concurrent_crawl_repairs_gaps_releases_leases_and_aggregates_reasons() {
    use crate::catalog::test_support::count;
    use crate::nntp::OverviewUnresolvedReason::InvalidMessageId;
    let (_sim, pool) = crawl_sim(28, 4, &[2, 3, 12, 23], None).await;
    let dir = unique_temp_dir("pipeline");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    // A previous worker committed an upper chunk before the lower one finished.
    db.ingest_crawl_batch(epoch, 16, 19, "processed", &[])
        .unwrap();
    db.lock()
        .unwrap()
        .conn
        .execute_batch(
            "CREATE TEMP TABLE concurrency(n INTEGER);
        CREATE TEMP TRIGGER track_leases AFTER INSERT ON crawl_range_leases BEGIN
          INSERT INTO concurrency SELECT count(*) FROM crawl_range_leases;
        END;",
        )
        .unwrap();
    let watched = pool.clone();
    let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = finished.clone();
    let least_spare = tokio::spawn(async move {
        let mut least = usize::MAX;
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            least = least.min(watched.spare());
            tokio::task::yield_now().await;
        }
        least
    });
    let summary = crawl_options(&db, &pool, Default::default()).await.unwrap();
    finished.store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(
        (summary.inserted, summary.unresolved, summary.high_water),
        (20, 4, Some(28))
    );
    assert_eq!(summary.unresolved_stats.by_reason[&InvalidMessageId], 4);
    assert_eq!(summary.unresolved_stats.samples.len(), 4);
    // Three workers ran side by side and never took the fourth connection.
    assert!(count(&db, "SELECT max(n) FROM concurrency") >= 3);
    assert_eq!(least_spare.await.unwrap(), 1);
    assert_eq!(count(&db, "SELECT count(*) FROM crawl_range_leases"), 0);
    assert_eq!(db.covered_ranges(epoch, 1, 28).unwrap(), [(1, 28)]);
    let mut bad = db.list_unresolved_ranges(epoch, 8).unwrap();
    bad.sort_unstable();
    assert_eq!(bad, [(2, 3), (12, 12), (23, 23)]);
    let replay = crawl_options(&db, &pool, Default::default()).await.unwrap();
    assert_eq!((replay.scanned_articles, replay.unresolved), (0, 4));
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn restart_drops_the_leases_of_a_killed_crawl() {
    use crate::catalog::test_support::count;
    let (_sim, pool) = crawl_sim(24, 4, &[], None).await;
    let dir = unique_temp_dir("killed_crawl");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    // Killed with the newest chunk in flight.
    assert!(db.claim_crawl_lease(epoch, 21, 24, "dead", 600).unwrap());
    JobStore(&db).reconcile_interrupted_jobs().unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM crawl_range_leases"), 0);
    let summary = crawl_options(&db, &pool, Default::default()).await.unwrap();
    assert_eq!((summary.inserted, summary.high_water), (24, Some(24)));
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Copy the database and its log as a kill would leave them at this instant.
fn snapshot_catalog(db: &SqliteCatalog, live: &std::path::Path, dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    // The writer lock keeps the two files consistent with each other.
    let _writer = db.lock().unwrap();
    for name in ["catalog.db", "catalog.db-wal"] {
        std::fs::copy(live.join(name), dir.join(name)).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crawl_killed_at_any_moment_restarts_without_losing_a_range() {
    use super::crawl::{CrawlDirection, CrawlOptions, run_header_crawl_with_progress};
    use crate::catalog::test_support::count;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    const LAST: u64 = 120;
    let epoch = bindiggity_contracts::EpochId(1);
    let backward = CrawlOptions {
        direction: CrawlDirection::Backward,
        backfill_count: Some(LAST),
        ..Default::default()
    };
    for options in [CrawlOptions::default(), backward] {
        let (_sim, pool) = crawl_sim(LAST, 4, &[], None).await;
        let dir = unique_temp_dir("kill_points");
        let db = Arc::new(SqliteCatalog::open(&dir.join("live")).unwrap());
        crate::catalog::test_support::seed_epoch(&db);
        JobStore(&db)
            .enqueue(JobKind::HeaderCrawl, "{}", None, 3)
            .unwrap();
        JobStore(&db).claim_next().unwrap().unwrap();

        // One kill after planning and after every commit, plus as many as fit in
        // between, where leases are claimed and released.
        let kills = Arc::new(AtomicUsize::new(0));
        let snapshot = {
            let (db, dir, kills) = (db.clone(), dir.clone(), kills.clone());
            move || {
                let n = kills.fetch_add(1, Ordering::AcqRel);
                snapshot_catalog(&db, &dir.join("live"), &dir.join(n.to_string()));
            }
        };
        let done = Arc::new(AtomicBool::new(false));
        let between = std::thread::spawn({
            let (done, snapshot) = (done.clone(), snapshot.clone());
            move || {
                while !done.load(Ordering::Acquire) {
                    snapshot();
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        });
        let crawl = run_header_crawl_with_progress(
            &db,
            &pool,
            "alt.binaries.test",
            bindiggity_contracts::GroupId(1),
            epoch,
            4,
            None,
            options,
            |_| snapshot(),
        )
        .await;
        done.store(true, Ordering::Release);
        between.join().unwrap();
        crawl.unwrap();

        let (mut leased, mut partial) = (0, 0);
        for n in 0..kills.load(Ordering::Acquire) {
            let db = Arc::new(SqliteCatalog::open(&dir.join(n.to_string())).unwrap());
            leased += usize::from(count(&db, "SELECT count(*) FROM crawl_range_leases") > 0);
            let before = db.covered_ranges(epoch, 1, LAST).unwrap();
            partial += usize::from(!before.is_empty() && before != [(1, LAST)]);
            assert_eq!(JobStore(&db).reconcile_interrupted_jobs().unwrap(), 1);
            let restarted = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                crawl_options(&db, &pool, options),
            )
            .await;
            restarted.expect("restart waits for a dead crawl").unwrap();
            assert_eq!(
                db.covered_ranges(epoch, 1, LAST).unwrap(),
                [(1, LAST)],
                "kill {n}: had {before:?}"
            );
            assert_eq!(
                count(&db, "SELECT count(*) FROM article_locations"),
                LAST as i64,
                "kill {n}: had {before:?}"
            );
        }
        assert!(
            leased > 0 && partial > 0,
            "{leased} leased, {partial} partial"
        );
        // Windows cannot delete a file that this closure's catalog keeps open.
        drop(snapshot);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tokio::test]
async fn crawl_does_not_succeed_while_part_of_its_range_is_leased_elsewhere() {
    use super::crawl::{CrawlDirection, CrawlOptions};
    use std::time::Duration;
    let backward = CrawlOptions {
        direction: CrawlDirection::Backward,
        backfill_count: Some(24),
        ..Default::default()
    };
    for options in [CrawlOptions::default(), backward] {
        // One connection: the waiting crawl must hand it to the one it waits for.
        let (_sim, pool) = crawl_sim(24, 1, &[], None).await;
        let dir = unique_temp_dir("leased_elsewhere");
        let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
        crate::catalog::test_support::seed_epoch(&db);
        let epoch = bindiggity_contracts::EpochId(1);
        for (lo, hi) in [(9, 12), (21, 24)] {
            assert!(db.claim_crawl_lease(epoch, lo, hi, "other", 600).unwrap());
        }
        let crawl = tokio::spawn({
            let (db, pool) = (db.clone(), pool.clone());
            async move { crawl_options(&db, &pool, options).await }
        });
        let others = [(1, 8), (13, 20)];
        tokio::time::timeout(Duration::from_secs(20), async {
            while db.covered_ranges(epoch, 1, 24).unwrap() != others || pool.spare() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!crawl.is_finished());
        // The other crawl records one range and gives up on the other.
        db.ingest_crawl_batch(epoch, 9, 12, "processed", &[])
            .unwrap();
        for (lo, hi) in [(9, 12), (21, 24)] {
            assert!(db.release_crawl_lease(epoch, lo, hi, "other").unwrap());
        }
        let summary = tokio::time::timeout(Duration::from_secs(20), crawl)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(summary.inserted, 20);
        assert_eq!(db.covered_ranges(epoch, 1, 24).unwrap(), [(1, 24)]);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tokio::test]
async fn catching_up_continues_from_the_newest_article_and_leaves_older_gaps_to_backfill() {
    use super::crawl::{CrawlDirection, CrawlOptions};
    let (_sim, pool) = crawl_sim(120, 4, &[], None).await;
    let dir = unique_temp_dir("catch_up");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    let catch_up = CrawlOptions {
        initial_window: Some(8),
        catch_up: true,
        ..Default::default()
    };
    let scan = CrawlOptions {
        max_articles: Some(10),
        ..catch_up
    };
    let backward = CrawlOptions {
        direction: CrawlDirection::Backward,
        backfill_count: Some(50),
        ..Default::default()
    };
    let covered = |ranges: &[(u64, u64)]| {
        assert_eq!(db.covered_ranges(epoch, 1, 120).unwrap(), ranges);
    };
    // Old articles, then some newer ones: catching up must not fill between them.
    for (lo, hi) in [(1, 4), (61, 64)] {
        let range = CrawlOptions {
            range_start: Some(lo),
            range_end: Some(hi),
            ..Default::default()
        };
        crawl_options(&db, &pool, range).await.unwrap();
    }
    // A capped scan reads the oldest new articles, and the next one carries on.
    crawl_options(&db, &pool, scan).await.unwrap();
    covered(&[(1, 4), (61, 74)]);
    crawl_options(&db, &pool, scan).await.unwrap();
    covered(&[(1, 4), (61, 84)]);
    // An explicit window means the newest articles and nothing else.
    let newest = CrawlOptions {
        catch_up: false,
        ..catch_up
    };
    crawl_options(&db, &pool, newest).await.unwrap();
    covered(&[(1, 4), (61, 84), (113, 120)]);
    let idle = crawl_options(&db, &pool, catch_up).await.unwrap();
    assert_eq!(idle.scanned_articles, 0);
    // Older headers fill the gaps, newest first.
    crawl_options(&db, &pool, backward).await.unwrap();
    covered(&[(1, 4), (39, 120)]);
    crawl_options(&db, &pool, backward).await.unwrap();
    covered(&[(1, 120)]);
    drop(db);

    // With nothing on record, only the newest articles are read.
    for options in [catch_up, scan] {
        let dir = dir.join(if options == scan { "scan" } else { "manual" });
        let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
        crate::catalog::test_support::seed_epoch(&db);
        crawl_options(&db, &pool, options).await.unwrap();
        assert_eq!(db.covered_ranges(epoch, 1, 120).unwrap(), [(113, 120)]);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn oversized_crawls_are_refused_before_reading_and_scans_skip_a_huge_backlog() {
    use super::crawl::{CrawlOptions, CrawlSizing, UNCONFIRMED_CRAWL_LIMIT, estimate_header_crawl};
    use bindiggity_contracts::{EpochId, GroupId};
    // Few articles, but numbered like a group far over the limit.
    let last = UNCONFIRMED_CRAWL_LIMIT * 2;
    let (_sim, pool) = crawl_sim_of((1..=4).chain(last - 19..=last), 2, &[], None).await;
    let dir = unique_temp_dir("oversized");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = EpochId(1);
    let guarded = CrawlOptions {
        refuse_above: Some(UNCONFIRMED_CRAWL_LIMIT),
        ..Default::default()
    };
    let estimate = |options| {
        let (db, pool) = (&db, &pool);
        async move {
            let (group, budget) = ("alt.binaries.test", std::time::Duration::ZERO);
            match estimate_header_crawl(db, pool, group, GroupId(1), epoch, options, budget)
                .await
                .unwrap()
            {
                CrawlSizing::Done(estimate) => estimate,
                CrawlSizing::Searching(_) => panic!("no dates to look for"),
            }
        }
    };
    let full = estimate(guarded).await;
    assert_eq!((full.headers, full.confirmation_required), (last, true));
    let refused = crawl_options(&db, &pool, guarded).await.unwrap_err();
    assert!(matches!(&refused, ContractError::InvalidQuery(m) if m.contains("20000000 headers")));
    assert_eq!(db.covered_ranges(epoch, 1, last).unwrap(), []);

    // A custom range of very old articles leaves a backlog over the limit.
    let old = CrawlOptions {
        range_start: Some(1),
        range_end: Some(4),
        ..guarded
    };
    assert!(!estimate(old).await.confirmation_required);
    crawl_options(&db, &pool, old).await.unwrap();
    let catch_up = CrawlOptions {
        initial_window: Some(8),
        catch_up: true,
        ..guarded
    };
    assert_eq!(estimate(catch_up).await.headers, last - 4);
    assert!(crawl_options(&db, &pool, catch_up).await.is_err());
    let scan = CrawlOptions {
        max_articles: Some(10),
        ..catch_up
    };
    crawl_options(&db, &pool, scan).await.unwrap();
    assert_eq!(
        db.covered_ranges(epoch, 1, last).unwrap(),
        [(1, 4), (last - 7, last)]
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Every form in which an .nzb file is posted, with the name that it gets.
#[test]
fn nzb_files_are_recognised_however_their_subject_names_them() {
    use super::crawl::classify_subject;
    const SIZE: Option<u64> = Some(40_000);
    for (subject, name) in [
        (r#""Title.nzb" yEnc (1/1)"#, "Title.nzb"),
        (r#""MY TITLE.NZB" yEnc (1/3)"#, "MY TITLE.NZB"),
        (
            r#"[1/5] - "Title.mkv.nzb" yEnc (1/3) 12345"#,
            "Title.mkv.nzb",
        ),
        (r#""Title.nzb (more text)" yEnc (1/1)"#, "Title.nzb"),
        ("=?UTF-8?B?IlTDrXRsZS5uemIiIHlFbmMgKDEvMSk=?=", "Títle.nzb"),
        ("Title.nzb", "Title.nzb"),
        ("Title.nzb(1/1)", "Title.nzb"),
        ("(Title.nzb) (1/1)", "Title.nzb"),
        ("[My Title.Nzb] yEnc (1/1)", "My Title.Nzb"),
        ("<Title.nzb> (1/1)", "Title.nzb"),
        ("Here: Title.nzb; (1/1)", "Title.nzb"),
        ("Title.nzb. (1/1)", "Title.nzb"),
        ("Title.nzb_yEnc_(1/1)", "Title.nzb"),
        ("&quot;My Title.nzb&quot; yEnc (1/1)", "My Title.nzb"),
        ("“My Title.nzb” yEnc (1/1)", "My Title.nzb"),
        ("«Títle.nzb» yEnc (1/1)", "Títle.nzb"),
        // Posted under the subject of the file that it leads to.
        (
            r#"[1/2] - "film.mov" yEnc (~/9) - "film.nzb" (1/1) 9.9 MB yEnc"#,
            "film.nzb",
        ),
        (r#"Re: "Title.nzb" yEnc (1/1)"#, "Title.nzb"),
    ] {
        let parsed = classify_subject(subject, SIZE);
        assert_eq!(parsed.content_type, ContentType::Nzb, "{subject}");
        assert_eq!(parsed.filename.as_deref(), Some(name), "{subject}");
    }
    // The file is called nothing but `.nzb`. Its subject has to tell it from the others.
    for subject in [
        r#"(A title) [1/9] - ".nzb" yEnc (1/2)"#,
        r#"".NZB" yEnc (1/1)"#,
        ".nzb - 12 May 34 - A-Title 5 (1/1)",
    ] {
        let parsed = classify_subject(subject, SIZE);
        assert_eq!(parsed.content_type, ContentType::Nzb, "{subject}");
        assert_eq!(parsed.filename, None, "{subject}");
    }
    for (subject, kind) in [
        (r#""Title.nzb.gz" yEnc (1/1)"#, ContentType::Archives),
        (
            r#""Title .nzb.vol0+1.par2" yEnc (1/1)"#,
            ContentType::Archives,
        ),
        ("(Title.nzb.rar) (1/1)", ContentType::Unidentified),
        (r#"Title.nzb "photo.jpg" (1/1)"#, ContentType::Photos),
        (r#""Title nzb" yEnc (1/1)"#, ContentType::Unidentified),
        ("What is a .nzb file?", ContentType::Unidentified),
        ("Title.nzbx (1/1)", ContentType::Unidentified),
    ] {
        assert_eq!(
            classify_subject(subject, SIZE).content_type,
            kind,
            "{subject}"
        );
    }
    // An .nzb file is often as small as a reply. One that only quotes it is smaller still.
    let reply = r#"Re: Trains [1/1] "trains.nzb" yEnc (1/1)"#;
    for (bytes, kind) in [
        (2_900, ContentType::Unidentified),
        (5_800, ContentType::Nzb),
    ] {
        assert_eq!(classify_subject(reply, Some(bytes)).content_type, kind);
    }
}

#[tokio::test]
async fn text_replies_and_introductions_are_not_listed_as_photos() {
    use bindiggity_nntp_sim::{SimArticle, SimGroup};
    let posts = [
        // (subject, bytes, listed as a photo)
        (r#"Re: Trains - "engine.jpg" yEnc (1/1)"#, 2_100, false),
        ("RE: Trains engine.jpg", 1_400, false),
        ("AW: Trains engine.jpg (1/3)", 3_000, false),
        ("Trains engine.jpg (0/1)", 900, false),
        (r#"Trains "engine.jpg" yEnc (00/12)"#, 5_000, false),
        (r#"Neon Saturn - "saturn.jpg"  yEnc"#, 1_159, false),
        // Real files, whatever their subject starts with.
        (r#"Neon Saturn - "small.jpg" yEnc"#, 2_400, true),
        (r#"Neon Saturn - "last.jpg" yEnc (9/9)"#, 900, true),
        (r#"Neon Saturn - "dot.gif" yEnc"#, 900, true),
        (r#"Re: Trains - "request1.jpg" yEnc (1/1)"#, 240_000, true),
        ("Re: Trains request2.jpg (1/2)", 390_000, true),
        ("Re: Trains request2.jpg (2/2)", 2_000, true),
        ("Trains thumbnail.jpg (1/1)", 3_000, true),
        ("Trains whole.jpg (0/1)", 180_000, true),
        // A file index of zero is not a part.
        (r#"Trains (0/4) "index.jpg" yEnc (1/1)"#, 4_000, true),
        ("Regatta: boats.jpg (1/1)", 4_000, true),
    ];
    let articles = posts
        .iter()
        .zip(1..)
        .map(|(&(subject, bytes, _), n)| {
            let article = SimArticle {
                article_number: n,
                message_id: format!("<{n}@example.org>"),
                subject: subject.into(),
                from: format!("poster{n}"),
                date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                declared_bytes: bytes,
                raw_body_lines: Vec::new(),
            };
            (n, article)
        })
        .collect();
    let group = SimGroup {
        name: "alt.binaries.test".into(),
        articles,
    };
    let (_sim, pool) = serve_sim(group, 2, None).await;
    let dir = unique_temp_dir("text_posts");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    crawl_options(&db, &pool, Default::default()).await.unwrap();
    for ((subject, _, photo), n) in posts.iter().zip(1..) {
        let (kind, name): (String, String) = db
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT f.content_type,f.display_filename FROM files f
                 JOIN file_segments s USING(file_id) JOIN article_locations l USING(article_id)
                 WHERE l.article_number=?",
                [n],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(kind == "photos", *photo, "{subject}: {kind}");
        // Still listed under its name, so nothing disappears.
        let named = subject.split([' ', '"']).any(|word| word == name);
        assert!(named && name.contains('.'), "{subject}: {name}");
    }
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn date_windows_find_their_articles_despite_wrong_dates_and_holes() {
    use super::crawl::{CrawlOptions, CrawlSizing, estimate_header_crawl};
    use bindiggity_contracts::{EpochId, GroupId};
    // Ten articles an hour from 1 December 2026, with some nonsense dates and a
    // large expired stretch.
    const START: i64 = 1_796_083_200;
    const HOUR: i64 = 3600;
    fn date(n: u64) -> String {
        if n.is_multiple_of(97) {
            return "Thu, 01 Jan 1998 00:00:00 +0000".into();
        }
        if n.is_multiple_of(89) {
            return "no date".into();
        }
        let minutes = n * 6;
        let (day, hour, minute) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
        format!("{:02} Dec 2026 {hour:02}:{minute:02}:00 +0000", day + 1)
    }
    let numbers = (1..=1_500).chain(4_500..=6_000);
    let (_sim, pool) = crawl_sim_dated(numbers, 2, &[], None, date).await;
    let dir = unique_temp_dir("dates");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = EpochId(1);
    let window = |since: Option<i64>, until: Option<i64>| CrawlOptions {
        since_utc: since.map(|h| START + h * HOUR),
        until_utc: until.map(|h| START + h * HOUR),
        ..Default::default()
    };
    let size = |options| {
        let (db, pool) = (&db, &pool);
        async move {
            // Without a budget every call makes one round and the next carries on.
            let (group, budget) = ("alt.binaries.test", std::time::Duration::ZERO);
            for _ in 0..15 {
                match estimate_header_crawl(db, pool, group, GroupId(1), epoch, options, budget)
                    .await
                    .unwrap()
                {
                    CrawlSizing::Done(e) => return (e.first_article, e.last_article),
                    CrawlSizing::Searching(share) => assert!((0.0..=1.0).contains(&share)),
                }
            }
            panic!("the search does not end");
        }
    };
    // Hour h starts at article 10h; the window reaches one hour past each end.
    // Dates that are wrong may only widen it, by up to about a thousand articles.
    for (since, until) in [(500, 520), (20, 40), (460, 470)] {
        let (first, last) = size(window(Some(since), Some(until))).await;
        let (first, last) = (first.unwrap() as i64, last.unwrap() as i64);
        assert!(
            (since * 10 - 1_010..=since * 10).contains(&first),
            "{since}: {first}"
        );
        assert!(
            (until * 10 - 1..=until * 10 + 1_010).contains(&last),
            "{until}: {last}"
        );
    }
    // A window inside the hole starts at the first article after it.
    let (first, _) = size(window(Some(300), None)).await;
    assert!(first.unwrap() > 1_490 && first.unwrap() <= 4_500);
    assert_eq!(
        size(window(Some(-900), Some(900))).await,
        (Some(1), Some(6_000))
    );
    assert_eq!(size(window(Some(700), None)).await, (None, None));

    let summary = crawl_options(&db, &pool, window(Some(590), None))
        .await
        .unwrap();
    assert!(
        (100..=1_110).contains(&summary.inserted),
        "{}",
        summary.inserted
    );
    assert_eq!(
        db.covered_ranges(epoch, 5_900, 6_000).unwrap(),
        [(5_900, 6_000)]
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn crawl_stops_at_the_catalog_size_limit_and_continues_once_it_is_raised() {
    use super::crawl::CrawlOptions;
    use crate::catalog::test_support::count;
    let (_sim, pool) = crawl_sim(3_000, 2, &[], None).await;
    let dir = unique_temp_dir("size_limit");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    let limited = |bytes| CrawlOptions {
        stop_at_catalog_bytes: Some(bytes),
        ..Default::default()
    };
    let empty = db.catalog_bytes().unwrap();
    let refused = crawl_options(&db, &pool, limited(empty)).await.unwrap_err();
    assert!(refused.to_string().contains("catalog size limit"));
    assert_eq!(count(&db, "SELECT count(*) FROM article_locations"), 0);

    let stopped = crawl_options(&db, &pool, limited(empty + 200_000)).await;
    assert!(
        stopped
            .unwrap_err()
            .to_string()
            .contains("catalog size limit")
    );
    let kept = count(&db, "SELECT count(*) FROM article_locations");
    assert!((1..3_000).contains(&kept), "{kept}");
    assert_eq!(count(&db, "SELECT count(*) FROM crawl_range_leases"), 0);
    // Commits may exceed the limit by one batch at most.
    assert!(db.catalog_bytes().unwrap() >= empty + 200_000);

    crawl_options(&db, &pool, limited(u64::MAX)).await.unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM article_locations"), 3_000);
    assert_eq!(db.covered_ranges(epoch, 1, 3_000).unwrap(), [(1, 3_000)]);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Forward to `target`, holding back every request for `delay` like a provider
/// that has to look for old headers. Counts the requests, handshakes included.
async fn slow_proxy(
    target: std::net::SocketAddr,
    delay: std::time::Duration,
) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let counter = counter.clone();
            tokio::spawn(async move {
                let server = tokio::net::TcpStream::connect(target).await.unwrap();
                let (mut from_client, mut to_client) = client.into_split();
                let (mut from_server, mut to_server) = server.into_split();
                let up = async {
                    let mut buf = vec![0; 16 * 1024];
                    while let Ok(n @ 1..) = from_client.read(&mut buf).await {
                        counter.fetch_add(1, Ordering::AcqRel);
                        tokio::time::sleep(delay).await;
                        if to_server.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                };
                let down = tokio::io::copy(&mut from_server, &mut to_client);
                tokio::select! { _ = up => {}, _ = down => {} }
            });
        }
    });
    (port, requests)
}

/// Live crawls ran at about 1,000 headers a second: the provider needs up to a
/// second per request, and requests of 500 headers spent all their time waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crawl_outgrows_a_provider_that_is_slow_to_answer_and_remembers_its_speed() {
    use super::crawl::{CrawlOptions, CrawlSizing, estimate_header_crawl};
    use bindiggity_contracts::{EpochId, GroupId, ProviderEndpointId};
    use std::{sync::atomic::Ordering, time::Duration};
    const LAST: u64 = 60_000;
    let (sim, direct) = crawl_sim(LAST, 4, &[], None).await;
    drop(direct);
    let (port, requests) = slow_proxy(sim.addr, Duration::from_millis(100)).await;
    let pool = sim_pool(&sim, port, 4);
    let dir = unique_temp_dir("slow_provider");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let options = CrawlOptions {
        grow_requests: true,
        ..Default::default()
    };
    let sizing = async || {
        let (group, budget) = ("alt.binaries.test", Duration::ZERO);
        let ids = (GroupId(1), EpochId(1));
        match estimate_header_crawl(&db, &pool, group, ids.0, ids.1, options, budget)
            .await
            .unwrap()
        {
            CrawlSizing::Done(estimate) => estimate,
            CrawlSizing::Searching(_) => panic!("no dates to look for"),
        }
    };
    let guess = sizing().await;
    assert_eq!((guess.seconds, guess.speed_measured), (60, false));

    let before = requests.load(Ordering::Acquire);
    let summary = super::crawl::run_header_crawl_with_progress(
        &db,
        &pool,
        "alt.binaries.test",
        GroupId(1),
        EpochId(1),
        500,
        None,
        options,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(summary.inserted as u64, LAST);
    assert_eq!(db.covered_ranges(EpochId(1), 1, LAST).unwrap(), [(1, LAST)]);
    // 120 requests of 500 headers without growing, plus a few to connect.
    let sent = requests.load(Ordering::Acquire) - before;
    assert!(sent < 60, "{sent} requests");
    // It left the last connection free and said that it could have used it.
    assert!(pool.shortages() > 0);
    let speed = db.crawl_speed(ProviderEndpointId(1)).unwrap().unwrap();
    assert!(speed > 1_000, "{speed}/s");
    assert!(sizing().await.speed_measured);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_raised_connection_limit_reaches_a_running_crawl_and_leaves_one_free() {
    use bindiggity_contracts::{EpochId, GroupId};
    use std::time::Duration;
    const LAST: u64 = 20_000;
    let (sim, direct) = crawl_sim(LAST, 4, &[], None).await;
    drop(direct);
    let (port, _) = slow_proxy(sim.addr, Duration::from_millis(50)).await;
    let pool = sim_pool(&sim, port, 4);
    pool.set_active_limit(2);
    let dir = unique_temp_dir("raised_limit");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let crawl = super::crawl::run_header_crawl_with_progress(
        &db,
        &pool,
        "alt.binaries.test",
        GroupId(1),
        EpochId(1),
        200,
        None,
        Default::default(),
        |_| {},
    );
    // Stands in for the automatic tuning: one step up for each reported shortage.
    let (mut most, mut before_raise) = (0, 0);
    let tuning = async {
        loop {
            let load = pool.load();
            assert!(load.active < load.active_limit, "one stays free: {load:?}");
            most = most.max(load.active);
            if load.active_limit == 2 {
                before_raise = most;
            }
            if load.active == load.active_limit - 1 && pool.shortages() > 0 {
                pool.set_active_limit((load.active_limit + 1).min(4));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let summary = tokio::select! {
        summary = crawl => summary.unwrap(),
        () = tuning => unreachable!(),
    };
    assert_eq!(summary.inserted as u64, LAST);
    assert_eq!((before_raise, most), (1, 3));
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn unattributable_line_keeps_the_chunk_retryable_and_stream_errors_release_leases() {
    use crate::catalog::test_support::count;
    use crate::nntp::OverviewUnresolvedReason::InvalidArticleNumber;
    use bindiggity_nntp_sim::SimFault;
    let epoch = bindiggity_contracts::EpochId(1);
    let dir = unique_temp_dir("unknown_overview");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let (_sim, pool) = crawl_sim(8, 3, &[3], Some(SimFault::InvalidLineInOverviewAtIndex(0))).await;
    let options = super::crawl::CrawlOptions {
        range_end: Some(4),
        ..Default::default()
    };
    let summary = crawl_options(&db, &pool, options).await.unwrap();
    assert_eq!(summary.unresolved_stats.by_reason[&InvalidArticleNumber], 1);
    assert_eq!(summary.unresolved, 2);
    assert_eq!(db.list_unresolved_ranges(epoch, 8).unwrap(), [(1, 4)]);
    let (_sim, pool) = crawl_sim(12, 4, &[], Some(SimFault::TruncatedMultilineBeforeDot)).await;
    let options = super::crawl::CrawlOptions {
        range_start: Some(5),
        ..Default::default()
    };
    assert!(crawl_options(&db, &pool, options).await.is_err());
    assert_eq!(count(&db, "SELECT count(*) FROM crawl_range_leases"), 0);
    assert_eq!(db.covered_ranges(epoch, 1, 12).unwrap(), [(1, 4)]);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_higher_priority_job_starts_first_and_equal_jobs_keep_their_order() {
    let catalog = SqliteCatalog::open(&unique_temp_dir("job_priority")).unwrap();
    let store = JobStore(&catalog);
    let add = |priority| {
        store
            .enqueue_with_priority(JobKind::GroupingRefresh, "{}", None, 1, priority)
            .unwrap()
    };
    let (low, first, second, high) = (add(-1), add(0), add(0), add(1));
    assert!(store.set_priority(second, 1).unwrap());
    let order: Vec<_> = std::iter::from_fn(|| store.claim_next().unwrap())
        .map(|job| job.job_id)
        .collect();
    assert_eq!(order, [second, high, first, low]);
    assert!(!store.set_priority(high, 0).unwrap());
}

/// Forward to `target`, cutting each connection once it has carried `limit` bytes
/// from the server.
async fn cutting_proxy(
    target: std::net::SocketAddr,
    limit: usize,
) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let cuts = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = cuts.clone();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let counter = counter.clone();
            tokio::spawn(async move {
                let server = tokio::net::TcpStream::connect(target).await.unwrap();
                let (mut client_read, mut client_write) = client.into_split();
                let (mut server_read, mut server_write) = server.into_split();
                let upload = tokio::io::copy(&mut client_read, &mut server_write);
                let download = async {
                    let mut left = limit;
                    let mut buffer = [0; 1024];
                    while left > 0 {
                        let n = server_read.read(&mut buffer).await.unwrap_or(0);
                        if n == 0
                            || client_write
                                .write_all(&buffer[..n.min(left)])
                                .await
                                .is_err()
                        {
                            return;
                        }
                        left -= n.min(left);
                    }
                    counter.fetch_add(1, Ordering::AcqRel);
                };
                tokio::select! { _ = upload => {}, _ = download => {} }
            });
        }
    });
    (port, cuts)
}

#[tokio::test]
async fn crawl_reconnects_after_dropped_connections_without_losing_articles() {
    use crate::nntp::{Endpoint, Pool};
    let (sim, _direct) = crawl_sim(600, 1, &[], None).await;
    let (port, cuts) = cutting_proxy(sim.addr, 12_000).await;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(sim.cert_der.clone().into()).unwrap();
    let pool = Pool::new(
        Endpoint {
            id: bindiggity_contracts::ProviderEndpointId(1),
            host: "127.0.0.1".into(),
            port,
            server_name: "localhost".into(),
            credentials: None,
            compress: false,
            roots,
        },
        std::num::NonZeroUsize::new(4).unwrap(),
    )
    .unwrap();
    let dir = unique_temp_dir("cut_crawl");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let summary = crawl_options(&db, &pool, Default::default()).await.unwrap();
    assert_eq!((summary.inserted, summary.unresolved), (600, 0));
    assert!(cuts.load(std::sync::atomic::Ordering::Acquire) >= 3);
    let epoch = bindiggity_contracts::EpochId(1);
    assert_eq!(db.covered_ranges(epoch, 1, 600).unwrap(), [(1, 600)]);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn reply_over_the_malformed_row_limit_is_split_instead_of_ending_the_crawl() {
    // 2,600 malformed rows exceed the 1,024 a single reply may carry.
    let bad: Vec<u64> = (101..=2_700).collect();
    let (_sim, pool) = crawl_sim(3_000, 3, &bad, None).await;
    let dir = unique_temp_dir("oversized_crawl");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    let summary = super::crawl::run_header_crawl_with_progress(
        &db,
        &pool,
        "alt.binaries.test",
        bindiggity_contracts::GroupId(1),
        epoch,
        5_000,
        None,
        Default::default(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((summary.inserted, summary.unresolved), (400, 2_600));
    assert_eq!(db.covered_ranges(epoch, 1, 3_000).unwrap(), [(1, 3_000)]);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A preview or download must get a connection while a crawl of a huge group runs.
#[tokio::test]
async fn crawl_hands_its_only_connection_to_a_waiting_user() {
    let (_sim, pool) = crawl_sim(2_000, 1, &[], None).await;
    let dir = unique_temp_dir("polite_crawl");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let progress = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let seen = progress.clone();
    let crawl = super::crawl::run_header_crawl_with_progress(
        &db,
        &pool,
        "alt.binaries.test",
        bindiggity_contracts::GroupId(1),
        bindiggity_contracts::EpochId(1),
        20,
        None,
        Default::default(),
        |p| seen.store(p.done, std::sync::atomic::Ordering::Release),
    );
    let user = async {
        while progress.load(std::sync::atomic::Ordering::Acquire) == 0 {
            tokio::task::yield_now().await;
        }
        drop(pool.acquire().await.unwrap());
        progress.load(std::sync::atomic::Ordering::Acquire)
    };
    let (summary, done_when_served) = tokio::join!(crawl, user);
    assert_eq!(summary.unwrap().inserted, 2_000);
    assert!(done_when_served < 2_000, "served only after the crawl");
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn progress_restores_attempts_and_busy_jobs_are_passed_over() {
    let dir = unique_temp_dir("patient_jobs");
    let db = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&db);
    let enqueue = || {
        store
            .enqueue(JobKind::GroupingRefresh, "{}", None, 2)
            .unwrap()
    };
    let (first, second) = (enqueue(), enqueue());
    let claim = |busy: &[JobId]| {
        store
            .claim_next_excluding(&[JobKind::GroupingRefresh], busy)
            .unwrap()
            .map(|job| (job.job_id, job.attempts))
    };
    assert_eq!(claim(&[first]), Some((second, 1)));
    assert_eq!(claim(&[first, second]), None);
    let fail = || {
        store
            .fail(first, FailureClass::TransientRemote, "outage")
            .unwrap()
    };
    // Without progress the limit of two attempts holds.
    assert_eq!(claim(&[]), Some((first, 1)));
    assert_eq!(fail(), JobState::Queued);
    assert_eq!(claim(&[]), Some((first, 2)));
    // Progress makes the count start over, so the next outage is the first again.
    store.restart_attempts(first).unwrap();
    assert_eq!(fail(), JobState::Queued);
    assert_eq!(claim(&[]), Some((first, 2)));
    // A job that only waits for its provider is not charged for it, however often.
    let last_error = || store.get(first).unwrap().unwrap().last_error;
    for _ in 0..5 {
        assert!(store.requeue(first, Some("no answer")).unwrap());
        assert_eq!(last_error().as_deref(), Some("no answer"));
        // What went wrong before says nothing about a job that runs again.
        assert_eq!(claim(&[]), Some((first, 2)));
        assert_eq!(last_error(), None);
    }
    assert_eq!(fail(), JobState::Failed);
    assert!(!store.requeue(first, None).unwrap());
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

/// EFM-002: contradictory numbers withhold their own range and nothing else.
#[tokio::test]
async fn renumbered_articles_withhold_only_their_chunk() {
    use crate::catalog::test_support::count;
    let (_sim, pool) = crawl_sim(12, 4, &[], None).await;
    let dir = unique_temp_dir("renumbered");
    let db = std::sync::Arc::new(SqliteCatalog::open(&dir).unwrap());
    crate::catalog::test_support::seed_epoch(&db);
    let epoch = bindiggity_contracts::EpochId(1);
    let mut old = crate::catalog::generate_synthetic_corpus(0, 1);
    old[0].epoch_id = epoch;
    old[0].article_number = 6;
    db.ingest_batch(&old).unwrap();
    for _ in 0..2 {
        crawl_options(&db, &pool, Default::default()).await.unwrap();
        assert_eq!(db.list_unresolved_ranges(epoch, 8).unwrap(), [(5, 8)]);
        // Eight new articles and the original owner of number 6.
        assert_eq!(count(&db, "SELECT count(*) FROM article_locations"), 9);
    }
    assert_eq!(count(&db, "SELECT count(*) FROM crawl_range_leases"), 0);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The downloads in the order in which they would start, with their priorities.
fn download_order(store: &JobStore<'_>) -> Vec<(i64, i64)> {
    let mut jobs = store.list().unwrap();
    jobs.retain(|job| {
        matches!(
            job.state,
            JobState::Queued | JobState::Running | JobState::Paused
        )
    });
    jobs.sort_by_key(|job| (-job.priority, job.queue_rank));
    jobs.iter()
        .map(|job| (job.job_id.get(), job.priority))
        .collect()
}

#[test]
fn downloads_start_in_the_order_the_user_gave_them() {
    use queue::QueuePlace::{Before, First, Last};
    let dir = unique_temp_dir("queue_order");
    let db = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&db);
    crate::catalog::test_support::seed_epoch(&db);
    db.ingest_batch(&crate::catalog::generate_synthetic_corpus(0, 1))
        .unwrap();
    let add = |priority| {
        store
            .enqueue_with_priority(
                JobKind::FileDownload,
                r#"{"file_id":"1"}"#,
                None,
                3,
                priority,
            )
            .unwrap()
    };
    let ids = || -> Vec<i64> { download_order(&store).iter().map(|job| job.0).collect() };
    let jobs: Vec<JobId> = (0..5).map(|_| add(0)).collect();
    let [a, b, c, d, e] = jobs[..] else { panic!() };
    assert_eq!(ids(), [1, 2, 3, 4, 5]);
    assert!(store.move_downloads(&[d, b], First).unwrap());
    assert_eq!(ids(), [2, 4, 1, 3, 5], "they keep their own order");
    assert!(!store.move_downloads(&[b, d], First).unwrap());
    store.move_downloads(&[b], Last).unwrap();
    assert_eq!(ids(), [4, 1, 3, 5, 2]);
    store.move_downloads(&[e], Before(a)).unwrap();
    assert_eq!(ids(), [4, 5, 1, 3, 2]);
    store.move_downloads(&[a, c], Before(c)).unwrap();
    assert_eq!(ids(), [4, 5, 1, 3, 2]);

    // A new one comes last, and an urgent one first. Moving across that border adapts it.
    let (f, urgent) = (add(0), add(1));
    assert_eq!(ids(), [7, 4, 5, 1, 3, 2, 6]);
    store.move_downloads(&[f], First).unwrap();
    store.move_downloads(&[urgent], Last).unwrap();
    assert_eq!(
        download_order(&store),
        [(6, 1), (4, 0), (5, 0), (1, 0), (3, 0), (2, 0), (7, 0)]
    );

    // A pause keeps the place, and so does the end of the application.
    let claim = || {
        store
            .claim_next_of_kind(JobKind::FileDownload)
            .unwrap()
            .unwrap()
            .job_id
    };
    assert!(store.pause(f).unwrap());
    assert_eq!((claim(), claim()), (d, e));
    assert_eq!(store.running_downloads().unwrap(), [d, e]);
    store.reconcile_interrupted_jobs().unwrap();
    assert_eq!(ids(), [6, 4, 5, 1, 3, 2, 7]);
    assert_eq!(store.get(f).unwrap().unwrap().state, JobState::Paused);
    assert_eq!(claim(), d);

    // One that ended meanwhile stood before all others.
    assert!(store.complete(d).unwrap());
    store.move_downloads(&[c], Before(d)).unwrap();
    assert_eq!(ids(), [3, 6, 5, 1, 2, 7]);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn many_downloads_change_in_one_step_and_ended_ones_leave_the_list() {
    use queue::QueueAction;
    let dir = unique_temp_dir("queue_changes");
    let db = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&db);
    crate::catalog::test_support::seed_epoch(&db);
    db.ingest_batch(&crate::catalog::generate_synthetic_corpus(0, 1))
        .unwrap();
    db.lock()
        .unwrap()
        .conn
        .execute("UPDATE files SET known_bytes=5000", [])
        .unwrap();
    let ids: Vec<JobId> = (0..4)
        .map(|_| {
            store
                .enqueue(JobKind::FileDownload, r#"{"file_id":"1"}"#, None, 3)
                .unwrap()
        })
        .collect();
    let crawl = store.enqueue(JobKind::HeaderCrawl, "{}", None, 3).unwrap();
    let state = |id| store.get(id).unwrap().unwrap().state;
    // The size is known before the first part, and stays until there is a better one.
    let size = |id| store.get(id).unwrap().unwrap().progress_total;
    assert_eq!(size(ids[0]), Some(5000));
    store.update_progress(ids[0], 0, None).unwrap();
    assert_eq!(size(ids[0]), Some(5000));

    let all = [&ids[..], &[crawl]].concat();
    assert_eq!(store.change_all(&all, QueueAction::Pause).unwrap(), ids);
    assert_eq!(state(crawl), JobState::Queued);
    assert_eq!(
        store.change_all(&ids[..2], QueueAction::Resume).unwrap(),
        ids[..2]
    );
    assert_eq!(
        store.change_all(&ids[1..3], QueueAction::Cancel).unwrap(),
        ids[1..3]
    );
    assert_eq!(
        ids.iter().map(|&id| state(id)).collect::<Vec<_>>(),
        [
            JobState::Queued,
            JobState::Cancelled,
            JobState::Cancelled,
            JobState::Paused
        ]
    );

    // A failed one goes on where it stopped.
    store.claim_next_of_kind(JobKind::FileDownload).unwrap();
    store.update_progress(ids[0], 2000, Some(4900)).unwrap();
    store
        .fail(ids[0], FailureClass::SourceAbsent, "gone")
        .unwrap();
    assert!(store.retry(ids[0]).unwrap());
    let again = store.get(ids[0]).unwrap().unwrap();
    assert_eq!(
        (again.progress_done, again.progress_total),
        (2000, Some(4900))
    );

    let ended = [JobState::Succeeded, JobState::Cancelled];
    let listed = || -> Vec<JobId> { store.list().unwrap().iter().map(|job| job.job_id).collect() };
    assert_eq!(store.clear(Some(&ids[..2]), &ended).unwrap(), 1);
    assert_eq!(listed(), [ids[0], ids[2], ids[3], crawl]);
    // What waits or runs is never cleared, whatever is asked for.
    let open = [JobState::Queued, JobState::Running, JobState::Cancelled];
    assert_eq!(store.clear(None, &open).unwrap(), 1);
    assert_eq!(listed(), [ids[0], ids[3], crawl]);
    let paused = [JobState::Paused];
    assert_eq!(store.clear(Some(&[ids[0]]), &paused).unwrap(), 0);
    assert_eq!(store.clear(None, &paused).unwrap(), 1);
    assert_eq!(listed(), [ids[0], crawl]);

    // The highest number is not given out again.
    let last = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":"1"}"#, None, 3)
        .unwrap();
    store.change_all(&[last], QueueAction::Cancel).unwrap();
    assert_eq!(store.clear(None, &ended).unwrap(), 1);
    assert!(!listed().contains(&last));
    let next = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":"1"}"#, None, 3)
        .unwrap();
    assert!(next > last);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_timed_pause_of_the_queue_ends_by_itself() {
    use queue::QueueSettings;
    let mut queue = QueueSettings::default();
    assert!(!queue.is_paused(100));
    queue.paused = true;
    assert!(queue.is_paused(i64::MAX));
    queue.paused_until_utc = Some(200);
    assert!(queue.is_paused(199) && !queue.is_paused(200));
}

/// A queue from before migration 0019, with work in every open state.
#[test]
fn an_upgraded_catalog_goes_on_with_its_old_queue() {
    use queue::QueuePlace;
    let dir = unique_temp_dir("queue_upgrade");
    {
        SqliteCatalog::make_older(&dir, 18)
            .execute_batch(
                r#"INSERT INTO durable_jobs(job_id,kind,state,payload_json,attempts,progress_done,
                    created_at_utc,updated_at_utc,priority)
                 VALUES(4,'file_download','queued','{"file_id":"1"}',0,0,1,1,0),
                       (5,'file_download','paused','{"file_id":"2"}',0,700,1,1,0),
                       (6,'file_download','running','{"file_id":"3"}',1,900,1,1,0),
                       (7,'file_download','queued','{"file_id":"4"}',0,0,1,1,1),
                       (8,'file_download','succeeded','{"file_id":"5"}',1,50,1,1,0);"#,
            )
            .unwrap();
    }
    let db = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&db);
    store.reconcile_interrupted_jobs().unwrap();
    assert_eq!(store.list().unwrap().len(), 5);
    assert_eq!(download_order(&store), [(7, 1), (4, 0), (5, 0), (6, 0)]);
    let paused = store.get(JobId(5)).unwrap().unwrap();
    assert_eq!(
        (paused.state, paused.progress_done),
        (JobState::Paused, 700)
    );
    let interrupted = store.get(JobId(6)).unwrap().unwrap();
    assert_eq!(
        (interrupted.state, interrupted.progress_done),
        (JobState::Queued, 900)
    );
    assert!(
        store
            .move_downloads(&[JobId(6)], QueuePlace::First)
            .unwrap()
    );
    let next = store.claim_next_of_kind(JobKind::FileDownload).unwrap();
    assert_eq!(next.unwrap().job_id, JobId(6));
    assert!(!store.queue_settings().unwrap().paused);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn many_downloads_are_queued_in_one_write_without_missing_or_doubled_ones() {
    let dir = unique_temp_dir("jobs_many");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    crate::catalog::test_support::seed_epoch(&catalog);
    catalog
        .ingest_batch(&crate::catalog::generate_synthetic_corpus(0, 3))
        .unwrap();
    let store = JobStore(&catalog);
    let download = |id| {
        let payload = format!(r#"{{"file_id":"{id}","dest_rel_path":"{id}.jpg"}}"#);
        (format!("dl:{id}"), payload)
    };
    let first = store.enqueue_downloads(&[download(2)], 0).unwrap();
    // The third file was removed from the catalog in the meantime.
    let wanted = [download(1), download(2), download(99), download(3)];
    let jobs = store.enqueue_downloads(&wanted, 1).unwrap();
    let keys: Vec<_> = jobs
        .iter()
        .filter_map(|j| j.dedupe_key.as_deref())
        .collect();
    assert_eq!(keys, ["dl:1", "dl:2", "dl:3"]);
    assert_eq!(jobs[1].job_id, first[0].job_id);
    assert!(jobs.iter().all(|job| job.state == JobState::Queued));
    assert_eq!(store.enqueue_downloads(&[], 0).unwrap().len(), 0);
    drop(catalog);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_job_ends_together_with_its_final_figures() {
    let dir = unique_temp_dir("job-end-figures");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&catalog);
    crate::catalog::test_support::seed_epoch(&catalog);
    let payload = r#"{"group_name":"alt.binaries.test","group_id":"1","epoch_id":"1"}"#;
    for (before, size, after) in [
        (Some((0, 252)), Some(240), 240),
        (Some((10, 252)), None, 252),
        (Some((300, 252)), None, 300),
        (Some((0, 252)), Some(0), 252),
        (None, None, 1),
    ] {
        let id = store
            .enqueue(JobKind::HeaderCrawl, payload, None, 3)
            .unwrap();
        assert!(!store.complete_in_full(id, size).unwrap());
        assert_eq!(store.claim_next().unwrap().unwrap().job_id, id);
        if let Some((done, total)) = before {
            store.update_progress(id, done, Some(total)).unwrap();
        }
        assert!(store.complete_in_full(id, size).unwrap());
        let job = store.get(id).unwrap().unwrap();
        assert_eq!(job.state, JobState::Succeeded);
        assert_eq!(job.progress_done, after);
        assert_eq!(job.progress_total, Some(after.min(252)));
        assert!(!store.complete_in_full(id, size).unwrap());
    }
}
