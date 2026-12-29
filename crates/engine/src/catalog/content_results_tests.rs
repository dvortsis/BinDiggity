use super::super::content_checks::tests::{header, random, search_all, store};
use super::*;
use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
use crate::nzb::summary::NzbSummary;
use crate::unscramble::contents::{Protected, Volume};

const DAY: i64 = 20_260_102;

fn contents(format: Format, title: Option<&str>, volume: Volume) -> Contents {
    Contents {
        format,
        title: title.map(str::to_owned),
        volume,
        nzb: None,
        protects: Vec::new(),
        head_md5: Some([format as u8; 16]),
    }
}

fn read(file: i64, contents: Contents) -> Checked {
    Checked {
        file: FileId(file),
        outcome: Outcome::Read {
            contents: Box::new(contents),
            in_post: None,
        },
    }
}

/// Type and name of every file.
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

fn sets(db: &SqliteCatalog) -> Vec<String> {
    let db = db.lock().unwrap();
    db.conn
        .prepare(
            "SELECT concat_ws(' ',s.content_type,s.title,count(*)) FROM sets s
             CROSS JOIN set_members m ON m.set_id=s.set_id GROUP BY s.set_id ORDER BY s.set_id",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// Search index, counts of newsgroups and foreign keys are still right.
fn assert_sound(db: &SqliteCatalog) {
    db.lock()
        .unwrap()
        .conn
        .execute_batch("INSERT INTO files_fts(files_fts,rank) VALUES('integrity-check',1)")
        .unwrap();
    for sql in [
        "SELECT count(*) FROM pragma_foreign_key_check",
        "SELECT count(*) FROM (SELECT group_id,kind,count(*) n FROM file_groups GROUP BY 1,2) g
         LEFT JOIN group_file_counts c USING(group_id,kind) WHERE c.file_count IS NOT g.n",
        "SELECT count(*) FROM (SELECT stage,group_id,waiting,(SELECT count(*) FROM content_queue q
         WHERE q.stage=y.stage AND q.group_id=y.group_id) n FROM content_yield y) WHERE waiting<>n",
    ] {
        assert_eq!(count(db, sql), 0, "{sql}");
    }
}

fn open(label: &str) -> (SqliteCatalog, std::path::PathBuf) {
    let dir = unique_temp_dir(label);
    let db = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&db);
    (db, dir)
}

