use super::*;
use crate::catalog::CrawlCandidate;
use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
use bindiggity_contracts::EpochId;

/// A header with the name and type that an earlier version gave it.
fn header(number: i64, subject: &str, name: Option<&str>, kind: ContentType) -> CrawlCandidate {
    let parsed = classify_subject(subject, Some(40_000));
    CrawlCandidate {
        message_id: Some(format!("<{number}@x>")),
        raw_subject: subject.into(),
        base_subject: parsed.base_subject,
        sender: Some("Poster".into()),
        post_date_utc: Some(1_700_000_000 + number),
        declared_bytes: Some(40_000),
        article_number: number,
        observed_at_utc: 1_700_000_000,
        filename: name.map(str::to_owned),
        content_type: kind,
        part_number: i64::from(parsed.part_number),
        total_parts: parsed.total_parts,
        range_start: 0,
        range_end: 40_000,
    }
}

/// The header as this version reads it.
fn now(number: i64, subject: &str) -> CrawlCandidate {
    let parsed = classify_subject(subject, Some(40_000));
    header(
        number,
        subject,
        parsed.filename.as_deref(),
        parsed.content_type,
    )
}

fn store(db: &SqliteCatalog, rows: &[CrawlCandidate]) {
    let (lo, hi) = (rows[0].article_number, rows[rows.len() - 1].article_number);
    db.ingest_crawl_batch(EpochId(1), lo as u64, hi as u64, "processed", rows)
        .unwrap();
}

/// Type, name, extension and number of parts of every file.
fn files(db: &SqliteCatalog) -> Vec<String> {
    let db = db.lock().unwrap();
    db.conn
        .prepare(
            "SELECT concat_ws(' ',content_type,coalesce(display_filename,'-'),coalesce(extension,'-'),
                    (SELECT count(*) FROM file_segments s WHERE s.file_id=f.file_id))
             FROM files f ORDER BY file_id",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// Moved and kept files.
fn run(db: &SqliteCatalog, limit: usize) -> (usize, usize) {
    let mut total = (0, 0);
    loop {
        let step = db.nzb_names_step(limit).unwrap();
        total = (total.0 + step.moved, total.1 + step.kept);
        if step.finished {
            return total;
        }
    }
}

#[test]
fn known_files_are_read_again_and_later_parts_join_them() {
    use ContentType::{Nzb, Photos, Unidentified, Videos};
    let dir = unique_temp_dir("nzb_names");
    let db = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&db);
    let both = r#""film.mov" yEnc (~/9) - "film.nzb" (1/1) yEnc"#;
    store(
        &db,
        &[
            header(1, r#"One - ".nzb" yEnc (1/2)"#, None, Unidentified),
            header(2, r#"Two - ".nzb" yEnc (1/2)"#, None, Unidentified),
            header(3, "(name.nzb) (1/2)", None, Unidentified),
            header(4, both, Some("film.mov"), Videos),
            header(5, "About nzb files", None, Unidentified),
            header(6, r#"For nzb "a.jpg" (1/1)"#, Some("a.jpg"), Photos),
            header(7, r#""good.nzb" yEnc (1/1)"#, Some("good.nzb"), Nzb),
            header(8, "Nothing (1/1)", None, Unidentified),
        ],
    );
    while !db.grouping_step(1_000).unwrap().finished {}

    assert_eq!(run(&db, 2), (4, 0));
    let expected = [
        "nzb - nzb 1",
        "nzb - nzb 1",
        "nzb name.nzb nzb 1",
        "nzb film.nzb nzb 1",
        "unidentified - - 1",
        "photos a.jpg jpg 1",
        "nzb good.nzb nzb 1",
        "unidentified - - 1",
    ];
    assert_eq!(files(&db), expected);
    for (sql, expected) in [
        ("SELECT file_count FROM group_file_counts WHERE kind=4", 5),
        ("SELECT count(*) FROM file_groups WHERE kind=4", 5),
        ("SELECT count(*) FROM file_groups", 8),
        (
            "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'display_filename : film'",
            1,
        ),
    ] {
        assert_eq!(count(&db, sql), expected, "{sql}");
    }
    db.lock()
        .unwrap()
        .conn
        .execute_batch("INSERT INTO files_fts(files_fts,rank) VALUES('integrity-check',1)")
        .unwrap();

    // It is done once. Parts that come later find their file, also when it has no name.
    assert_eq!(run(&db, 100), (0, 0));
    store(
        &db,
        &[
            now(9, r#"One - ".nzb" yEnc (2/2)"#),
            now(10, "(name.nzb) (2/2)"),
            now(11, r#"Two - ".nzb" yEnc (2/2)"#),
            now(12, r#"Three - ".nzb" yEnc (1/1)"#),
        ],
    );
    let files = files(&db);
    assert_eq!(
        files[..3],
        ["nzb - nzb 2", "nzb - nzb 2", "nzb name.nzb nzb 2"]
    );
    assert_eq!(files[8..], ["nzb - nzb 1"]);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn files_in_a_set_that_the_user_made_keep_their_type() {
    let dir = unique_temp_dir("nzb_names_sets");
    let db = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&db);
    let one = |n: i64| {
        let subject = format!("({n}.nzb) (1/1)");
        header(n, &subject, None, ContentType::Unidentified)
    };
    store(&db, &[one(1), one(2), one(3)]);
    db.lock()
        .unwrap()
        .conn
        .execute_batch(
            "INSERT INTO sets(set_id,title,content_type,user_confirmed,created_revision)
             VALUES(1,'Mine','unidentified',1,1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin,membership_revision)
             SELECT 1,file_id,file_id,'user_confirmed',1 FROM files WHERE file_id<=2;",
        )
        .unwrap();
    assert_eq!(run(&db, 100), (1, 2));
    assert_eq!(
        files(&db),
        [
            "unidentified - - 1",
            "unidentified - - 1",
            "nzb 3.nzb nzb 1"
        ]
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
