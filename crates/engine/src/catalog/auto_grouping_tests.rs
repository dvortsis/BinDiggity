use super::*;
use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
use bindiggity_contracts::{ContentType, SetId};

pub(in crate::catalog) const LLOYD: &str = "lloyd <vernonn@mail.com>";

pub(in crate::catalog) struct Fixture {
    dir: std::path::PathBuf,
    pub(in crate::catalog) db: SqliteCatalog,
    next: i64,
}

impl Fixture {
    pub(in crate::catalog) fn new(label: &str) -> Self {
        let dir = unique_temp_dir(label);
        let db = SqliteCatalog::open(&dir).unwrap();
        seed_epoch(&db);
        Self { dir, db, next: 1 }
    }

    fn run(&self, sql: &str) {
        self.db.lock().unwrap().conn.execute_batch(sql).unwrap();
    }

    pub(in crate::catalog) fn add(
        &mut self,
        kind: &str,
        sender: &str,
        subject: &str,
        name: &str,
    ) -> i64 {
        let id = self.next;
        self.next += 1;
        self.db
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO files(file_id,content_type,display_filename,normalized_subject,normalized_sender,
                    completeness,availability,created_revision) VALUES(?,?,?,?,?,'unknown','unknown',1)",
                params![id, kind, name, subject.to_lowercase(), sender],
            )
            .unwrap();
        id
    }

    /// Photos of one post, with the subjects of the screenshots.
    pub(in crate::catalog) fn post(&mut self, title: &str, names: &[&str]) -> Vec<i64> {
        names
            .iter()
            .map(|name| self.add("photos", LLOYD, &format!("{title} - {name}"), name))
            .collect()
    }

    pub(in crate::catalog) fn group(&self, limit: usize) -> bool {
        let mut changed = false;
        loop {
            let step = self.db.grouping_step(limit).unwrap();
            changed |= step.changed;
            if step.finished {
                return changed;
            }
        }
    }

    /// Key, title and members in order of every set.
    pub(in crate::catalog) fn sets(&self) -> Vec<(String, String, String)> {
        self.db
            .lock()
            .unwrap()
            .conn
            .prepare(
                "SELECT k.group_key,s.title,group_concat(m.file_id ORDER BY m.ordinal)
                 FROM sets s JOIN set_group_keys k USING(set_id) JOIN set_members m USING(set_id)
                 GROUP BY s.set_id ORDER BY k.group_key",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    pub(in crate::catalog) fn titles(&self) -> Vec<(String, String)> {
        self.sets().into_iter().map(|(_, t, m)| (t, m)).collect()
    }

    pub(in crate::catalog) fn set_of(&self, file: i64) -> SetId {
        let sql = format!("SELECT set_id FROM set_members WHERE file_id={file}");
        SetId(count(&self.db, &sql))
    }

    pub(in crate::catalog) fn close(self) {
        drop(self.db);
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}

pub(in crate::catalog) fn set(title: &str, members: &str) -> (String, String) {
    (title.into(), members.into())
}

#[test]
fn files_with_unrelated_names_join_by_their_shared_title() {
    let mut fx = Fixture::new("auto-title");
    fx.post(
        "elegant ladies retro",
        &[
            "1b60e76385b39cbe865cc41e8cb63d5d.jpg",
            "1-178.jpg",
            "1a.jpg",
            "1-17.jpg",
            "1_e7c26fc7-2182-4a2f-8b3e-f80b91e0ac8a_900x.jpg",
            "5c.jpg",
            "1-5.jpg",
            "b2126bba8836_083.jpg",
            "b2126bba8836_084.jpg",
        ],
    );
    // Another title, another sender and another type are other posts.
    fx.post("garden party", &["1b.jpg", "2b.jpg"]);
    fx.add("photos", "someone", "elegant ladies retro - 9.jpg", "9.jpg");
    fx.add("videos", LLOYD, "elegant ladies retro - a.mp4", "a.mp4");
    fx.add("videos", LLOYD, "elegant ladies retro - b.mp4", "b.mp4");
    assert!(fx.group(1_000));
    let expected = [
        set("elegant ladies retro", "7,4,2,5,3,1,6,8,9"),
        set("garden party", "10,11"),
        set("elegant ladies retro", "13,14"),
    ];
    assert_eq!(fx.titles(), expected);
    // Nothing is left to do, and nothing changes.
    assert!(!fx.group(1_000));
    fx.close();
}

#[test]
fn later_files_join_the_same_set_whatever_the_step_size() {
    for limit in [1, 3, 1_000] {
        let mut fx = Fixture::new("auto-later");
        let first = fx.post("elegant ladies retro", &["1a.jpg", "3a.jpg"])[0];
        fx.group(limit);
        let id = fx.set_of(first);
        fx.post("other thing", &["x.jpg"]);
        fx.post("elegant ladies retro", &["2a.jpg", "10a.jpg"]);
        assert!(fx.group(limit));
        assert_eq!(fx.titles(), [set("elegant ladies retro", "1,4,2,5")]);
        assert_eq!(fx.set_of(5), id);
        fx.close();
    }
}

#[test]
fn a_weaker_set_goes_over_into_the_title_and_keeps_its_id() {
    let mut fx = Fixture::new("auto-weaker");
    let a = fx.add("photos", "a", "\"alpine_01.jpg\"", "alpine_01.jpg");
    fx.add("photos", "a", "\"alpine_02.jpg\"", "alpine_02.jpg");
    fx.add("photos", "a", "tour - alpine_03.jpg", "alpine_03.jpg");
    fx.group(1_000);
    assert_eq!(fx.titles(), [set("alpine", "1,2,3")]);
    // The third file finds its post, and the other two stay together.
    fx.add("photos", "a", "tour - lake.jpg", "lake.jpg");
    fx.group(1_000);
    assert_eq!(fx.titles(), [set("alpine", "1,2"), set("tour", "3,4")]);
    assert_ne!(fx.set_of(a), fx.set_of(3));

    // A catalog that was grouped before subjects were read.
    for n in 1..=2 {
        let name = format!("beach_{n}.jpg");
        fx.add("photos", "d", &format!("holiday - {name}"), &name);
    }
    fx.run(
        "INSERT INTO sets(set_id,title,content_type,created_revision) VALUES(90,'beach','photos',1);
         INSERT INTO set_group_keys VALUES(90,'photos:numbered_stem:beach');
         INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(90,5,1,'inferred'),(90,6,2,'inferred');",
    );
    fx.group(1_000);
    assert_eq!(fx.set_of(5), SetId(90));
    assert!(fx.titles().contains(&set("holiday", "5,6")));
    fx.close();
}

#[test]
fn what_the_user_decided_stays() {
    let mut fx = Fixture::new("auto-user");
    fx.post(
        "elegant ladies retro",
        &["1.jpg", "2.jpg", "3.jpg", "4.jpg"],
    );
    fx.group(1_000);
    let id = fx.set_of(1);
    fx.db.reject_set_member(id, FileId(2)).unwrap();
    let (split, _) = fx.db.split_set(id, &[FileId(4)], Some("mine")).unwrap();
    fx.db
        .update_set_metadata(id, Some(Some("Retro")), None, None, None, None)
        .unwrap();
    fx.db
        .reorder_set_members(id, &[FileId(3), FileId(1)])
        .unwrap();
    fx.db
        .update_set_metadata(id, None, None, None, None, Some(true))
        .unwrap();
    fx.post("elegant ladies retro", &["0.jpg"]);
    fx.group(1_000);
    let kept = |fx: &Fixture| {
        let mut sets = fx.titles();
        sets.sort();
        sets
    };
    assert_eq!(kept(&fx), [set("Retro", "3,1,5"), set("mine", "4")]);
    assert_eq!(fx.set_of(4), split);
    // A locked set takes no further files.
    fx.db
        .update_set_metadata(id, None, None, None, Some(true), None)
        .unwrap();
    fx.post("elegant ladies retro", &["7.jpg"]);
    fx.group(1_000);
    assert_eq!(kept(&fx), [set("Retro", "3,1,5"), set("mine", "4")]);
    fx.close();
}

#[test]
fn a_set_that_the_user_worked_with_is_not_taken_apart() {
    for touch in [
        "UPDATE sets SET user_confirmed=1",
        "UPDATE sets SET set_tag='x'",
        "INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) SELECT 'set',set_id,'x',0 FROM sets",
        "INSERT INTO policy_rules(axis,target_kind,target_id,enabled,rule_revision) SELECT 'hide','real_set',set_id,1,1 FROM sets",
    ] {
        for full in [false, true] {
            let mut fx = Fixture::new("auto-kept");
            fx.add("photos", "a", "\"alpine_1.jpg\"", "alpine_1.jpg");
            fx.add("photos", "a", "tour - alpine_2.jpg", "alpine_2.jpg");
            fx.group(1_000);
            fx.run(touch);
            fx.add("photos", "a", "tour - lake.jpg", "lake.jpg");
            fx.add("photos", "a", "tour - hill.jpg", "hill.jpg");
            fx.add("photos", "a", "\"alpine_0.jpg\"", "alpine_0.jpg");
            if full {
                fx.db.refresh_grouping(ContentType::Photos, 1_000).unwrap();
            } else {
                fx.group(1_000);
            }
            assert_eq!(fx.titles(), [set("alpine", "5,1,2"), set("tour", "4,3")]);
            fx.close();
        }
    }
}

/// Automatic grouping in any step size gives what a full refresh gives.
#[test]
fn steps_agree_with_a_full_refresh() {
    let mut state = 7u64;
    let mut random = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % n
    };
    for limit in [1, 7, 1_000] {
        let mut fx = Fixture::new("auto-parity");
        for _ in 0..400 {
            let kind = ["photos", "videos"][random(2) as usize];
            let sender = ["ann", "bob", "cid"][random(3) as usize];
            let name = match random(4) {
                0 => format!("alpine_{}.jpg", random(20)),
                1 => format!("{:08x}{}.jpg", random(1 << 30), random(9)),
                2 => format!("orion {}.jpg", ["a", "b"][random(2) as usize]),
                _ => format!("image_{}.jpg", random(30)),
            };
            let title = ["summer trip", "old cars", "photo"][random(3) as usize];
            let subject = match random(4) {
                0 => format!("{title} - {name}"),
                1 => format!("{title} [{}/12] \"{name}\"", random(12) + 1),
                2 => format!("{title} ({}/9)", random(9) + 1),
                _ => format!("\"{name}\""),
            };
            fx.add(kind, sender, &subject, &name);
        }
        fx.group(limit);
        let stepped = fx.sets();
        assert!(stepped.len() > 10, "{}", stepped.len());
        for kind in [ContentType::Photos, ContentType::Videos] {
            let full = fx.db.refresh_grouping(kind, 10_000).unwrap();
            assert_eq!(
                (full.sets_created, full.sets_updated, full.sets_removed),
                (0, 0, 0)
            );
        }
        assert_eq!(fx.sets(), stepped);
        fx.close();
    }
}