#[test]
fn an_nzb_gets_its_type_and_title() {
    let (db, dir) = open("content_nzb");
    let parts = format!("\"{}\" yEnc", random(3));
    store(
        &db,
        &[
            header(1, &random(1), 50_000),
            header(2, &random(2), 60_000),
            header(3, &format!("{parts} (1/2)"), 740_000),
            header(4, &random(4), 70_000),
            header(5, &random(5), 80_000),
            header(6, &random(6), 90_000),
        ],
    );
    while !db.grouping_step(1_000).unwrap().finished {}
    search_all(&db);
    let nzb = |title: &str| {
        let mut found = contents(Format::Nzb, Some(title), Volume::Whole);
        found.nzb = Some(NzbSummary {
            title: Some(title.into()),
            category: Some("Travel".into()),
            has_password: true,
            files: Some(12),
            bytes: Some(3_000_000),
        });
        found
    };
    let checks = [
        read(1, nzb("Trip to Oslo")),
        read(2, contents(Format::Nzb, None, Volume::Whole)),
        read(3, nzb("Trip to Rome")),
        read(4, Contents::piece()),
        Checked {
            file: FileId(5),
            outcome: Outcome::Missing,
        },
        Checked {
            file: FileId(6),
            outcome: Outcome::Blocked,
        },
        // Deleted meanwhile.
        read(99, nzb("Nothing")),
    ];
    let changes = db.record_content_checks(&checks, DAY, 1_000).unwrap();
    assert_eq!((changes.changed, changes.nzb, changes.named), (3, 3, 2));
    assert_eq!(changes.finds.len(), 3);
    assert_eq!(
        files(&db),
        [
            "nzb Trip to Oslo.nzb nzb 1",
            "nzb - nzb 1",
            "nzb Trip to Rome.nzb nzb 1",
            "unidentified - - 1",
            "unidentified - - 1",
            "unidentified - - 1",
        ]
    );
    assert_sound(&db);
    let facts = db.content_facts(FileId(1)).unwrap().unwrap();
    assert_eq!((facts.found.as_deref(), facts.renamed), (Some("nzb"), true));
    assert_eq!(
        (facts.posted_name, facts.source.as_deref()),
        (None, Some("contents"))
    );
    assert_eq!(facts.details.unwrap()["files"], 12);
    assert_eq!(
        db.content_facts(FileId(4))
            .unwrap()
            .unwrap()
            .found
            .as_deref(),
        Some("piece")
    );
    assert_eq!(
        db.content_facts(FileId(5))
            .unwrap()
            .unwrap()
            .found
            .as_deref(),
        Some("missing")
    );
    assert!(db.content_facts(FileId(6)).unwrap().is_none());
    let expected = DayCounts {
        checked: 7,
        nzb: 3,
        archives: 0,
        named: 2,
        bytes: 1_000,
    };
    assert_eq!(db.content_day(DAY).unwrap(), expected);
    assert_eq!(db.content_day(DAY + 1).unwrap(), DayCounts::default());
    assert_eq!(db.content_total().unwrap(), expected);
    assert_eq!(db.recent_content_finds(5).unwrap().len(), 3);

    // Later parts and copies come under the names that were posted.
    store(
        &db,
        &[
            header(10, &format!("{parts} (2/2)"), 740_000),
            header(11, &format!("{parts} (2/2)"), 740_000),
        ],
    );
    let now = files(&db);
    assert_eq!(now[2], "nzb Trip to Rome.nzb nzb 2");
    assert_eq!(
        now.len(),
        7,
        "one more post with the same name is another file"
    );
    search_all(&db);
    assert_eq!(
        count(&db, "SELECT count(*) FROM content_queue WHERE file_id<=5"),
        0,
        "nothing is looked into twice"
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_copy_in_another_newsgroup_is_the_same_file() {
    let (db, dir) = open("content_copy");
    let subjects = [random(1), format!("\"{}\" yEnc (1/1)", random(2))];
    let rows = [
        header(1, &subjects[0], 50_000),
        header(2, &subjects[1], 50_000),
    ];
    store(&db, &rows);
    let found = |n| {
        read(
            n,
            contents(Format::Nzb, Some("Trip to Oslo"), Volume::Whole),
        )
    };
    db.record_content_checks(&[found(1), found(2)], DAY, 0)
        .unwrap();
    db.lock()
        .unwrap()
        .conn
        .execute_batch(
            "INSERT INTO newsgroups(group_id,group_name,followed) VALUES(2,'alt.binaries.other',1);
             INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
             VALUES(2,1,2,1,'active',1700000000);",
        )
        .unwrap();
    db.ingest_crawl_batch(bindiggity_contracts::EpochId(2), 1, 2, "processed", &rows)
        .unwrap();
    assert_eq!(files(&db).len(), 2);
    assert_eq!(
        count(&db, "SELECT count(*) FROM file_groups WHERE kind=4"),
        4
    );
    assert_sound(&db);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_volume_names_the_whole_archive() {
    let (db, dir) = open("content_volumes");
    let (name, other) = (random(1), random(2));
    let volume =
        |n: i64, ending: &str| header(n, &format!("\"{name}.{ending}\" yEnc (1/9)"), 740_000);
    store(
        &db,
        &[
            volume(1, "part01.rar"),
            volume(2, "part02.rar"),
            volume(3, "part03.rar"),
            volume(4, "vol00+01.par2"),
            header(5, &format!("\"{other}.part01.rar\" yEnc (1/9)"), 740_000),
            // Another post, although its name begins like the first.
            header(6, &format!("\"{name}.x.part01.rar\" yEnc (1/9)"), 740_000),
        ],
    );
    while !db.grouping_step(1_000).unwrap().finished {}
    assert_eq!(sets(&db).len(), 1);
    search_all(&db);
    let title = Some("Trip to Oslo");
    let changes = db
        .record_content_checks(
            &[read(1, contents(Format::Rar, title, Volume::Unknown))],
            DAY,
            0,
        )
        .unwrap();
    assert_eq!((changes.archives, changes.named), (1, 1));
    let mut named = 0;
    while let Some(step) = db.content_titles_step(DAY).unwrap() {
        named += step.named;
    }
    assert_eq!(named, 3);
    let expected = [
        "archives Trip to Oslo.part01.rar rar 1".to_owned(),
        "archives Trip to Oslo.part02.rar rar 1".to_owned(),
        "archives Trip to Oslo.part03.rar rar 1".to_owned(),
        "archives Trip to Oslo.vol00+01.par2 par2 1".to_owned(),
        format!("archives {other}.part01.rar rar 1"),
        format!("archives {name}.x.part01.rar rar 1"),
    ];
    assert_eq!(files(&db), expected);
    assert_eq!(sets(&db), ["archives trip to oslo part 3"]);
    assert_sound(&db);
    let facts = db.content_facts(FileId(2)).unwrap().unwrap();
    assert_eq!(facts.posted_name, Some(format!("{name}.part02.rar")));
    assert_eq!(
        (facts.found, facts.source.as_deref()),
        (None, Some("contents"))
    );

    // The second part of a volume, and a volume that comes later.
    store(
        &db,
        &[
            header(11, &format!("\"{name}.part02.rar\" yEnc (2/9)"), 740_000),
            volume(12, "part04.rar"),
        ],
    );
    assert_eq!(files(&db)[1], "archives Trip to Oslo.part02.rar rar 2");
    while !db.grouping_step(1_000).unwrap().finished {}
    search_all(&db);
    while db.content_titles_step(DAY).unwrap().is_some() {}
    assert_eq!(files(&db)[6], "archives Trip to Oslo.part04.rar rar 1");
    assert_eq!(sets(&db), ["archives trip to oslo part 4"]);
    assert_sound(&db);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn volumes_with_nothing_but_an_ending_do_not_share_a_title() {
    let (db, dir) = open("content_endings");
    store(
        &db,
        &[
            header(1, "\".part01.rar\" yEnc (1/1)", 740_000),
            header(2, "other post \".part02.rar\" yEnc (1/1)", 740_000),
        ],
    );
    let titled = |file, title| {
        let found = contents(Format::Rar, Some(title), Volume::Number(file as u64));
        read(file, found)
    };
    db.record_content_checks(&[titled(1, "Trip to Oslo")], DAY, 0)
        .unwrap();
    // Neither at once nor when the catalog is gone through again.
    search_all(&db);
    while db.content_titles_step(DAY).unwrap().is_some() {}
    assert_eq!(count(&db, "SELECT count(*) FROM content_titles"), 0);
    let first = "archives Trip to Oslo.part01.rar rar 1";
    assert_eq!(files(&db), [first, "archives .part02.rar rar 1"]);
    // Its own contents still name it.
    db.record_content_checks(&[titled(2, "Harbour walk")], DAY, 0)
        .unwrap();
    assert_eq!(
        files(&db),
        [first, "archives Harbour walk.part02.rar rar 1"]
    );
    assert_sound(&db);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_repair_file_names_files_that_were_all_posted_under_names_of_their_own() {
    let (db, dir) = open("content_repair");
    let rows: Vec<_> = (1..=3)
        .map(|n| {
            // Only the first one has something that can pass for a file name.
            let ending = if n == 1 { ".bin" } else { "" };
            let subject = format!("\"{}{ending}\" yEnc (1/90)", random(n as u64));
            header(n, &subject, 740_000)
        })
        .chain([header(4, &random(4), 20_000)])
        .collect();
    store(&db, &rows);
    search_all(&db);
    let volume = |file: i64| {
        let mut found = contents(Format::Rar, None, Volume::Unknown);
        found.head_md5 = Some([file as u8; 16]);
        read(file, found)
    };
    // One volume before the list is found, one after it, and one never.
    db.record_content_checks(&[volume(1)], DAY, 0).unwrap();
    assert_eq!(files(&db)[0], format!("archives {}.rar rar 1", random(1)));
    let mut list = contents(Format::Par2, Some("Trip to Oslo"), Volume::Whole);
    list.protects = (1..=3)
        .map(|n| Protected {
            head_md5: [n; 16],
            bytes: 50_000_000,
            name: format!("Trip to Oslo.part{n:02}.rar"),
        })
        .collect();
    let changes = db.record_content_checks(&[read(4, list)], DAY, 0).unwrap();
    assert_eq!((changes.archives, changes.named), (1, 2));
    db.record_content_checks(&[volume(2)], DAY, 0).unwrap();
    assert_eq!(
        files(&db),
        [
            "archives Trip to Oslo.part01.rar rar 1".to_owned(),
            "archives Trip to Oslo.part02.rar rar 1".to_owned(),
            "unidentified - - 1".to_owned(),
            "archives Trip to Oslo.par2 par2 1".to_owned(),
        ]
    );
    let facts = db.content_facts(FileId(1)).unwrap().unwrap();
    assert_eq!(
        facts.posted_name,
        Some(format!("{}.bin", random(1))),
        "not the name in between"
    );
    assert_eq!(facts.source.as_deref(), Some("repair"));
    assert_sound(&db);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn par2_names_scrambled_media_in_both_orders_only_when_enabled() {
    for enabled in [true, false] {
        let (db, dir) = open("par2_media");
        store(
            &db,
            &[
                header(1, &format!("\"{}.bin\" yEnc (1/2)", random(1)), 740_000),
                header(2, &random(2), 80_000),
                header(3, &random(3), 70_000),
                header(4, "\"Chosen.jpg\" yEnc (1/1)", 50_000),
                header(5, &random(5), 20_000),
            ],
        );
        let media = |id: u8, format| {
            let mut found = contents(format, None, Volume::Whole);
            found.head_md5 = Some([id; 16]);
            read(i64::from(id), found)
        };
        let record = |checks: &[Checked]| {
            db.record_content_checks_with_par2(checks, DAY, 0, enabled)
                .unwrap()
        };
        record(&[media(1, Format::Photo), media(3, Format::Other)]);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM content_checks WHERE head_md5 IS NOT NULL"
            ),
            if enabled { 2 } else { 0 }
        );
        let mut list = contents(Format::Par2, Some("Oslo"), Volume::Whole);
        list.protects = [
            ("Harbour.jpg", 80_000),
            ("Harbour.MKV", 80_000),
            ("Map.png", 70_000),
            ("Different.png", 50_000),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, bytes))| Protected {
            head_md5: [i as u8 + 1; 16],
            bytes,
            name: name.into(),
        })
        .collect();
        record(&[read(5, list)]);
        let changes = record(&[media(2, Format::Video), media(4, Format::Photo)]);
        assert_eq!(changes.archives, 0);
        let rows = files(&db);
        assert_eq!(rows[3], "photos Chosen.jpg jpg 1");
        if enabled {
            assert_eq!(
                &rows[..3],
                [
                    "photos Harbour.jpg jpg 1",
                    "videos Harbour.MKV mkv 1",
                    "photos Map.png png 1"
                ]
            );
            for id in 1..=3 {
                let facts = db.content_facts(FileId(id)).unwrap().unwrap();
                assert_eq!(facts.source.as_deref(), Some("repair"));
                assert!(facts.renamed);
            }
            assert_eq!(
                db.content_facts(FileId(1)).unwrap().unwrap().posted_name,
                Some(format!("{}.bin", random(1)))
            );
        } else {
            assert_eq!(rows[0], format!("unidentified {}.bin bin 1", random(1)));
            assert_eq!(&rows[1..3], ["unidentified - - 1", "unidentified - - 1"]);
        }
        assert_sound(&db);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn files_in_a_set_that_the_user_made_keep_their_type() {
    let (db, dir) = open("content_kept");
    store(&db, &[header(1, &random(1), 50_000)]);
    db.lock()
        .unwrap()
        .conn
        .execute_batch(
            "INSERT INTO sets(set_id,title,content_type,user_confirmed,membership_locked,created_revision)
             VALUES(1,'Mine','unidentified',1,1,1);
             INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin,membership_revision)
             VALUES(1,1,1,1,'user_confirmed',1);",
        )
        .unwrap();
    let found = contents(Format::Nzb, Some("Trip to Oslo"), Volume::Whole);
    let changes = db.record_content_checks(&[read(1, found)], DAY, 0).unwrap();
    assert_eq!((changes.changed, changes.kept), (0, 1));
    assert_eq!(files(&db), ["unidentified - - 1"]);
    let facts = db.content_facts(FileId(1)).unwrap().unwrap();
    assert_eq!(
        (facts.found.as_deref(), facts.renamed),
        (Some("nzb"), false)
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
