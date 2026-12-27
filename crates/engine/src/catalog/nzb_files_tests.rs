use super::*;
use crate::catalog::test_support::{count, unique_temp_dir};
use crate::storage::PrivateRootManager;
use crate::storage::lifecycle::restore_tier_b_backup;
use bindiggity_contracts::{FileId, GroupId, Projection, QueryScope, SetId};
use std::path::{Path, PathBuf};

/// Two archives, three .nzb files and a photo in one newsgroup, as version 21 stores them.
const FILES: &[(i64, &str, &str, &str)] = &[
    (1, "archives", "holiday.part1.rar", "rar"),
    (2, "archives", "holiday.part2.rar", "rar"),
    (3, "archives", "holiday.nzb", "nzb"),
    (4, "archives", "concert.nzb", "nzb"),
    (5, "archives", "garden.nzb", "nzb"),
    (6, "photos", "holiday.jpg", "jpg"),
];

const ONLY_ARCHIVES: &str =
    r#"{"node":"leaf","value":{"op":"eq","field":"content_type","value":"archives"}}"#;

fn leaf(field: &str, value: &str) -> String {
    format!(r#"{{"node":"leaf","value":{{"op":"eq","field":"{field}","value":"{value}"}}}}"#)
}

fn search(content_type: ContentType, selector: Option<&str>) -> String {
    serde_json::to_string(&QueryAst {
        semantic_version: 1,
        content_type,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: selector.map(|s| serde_json::from_str(s).unwrap()),
        hierarchy_keys: Vec::new(),
        sort_keys: Vec::new(),
        include_singletons_in_sets: true,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size: 50,
    })
    .unwrap()
}

/// A catalog that went through every migration up to 21.
fn version_21(dir: &Path) -> Connection {
    let mut handle = crate::catalog::open_contained_catalog(dir).unwrap();
    SqliteCatalog::upgrade_to(&mut handle.conn, 21, || Ok(u64::MAX)).unwrap();
    handle
        .conn
        .execute_batch(
            "INSERT INTO provider_endpoints(endpoint_id,name,host,port,tls_mode,role,max_connections)
             VALUES(1,'sim','127.0.0.1',563,'implicit_tls','primary',4);
             INSERT INTO newsgroups(group_id,group_name,followed) VALUES(1,'alt.binaries.test',1);
             INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
             VALUES(1,1,1,1,'active',1700000000);",
        )
        .unwrap();
    for (id, kind, name, extension) in FILES {
        handle
            .conn
            .execute_batch(&format!(
                "INSERT INTO articles(article_id,message_id,raw_subject) VALUES({id},'<{id}@t>','{name}');
                 INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc)
                 VALUES({id},1,{id},0);
                 INSERT INTO files(file_id,content_type,display_filename,extension,normalized_sender,
                     normalized_subject,post_date_utc,known_bytes,completeness,availability,created_revision)
                 VALUES({id},'{kind}','{name}','{extension}','poster','post {id} {name}',1700000000,1000,
                     'structurally_complete','unknown',1);
                 INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
                 VALUES({id},{id},1,0,1000);"
            ))
            .unwrap();
    }
    handle.conn
}

fn schema_version(db: &Connection) -> i64 {
    db.query_row("SELECT max(version) FROM schema_migrations", [], |r| {
        r.get(0)
    })
    .unwrap()
}

/// Runs every step and returns how many files were moved and kept.
fn run(db: &SqliteCatalog, limit: usize) -> (usize, usize) {
    let (mut after, mut total) = (0, (0, 0));
    loop {
        let step = db.nzb_step(after, limit).unwrap();
        total.0 += step.moved;
        total.1 += step.kept;
        if step.finished {
            return total;
        }
        assert!(step.last > after);
        after = step.last;
    }
}

/// File numbers by type, and the counters of the newsgroup.
fn types(db: &SqliteCatalog) -> (String, String) {
    let text = |sql: &str| -> String {
        let db = db.lock().unwrap();
        db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    (
        text(
            "SELECT group_concat(content_type||':'||ids,' ') FROM (
                SELECT content_type,group_concat(file_id ORDER BY file_id) AS ids
                FROM files GROUP BY content_type ORDER BY content_type)",
        ),
        text(
            "SELECT group_concat(kind||'='||file_count,' ') FROM (
                SELECT kind,file_count FROM group_file_counts WHERE file_count>0 ORDER BY kind)",
        ),
    )
}