/// A catalog that earlier rules grouped ends up as if today's rules had grouped it from the
/// start, apart from the sets that the user worked with.
#[test]
fn sets_from_earlier_rules_are_brought_up_to_date() {
    for limit in [1, 3, 1_000] {
        let mut fx = Fixture::new("auto-rules");
        let named = |fx: &mut Fixture, sender: &str, name: &str| {
            fx.add("photos", sender, &format!("\"{name}\""), name)
        };
        for n in 1..=3 {
            named(&mut fx, "ann", &format!("tower{n}.jpg"));
        }
        named(&mut fx, "bob", "tower31.jpg");
        named(&mut fx, "bob", "tower32.jpg");
        named(&mut fx, "cid", "tower7.jpg");
        for n in 1..=3 {
            named(&mut fx, "ann", &format!("lake{n}.jpg"));
        }
        for (n, sender) in ["ann", "bob"].into_iter().enumerate() {
            named(&mut fx, sender, &format!("hill{n}.jpg"));
        }
        for n in 1..=2 {
            let name = format!("{n}x.jpg");
            fx.add(
                "photos",
                "ann",
                &format!("trip - file {n} of 9 - {name}"),
                &name,
            );
        }
        fx.group(1_000);
        fx.run(
            "DELETE FROM set_members; DELETE FROM set_group_keys; DELETE FROM sets; DELETE FROM settings;
             INSERT INTO sets(set_id,title,content_type,user_confirmed,created_revision) VALUES
                (50,'tower','photos',0,1),(51,'lake','photos',1,1),(52,'hill','photos',1,1),(53,'trip file','photos',0,1);
             INSERT INTO set_group_keys VALUES(50,'photos:numbered_stem:tower'),(51,'photos:numbered_stem:lake'),
                (52,'photos:numbered_stem:hill'),(53,'photos:sender_title:[\"ann\",\"trip file/9\"]');
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(50,1,1,'inferred'),(50,2,2,'inferred'),
                (50,3,3,'inferred'),(50,6,4,'inferred'),(50,4,5,'inferred'),(50,5,6,'inferred'),
                (51,7,1,'inferred'),(51,8,2,'inferred'),(52,10,1,'inferred'),(52,11,2,'inferred'),
                (53,12,1,'inferred'),(53,13,2,'inferred');
             INSERT INTO grouping_rejections VALUES('photos:numbered_stem:lake',9,0);",
        );
        assert!(fx.group(limit));
        let mut sets = fx.titles();
        sets.sort();
        // One set for each sender. The confirmed ones keep their members and their ID.
        let expected = [
            set("hill", "10,11"),
            set("lake", "7,8"),
            set("tower", "1,2,3"),
            set("tower", "4,5"),
            set("trip", "12,13"),
        ];
        assert_eq!(sets, expected);
        assert_eq!((fx.set_of(7), fx.set_of(10)), (SetId(51), SetId(52)));
        assert_eq!(fx.set_of(12), SetId(53));
        // The confirmed set still grows, and the file that was taken out of it stays out.
        named(&mut fx, "ann", "lake4.jpg");
        assert!(fx.group(limit));
        assert_eq!(fx.set_of(14), SetId(51));
        assert!(fx.titles().contains(&set("lake", "7,8,14")));
        let stepped = fx.sets();
        fx.db.refresh_grouping(ContentType::Photos, 1_000).unwrap();
        assert_eq!(fx.sets(), stepped);
        assert!(!fx.group(limit));
        fx.close();
    }
}

