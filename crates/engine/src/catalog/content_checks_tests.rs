use super::*;
use crate::catalog::CrawlCandidate;
use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
use bindiggity_contracts::EpochId;

/// A header as the crawl reads it.
pub(in crate::catalog) fn header(number: i64, subject: &str, bytes: i64) -> CrawlCandidate {
    let parsed = classify_subject(subject.as_bytes(), u64::try_from(bytes).ok());
    CrawlCandidate {
        message_id: Some(format!("<{number}@x>")),
        raw_subject: subject.into(),
        base_subject: parsed.base_subject,
        sender: Some("Poster".into()),
        post_date_utc: Some(1_700_000_000 + number),
        declared_bytes: Some(bytes),
        article_number: number,
        observed_at_utc: 1_700_000_000,
        filename: parsed.filename,
        content_type: parsed.content_type,
        part_number: i64::from(parsed.part_number),
        total_parts: parsed.total_parts,
        range_start: 0,
        range_end: bytes,
    }
}

pub(in crate::catalog) fn store(db: &SqliteCatalog, rows: &[CrawlCandidate]) {
    let (lo, hi) = (rows[0].article_number, rows[rows.len() - 1].article_number);
    db.ingest_crawl_batch(EpochId(1), lo as u64, hi as u64, "processed", rows)
        .unwrap();
}

pub(in crate::catalog) fn search_all(db: &SqliteCatalog) {
    while !db.content_search_step(false).unwrap().finished {}
}

/// A made-up random name.
pub(in crate::catalog) fn random(number: u64) -> String {
    blake3::hash(&number.to_le_bytes()).to_hex()[..32].to_owned()
}