/// Title, type, key and members of every set.
fn sets(db: &SqliteCatalog) -> Vec<(i64, String, String, String)> {
    let db = db.lock().unwrap();
    db.conn
        .prepare(
            "SELECT s.set_id,s.content_type,k.group_key,group_concat(m.file_id ORDER BY m.ordinal)
             FROM sets s JOIN set_group_keys k USING(set_id) JOIN set_members m USING(set_id)
             GROUP BY s.set_id ORDER BY s.set_id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn group(db: &SqliteCatalog) {
    while !db.grouping_step(1_000).unwrap().finished {}
}

struct Dir(PathBuf);
impl Dir {
    fn new(label: &str) -> Self {
        Self(unique_temp_dir(label))
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_older_catalog_gets_the_schema_of_a_new_one() {
    let (old, new) = (Dir::new("nzb-old"), Dir::new("nzb-new"));
    let before = version_21(&old.0);
    assert_eq!(schema_version(&before), 21);
    let cookie = |db: &Connection| -> i64 {
        db.query_row("PRAGMA schema_version", [], |r| r.get(0))
            .unwrap()
    };
    let earlier = cookie(&before);
    drop(before);

    let db = SqliteCatalog::open(&old.0).unwrap();
    let fresh = SqliteCatalog::open(&new.0).unwrap();
    {
        let (db, fresh) = (db.lock().unwrap(), fresh.lock().unwrap());
        assert_eq!(schema_version(&db.conn), 22);
        assert!(cookie(&db.conn) > earlier);
        assert_eq!(schema(&db.conn).unwrap(), schema(&fresh.conn).unwrap());
        let setting: i64 = (db.conn)
            .query_row("PRAGMA writable_schema", [], |r| r.get(0))
            .unwrap();
        assert_eq!(setting, 0);
        // The CHECKs still refuse what is no type.
        let store = |kind: &str| {
            db.conn.execute(
                "INSERT INTO files(file_id,content_type,completeness,availability,created_revision)
                 VALUES(100,?1,'unknown','unknown',1)",
                [kind],
            )
        };
        assert!(store("nzbs").is_err());
        store("nzb").unwrap();
        db.conn
            .execute("DELETE FROM files WHERE file_id=100", [])
            .unwrap();
    }
    // The start has moved nothing yet.
    assert_eq!(types(&db).0, "archives:1,2,3,4,5 photos:6");
    assert_eq!(run(&db, 2), (3, 0));
    assert_eq!(
        types(&db),
        (
            "archives:1,2 nzb:3,4,5 photos:6".into(),
            "0=1 2=2 4=3".into()
        )
    );
    let check: String = db
        .with_reader(|db| {
            db.query_row("PRAGMA quick_check", [], |r| r.get(0))
                .map_err(persistence)
        })
        .unwrap();
    assert_eq!(check, "ok");
    assert_eq!(
        count(&db, "SELECT count(*) FROM file_groups WHERE kind=4"),
        3
    );
    // Nothing is left for the next start.
    let step = db.nzb_step(0, 100).unwrap();
    assert!(step.finished && step.moved == 0);
    let stats = db.list_newsgroups_enriched().unwrap()[0]
        .catalog_stats
        .clone()
        .unwrap();
    assert_eq!((stats.total_files, stats.archives, stats.nzb), (6, 2, 3));
}

#[test]
fn an_update_that_does_not_finish_leaves_version_21() {
    for (label, sabotage, message) in [
        (
            "missing",
            "DROP TRIGGER file_groups_nzb_insert",
            "it has no file_groups_nzb_insert",
        ),
        (
            "different",
            "DROP TRIGGER file_groups_newsgroup_insert;
             CREATE TRIGGER file_groups_newsgroup_insert AFTER INSERT ON newsgroups BEGIN SELECT 1; END",
            "file_groups_newsgroup_insert differs",
        ),
        // Fails after the schema has changed.
        (
            "stopped",
            "INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('hide','predicate',
                '{\"node\":\"leaf\",\"value\":{\"op\":\"eq\",\"field\":\"content_type\",\"value\":\"archives\"}}');
             CREATE TRIGGER refuse BEFORE UPDATE ON policy_rules BEGIN SELECT raise(ABORT,'stopped'); END",
            "stopped",
        ),
    ] {
        let dir = Dir::new(label);
        let db = version_21(&dir.0);
        db.execute_batch(sabotage).unwrap();
        let before = schema(&db).unwrap();
        drop(db);
        let err = SqliteCatalog::open(&dir.0).err().unwrap();
        assert!(err.to_string().contains(message), "{label}: {err}");

        let db = crate::catalog::open_contained_catalog(&dir.0).unwrap().conn;
        assert_eq!(schema_version(&db), 21);
        assert_eq!(schema(&db).unwrap(), before);
        let check: String = db
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        assert!(
            db.execute("UPDATE files SET content_type='nzb' WHERE file_id=3", [])
                .is_err()
        );
        if label == "stopped" {
            db.execute_batch("DROP TRIGGER refuse").unwrap();
            drop(db);
            let db = SqliteCatalog::open(&dir.0).unwrap();
            assert_eq!(run(&db, 100), (3, 0));
        }
    }
}

#[test]
fn a_full_backup_from_before_the_type_can_be_restored() {
    let (old, base) = (Dir::new("nzb-backup"), Dir::new("nzb-root"));
    drop(version_21(&old.0));
    let snapshot = old.0.join("snapshot.sqlite");
    let db = crate::catalog::open_contained_catalog(&old.0).unwrap().conn;
    db.execute("VACUUM INTO ?1", [snapshot.to_str().unwrap()])
        .unwrap();
    drop(db);
    let root = PrivateRootManager::open(&base.0.join("root")).unwrap();
    let catalog = root.path().join("catalog");
    drop(SqliteCatalog::open(&catalog).unwrap());
    restore_tier_b_backup(&root, &snapshot, None).unwrap();
    let db = SqliteCatalog::open(&catalog).unwrap();
    assert_eq!(run(&db, 100), (3, 0));
    assert_eq!(types(&db).0, "archives:1,2 nzb:3,4,5 photos:6");
}

#[test]
fn stored_rules_and_searches_go_on_to_cover_nzb_files() {
    let dir = Dir::new("nzb-rules");
    let db = version_21(&dir.0);
    let nzb = leaf("extension", "nzb");
    let photos = leaf("content_type", "photos");
    let not = format!(r#"{{"node":"not","value":{ONLY_ARCHIVES}}}"#);
    for rule in [ONLY_ARCHIVES, &photos, &not] {
        db.execute(
            "INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('protect','predicate',?1)",
            [rule],
        )
        .unwrap();
    }
    let all = search(ContentType::Archives, None);
    let only_nzb = search(ContentType::Archives, Some(&nzb));
    for (name, json) in [("all", &all), ("nzb", &only_nzb)] {
        db.execute(
            "INSERT INTO saved_searches(name,query_ast_json,presentation,created_at_utc,updated_at_utc)
             VALUES(?1,?2,'grid',0,0)",
            [name, json],
        )
        .unwrap();
        db.execute(
            "INSERT INTO watches(name,query_ast_json,seed_file_id,cursor_file_id,created_at_utc,updated_at_utc)
             VALUES(?1,?2,0,0,0,0)",
            [name, json],
        )
        .unwrap();
    }
    drop(db);

    let db = SqliteCatalog::open(&dir.0).unwrap();
    let column = |sql: &str| -> Vec<String> {
        db.with_reader(|db| {
            db.prepare(sql)
                .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
                .map_err(persistence)
        })
        .unwrap()
    };
    let either = format!(
        r#"{{"node":"or","value":[{ONLY_ARCHIVES},{}]}}"#,
        leaf("content_type", "nzb")
    );
    let rules = column("SELECT predicate_json FROM policy_rules ORDER BY rule_id");
    let not = format!(r#"{{"node":"not","value":{either}}}"#);
    assert_eq!(rules, [either, photos, not]);
    for rule in &rules {
        crate::policies::parse_predicate_rule(rule).unwrap();
    }
    for table in ["saved_searches", "watches"] {
        assert_eq!(
            column(&format!("SELECT query_ast_json FROM {table} ORDER BY name")),
            [all.clone(), search(ContentType::Nzb, Some(&nzb))]
        );
    }
}

#[test]
fn a_search_changes_only_if_nothing_but_nzb_files_can_match() {
    let wants = |json: String| wants_nzb(&serde_json::from_str(&json).unwrap());
    let contains = |field: &str, value: &str| {
        format!(
            r#"{{"node":"leaf","value":{{"op":"matches","field":"{field}","value":"{value}"}}}}"#
        )
    };
    let (nzb, rar) = (leaf("extension", ".NZB"), leaf("extension", "rar"));
    assert!(wants(nzb.clone()));
    assert!(wants(contains("filename", "*.nzb")));
    assert!(wants(format!(
        r#"{{"node":"and","value":[{},{nzb}]}}"#,
        leaf("sender", "a")
    )));
    assert!(!wants(format!(r#"{{"node":"or","value":[{rar},{nzb}]}}"#)));
    assert!(!wants(format!(r#"{{"node":"not","value":{nzb}}}"#)));
    assert!(!wants(contains("subject", "nzb")));
}

/// The two archives and the first .nzb file share a title, and so do the other two.
fn titled(dir: &Dir) -> SqliteCatalog {
    let db = version_21(&dir.0);
    db.execute_batch(
        "UPDATE files SET normalized_subject='summer holiday - '||display_filename WHERE file_id<4;
         UPDATE files SET normalized_subject='evening concert - '||display_filename WHERE file_id IN (4,5);",
    )
    .unwrap();
    drop(db);
    let db = SqliteCatalog::open(&dir.0).unwrap();
    group(&db);
    db
}

#[test]
fn sets_follow_the_files_to_their_new_type() {
    let dir = Dir::new("nzb-sets");
    let db = titled(&dir);
    let before = sets(&db);
    let members = |sets: &[(i64, String, String, String)]| -> Vec<(String, String)> {
        let mut found: Vec<_> = sets.iter().map(|s| (s.1.clone(), s.3.clone())).collect();
        found.sort();
        found
    };
    let pair = |kind: &str, files: &str| (kind.to_owned(), files.to_owned());
    assert_eq!(
        members(&before),
        [pair("archives", "3,1,2"), pair("archives", "4,5")]
    );
    // One at a time, so that a set is in between for a while.
    assert_eq!(run(&db, 1), (3, 0));
    group(&db);
    let after = sets(&db);
    assert_eq!(
        members(&after),
        [pair("archives", "1,2"), pair("nzb", "4,5")]
    );
    assert!(after.iter().all(|s| s.2.starts_with(&format!("{}:", s.1))));
    // Every set and file is found by the right key: grouping all of it again changes nothing.
    db.lock()
        .unwrap()
        .conn
        .execute("UPDATE grouping_progress SET after_file_id=0", [])
        .unwrap();
    group(&db);
    assert_eq!(sets(&db), after);
}

#[test]
fn sets_that_the_user_made_keep_their_files() {
    let dir = Dir::new("nzb-user-sets");
    let db = titled(&dir);
    let make = |ids: &[i64]| -> SetId {
        let ids: Vec<_> = ids.iter().map(|&id| FileId(id)).collect();
        db.create_set(&ids, Some("mine"), None).unwrap().0
    };
    let (mixed, pure) = (make(&[1, 3]), make(&[4, 5]));
    assert_eq!(run(&db, 1), (2, 1));
    assert_eq!(types(&db).0, "archives:1,2,3 nzb:4,5 photos:6");
    let of = |set: SetId, kind| db.eligible_members(set, kind, 0, None).unwrap().len();
    assert_eq!(of(mixed, ContentType::Archives), 2);
    assert_eq!(of(pure, ContentType::Nzb), 2);
    // The next start leaves it at that.
    assert_eq!(run(&db, 100), (0, 1));
}

#[test]
fn a_newsgroup_lists_its_nzb_files() {
    let dir = Dir::new("nzb-browse");
    drop(version_21(&dir.0));
    let db = SqliteCatalog::open(&dir.0).unwrap();
    run(&db, 100);
    let mut ast: QueryAst = serde_json::from_str(&search(ContentType::Nzb, None)).unwrap();
    for scope in [QueryScope::FollowedGroups, QueryScope::Group(GroupId(1))] {
        ast.scope = scope;
        for (kind, files) in [(ContentType::Nzb, 3), (ContentType::Archives, 2)] {
            ast.content_type = kind;
            let compiled = crate::query::compile_query(&ast).unwrap();
            use crate::catalog::CatalogReadRepository;
            let page = db.execute_file_query(&compiled).unwrap();
            assert_eq!(page.items.len(), files, "{kind:?}");
        }
    }
}