#[test]
fn removed_files_leave_no_keys_behind() {
    let mut fx = Fixture::new("auto-removed");
    fx.post("elegant ladies retro", &["1.jpg", "2.jpg", "3.jpg"]);
    fx.group(1_000);
    let keys = "SELECT count(*) FROM grouping_keys";
    let before = count(&fx.db, keys);
    fx.run("UPDATE files SET post_date_utc=CASE file_id WHEN 1 THEN 5 ELSE 500 END");
    assert_eq!(
        fx.db
            .execute_prune(Some(100), None, |_| true)
            .unwrap()
            .deleted_files,
        1
    );
    assert_eq!(count(&fx.db, keys), before * 2 / 3);
    let orphans =
        "SELECT count(*) FROM grouping_keys WHERE file_id NOT IN (SELECT file_id FROM files)";
    assert_eq!(count(&fx.db, orphans), 0);
    fx.close();
}

#[test]
fn an_upgraded_catalog_keeps_its_sets_and_rejections() {
    let dir = unique_temp_dir("auto-upgrade");
    drop(crate::catalog::test_support::open_v4_catalog(&dir));
    {
        let handle = crate::catalog::open_contained_catalog(&dir).unwrap();
        handle
            .conn
            .execute_batch(
                "INSERT INTO files(file_id,content_type,display_filename,normalized_subject,normalized_sender,
                    completeness,availability,created_revision)
                 VALUES(1,'videos','alpine_1.avi','\"alpine_1.avi\"','a','unknown','unknown',1),
                       (2,'videos','alpine_2.avi','\"alpine_2.avi\"','a','unknown','unknown',1),
                       (3,'videos','alpine_3.avi','\"alpine_3.avi\"','a','unknown','unknown',1);
                 INSERT INTO sets(set_id,title,content_type,created_revision) VALUES(5,'My alps','videos',1);
                 INSERT INTO set_group_keys VALUES(5,'numbered_stem:alpine');
                 INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(5,1,1,'inferred'),(5,2,2,'inferred');
                 INSERT INTO grouping_rejections VALUES('numbered_stem:alpine',3,0);",
            )
            .unwrap();
    }
    let fx = Fixture {
        db: SqliteCatalog::open(&dir).unwrap(),
        dir,
        next: 4,
    };
    fx.group(1_000);
    assert_eq!(
        fx.sets(),
        [(
            r#"videos:sender_stem:["a","alpine"]"#.into(),
            "My alps".into(),
            "1,2".into()
        )]
    );
    assert_eq!(fx.set_of(1), SetId(5));
    fx.close();
}