/// Files with the stage that they wait for, in the order of their IDs.
fn queue(db: &SqliteCatalog) -> Vec<(i64, Stage)> {
    let db = db.lock().unwrap();
    db.conn
        .prepare("SELECT file_id,stage FROM content_queue ORDER BY file_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, Stage::of(r.get(1)?).unwrap())))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn next(db: &SqliteCatalog, stages: &[Stage], limit: usize) -> Vec<i64> {
    let candidates = db.next_content_checks(stages, limit, &[]).unwrap();
    candidates.iter().map(|c| c.file.get()).collect()
}

fn waiting(db: &SqliteCatalog, stage: Stage) -> StageCounts {
    let stages = db.content_stages().unwrap();
    stages.into_iter().find(|(s, _)| *s == stage).unwrap().1
}

#[test]
fn only_files_that_can_be_told_something_about_wait_for_a_look() {
    let dir = unique_temp_dir("content_queue");
    let db = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&db);
    let name = random(1);
    let subjects = [
        (random(10), 60_000),                            // 1: as small as an NZB
        (random(11), 740_000),                           // 2: a full piece
        (random(12), 400_000),                           // 3: larger than most
        ("Good morning".to_owned(), 300),                // 4: a message
        (format!("\"{name}.par2\" yEnc (1/1)"), 30_000), // 5: list of a repair set
        (format!("\"{name}.vol00+01.par2\" yEnc (1/1)"), 90_000), // 6: repair data
        (format!("\"{name}.part01.rar\" yEnc (1/90)"), 740_000), // 7: first volume
        (format!("\"{name}.part02.rar\" yEnc (1/90)"), 740_000), // 8: another volume
        (
            "\"Trip to Oslo.part01.rar\" yEnc (1/90)".to_owned(),
            740_000,
        ), // 9: has a name
        ("\"Trip.nzb\" yEnc (1/1)".to_owned(), 30_000),  // 10: has a name
        (format!("\"{}.nzb\" yEnc (1/1)", random(13)), 30_000), // 11: an NZB without one
        (format!("\"{}\" yEnc (1/3)", random(14)), 740_000), // 12: a few parts
        (format!("\"{}\" yEnc (1/70)", random(15)), 740_000), // 13: many parts
        (format!("\"{}\" yEnc (2/3)", random(16)), 740_000), // 14: its start is missing
        (format!("\"{}.7z.001\" yEnc (1/9)", random(17)), 740_000), // 15: first volume
        ("\"photo.jpg\" yEnc (1/1)".to_owned(), 60_000), // 16: is a photo
        ("\"104.nzb\" yEnc (1/1)".to_owned(), 30_000),   // 17: an NZB with a number
        ("\".nzb\" yEnc (1/1)".to_owned(), 30_000),      // 18: an NZB with nothing else
    ];
    let rows: Vec<_> = (1..)
        .zip(&subjects)
        .map(|(number, (subject, bytes))| header(number, subject, *bytes))
        .collect();
    store(&db, &rows);
    assert!(!db.content_search().unwrap().finished);
    search_all(&db);
    let expected = [
        (1, Stage::Small),
        (3, Stage::Large),
        (5, Stage::Repair),
        (7, Stage::Volume),
        (11, Stage::Nzb),
        (12, Stage::Small),
        (13, Stage::Large),
        (15, Stage::Volume),
        (17, Stage::Nzb),
        (18, Stage::Nzb),
    ];
    assert_eq!(queue(&db), expected);
    assert_eq!(
        db.content_search().unwrap(),
        Search {
            finished: true,
            done: 1.0
        }
    );
    assert_eq!(waiting(&db, Stage::Small).waiting, 2);
    assert_eq!(waiting(&db, Stage::Small).waiting_bytes, 800_000);

    assert_eq!(next(&db, &Stage::ALL, 9), [18, 17, 11], "the best first");
    assert_eq!(
        next(&db, &[Stage::Small, Stage::Repair], 1),
        [12],
        "then the newest"
    );
    let first = &db
        .next_content_checks(&[Stage::Small], 9, &[FileId(12)])
        .unwrap()[..];
    assert_eq!(first[0].message_id.as_deref(), Some("<1@x>"));
    assert_eq!(first.len(), 1);

    // New files follow, and nothing is queued twice.
    store(&db, &[header(19, &random(20), 50_000)]);
    // Those that a crawl may still bring parts for wait until it is through.
    assert!(db.content_search_step(true).unwrap().finished);
    assert_eq!(queue(&db).len(), 10);
    search_all(&db);
    assert_eq!(queue(&db).len(), 11);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pieces_of_one_size_and_deleted_files_do_not_wait() {
    let dir = unique_temp_dir("content_pieces");
    let db = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&db);
    let mut rows: Vec<_> = (1..=20)
        .map(|n| header(n, &random(n as u64), 326_100 + n))
        .collect();
    rows.push(header(21, &random(21), 250_000));
    rows.push(header(22, &random(22), 25_000));
    store(&db, &rows);
    search_all(&db);
    assert_eq!(queue(&db), [(21, Stage::Large), (22, Stage::Small)]);
    {
        let mut handle = db.lock().unwrap();
        let tx = handle.conn.transaction().unwrap();
        tx.execute_batch(
            "DELETE FROM file_segments WHERE file_id=22; DELETE FROM files WHERE file_id=22;",
        )
        .unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(queue(&db).len(), 1);
    assert_eq!(waiting(&db, Stage::Small).waiting, 1, "not known yet");
    assert!(next(&db, &[Stage::Small], 5).is_empty());
    assert_eq!(waiting(&db, Stage::Small).waiting, 0);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn newsgroups_take_turns_and_one_without_finds_is_left_alone() {
    let dir = unique_temp_dir("content_groups");
    let db = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&db);
    let rows: Vec<_> = (1..=6)
        .map(|n| header(n, &random(n as u64), 9_000))
        .collect();
    store(&db, &rows);
    db.lock()
        .unwrap()
        .conn
        .execute_batch(
            "INSERT INTO newsgroups(group_id,group_name,followed) VALUES(2,'alt.binaries.other',1);
             UPDATE file_groups SET group_id=2 WHERE file_id<=2;",
        )
        .unwrap();
    search_all(&db);
    assert_eq!(next(&db, &[Stage::Small], 4), [6, 2, 5, 1]);

    let set = |sql: &str| db.lock().unwrap().conn.execute(sql, []).unwrap();
    set("UPDATE content_yield SET checked=1000 WHERE group_id=1");
    assert_eq!(next(&db, &[Stage::Small], 4), [2, 1]);
    let counts = waiting(&db, Stage::Small);
    assert_eq!(
        (counts.waiting, counts.left_out, counts.left_out_groups),
        (2, 4, 1)
    );
    // One find is enough to go on.
    set("UPDATE content_yield SET found=1 WHERE group_id=1");
    assert_eq!(next(&db, &[Stage::Small], 4).len(), 4);
    assert_eq!(count(&db, "SELECT sum(waiting) FROM content_yield"), 6);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saved_files_come_first_and_need_no_provider() {
    let dir = unique_temp_dir("content_saved");
    let db = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&db);
    let archive = format!("\"{}.part07.rar\" yEnc (1/90)", random(2));
    store(
        &db,
        &[
            header(1, &random(1), 50_000),
            header(2, &archive, 740_000),
            header(3, "\"Trip.zip\" yEnc (1/1)", 50_000),
        ],
    );
    search_all(&db);
    assert_eq!(queue(&db), [(1, Stage::Small)]);
    // Saved after the search has passed them.
    for file in 1..=3 {
        db.lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
                 VALUES(?1,'downloads/'||?1,'00',1,'finalized',0)",
                [file],
            )
            .unwrap();
    }
    search_all(&db);
    assert_eq!(queue(&db), [(1, Stage::Saved), (2, Stage::Saved)]);
    assert_eq!(waiting(&db, Stage::Small).waiting, 0);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn first_volumes_are_known_by_their_names() {
    for (name, first) in [
        ("a.rar", true),
        ("a.part1.rar", true),
        ("a.part001.RAR", true),
        ("a.part10.rar", false),
        ("a.part2.rar", false),
        ("a.r00", false),
        ("a.7z", true),
        ("a.7z.001", true),
        ("a.7z.011", false),
        ("a.zip.001", true),
        ("a.z01", false),
        ("a", false),
    ] {
        assert_eq!(is_first_volume(name), first, "{name}");
    }
}