/// Subjects as they stand in real newsgroups, read the way a crawl reads them.
#[test]
fn real_subjects_give_the_title_of_their_post() {
    for (raw, title) in [
        (
            "elegant ladies retro - 1a.jpg (1/1)",
            "elegant ladies retro",
        ),
        ("f-104 - file 01 of 64 - tf-104g_2.jpg (1/1)", "f-104"),
        (
            "century series f-104 - file 3 of 5 - peeling an apple 104.jpg (1/1)",
            "century series f-104",
        ),
        ("F-35 - File 01 of 64 - F-35_2.jpg yEnc (1/3)", "F-35"),
        (
            r#"[02/18] "found online - norman rockwell - 4pwqa9p.jpg" yEnc (1/1)"#,
            "found online - norman rockwell",
        ),
        (
            r#""gb crewe station a signal box notice.jpg" 723.4 kbytes yEnc (1/2)"#,
            "gb crewe station a signal box notice.jpg",
        ),
        // Without quotes the filename is only the last word.
        (
            "gb crewe station a signal box notice.jpg 723.4 kbytes",
            "gb crewe station a signal box",
        ),
    ] {
        let read = crate::jobs::crawl::classify_subject(raw, None);
        let found =
            crate::grouping::subject_title(Some(&read.base_subject), read.filename.as_deref());
        assert_eq!(found.as_deref(), Some(title), "{raw}: {read:?}");
    }
}
