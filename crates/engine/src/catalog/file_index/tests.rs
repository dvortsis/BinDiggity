//! Lists from the index must be the same as those that SQL makes from the tables, however much
//! of the index is stored and whatever changed since.
use super::*;
use crate::catalog::{
    CatalogReadRepository, CrawlCandidate, SqliteCatalog,
    browse::{PopulationSpec, Position},
    browse_tests::{catalog, sql},
    grouped::{Bucket, Grouping},
    posted_size::Sizer,
    test_support::count,
};
use crate::query::PopulationMode;
use bindiggity_contracts::*;
use rusqlite::{config::DbConfig, params_from_iter, types::Value};

const KEYS: [Grouping; 16] = [
    Grouping::Attribute(AttributeKey::GroupName),
    Grouping::Attribute(AttributeKey::ContentType),
    Grouping::Attribute(AttributeKey::Extension),
    Grouping::Attribute(AttributeKey::Sender),
    Grouping::Attribute(AttributeKey::Completeness),
    Grouping::Attribute(AttributeKey::Availability),
    Grouping::Attribute(AttributeKey::SetTag),
    Grouping::ReleaseSet,
    Grouping::SetStatus,
    Grouping::SubjectPattern,
    Grouping::SubjectStart,
    Grouping::FilePattern,
    Grouping::SetNumber,
    Grouping::Day,
    Grouping::Month,
    Grouping::Size,
];

fn leaf(leaf: FieldPredicate) -> MemberExpr {
    MemberExpr::Leaf(leaf)
}

fn eq(field: AttributeKey, value: &str) -> MemberExpr {
    let value = value.into();
    leaf(FieldPredicate::Eq { field, value })
}

fn matches(field: AttributeKey, value: &str) -> MemberExpr {
    let value = value.into();
    leaf(FieldPredicate::Matches { field, value })
}

fn selectors() -> Vec<MemberExpr> {
    use AttributeKey::*;
    use FieldPredicate::*;
    let mut all = vec![
        eq(Extension, "png"),
        eq(GroupName, "alt.test.three"),
        eq(SetTag, "blue"),
        eq(Completeness, "unknown"),
        eq(Availability, "available"),
        eq(ContentType, "archives"),
        matches(Subject, "a*1"),
        matches(Filename, "*2?.*"),
        matches(Sender, "POSTER"),
        leaf(Contains {
            field: Filename,
            value: "1".into(),
        }),
        leaf(Contains {
            field: Sender,
            value: String::new(),
        }),
        leaf(NoneInCollection {
            field: SetTag,
            value: "blue".into(),
        }),
        leaf(NoneInCollection {
            field: GroupName,
            value: "alt.test.one".into(),
        }),
        leaf(GteI64 {
            field: PostDateUtc,
            value: 1_700_000_003,
        }),
        leaf(LteI64 {
            field: SizeBytes,
            value: 3,
        }),
        leaf(LteI64 {
            field: Sender,
            value: 3,
        }),
    ];
    for field in [
        PostDateUtc,
        SizeBytes,
        Extension,
        Filename,
        Completeness,
        SetTag,
        GroupName,
    ] {
        all.push(leaf(IsUnknown { field }));
        all.push(leaf(IsNotApplicable { field }));
    }
    // Conditions on something unknown, below every operator.
    let some = all.clone();
    for (at, one) in some.iter().enumerate() {
        let other = some[(at * 7 + 3) % some.len()].clone();
        all.push(MemberExpr::Not(Box::new(one.clone())));
        all.push(MemberExpr::Or(vec![
            MemberExpr::Not(Box::new(other.clone())),
            one.clone(),
        ]));
        all.push(MemberExpr::Not(Box::new(MemberExpr::And(vec![
            one.clone(),
            MemberExpr::Not(Box::new(other)),
        ]))));
    }
    all.push(MemberExpr::And(vec![]));
    all.push(MemberExpr::Or(vec![]));
    all
}

type Path = Vec<(Grouping, Option<String>, Option<SetId>)>;

fn paths() -> Vec<Path> {
    use AttributeKey::*;
    let text = |key, value: &str| vec![(key, Some(value.to_owned()), None)];
    let set = |id| {
        (
            Grouping::ReleaseSet,
            Some("any".to_owned()),
            Some(SetId(id)),
        )
    };
    vec![
        text(Grouping::Attribute(Extension), "png"),
        text(Grouping::Attribute(GroupName), "alt.test.three"),
        text(Grouping::Attribute(SetTag), "blue"),
        text(Grouping::SetStatus, "ungrouped"),
        text(Grouping::Day, "2023-11-14"),
        text(Grouping::Size, "<1MB"),
        vec![(Grouping::Attribute(Extension), None, None)],
        vec![(Grouping::Attribute(SetTag), None, None)],
        vec![(Grouping::Attribute(Completeness), None, None)],
        vec![(Grouping::Month, None, None)],
        vec![(Grouping::ReleaseSet, None, None)],
        vec![set(1)],
        vec![
            set(2),
            (Grouping::Attribute(Extension), Some("png".into()), None),
        ],
        vec![(Grouping::SubjectPattern, None, None)],
        vec![(Grouping::FilePattern, None, None)],
        vec![(Grouping::SetNumber, None, None)],
        vec![(Grouping::SetNumber, Some("Set 3".into()), None)],
    ]
}

/// Many different requests. Each has only some of what a request can have, and together they
/// have most pairs.
fn specs(groups: &[GroupId], rules: &[(i64, String)]) -> Vec<PopulationSpec> {
    let types = [
        None,
        Some(ContentType::Photos),
        Some(ContentType::Archives),
        Some(ContentType::Unidentified),
        Some(ContentType::Nzb),
    ];
    let scopes = [
        QueryScope::Group(groups[0]),
        QueryScope::FollowedGroups,
        QueryScope::Group(groups[2]),
        QueryScope::VirtualGroups(vec![groups[1], groups[2]]),
    ];
    let plain = |at: usize| PopulationSpec {
        scope: scopes[at % scopes.len()].clone(),
        content_type: types[at / 4 % types.len()],
        selector: None,
        hide_known_incomplete: at % 3 == 1,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: rules.to_vec(),
        now: 1_700_090_000,
        offset: [0, 7_200, -34_200][at % 3],
        mode: match at % 4 {
            3 => PopulationMode::QueryV1,
            _ => PopulationMode::GroupedBrowse,
        },
        path: Vec::new(),
    };
    let mut all: Vec<PopulationSpec> = (0..20).map(plain).collect();
    for (at, selector) in selectors().into_iter().enumerate() {
        all.push(PopulationSpec {
            selector: Some(selector),
            content_type: types[at % 2],
            ..plain(at)
        });
    }
    for (at, path) in paths().into_iter().enumerate() {
        all.push(PopulationSpec {
            path,
            content_type: None,
            search_phrase: (at % 4 == 0).then(|| "sample".to_owned()),
            ..plain(at)
        });
    }
    all
}

/// Everything that a group shows, in an order that does not depend on how it was found.
fn shown(buckets: Vec<Bucket>) -> Vec<String> {
    let mut all: Vec<String> = buckets.iter().map(|b| format!("{b:?}")).collect();
    all.sort();
    all
}

fn sorts() -> Vec<Vec<SortKey>> {
    let mut sorts = vec![vec![]];
    for field in [AttributeKey::PostDateUtc, AttributeKey::SizeBytes] {
        for direction in [SortDirection::Asc, SortDirection::Desc] {
            for null_ordering in [NullOrdering::UnknownFirst, NullOrdering::UnknownLast] {
                sorts.push(vec![SortKey {
                    field,
                    direction,
                    null_ordering,
                }]);
            }
        }
    }
    sorts
}

/// Compares every request, from the index as it is in memory and from a new one.
fn compare(cat: &SqliteCatalog, groups: &[GroupId], when: &str) {
    let rules = cat.with_reader(crate::policies::inline_rules).unwrap();
    let new = FileIndex::default();
    let reader = cat.checkout_reader().unwrap();
    let db = &reader.unchecked_transaction().unwrap();
    let mut files = 0;
    for (at, spec) in specs(groups, &rules).into_iter().enumerate() {
        let case = format!("{when}, request {at}: {:?} {:?}", spec.selector, spec.path);
        // Each request asks for some of the keys, so that parts get their columns in turn.
        let keys: Vec<Grouping> = (0..4).map(|n| KEYS[(at * 4 + n) % KEYS.len()]).collect();
        let mut sizer = Sizer::patient(db, &cat.posted_sizes).unwrap();
        let (mut pop, source) = spec.cheapest(db).unwrap();
        let (total, expected) = pop.tally(db, &source, &keys, Some(&mut sizer)).unwrap();
        files += total;
        let expected: Vec<_> = expected.into_iter().map(shown).collect();
        for index in [&*cat.file_index, &new] {
            let list = spec.indexed(db, index, false).unwrap().expect(&case);
            let mut sizer = Sizer::patient(db, &cat.posted_sizes).unwrap();
            let (count, found) = list.tally(&keys, Some(&mut sizer)).unwrap().expect(&case);
            assert_eq!(count, total, "{case}");
            for ((found, expected), key) in found.into_iter().zip(&expected).zip(&keys) {
                assert_eq!(&shown(found), expected, "{case}, by {key:?}");
            }
        }
        let sorts = sorts();
        let sort = &sorts[at % sorts.len()];
        let order = crate::query::file_order(sort, "f.file_id");
        let (pop, source) = spec.cheapest(db).unwrap();
        let sql = format!(
            "{} SELECT f.file_id FROM {source} f ORDER BY {order}",
            pop.sql
        );
        let expected: Vec<i64> = db
            .prepare(&sql)
            .unwrap()
            .query_map(params_from_iter(&pop.args), |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let list = spec.indexed(db, &cat.file_index, false).unwrap().unwrap();
        let (mut after, mut paged): (Option<Position>, Vec<i64>) = (None, Vec::new());
        loop {
            let limit = 1 + expected.len() / 3;
            let page = list.page(sort, after.as_ref(), 0, limit).unwrap().unwrap();
            paged.extend(page.ids);
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert_eq!(paged, expected, "{case}, sorted {sort:?}");
        let mut every = expected.clone();
        every.sort_unstable();
        let mut found = list.up_to(every.len()).unwrap().expect(&case);
        found.sort_unstable();
        assert_eq!(found, every, "{case}");
        if let Some(less) = expected.len().checked_sub(1) {
            assert_eq!(list.up_to(less).unwrap(), None, "{case}");
        }
        let skipped = list.page(sort, None, 5, 7).unwrap().unwrap().ids;
        let some: Vec<i64> = expected.iter().skip(5).take(7).copied().collect();
        assert_eq!(skipped, some, "{case}, sorted {sort:?}");
    }
    assert!(files > 1_000, "{when}: the requests find too little");
}

/// Files of every type, in sets with and without tags, from posts and from NZB files alone.
fn mixed(files: usize) -> (crate::catalog::tests::Fixture, Vec<GroupId>, Vec<EpochId>) {
    let (fx, groups, epochs) = catalog(files);
    sql(
        &fx.catalog,
        "UPDATE files SET content_type='archives' WHERE file_id%5=1;
         UPDATE files SET content_type='unidentified' WHERE file_id%5=2;
         UPDATE files SET content_type='nzb' WHERE file_id%35=3;
         UPDATE files SET availability='available' WHERE file_id%4=1;
         UPDATE file_segments SET range_start=0,range_end=file_id%19*1000 WHERE file_id%3>0;
         INSERT INTO sets(set_id,title,content_type,set_tag,created_revision) VALUES
            (1,'One','photos','blue',1),(2,NULL,'photos','red',1),(3,'Three','archives',NULL,1),
            (4,'One','photos','blue',1);
         INSERT OR IGNORE INTO set_members(set_id,file_id,ordinal,origin)
            SELECT 1+file_id%4,file_id,file_id/2,'inferred' FROM files WHERE file_id%3=0;
         INSERT OR IGNORE INTO set_members(set_id,file_id,ordinal,origin)
            SELECT 1+file_id%3,file_id,500-file_id,'inferred' FROM files WHERE file_id%6=0;
         INSERT INTO files(file_id,content_type,display_filename,normalized_subject,normalized_sender,
            completeness,availability,created_revision)
            SELECT file_id+5000,'archives','n'||file_id||'.rar','from an nzb','n@x','unknown','unknown',1
            FROM files WHERE file_id%20=0;
         INSERT INTO nzb_file_groups(file_id,group_name)
            SELECT file_id,'alt.test.two' FROM files WHERE file_id>5000;
         INSERT INTO nzb_file_groups(file_id,group_name)
            SELECT file_id,'alt.test.unlisted' FROM files WHERE file_id>5000 AND file_id%40=0;
         INSERT INTO files_fts(files_fts) VALUES('rebuild');",
    );
    (fx, groups, epochs)
}

#[test]
fn crosspost_limit_matches_sql_and_partitions_cache_keys() {
    let (fx, groups, epochs) = catalog(40);
    let cat = &fx.catalog;
    // Article 1 already belongs to the second group. Add the other two.
    let mut first = crate::catalog::generate_synthetic_corpus(99, 1).remove(0);
    for epoch in [epochs[0], epochs[2]] {
        first.epoch_id = epoch;
        cat.ingest_batch(std::slice::from_ref(&first)).unwrap();
    }
    assert_eq!(
        count(cat, "SELECT count(*) FROM file_groups WHERE file_id=1"),
        3
    );
    store_all(cat);
    let mut spec = PopulationSpec {
        scope: QueryScope::VirtualGroups(groups),
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    let db = cat.checkout_reader().unwrap();
    let mut keys = std::collections::HashSet::new();
    for limit in [None, Some(2), Some(3), Some(50)] {
        spec.max_crosspost_groups = limit;
        assert!(keys.insert(spec.key("branches", "test", 1)));
        assert_eq!(spec.whole_scope(), limit.is_none());
        let (pop, source) = spec.cheapest(&db).unwrap();
        assert_eq!(
            pop.sql.contains("json_array_length(f.groups_json)"),
            limit.is_some()
        );
        let query = format!(
            "{} SELECT f.file_id FROM {source} f ORDER BY f.file_id",
            pop.sql
        );
        let rows = db
            .prepare(&query)
            .unwrap()
            .query_map(params_from_iter(&pop.args), |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<i64>>>()
            .unwrap();
        let mut indexed = spec
            .indexed(&db, &cat.file_index, false)
            .unwrap()
            .unwrap()
            .up_to(40)
            .unwrap()
            .unwrap();
        indexed.sort_unstable();
        assert_eq!(rows, indexed);
        assert_eq!(
            rows,
            (if limit == Some(2) { 2 } else { 1 }..=40).collect::<Vec<_>>()
        );
    }
    for invalid in [0, 1, 51] {
        spec.max_crosspost_groups = Some(invalid);
        assert!(matches!(
            spec.cheapest(&db),
            Err(ContractError::InvalidQuery(_))
        ));
    }
}

fn store_all(cat: &SqliteCatalog) {
    for _ in 0..1_000 {
        let step = cat.file_index_step().unwrap();
        if step.finished {
            assert!(step.stored > 0 && step.stored <= step.blocks);
            return;
        }
    }
    panic!("the index is never finished");
}

/// Lists that a short walk doesn't fill go on with the index, whatever their order is.
#[test]
fn a_page_in_any_order_is_the_same_from_the_index() {
    use AttributeKey::{Extension, Filename, PostDateUtc, Sender, SizeBytes, Subject};
    let (fx, _, _) = catalog(3_000);
    let cat = &fx.catalog;
    store_all(cat);
    assert!(cat.file_index.is_ready());
    let key = |field, direction, null_ordering| SortKey {
        field,
        direction,
        null_ordering,
    };
    let mut sorts = sorts();
    for field in [Filename, Subject, Sender, Extension] {
        sorts.push(vec![key(
            field,
            SortDirection::Asc,
            NullOrdering::UnknownLast,
        )]);
        sorts.push(vec![key(
            field,
            SortDirection::Desc,
            NullOrdering::UnknownFirst,
        )]);
    }
    sorts.push(vec![
        key(Extension, SortDirection::Desc, NullOrdering::UnknownLast),
        key(PostDateUtc, SortDirection::Asc, NullOrdering::UnknownFirst),
    ]);
    let spec = PopulationSpec {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        selector: Some(leaf(FieldPredicate::LteI64 {
            field: SizeBytes,
            value: 1,
        })),
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: Vec::new(),
        now: 1_700_090_000,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: Vec::new(),
    };
    let reader = cat.checkout_reader().unwrap();
    let tx = reader.unchecked_transaction().unwrap();
    let db: &rusqlite::Connection = &tx;
    let size = crate::catalog::browse::ScopeSize::of(db, &spec)
        .unwrap()
        .unwrap();
    for sort in &sorts {
        let (pop, source) = spec.cheapest(db).unwrap();
        let sql = format!(
            "{} SELECT f.file_id FROM {source} f ORDER BY {}",
            pop.sql,
            crate::query::file_order(sort, "f.file_id")
        );
        let expected: Vec<i64> = db
            .prepare(&sql)
            .unwrap()
            .query_map(params_from_iter(&pop.args), |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(expected.len() > 300);
        let (mut after, mut paged) = (None, Vec::new());
        loop {
            let page = spec
                .page(db, &cat.file_index, &size, sort, after, 0, 150)
                .unwrap();
            // Nobody has to ask again and again for files that come late in the order.
            assert!(page.ids.len() == 150 || page.next.is_none(), "{sort:?}");
            paged.extend(page.ids);
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert_eq!(paged, expected, "sorted {sort:?}");
    }
    drop(tx);
    drop(reader);
    fx.cleanup();
}

const EXPRESSION: &str = r#"{"node":"and","value":[{"node":"leaf","value":{"op":"eq","field":"extension","value":"png"}},{"node":"leaf","value":{"op":"lte_i64","field":"size_bytes","value":2}}]}"#;

#[test]
fn lists_are_the_same_as_from_the_tables() {
    let (fx, groups, _) = mixed(400);
    let cat = &fx.catalog;
    compare(cat, &groups, "nothing stored");
    cat.file_index_step().unwrap();
    compare(cat, &groups, "a part stored");
    store_all(cat);
    let last = count(cat, "SELECT max(file_id)/16 FROM files");
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM file_index_blocks WHERE block>=0 AND stored=31"
        ),
        last
    );
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM file_index_changes WHERE file_id/16<(SELECT max(file_id)/16 FROM files)"
        ),
        0
    );
    compare(cat, &groups, "all stored");
}

#[test]
fn rules_and_their_exceptions_apply() {
    let (fx, groups, _) = mixed(300);
    let cat = &fx.catalog;
    store_all(cat);
    sql(
        cat,
        &format!(
            "INSERT INTO policy_rules(rule_id,axis,target_kind,target_id) VALUES
                (1,'hide','logical_file',7),(2,'block','logical_file',8),(3,'hide','real_set',2),
                (5,'protect','logical_file',10),(6,'hide','logical_file',12);
             INSERT INTO policy_rules(axis,target_kind,target_id)
                SELECT 'hide','membership',membership_id FROM set_members WHERE file_id IN (6,24,30);
             INSERT INTO policy_rules(rule_id,axis,target_kind,predicate_json) VALUES
                (4,'hide','predicate','{EXPRESSION}');
             UPDATE policy_rules SET enabled=0 WHERE rule_id=6;
             INSERT INTO policy_rule_exceptions(rule_id,target_kind,target_id,created_at_utc)
                VALUES(1,'logical_file',7,0),(4,'logical_file',16,0),(4,'logical_file',32,0);"
        ),
    );
    assert_eq!(
        cat.with_reader(crate::policies::inline_rules)
            .unwrap()
            .len(),
        1
    );
    compare(cat, &groups, "with rules");
    // A hidden post can take a file out of a newsgroup, which the index does not know.
    sql(
        cat,
        "INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','source_observation',1);",
    );
    let spec = specs(&groups, &[]).swap_remove(0);
    let listed = cat.with_reader(|db| Ok(spec.indexed(db, &cat.file_index, false)?.is_some()));
    assert!(!listed.unwrap());
}

#[test]
fn every_change_reaches_the_lists() {
    let (fx, groups, epochs) = mixed(300);
    let cat = &fx.catalog;
    store_all(cat);
    compare(cat, &groups, "before");
    let changes = [
        "UPDATE files SET normalized_sender='someone else',extension='jpg' WHERE file_id%31=0;",
        "UPDATE files SET content_type='photos',known_bytes=99 WHERE file_id IN (2,7,33,34,35);",
        "UPDATE files SET display_filename='sample 21.png',normalized_subject='sample' WHERE file_id=40;",
        "DELETE FROM set_members WHERE file_id%9=0;",
        "UPDATE set_members SET ordinal=1,set_id=2 WHERE file_id=30 AND set_id=1;",
        "INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(4,31,1,'inferred');",
        "UPDATE file_segments SET range_end=777 WHERE file_id IN (1,2,50,51);",
        "UPDATE sets SET title='New',set_tag='red' WHERE set_id=1;",
        "UPDATE newsgroups SET followed=0 WHERE group_name='alt.test.two';",
        "DELETE FROM nzb_file_groups WHERE file_id%40=0;",
    ];
    for (at, change) in changes.iter().enumerate() {
        sql(cat, change);
        compare(cat, &groups, change);
        if at % 3 == 2 {
            store_all(cat);
            compare(cat, &groups, &format!("stored after {change}"));
        }
    }
    let post = |file: &str, part: i64, total: u32, article: i64, name: &str| CrawlCandidate {
        message_id: Some(format!("<{article}@test>")),
        raw_subject: format!("\"{file}\" yEnc ({part}/{total})"),
        base_subject: format!("\"{file}\" yEnc"),
        sender: Some(name.into()),
        post_date_utc: Some(1_700_000_000 + article % 9),
        declared_bytes: Some(100),
        article_number: article,
        observed_at_utc: 0,
        filename: Some(file.into()),
        content_type: ContentType::Archives,
        part_number: part,
        total_parts: total,
        range_start: (part - 1) * 100,
        range_end: part * 100,
    };
    let crawl = |epoch: usize, rows: &[CrawlCandidate]| {
        let (at, until) = (rows[0].article_number, rows[rows.len() - 1].article_number);
        cat.ingest_crawl_subranges(
            epochs[epoch],
            &[(at as u64, until as u64, "processed")],
            rows,
        )
        .unwrap();
    };
    let many: Vec<_> = (0..60)
        .map(|n| post(&format!("long{n}.rar"), 1, 3, 900_000 + n, "crawl@x"))
        .collect();
    crawl(0, &many);
    compare(cat, &groups, "a crawl with new files");
    store_all(cat);
    crawl(0, &[post("long3.rar", 2, 3, 900_100, "crawl@x")]);
    compare(cat, &groups, "a file that got a part");
    // The same articles in another newsgroup.
    crawl(2, &many[10..20]);
    compare(cat, &groups, "cross-posts");
    store_all(cat);
    compare(cat, &groups, "all stored again");
}

#[test]
fn removed_files_and_newsgroups_leave_the_lists() {
    let (fx, groups, _) = mixed(300);
    let cat = &fx.catalog;
    store_all(cat);
    compare(cat, &groups, "before");
    cat.begin_group_removal(groups[1]).unwrap();
    let mut cursor = Default::default();
    while let Some(step) = cat.remove_group_step(groups[1], cursor, 40).unwrap() {
        cursor = step.next;
    }
    compare(cat, &groups, "a newsgroup less");
    cat.execute_group_removal(groups[1], true, true).unwrap();
    compare(cat, &groups, "all of it is gone");
    store_all(cat);
    compare(cat, &groups, "stored after that");
}

#[test]
fn a_reader_with_an_older_state_finds_what_it_sees() {
    let (fx, groups, _) = mixed(200);
    let cat = &fx.catalog;
    store_all(cat);
    let spec = specs(&groups, &[]).swap_remove(4);
    let total = |db: &Connection| {
        let list = spec.indexed(db, &cat.file_index, false).unwrap().unwrap();
        list.tally(&[], None).unwrap().unwrap().0
    };
    let reader = cat.checkout_reader().unwrap();
    let old = reader.unchecked_transaction().unwrap();
    let before = total(&old);
    sql(
        cat,
        "UPDATE files SET content_type='videos' WHERE file_id<50;",
    );
    let after = cat.with_reader(|db| Ok(total(db))).unwrap();
    assert!(after < before);
    assert_eq!(total(&old), before);
    store_all(cat);
    assert_eq!(cat.with_reader(|db| Ok(total(db))).unwrap(), after);
    assert_eq!(total(&old), before);
}

#[test]
fn an_index_of_another_format_is_made_anew() {
    let (fx, groups, _) = mixed(200);
    let cat = &fx.catalog;
    store_all(cat);
    sql(
        cat,
        "UPDATE file_index_blocks SET version=77 WHERE block=-1; UPDATE file_index SET data=x'00';",
    );
    cat.file_index.forget();
    compare(cat, &groups, "another format");
    store_all(cat);
    compare(cat, &groups, "stored in this format");
}

/// Copies every row into a catalog that is as new as the migration `version`.
fn copy_to_older(cat: &SqliteCatalog, dir: &std::path::Path, version: i64) {
    let older = SqliteCatalog::make_older(dir, version);
    older
        .set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)
        .unwrap();
    older.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    let tables: Vec<String> = older
        .prepare(
            "SELECT name FROM pragma_table_list WHERE schema='main' AND type='table'
             AND name NOT LIKE 'sqlite%' AND name<>'schema_migrations'",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let reader = cat.checkout_reader().unwrap();
    for table in tables {
        older.execute(&format!("DELETE FROM {table}"), []).unwrap();
        // Later migrations may have added columns.
        let columns = older.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = columns.column_names().collect::<Vec<_>>().join(",");
        let mut read = reader
            .prepare(&format!("SELECT {columns} FROM {table}"))
            .unwrap();
        let marks = vec!["?"; read.column_count()].join(",");
        let mut put = older
            .prepare(&format!("INSERT INTO {table}({columns}) VALUES({marks})"))
            .unwrap();
        let mut rows = read.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let values = (0..put.parameter_count()).map(|at| row.get_unwrap::<_, Value>(at));
            put.execute(params_from_iter(values)).unwrap();
        }
    }
    older
        .execute_batch("INSERT INTO files_fts(files_fts) VALUES('rebuild')")
        .unwrap();
}

#[test]
fn a_catalog_of_the_version_before_keeps_its_lists() {
    let (fx, groups, _) = mixed(400);
    let dir = fx.base.join("older");
    copy_to_older(&fx.catalog, &dir, 22);
    let cat = SqliteCatalog::open(&dir).unwrap();
    assert_eq!(
        count(&cat, "SELECT max(version) FROM schema_migrations"),
        26
    );
    let files = count(&fx.catalog, "SELECT count(*) FROM files");
    assert_eq!(count(&cat, "SELECT count(*) FROM files"), files);
    // The upgrade itself leaves all of the index to the background work.
    assert_eq!(count(&cat, "SELECT count(*) FROM file_index"), 0);
    compare(&cat, &groups, "just upgraded");
    cat.file_index_step().unwrap();
    compare(&cat, &groups, "partly stored after the upgrade");
    store_all(&cat);
    compare(&cat, &groups, "stored after the upgrade");
}

#[test]
fn a_change_while_a_block_is_stored_is_not_lost() {
    let (fx, groups, _) = mixed(200);
    let cat = &fx.catalog;
    let made = cat.make_blocks(&[0, 1, 2], false).unwrap();
    sql(
        cat,
        "UPDATE files SET extension='late' WHERE file_id=20; DELETE FROM set_members WHERE file_id=21;",
    );
    cat.store_blocks(&made, false).unwrap();
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM file_index_changes WHERE file_id IN (20,21)"
        ),
        2
    );
    compare(cat, &groups, "changed while it was read");
    let sizes = cat.make_blocks(&[0, 1, 2], true).unwrap();
    sql(
        cat,
        "UPDATE file_segments SET range_end=12345 WHERE file_id=22;",
    );
    cat.store_blocks(&sizes, true).unwrap();
    compare(cat, &groups, "a part changed while sizes were read");
}

#[test]
fn storing_does_not_count_as_a_change_of_the_catalog() {
    let (fx, ..) = mixed(100);
    let before = fx.catalog.current_publication_meta().unwrap();
    store_all(&fx.catalog);
    assert_eq!(fx.catalog.current_publication_meta().unwrap(), before);
}

#[test]
fn set_numbers_match_sql_and_drill_down_without_new_columns() {
    use crate::catalog::threaded::*;
    let (fx, _, _) = catalog(40);
    let cat = &fx.catalog;
    sql(cat, "UPDATE files SET content_type='videos' WHERE file_id NOT IN (1,2,6);
        UPDATE files SET normalized_subject=CASE file_id WHEN 1 THEN 'trip set_04' WHEN 2 THEN 'trip 04 - 002.jpg' ELSE 'beach' END,
        display_filename=CASE file_id WHEN 6 THEN 'beach_012.jpg' ELSE 'trip_04_002.jpg' END;");
    store_all(cat);
    let mut spec = PopulationSpec {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    for (path, expected) in [
        (vec![], 3),
        (vec![(Grouping::SetNumber, Some("Set 4".into()), None)], 2),
        (vec![(Grouping::SetNumber, None, None)], 1),
    ] {
        spec.path = path;
        let db = cat.checkout_reader().unwrap();
        let (mut pop, source) = spec.build(&db, crate::query::Drive::Scope).unwrap();
        let table = pop
            .tally(&db, &source, &[Grouping::SetNumber], None)
            .unwrap();
        let index = spec.indexed(&db, &cat.file_index, false).unwrap().unwrap();
        let indexed = index.tally(&[Grouping::SetNumber], None).unwrap().unwrap();
        for (count, levels) in [table, indexed] {
            assert_eq!(count, expected);
            if expected != 2 {
                assert!(
                    levels[0]
                        .iter()
                        .any(|b| b.value.is_none() && b.label == "No set" && b.files == 1)
                );
            }
            if expected != 1 {
                assert!(levels[0].iter().any(|b| b.label == "Set 4" && b.files == 2));
            }
        }
    }
    let mut download = ThreadDownload {
        scope: QueryScope::FollowedGroups,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: vec![
            ThreadGroupKey::Sender,
            ThreadGroupKey::SubjectPattern,
            ThreadGroupKey::SetNumber,
        ],
        starts: vec![DownloadStart {
            files: vec![FileId(2), FileId(6)],
            at: 0,
            label: Some("Ann".into()),
        }],
    };
    let paths = download.folders(cat, &[FileId(2), FileId(6)]).unwrap();
    assert_eq!(paths[0], ["Ann", "trip", "Set 4"]);
    assert_eq!(paths[1], ["Ann", "beach"]);
    for (at, label, expected) in [
        (1, "trip", vec!["trip", "Set 4"]),
        (2, "Set 4", vec!["Set 4"]),
    ] {
        download.starts[0].at = at;
        download.starts[0].label = Some(label.into());
        assert_eq!(download.folders(cat, &[FileId(2)]).unwrap()[0], expected);
    }
    fx.cleanup();
}

#[test]
fn sender_branches_and_filters_agree_across_existing_spellings() {
    use crate::catalog::threaded::*;
    let (fx, _, _) = catalog(40);
    let cat = &fx.catalog;
    sql(
        cat,
        r#"UPDATE files SET content_type='videos' WHERE file_id NOT IN (1,2,6,7,18,19,35,36,37);
       UPDATE files SET known_bytes=file_id,post_date_utc=file_id,normalized_sender=CASE file_id
       WHEN 1 THEN 'Alice <alice@example.com>' WHEN 2 THEN 'alice@example.com (Alice)'
       WHEN 18 THEN '"Alice" <ALICE@EXAMPLE.COM>' WHEN 19 THEN '<alice@example.com>'
       WHEN 35 THEN 'alice@example.com' WHEN 36 THEN 'Alice (alice@example.com)'
       WHEN 37 THEN 'alice@example.com (alice@example.com)'
       WHEN 6 THEN 'Bob <bob@example.com>' ELSE 'anon poster' END;
       INSERT OR IGNORE INTO senders(normalized_sender) SELECT normalized_sender FROM files;"#,
    );
    store_all(cat);
    let sender = Grouping::Attribute(AttributeKey::Sender);
    let mut spec = PopulationSpec {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    let check = |spec: &PopulationSpec, expected| {
        let db = cat.checkout_reader().unwrap();
        let (mut pop, source) = spec.build(&db, crate::query::Drive::Scope).unwrap();
        let table = pop.tally(&db, &source, &[sender], None).unwrap();
        let index = spec.indexed(&db, &cat.file_index, false).unwrap().unwrap();
        let indexed = index.tally(&[sender], None).unwrap().unwrap();
        for (count, levels) in [table, indexed] {
            assert_eq!(count, expected);
            assert_eq!(levels[0].len(), if expected == 9 { 4 } else { 1 });
            let alice = levels[0]
                .iter()
                .find(|b| b.value.as_deref() == Some("alice <alice@example.com>"))
                .unwrap();
            assert_eq!(alice.label, "alice <alice@example.com>");
            assert_eq!((alice.files, alice.bytes, alice.latest), (4, 57, Some(36)));
        }
    };
    check(&spec, 9);
    spec.path
        .push((sender, Some("alice <alice@example.com>".into()), None));
    check(&spec, 4);
    spec.path.clear();
    spec.selector = Some(eq(AttributeKey::Sender, "Alice <ALICE@example.com>"));
    check(&spec, 4);
    let req:ThreadNodesRequest=serde_json::from_value(serde_json::json!({
        "scope":{"scope":"followed_groups"},"content_type":"photos","hide_known_incomplete":false,
        "evaluated_at_utc_secs":0,"timezone_offset_secs":0,"levels":[{"key":"sender","sort_by":"count","direction":"desc"}],
        "path":[{"key":"sender","value":"alice <alice@example.com>"}],"leaf_sort_keys":[]
    })).unwrap();
    let page = cat.query_thread_nodes(&req, &[]).unwrap();
    assert_eq!(
        page.files
            .iter()
            .map(|f| f.file_id.get())
            .collect::<Vec<_>>(),
        [1, 2, 18, 36]
    );
    let dl: ThreadDownload = serde_json::from_value(serde_json::json!({
        "scope": {"scope": "followed_groups"},
        "evaluated_at_utc_secs": 0,
        "timezone_offset_secs": 0,
        "levels": ["content_type", "sender"],
        "starts": [{"files": ["1", "2", "36", "37"], "at": 0, "label": "photos"}]
    }))
    .unwrap();
    let folders = dl
        .folders(cat, &[FileId(1), FileId(2), FileId(36), FileId(37)])
        .unwrap();
    assert_eq!(folders[3], ["photos", "alice@example.com"]);
    assert!(
        folders[..3]
            .iter()
            .all(|p| p == &["photos", "alice <alice@example.com>"])
    );
    assert_eq!(
        cat.senders_containing("alice", Some(ContentType::Photos), 50)
            .unwrap(),
        ["alice <alice@example.com>", "alice@example.com"]
    );
    let ast = QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: true,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size: 50,
    };
    let compiled = crate::query::compile_query(&ast).unwrap();
    let hierarchy = cat
        .compute_hierarchy_buckets(&compiled, AttributeKey::Sender, 10)
        .unwrap();
    let alice_bucket = hierarchy
        .iter()
        .find(|b| b.value.as_deref() == Some("alice <alice@example.com>"))
        .unwrap();
    assert_eq!(alice_bucket.count, 4);
    fx.cleanup();
}

fn group_population(scope: QueryScope) -> PopulationSpec {
    PopulationSpec {
        scope,
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    }
}

#[test]
fn combined_group_scope_includes_both_members_and_the_crosspost_once() {
    use crate::catalog::{
        CategoryDeleteRequest,
        threaded::{ThreadGroupKey, ThreadPathSegment},
    };
    let (fx, groups, _) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        &format!(
            "UPDATE files SET content_type='photos';
         DELETE FROM file_groups;
         INSERT INTO file_groups(group_id,kind,file_id,post_date_utc) VALUES
            ({a},0,1,1),({b},0,2,2),({a},0,3,3),({b},0,3,3);",
            a = groups[0].get(),
            b = groups[1].get(),
        ),
    );
    let a = "alt.test.one";
    cat.combine_groups(
        "group_name",
        &[a.into(), "alt.test.two".into()],
        Some(a),
        None,
    )
    .unwrap();
    store_all(cat);
    let spec = PopulationSpec {
        path: vec![(
            Grouping::Attribute(AttributeKey::GroupName),
            Some(a.into()),
            None,
        )],
        ..group_population(QueryScope::FollowedGroups)
    };
    let db = cat.checkout_reader().unwrap();
    for (pop, source) in [
        spec.build(&db, crate::query::Drive::Scope).unwrap(),
        spec.cheapest(&db).unwrap(),
    ] {
        assert_eq!(pop.count(&db, &source).unwrap(), 3);
    }
    let index = spec.indexed(&db, &cat.file_index, false).unwrap().unwrap();
    assert_eq!(index.up_to(3).unwrap().unwrap(), [1, 2, 3]);
    drop(db);

    let request = CategoryDeleteRequest {
        scope: spec.scope,
        content_type: spec.content_type,
        predicates: vec![],
        delete_local_copies: None,
        include_protected: None,
        confirmed: Some(true),
        within: vec![ThreadPathSegment {
            key: ThreadGroupKey::GroupName,
            value: Some(a.into()),
            set_id: None,
        }],
        search_phrase: None,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        block_predicates: vec![],
    };
    let plan = cat.plan_category_delete(&request).unwrap();
    assert_eq!((plan.matching_files, plan.eligible_files), (3, 3));
    assert_eq!(
        cat.category_files(&request, FileId(20)).unwrap().file_ids,
        [FileId(1), FileId(2), FileId(3)]
    );
    fx.cleanup();
}

fn sql_branch_ids(db: &Connection, spec: &PopulationSpec) -> Vec<i64> {
    let (pop, source) = spec.cheapest(db).unwrap();
    let sql = format!("{} SELECT file_id FROM {source} ORDER BY file_id", pop.sql);
    db.prepare(&sql)
        .unwrap()
        .query_map(params_from_iter(&pop.args), |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn sender_branch_tokens_are_not_decoded_twice() {
    let (fx, _, _) = catalog(32);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type=CASE WHEN file_id IN (1,17,18,19) THEN 'photos' ELSE 'videos' END,
           known_bytes=file_id, normalized_sender=CASE file_id
             WHEN 1 THEN 'a&amp;#38;'
             WHEN 17 THEN 'a&#38;'
             WHEN 18 THEN '(a&amp;[b]) (a&amp;[b])'
             ELSE 'a& (b)' END;",
    );
    store_all(cat);
    let key = Grouping::Attribute(AttributeKey::Sender);
    let parent = group_population(QueryScope::FollowedGroups);
    let db = cat.checkout_reader().unwrap();
    let (mut pop, source) = parent.cheapest(&db).unwrap();
    let (total, levels) = pop.tally(&db, &source, &[key], None).unwrap();
    assert_eq!((total, levels[0].len()), (4, 4));
    for reuse in [false, true] {
        cat.file_index
            .opt_flags
            .membership_reuse
            .store(reuse, Ordering::Relaxed);
        let list = parent
            .indexed(&db, &cat.file_index, false)
            .unwrap()
            .unwrap();
        let (count, indexed) = list.tally(&[key], None).unwrap().unwrap();
        assert_eq!(count, total);
        assert_eq!(shown(indexed[0].clone()), shown(levels[0].clone()));
        for (token, raw, id) in [
            ("a&#38;", "a&amp;#38;", 1),
            ("a&", "a&#38;", 17),
            ("\"a&[b]\"", "(a&amp;[b]) (a&amp;[b])", 18),
            ("a& (b)", "a& (b)", 19),
        ] {
            let bucket = levels[0]
                .iter()
                .find(|b| b.value.as_deref() == Some(token))
                .unwrap();
            let idx_bucket = indexed[0]
                .iter()
                .find(|b| b.value.as_deref() == Some(token))
                .unwrap();
            assert_eq!((bucket.files, bucket.bytes), (1, id as u64));
            let branch = PopulationSpec {
                path: vec![(key, bucket.value.clone(), None)],
                ..parent.clone()
            };
            assert_eq!(
                cat.file_index.narrow_in_snapshot(&db, &branch).unwrap(),
                reuse
            );
            let filter = PopulationSpec {
                selector: Some(eq(AttributeKey::Sender, raw)),
                ..parent.clone()
            };
            let pred = PopulationSpec {
                selector: bucket.predicate.clone(),
                ..parent.clone()
            };
            let idx_pred = PopulationSpec {
                selector: idx_bucket.predicate.clone(),
                ..parent.clone()
            };
            for spec in [branch, filter, pred, idx_pred] {
                assert_eq!(sql_branch_ids(&db, &spec), [id]);
                let expanded = spec.indexed(&db, &cat.file_index, false).unwrap().unwrap();
                assert_eq!(expanded.up_to(1).unwrap().unwrap(), [id]);
            }
        }
    }
    drop(db);

    // P1-6: Combining distinct canonical sender tokens preserves both members without re-decoding.
    let (group, _) = cat
        .combine_groups(
            "sender",
            &["a&#38;".into(), "a&".into()],
            Some("a&#38;"),
            Some("Both"),
        )
        .unwrap();
    assert_eq!(group.canonical_key, "a&#38;");
    assert_eq!(group.members, vec!["a&".to_owned(), "a&#38;".to_owned()]);
    let db = cat.checkout_reader().unwrap();
    let (mut pop, source) = parent.cheapest(&db).unwrap();
    let (total, levels) = pop.tally(&db, &source, &[key], None).unwrap();
    assert_eq!((total, levels[0].len()), (4, 3));
    let combined_bucket = levels[0]
        .iter()
        .find(|b| b.value.as_deref() == Some("a&#38;"))
        .unwrap();
    assert_eq!(combined_bucket.value.as_deref(), Some("a&#38;"));
    assert_eq!(combined_bucket.files, 2);
    let combined_branch = PopulationSpec {
        path: vec![(key, combined_bucket.value.clone(), None)],
        ..parent.clone()
    };
    let combined_pred = PopulationSpec {
        selector: combined_bucket.predicate.clone(),
        ..parent.clone()
    };
    for spec in [combined_branch, combined_pred] {
        assert_eq!(sql_branch_ids(&db, &spec), [1, 17]);
        let expanded = spec.indexed(&db, &cat.file_index, false).unwrap().unwrap();
        assert_eq!(expanded.up_to(2).unwrap().unwrap(), [1, 17]);
    }
    let idx = parent
        .indexed(&db, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (idx_total, idx_levels) = idx.tally(&[key], None).unwrap().unwrap();
    assert_eq!(idx_total, total);
    assert_eq!(shown(idx_levels[0].clone()), shown(levels[0].clone()));
    drop(db);

    let (removed, _) = cat.uncombine_group("sender", None, Some("a&#38;")).unwrap();
    assert_eq!(removed, 1);
    assert!(cat.alias_map().unwrap().is_empty());

    // Unobserved nested RFC 2047 alias member must not match an unrelated `bob` sender.
    sql(
        cat,
        "UPDATE files SET content_type='photos', known_bytes=20, normalized_sender='bob' WHERE file_id=20;",
    );
    store_all(cat);
    cat.combine_groups(
        "sender",
        &[
            "a&#38;".into(),
            "=?utf-8?q?=3D=3Futf-8=3Fq=3Fbob=3F=3D?=".into(),
        ],
        Some("a&#38;"),
        Some("Nested"),
    )
    .unwrap();
    let db = cat.checkout_reader().unwrap();
    let (mut pop, source) = parent.cheapest(&db).unwrap();
    let (_, sql_levels) = pop.tally(&db, &source, &[key], None).unwrap();
    let idx = parent
        .indexed(&db, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (_, idx_levels) = idx.tally(&[key], None).unwrap().unwrap();
    for levels in [&sql_levels[0], &idx_levels[0]] {
        let nested_bucket = levels
            .iter()
            .find(|b| b.value.as_deref() == Some("a&#38;"))
            .unwrap();
        let pred_spec = PopulationSpec {
            selector: Some(nested_bucket.predicate.clone().expect("verified predicate")),
            ..parent.clone()
        };
        assert_eq!(sql_branch_ids(&db, &pred_spec), [1]);
        let expanded = pred_spec
            .indexed(&db, &cat.file_index, false)
            .unwrap()
            .unwrap();
        assert_eq!(expanded.up_to(5).unwrap().unwrap(), [1]);
    }
    drop(db);
    fx.cleanup();
}

#[test]
fn combined_group_child_keeps_crosspost_outside_parent_scope_with_membership_reuse() {
    use crate::catalog::{
        CategoryDeleteRequest,
        threaded::{ThreadGroupKey, ThreadPathSegment},
    };
    let (fx, groups, _) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        &format!(
            "UPDATE files SET content_type='photos', known_bytes=file_id*10;
         INSERT INTO newsgroups(group_id,group_name,followed) VALUES(50,'alt.test.unrelated',0);
         DELETE FROM file_groups;
         INSERT INTO file_groups(group_id,kind,file_id,post_date_utc) VALUES
            ({b},0,1,1),({c},0,1,1),({a},0,17,17),({c},0,17,17),(50,0,17,17),({c},0,18,18);",
            a = groups[0].get(),
            b = groups[1].get(),
            c = groups[2].get(),
        ),
    );
    let b = "alt.test.two";
    cat.combine_groups(
        "group_name",
        &[b.into(), "alt.test.three".into()],
        Some(b),
        None,
    )
    .unwrap();
    store_all(cat);
    let key = Grouping::Attribute(AttributeKey::GroupName);
    let parent = group_population(QueryScope::VirtualGroups(groups[..2].to_vec()));
    let child = PopulationSpec {
        path: vec![(key, Some(b.into()), None)],
        ..parent.clone()
    };
    let request = CategoryDeleteRequest {
        scope: parent.scope.clone(),
        content_type: parent.content_type,
        predicates: vec![],
        delete_local_copies: None,
        include_protected: None,
        confirmed: Some(true),
        within: vec![ThreadPathSegment {
            key: ThreadGroupKey::GroupName,
            value: Some(b.into()),
            set_id: None,
        }],
        search_phrase: None,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        block_predicates: vec![],
    };
    let db = cat.checkout_reader().unwrap();
    let (mut pop, source) = parent.cheapest(&db).unwrap();
    let (count, levels) = pop.tally(&db, &source, &[key], None).unwrap();
    assert_eq!(count, 2);
    assert_eq!(sql_branch_ids(&db, &child), [1, 17]);
    for reuse in [false, true] {
        cat.file_index
            .opt_flags
            .membership_reuse
            .store(reuse, Ordering::Relaxed);
        let list = parent
            .indexed(&db, &cat.file_index, false)
            .unwrap()
            .unwrap();
        let (total, buckets) = list.tally(&[key], None).unwrap().unwrap();
        assert_eq!(total, 2);
        assert_eq!(buckets[0].len(), 2);
        assert_eq!(shown(buckets[0].clone()), shown(levels[0].clone()));
        for (name, files, bytes) in [("alt.test.one", 1, 170), (b, 2, 180)] {
            let bucket = buckets[0]
                .iter()
                .find(|v| v.value.as_deref() == Some(name))
                .unwrap();
            assert_eq!((bucket.files, bucket.bytes), (files, bytes));
        }
        assert_eq!(
            cat.file_index.narrow_in_snapshot(&db, &child).unwrap(),
            reuse
        );
        let plan = cat.plan_category_delete(&request).unwrap();
        assert_eq!((plan.matching_files, plan.eligible_files), (2, 2));
        assert_eq!(
            cat.category_files(&request, FileId(20)).unwrap().file_ids,
            [FileId(1), FileId(17)]
        );
        let expanded = child.indexed(&db, &cat.file_index, false).unwrap().unwrap();
        assert_eq!(
            expanded.up_to(2).unwrap().unwrap(),
            [1, 17],
            "reuse={reuse}"
        );
        assert_eq!(expanded.tally(&[], None).unwrap().unwrap().0, 2);
    }
    drop(db);
    fx.cleanup();
}

#[test]
fn manual_group_aliases_match_sql_without_double_counting_crossposts() {
    use crate::catalog::{
        AggregateWait,
        threaded::{
            ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadPathSegment, ThreadSortBy,
        },
    };
    let (fx, groups, _) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        &format!(
            "UPDATE files SET content_type=CASE WHEN file_id IN (1, 2) THEN 'photos' ELSE 'videos' END,
                known_bytes=file_id*100, post_date_utc=1700000000+file_id,
                normalized_sender=CASE file_id WHEN 1 THEN 'Alice <alice@example.com>' ELSE 'Bob <bob@example.com>' END;
             DELETE FROM file_groups;
             INSERT INTO file_groups(group_id, kind, file_id, post_date_utc) VALUES
                ({g1}, 0, 1, 1700000001),
                ({g1}, 0, 2, 1700000002),
                ({g2}, 0, 2, 1700000002);
             INSERT OR IGNORE INTO senders(normalized_sender) SELECT normalized_sender FROM files;",
            g1 = groups[0].get(),
            g2 = groups[1].get(),
        ),
    );
    let g1_name: String = cat
        .with_reader(|db| {
            db.query_row(
                "SELECT group_name FROM newsgroups WHERE group_id=?1",
                [groups[0].get()],
                |r| r.get(0),
            )
            .map_err(|e| ContractError::Persistence(e.to_string()))
        })
        .unwrap();
    let g2_name: String = cat
        .with_reader(|db| {
            db.query_row(
                "SELECT group_name FROM newsgroups WHERE group_id=?1",
                [groups[1].get()],
                |r| r.get(0),
            )
            .map_err(|e| ContractError::Persistence(e.to_string()))
        })
        .unwrap();
    store_all(cat);

    // Combine both senders and both crossposted newsgroups.
    cat.combine_groups(
        "sender",
        &[
            "alice <alice@example.com>".into(),
            "bob <bob@example.com>".into(),
        ],
        Some("alice <alice@example.com>"),
        Some("Alice & Bob"),
    )
    .unwrap();
    cat.combine_groups(
        "group_name",
        &[g1_name.clone(), g2_name],
        Some(&g1_name),
        Some("All Alias Groups"),
    )
    .unwrap();

    let req = |key| ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_700_000_100,
        timezone_offset_secs: 0,
        levels: vec![ThreadLevelSpec {
            key,
            sort_by: ThreadSortBy::Count,
            direction: SortDirection::Desc,
        }],
        path: vec![],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(50),
    };

    // Sender combine: 1 branch with 2 unique files (300 bytes).
    let sender_idx = cat
        .query_thread_nodes(&req(ThreadGroupKey::Sender), &[])
        .unwrap();
    assert_eq!(sender_idx.branches.len(), 1);
    assert_eq!(sender_idx.branches[0].file_count, 2);
    assert_eq!(sender_idx.branches[0].label, "Alice & Bob");

    // Crossposted group combine: 1 branch with 2 unique files (NOT 3!).
    let group_idx = cat
        .query_thread_nodes(&req(ThreadGroupKey::GroupName), &[])
        .unwrap();
    assert_eq!(group_idx.branches.len(), 1);
    assert_eq!(group_idx.branches[0].file_count, 2);
    assert_eq!(group_idx.branches[0].label, "All Alias Groups");

    // Drill-down inside combined sender must return BOTH alice and bob's files via reverse expansion.
    let mut drill = req(ThreadGroupKey::Sender);
    drill.path.push(ThreadPathSegment {
        key: ThreadGroupKey::Sender,
        value: Some("alice <alice@example.com>".into()),
        set_id: None,
    });
    let drilled = cat
        .browse_thread_nodes(&drill, AggregateWait::default())
        .unwrap();
    assert_eq!(drilled.files.len(), 2);

    // Confirm browse_thread_nodes on GroupName also skips the sum shortcut and reports 2.
    let group_browse = cat
        .browse_thread_nodes(&req(ThreadGroupKey::GroupName), AggregateWait::default())
        .unwrap();
    assert_eq!(group_browse.branches.len(), 1);
    assert_eq!(group_browse.branches[0].file_count, 2);
    fx.cleanup();
}

#[test]
fn set_number_backfill_preserves_posted_and_pending_changes() {
    let (fx, _, _) = catalog(20);
    let cat = &fx.catalog;
    sql(cat, "UPDATE files SET normalized_subject='trip set_04'");
    store_all(cat);
    let key = part_key(0, 0, Columns::SET_NUMBER);
    let blob = |key: i64| -> Vec<u8> {
        cat.checkout_reader()
            .unwrap()
            .query_row("SELECT data FROM file_index WHERE part=?1", [key], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let expected = blob(key);
    let posted = blob(part_key(0, 0, Columns::POSTED));
    sql(
        cat,
        &format!(
            "DELETE FROM file_index WHERE part={key};
         UPDATE file_index_blocks SET stored=stored & ~16 WHERE block=0;
         UPDATE files SET normalized_subject='trip set_09' WHERE file_id=1;"
        ),
    );
    let sign = || {
        Blocks::read(&cat.checkout_reader().unwrap())
            .unwrap()
            .all
            .remove(0)
    };
    let mut before = sign();
    assert!(before.is_near());
    assert_eq!(before.changes.len(), 1);
    assert!(Columns(before.stored).has(Columns::POSTED));
    assert!(!Columns(before.stored).has(Columns::SET_NUMBER));
    store_all(cat);
    before.stored |= Columns::SET_NUMBER.0;
    assert_eq!(sign(), before);
    assert_eq!(blob(key), expected, "backfill must use base names");
    assert_eq!(blob(part_key(0, 0, Columns::POSTED)), posted);
    fx.cleanup();
}

#[test]
fn optional_columns_do_not_redecode_first_and_corrupt_set_number_falls_back() {
    // One complete block plus the unstored tail.
    let (fx, _, _) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos',
            normalized_subject='Collection Set 03 - 01/10 yEnc',
            display_filename='pic_01.jpg';",
    );
    store_all(cat);
    cat.file_index.forget();
    cat.file_index.telemetry.reset();

    let spec_first = PopulationSpec {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    let reader = cat.checkout_reader().unwrap();
    let list = spec_first
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    list.tally(&[Grouping::Attribute(AttributeKey::Extension)], None)
        .unwrap()
        .unwrap();
    assert_eq!(cat.file_index.first_decodes(), 1);

    let mut sizer = Sizer::patient(&reader, &cat.posted_sizes).unwrap();
    list.tally(
        &[Grouping::SetNumber, Grouping::SubjectPattern],
        Some(&mut sizer),
    )
    .unwrap()
    .unwrap();
    assert_eq!(cat.file_index.first_decodes(), 1);
    let cached = cat.file_index.cache().blocks[&0].parts[0].clone().unwrap();
    assert!(
        cached.columns().has(
            Columns::FIRST
                .with(Columns::POSTED)
                .with(Columns::PATTERNS)
                .with(Columns::SET_NUMBER)
        )
    );
    drop(reader);

    // Corrupt the persisted SET_NUMBER blob for block 0, kind 0 and confirm safe on-demand fallback.
    let key = super::part_key(0, 0, Columns::SET_NUMBER);
    sql(
        cat,
        &format!("UPDATE file_index SET data = X'DEADBEEF' WHERE part = {key}"),
    );
    cat.file_index.forget();
    let reader = cat.checkout_reader().unwrap();
    let list = spec_first
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (_, buckets) = list.tally(&[Grouping::SetNumber], None).unwrap().unwrap();
    assert!(
        !buckets[0].is_empty(),
        "corrupt SET_NUMBER must fall back safely"
    );
    assert!(
        buckets[0]
            .iter()
            .any(|b| b.value.as_deref() == Some("Set 3"))
    );
    drop(reader);
    fx.cleanup();
}

#[test]
fn numeric_zone_maps_skip_impossible_ranges_but_keep_dirty_blocks() {
    use AttributeKey::{PostDateUtc, SizeBytes};
    use FieldPredicate::{GteI64, IsUnknown, LteI64};
    let (fx, _, _) = catalog(20);
    let cat = &fx.catalog;
    sql(cat, "UPDATE files SET post_date_utc=100, known_bytes=500");
    store_all(cat);
    let scan = |selector| {
        let spec = PopulationSpec {
            scope: QueryScope::FollowedGroups,
            content_type: Some(ContentType::Photos),
            selector: Some(selector),
            hide_known_incomplete: false,
            search_phrase: None,
            max_crosspost_groups: None,
            rules: vec![],
            now: 0,
            offset: 0,
            mode: PopulationMode::GroupedBrowse,
            path: vec![],
        };
        cat.file_index.telemetry.reset();
        let db = cat.checkout_reader().unwrap();
        let (mut pop, source) = spec.build(&db, crate::query::Drive::Scope).unwrap();
        let (expected, _) = pop.tally(&db, &source, &[], None).unwrap();
        let index = spec.indexed(&db, &cat.file_index, false).unwrap().unwrap();
        let (total, _) = index.tally(&[], None).unwrap().unwrap();
        assert_eq!(total, expected, "{:?}", spec.selector);
        let (_, loaded, skipped, ..) = cat.file_index.telemetry.snapshot();
        assert_eq!(loaded + skipped, 2);
        (total, skipped)
    };
    let date = leaf(GteI64 {
        field: PostDateUtc,
        value: 101,
    });
    let size = leaf(LteI64 {
        field: SizeBytes,
        value: 499,
    });
    assert_eq!(scan(date.clone()), (0, 1));
    assert_eq!(scan(size.clone()), (0, 1));
    assert_eq!(scan(eq(SizeBytes, "499")), (0, 1));
    assert_eq!(scan(eq(SizeBytes, "500")).1, 0);
    let inclusive = MemberExpr::And(vec![
        leaf(GteI64 {
            field: PostDateUtc,
            value: 100,
        }),
        leaf(LteI64 {
            field: SizeBytes,
            value: 500,
        }),
    ]);
    assert_eq!(scan(inclusive.clone()), (20, 0));
    assert_eq!(scan(MemberExpr::Or(vec![date.clone(), inclusive])), (20, 0));
    assert_eq!(scan(MemberExpr::Not(Box::new(size.clone()))), (20, 0));
    assert_eq!(scan(leaf(IsUnknown { field: SizeBytes })), (0, 0));
    let both = MemberExpr::And(vec![date.clone(), MemberExpr::And(vec![size.clone()])]);
    assert_eq!(scan(both.clone()), (0, 1));
    sql(
        cat,
        "UPDATE files SET post_date_utc=101, known_bytes=499 WHERE file_id=1",
    );
    assert_eq!(scan(both), (1, 0));
    sql(
        cat,
        "UPDATE files SET post_date_utc=NULL, known_bytes=NULL WHERE file_id IN (1,2)",
    );
    store_all(cat);
    assert_eq!(scan(date), (0, 0));
    assert_eq!(scan(size), (0, 0));
    fx.cleanup();
}

#[test]
fn zone_maps_skip_out_of_scope_clean_blocks_and_keep_dirty_blocks_eligible() {
    let (fx, groups, _) = catalog(40);
    let cat = &fx.catalog;
    let g0 = groups[0].get();
    let g1 = groups[1].get();
    // Put block 0 (file_id 1..15) strictly in group 0 (videos), rest in group 1 (photos).
    sql(
        cat,
        &format!(
            "UPDATE files SET content_type = CASE WHEN file_id < 16 THEN 'videos' ELSE 'photos' END;
             DELETE FROM file_groups;
             INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
             SELECT CASE WHEN file_id < 16 THEN {g0} ELSE {g1} END,
                    CASE WHEN file_id < 16 THEN 1 ELSE 0 END,
                    file_id, post_date_utc FROM files;"
        ),
    );
    store_all(cat);
    cat.file_index.forget();
    cat.file_index.telemetry.reset();

    let spec = PopulationSpec {
        scope: QueryScope::Group(groups[1]),
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    let reader = cat.checkout_reader().unwrap();
    let list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (total, _) = list
        .tally(&[Grouping::Attribute(AttributeKey::Extension)], None)
        .unwrap()
        .unwrap();
    assert!(total > 0);
    assert!(
        cat.file_index
            .telemetry
            .blocks_skipped_zone_map
            .load(Ordering::Relaxed)
            >= 1,
        "L3: clean out-of-scope block 0 must be skipped by zone map"
    );
    drop(reader);

    // Now dirty block 0 by moving file 1 into group 1 photos; zone map must fail open and include it.
    sql(
        cat,
        &format!(
            "UPDATE files SET content_type = 'photos' WHERE file_id = 1;
             DELETE FROM file_groups WHERE file_id = 1;
             INSERT INTO file_groups(group_id, kind, file_id, post_date_utc) VALUES ({g1}, 0, 1, 1);"
        ),
    );
    let reader = cat.checkout_reader().unwrap();
    let list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (new_total, _) = list
        .tally(&[Grouping::Attribute(AttributeKey::Extension)], None)
        .unwrap()
        .unwrap();
    assert_eq!(
        new_total,
        total + 1,
        "dirty block 0 must never be pruned by stale zone map"
    );
    drop(reader);
    fx.cleanup();
}

#[test]
fn unbackfilled_senders_table_keeps_all_merged_poster_files() {
    use crate::catalog::{
        AggregateWait,
        browse::FileBrowseRequest,
        facets::{FacetDimension, FacetQueryRequest},
        threaded::{
            ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadPathSegment, ThreadSortBy,
        },
    };
    let (fx, _, _) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        r#"UPDATE files SET content_type='photos', known_bytes=file_id*10, post_date_utc=1700000000+file_id,
           normalized_sender=CASE file_id
             WHEN 1 THEN 'Alice <alice@example.com>'
             WHEN 2 THEN 'alice@example.com (Alice)'
             WHEN 3 THEN '"Alice" <ALICE@EXAMPLE.COM>'
             WHEN 4 THEN '&#x22;Alice&#x22; &#x3c;alice@example.com&#x3e;'
             WHEN 5 THEN 'Alice&nbsp;<alice@example.com>'
             WHEN 6 THEN 'alice@example.com'
             WHEN 7 THEN 'Bob <bob@example.com>'
             ELSE 'Carol <carol@example.com>' END;
           UPDATE articles SET sender_id=NULL;
           DELETE FROM senders;"#,
    );
    store_all(cat);

    // 1. variants_for discovers every spelling from idx_files_browse_sender even with empty `senders`.
    let variants = cat
        .with_reader(|db| {
            crate::catalog::senders::variants_for(
                db,
                &["alice <alice@example.com>"],
                Some(ContentType::Photos),
            )
        })
        .unwrap();
    for expected in [
        "Alice <alice@example.com>",
        "alice@example.com (Alice)",
        "\"Alice\" <ALICE@EXAMPLE.COM>",
        "&#x22;Alice&#x22; &#x3c;alice@example.com&#x3e;",
        "Alice&nbsp;<alice@example.com>",
    ] {
        assert!(
            variants.iter().any(|v| v == expected),
            "missing variant {expected:?} in {variants:?}"
        );
    }

    assert!(!variants.iter().any(|v| v == "alice@example.com"));

    // 2. Autocomplete discovers un-backfilled senders.
    assert_eq!(
        cat.senders_containing("alice", Some(ContentType::Photos), 50)
            .unwrap(),
        ["alice <alice@example.com>", "alice@example.com"]
    );

    // 3. Threaded top-level & drill-down return all 5 named files.
    let req = ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_700_000_100,
        timezone_offset_secs: 0,
        levels: vec![ThreadLevelSpec {
            key: ThreadGroupKey::Sender,
            sort_by: ThreadSortBy::Count,
            direction: SortDirection::Desc,
        }],
        path: vec![],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(50),
    };
    let top = cat
        .browse_thread_nodes(&req, AggregateWait::default())
        .unwrap();
    let alice_branch = top
        .branches
        .iter()
        .find(|b| b.value.as_deref() == Some("alice <alice@example.com>"))
        .unwrap();
    assert_eq!(alice_branch.file_count, 5);

    let mut drill = req.clone();
    drill.path.push(ThreadPathSegment {
        key: ThreadGroupKey::Sender,
        value: Some("alice <alice@example.com>".into()),
        set_id: None,
    });
    let drilled = cat
        .browse_thread_nodes(&drill, AggregateWait::default())
        .unwrap();
    let mut ids: Vec<_> = drilled.files.iter().map(|f| f.file_id.get()).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);

    // 4. browse_files with Eq and Matches.
    let base_ast = QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: Some(eq(AttributeKey::Sender, "alice <alice@example.com>")),
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: true,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size: 50,
    };
    let eq_page = cat
        .browse_files(
            FileBrowseRequest {
                ast: &base_ast,
                search_phrase: None,
                max_crosspost_groups: None,
                branch: None,
                cursor: None,
            },
            AggregateWait::default(),
        )
        .unwrap();
    assert_eq!(eq_page.items.len(), 5);

    let match_ast = QueryAst {
        member_selector: Some(matches(AttributeKey::Sender, "*&#x22;*")),
        ..base_ast
    };
    let match_page = cat
        .browse_files(
            FileBrowseRequest {
                ast: &match_ast,
                search_phrase: None,
                max_crosspost_groups: None,
                branch: None,
                cursor: None,
            },
            AggregateWait::default(),
        )
        .unwrap();
    assert_eq!(match_page.items.len(), 1);
    assert_eq!(match_page.items[0].file_id.get(), 4);

    // 5. Facets show all 5 named files for Alice.
    let facets = cat
        .browse_facets(
            &FacetQueryRequest {
                scope: QueryScope::FollowedGroups,
                content_type: Some(ContentType::Photos),
                member_selector: None,
                search_phrase: None,
                max_crosspost_groups: None,
                hide_known_incomplete: false,
                evaluated_at_utc_secs: 0,
                timezone_offset_secs: 0,
                dimensions: vec![FacetDimension::Sender],
                limit: None,
                offset: 0,
                sort_by: None,
                ascending: false,
                containing: None,
                within: vec![],
                without_sizes: true,
            },
            std::time::Duration::from_secs(10),
        )
        .unwrap();
    let alice_facet = facets.facets[0]
        .buckets
        .iter()
        .find(|b| b.value.as_deref() == Some("alice <alice@example.com>"))
        .unwrap();
    assert_eq!(alice_facet.file_count, 5);
    fx.cleanup();
}

#[test]
fn combined_sender_aliases_survive_all_paths_and_force_walk() {
    use crate::catalog::{
        AggregateWait,
        browse::{FORCE_WALK, FileBrowseRequest},
        grouped_list::GroupedOptions,
        threaded::{
            ThreadDownload, ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadPathSegment,
            ThreadSortBy,
        },
    };
    let (fx, _, _) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        r#"UPDATE files SET content_type='photos', known_bytes=file_id*10, post_date_utc=1700000000+file_id,
           normalized_sender=CASE file_id
             WHEN 1 THEN 'Alice <alice@example.com>'
             WHEN 2 THEN 'alice@example.com (Alice)'
             WHEN 3 THEN '&#x22;Alice&#x22; &#x3c;alice@example.com&#x3e;'
             WHEN 4 THEN 'Bob <bob@example.com>'
             WHEN 5 THEN 'bob@example.com (Bob)'
             WHEN 6 THEN '"Bob" <BOB@EXAMPLE.COM>'
             ELSE 'Carol <carol@example.com>' END;
           UPDATE articles SET sender_id=NULL;
           DELETE FROM senders;"#,
    );
    cat.combine_groups(
        "sender",
        &[
            "alice <alice@example.com>".into(),
            "bob <bob@example.com>".into(),
        ],
        Some("alice <alice@example.com>"),
        Some("Merged Poster"),
    )
    .unwrap();
    store_all(cat);

    let req = ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_700_000_100,
        timezone_offset_secs: 0,
        levels: vec![ThreadLevelSpec {
            key: ThreadGroupKey::Sender,
            sort_by: ThreadSortBy::Count,
            direction: SortDirection::Desc,
        }],
        path: vec![],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(50),
    };
    let expected_pred = MemberExpr::Or(vec![
        eq(AttributeKey::Sender, "alice <alice@example.com>"),
        eq(AttributeKey::Sender, "bob <bob@example.com>"),
    ]);

    // 1. Threaded top-level returns canonical value, display label, full count, and Or predicate.
    let top = cat
        .browse_thread_nodes(&req, AggregateWait::default())
        .unwrap();
    let merged = top
        .branches
        .iter()
        .find(|b| b.value.as_deref() == Some("alice <alice@example.com>"))
        .unwrap();
    assert_eq!(merged.label, "Merged Poster");
    assert_eq!(merged.file_count, 6);
    assert_eq!(merged.predicate.as_ref(), Some(&expected_pred));

    // 2. Branch drill-down returns all 6 files under both normal path and FORCE_WALK.
    let mut drill = req.clone();
    drill.path.push(ThreadPathSegment {
        key: ThreadGroupKey::Sender,
        value: Some("alice <alice@example.com>".into()),
        set_id: None,
    });
    for force in [false, true] {
        FORCE_WALK.set(force);
        let drilled = cat.browse_thread_nodes(&drill, AggregateWait::default());
        FORCE_WALK.set(false);
        let drilled = drilled.unwrap();
        let mut ids: Vec<_> = drilled.files.iter().map(|f| f.file_id.get()).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![1, 2, 3, 4, 5, 6], "force_walk={force}");
    }

    // 3. browse_files with branch predicate returns all 6 files; raw Bob stays literal (3 files).
    let base_ast = QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: Some(expected_pred.clone()),
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: true,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size: 50,
    };
    fn browse_req(ast: &QueryAst) -> FileBrowseRequest<'_> {
        FileBrowseRequest {
            ast,
            search_phrase: None,
            max_crosspost_groups: None,
            branch: None,
            cursor: None,
        }
    }
    assert_eq!(
        cat.browse_files(browse_req(&base_ast), AggregateWait::default())
            .unwrap()
            .items
            .len(),
        6
    );
    let raw_bob_ast = QueryAst {
        member_selector: Some(eq(AttributeKey::Sender, "bob <bob@example.com>")),
        ..base_ast.clone()
    };
    assert_eq!(
        cat.browse_files(browse_req(&raw_bob_ast), AggregateWait::default())
            .unwrap()
            .items
            .len(),
        3
    );

    // 4. Grouped view keeps canonical value, explicit label, Or predicate, and full count.
    let plain_ast = QueryAst {
        member_selector: None,
        ..base_ast
    };
    let grouped_opts = GroupedOptions {
        levels: vec![ThreadLevelSpec {
            key: ThreadGroupKey::Sender,
            sort_by: ThreadSortBy::Count,
            direction: SortDirection::Desc,
        }],
        within: vec![],
        evaluated_at_utc_secs: 1_700_000_100,
        timezone_offset_secs: 0,
        closed: false,
        toggled: Default::default(),
        max_crosspost_groups: None,
    };
    let grouped_page = cat
        .browse_grouped(browse_req(&plain_ast), &grouped_opts)
        .unwrap();
    let heading = grouped_page
        .headings
        .iter()
        .find(|h| h.value.as_deref() == Some("alice <alice@example.com>"))
        .unwrap();
    assert_eq!(heading.label, "Merged Poster");
    assert_eq!(heading.file_count, 6);
    assert_eq!(heading.predicate.as_ref(), Some(&expected_pred));

    // 5. grouped view, grouped_files, and selection manifest with `within` return all 6 files.
    let within_opts = GroupedOptions {
        levels: vec![],
        within: vec![ThreadPathSegment {
            key: ThreadGroupKey::Sender,
            value: Some("alice <alice@example.com>".into()),
            set_id: None,
        }],
        ..grouped_opts
    };
    assert_eq!(
        cat.browse_grouped(browse_req(&plain_ast), &within_opts)
            .unwrap()
            .items
            .len(),
        6
    );
    let gfiles = cat
        .grouped_files(browse_req(&plain_ast), &within_opts, &[])
        .unwrap()
        .unwrap();
    assert_eq!(gfiles.len(), 6);
    let manifest = cat
        .build_selection_manifest_from_query(
            "download",
            browse_req(&plain_ast),
            Some(&within_opts),
            &[],
            None,
            None,
            None,
            || false,
            |_, _| {},
        )
        .unwrap();
    assert_eq!(manifest.total_files, 6);

    // 6. ThreadDownload::folders puts both Alice and Bob under "Merged Poster".
    let dl: ThreadDownload = serde_json::from_value(serde_json::json!({
        "scope": {"scope": "followed_groups"},
        "evaluated_at_utc_secs": 0,
        "timezone_offset_secs": 0,
        "levels": ["content_type", "sender"],
        "starts": [{"files": ["1", "2", "3", "4", "5", "6"], "at": 0, "label": "photos"}]
    }))
    .unwrap();
    let folders = dl
        .folders(
            cat,
            &[
                FileId(1),
                FileId(2),
                FileId(3),
                FileId(4),
                FileId(5),
                FileId(6),
            ],
        )
        .unwrap();
    assert!(
        folders.iter().all(|p| p == &["photos", "Merged Poster"]),
        "unexpected folders: {folders:?}"
    );
    fx.cleanup();
}

#[test]
fn zone_map_backfill_populates_existing_blocks_without_clearing_changes() {
    let (fx, groups, _) = catalog(40);
    let cat = &fx.catalog;
    sql(
        cat,
        &format!(
            "DELETE FROM file_groups;
             INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
             SELECT CASE WHEN file_id <= 16 THEN {g2} ELSE {g1} END,
                    CASE WHEN file_id <= 16 THEN 1 ELSE 0 END,
                    file_id, file_id
             FROM files;
             UPDATE files SET content_type = CASE WHEN file_id <= 16 THEN 'videos' ELSE 'photos' END;",
            g1 = groups[0].get(),
            g2 = groups[1].get(),
        ),
    );
    store_all(cat);
    // Simulate an existing pre-0026 catalog: empty file_index_block_meta + one dirty row in block 1.
    sql(
        cat,
        "DELETE FROM file_index_block_meta;
         UPDATE files SET display_filename = 'dirty.jpg' WHERE file_id = 17;",
    );
    assert_eq!(count(cat, "SELECT count(*) FROM file_index_block_meta"), 0);
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM file_index_changes WHERE file_id = 17"
        ),
        1
    );
    store_all(cat);
    assert!(count(cat, "SELECT count(*) FROM file_index_block_meta") >= 2);
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM file_index_changes WHERE file_id = 17"
        ),
        1,
        "zone-map backfill must never clear file_index_changes"
    );
    cat.file_index.telemetry.reset();
    let spec = PopulationSpec {
        scope: QueryScope::Group(groups[0]),
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    let reader = cat.checkout_reader().unwrap();
    let list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (total, _) = list
        .tally(&[Grouping::Attribute(AttributeKey::Extension)], None)
        .unwrap()
        .unwrap();
    assert_eq!(total, 24);
    assert!(
        cat.file_index
            .telemetry
            .blocks_skipped_zone_map
            .load(Ordering::Relaxed)
            >= 1
    );
    drop(reader);
    fx.cleanup();
}

#[test]
fn sender_dictionary_caches_updates_incrementally_and_rebuilds() {
    use crate::catalog::IngestRecord;
    let (fx, _, epochs) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_sender = CASE
            WHEN file_id = 1 THEN 'Alice <alice@example.com>'
            WHEN file_id = 2 THEN 'alice@example.com (Alice)'
            ELSE 'Bob <bob@example.com>' END;
         UPDATE articles SET sender_id = NULL;
         DELETE FROM senders;",
    );
    let v1 = cat
        .with_reader(|db| {
            cat.sender_dict.variants_for(
                db,
                &["alice <alice@example.com>"],
                Some(ContentType::Photos),
            )
        })
        .unwrap();
    assert_eq!(cat.sender_dict.rebuild_count(), 1);
    assert!(v1.iter().any(|s| s == "Alice <alice@example.com>"));
    assert!(v1.iter().any(|s| s == "alice@example.com (Alice)"));

    // Second lookup hits memory with zero rebuilds.
    let v2 = cat
        .with_reader(|db| {
            cat.sender_dict.variants_for(
                db,
                &["alice <alice@example.com>"],
                Some(ContentType::Photos),
            )
        })
        .unwrap();
    assert_eq!(v1, v2);
    assert_eq!(cat.sender_dict.rebuild_count(), 1);

    // Incremental ingest adds a new sender without triggering a full rebuild.
    cat.ingest_batch(&[IngestRecord {
        message_id: Some("<dana-dict@example.invalid>".into()),
        subject: "dana.jpg (1/1)".into(),
        sender: Some("Dana <dana@example.com>".into()),
        post_date_utc: Some(1_700_000_500),
        declared_bytes: Some(100),
        epoch_id: epochs[0],
        article_number: 99_999,
        observed_at_utc: 1_700_000_500,
        file_id: FileId(100),
        filename: Some("dana.jpg".into()),
        content_type: ContentType::Photos,
        known_bytes: Some(100),
        part_number: 1,
        range_start: 0,
        range_end: 99,
    }])
    .unwrap();
    let dana = cat
        .with_reader(|db| {
            cat.sender_dict.variants_for(
                db,
                &["dana <dana@example.com>"],
                Some(ContentType::Photos),
            )
        })
        .unwrap();
    assert!(dana.iter().any(|s| s == "dana <dana@example.com>"));
    assert_eq!(
        cat.sender_dict.rebuild_count(),
        1,
        "incremental ingest should update SenderDictionary in place"
    );

    // Explicit clear forces a clean rebuild.
    cat.sender_dict.clear();
    let rebuilt = cat
        .with_reader(|db| {
            cat.sender_dict.variants_for(
                db,
                &["alice <alice@example.com>"],
                Some(ContentType::Photos),
            )
        })
        .unwrap();
    assert_eq!(rebuilt, v1);
    assert_eq!(cat.sender_dict.rebuild_count(), 2);
    fx.cleanup();
}

#[test]
fn branch_directory_and_parent_masks_skip_blocks_and_invalidate() {
    let (fx, _, _) = catalog(100);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', known_bytes=10, extension='jpg',
           normalized_sender=CASE
             WHEN file_id <= 10 THEN 'Alice <alice@example.com>'
             WHEN file_id = 17 THEN 'Alice2 <alice2@example.com>'
             ELSE 'Bob <bob@example.com>' END;
         UPDATE articles SET sender_id=NULL;
         DELETE FROM senders;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    cat.combine_groups(
        "sender",
        &[
            "alice <alice@example.com>".into(),
            "alice2 <alice2@example.com>".into(),
        ],
        Some("alice <alice@example.com>"),
        Some("Team Alice"),
    )
    .unwrap();
    store_all(cat);

    let sender = Grouping::Attribute(AttributeKey::Sender);
    let ext = Grouping::Attribute(AttributeKey::Extension);
    let parent_spec = PopulationSpec {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    let reader = cat.checkout_reader().unwrap();
    let parent = parent_spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (ptotal, _) = parent.tally(&[sender], None).unwrap().unwrap();
    assert_eq!(ptotal, 100);
    drop(reader);

    // Child expand skips blocks 2..=6 (only blocks 0 and 1 hold Alice / Alice2).
    let child_spec = PopulationSpec {
        path: vec![(sender, Some("alice <alice@example.com>".into()), None)],
        ..parent_spec.clone()
    };
    cat.file_index.telemetry.reset();
    let reader = cat.checkout_reader().unwrap();
    let child = child_spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (ctotal, _) = child.tally(&[ext], None).unwrap().unwrap();
    assert_eq!(ctotal, 11);
    let loaded = cat
        .file_index
        .telemetry
        .blocks_loaded
        .load(Ordering::Relaxed);
    assert!(
        loaded <= 2,
        "expected BranchDirectory to skip non-matching blocks, loaded {loaded}"
    );
    drop(reader);

    // Uncombining bumps alias_generation and invalidates cached BranchDirectory.
    cat.uncombine_group("sender", Some("alice2 <alice2@example.com>"), None)
        .unwrap();
    let reader = cat.checkout_reader().unwrap();
    let child = child_spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (ctotal, _) = child.tally(&[ext], None).unwrap().unwrap();
    assert_eq!(ctotal, 10);
    drop(reader);

    // Hiding a file bumps policy_generation and invalidates cached results.
    sql(
        cat,
        "INSERT INTO policy_rules(axis, target_kind, target_id, enabled) VALUES ('hide', 'logical_file', 1, 1);
         UPDATE catalog_meta SET policy_generation = policy_generation + 1;",
    );
    let reader = cat.checkout_reader().unwrap();
    let child = child_spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (ctotal, _) = child.tally(&[ext], None).unwrap().unwrap();
    assert_eq!(ctotal, 9);
    drop(reader);
    fx.cleanup();
}

#[test]
fn file_index_lru_evicts_oldest_and_caches_new_block() {
    let (fx, _, _) = catalog(64);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', known_bytes=10,
           normalized_sender='poster@example.com';
         UPDATE articles SET sender_id=NULL;
         DELETE FROM senders;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    store_all(cat);
    let reader = cat.checkout_reader().unwrap();
    let blocks = Blocks::read(&reader).unwrap();
    let make_held = |block: i64| -> Held {
        let sign = blocks.all[block as usize].clone();
        let part = stored_part(&reader, block, 0, &sign, Columns::FIRST).unwrap();
        let mut parts: [Option<Arc<Part>>; KINDS.len()] = Default::default();
        parts[0] = Some(Arc::new(part));
        Held {
            sign,
            changed: Arc::default(),
            parts,
            used: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            charged: 0,
        }
    };
    let h0 = make_held(0);
    let h1 = make_held(1);
    let h2 = make_held(2);
    let b0 = h0.bytes();
    let b1 = h1.bytes();
    let b2 = h2.bytes();
    let limit = (b0 + b1).max(b0 + b2);
    assert!(
        limit < b0 + b1 + b2,
        "limit must force eviction of one block"
    );
    h0.used.store(20, Ordering::Relaxed);
    h1.used.store(10, Ordering::Relaxed);
    h2.used.store(30, Ordering::Relaxed);

    cat.file_index.forget();
    cat.file_index.keep_with_limit(0, h0, limit);
    cat.file_index.keep_with_limit(1, h1, limit);
    cat.file_index.keep_with_limit(2, h2, limit);

    let cache = cat.file_index.cache();
    assert!(cache.blocks.contains_key(&2), "new block must be cached");
    assert!(
        !cache.blocks.contains_key(&1),
        "oldest block must be evicted"
    );
    assert!(
        cache.blocks.contains_key(&0),
        "more recent block should remain"
    );
    drop(cache);
    drop(reader);
    fx.cleanup();
}

fn tally_spec(kind: ContentType, path: Path) -> PopulationSpec {
    PopulationSpec {
        scope: QueryScope::FollowedGroups,
        content_type: Some(kind),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path,
    }
}

fn warm_tally(
    cat: &SqliteCatalog,
    spec: &PopulationSpec,
    key: Grouping,
    sized: bool,
    parallel: bool,
) -> (u64, Vec<String>) {
    cat.opt_flags
        .parallel_reduction
        .store(parallel, Ordering::Relaxed);
    let reader = cat.checkout_reader().unwrap();
    let list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let mut sizer = sized.then(|| Sizer::patient(&reader, &cat.posted_sizes).unwrap());
    let (total, mut levels) = list.tally(&[key], sizer.as_mut()).unwrap().unwrap();
    (total, shown(levels.pop().unwrap()))
}

#[test]
fn warm_tally_resolves_parent_tags_and_unidentified_name_columns() {
    let (fx, _, _) = catalog(100);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='unidentified',
                normalized_subject='trip set_04', display_filename='trip_04_002.jpg';
              INSERT INTO sets(set_id,title,content_type,set_tag,created_revision)
                VALUES(1,'One','photos','blue',1);
              INSERT INTO set_members(set_id,file_id,ordinal,origin)
                SELECT 1,file_id,file_id,'inferred' FROM files WHERE file_id%2=0;",
    );
    store_all(cat);
    let ext = Grouping::Attribute(AttributeKey::Extension);
    let tag = Grouping::Attribute(AttributeKey::SetTag);
    let pattern =
        crate::grouping::subject_pattern(Some("trip set_04"), Some("trip_04_002.jpg")).unwrap();
    for (parent, value, expected) in [
        (tag, "blue", 50),
        (Grouping::SubjectPattern, pattern.as_str(), 100),
        (Grouping::SetNumber, "Set 4", 100),
    ] {
        let spec = tally_spec(
            ContentType::Unidentified,
            vec![(parent, Some(value.into()), None)],
        );
        let sequential = warm_tally(cat, &spec, ext, false, false);
        assert_eq!(sequential.0, expected, "{parent:?}");
        cat.file_index.parallel_blocks.store(0, Ordering::Relaxed);
        assert_eq!(
            warm_tally(cat, &spec, ext, false, true),
            sequential,
            "{parent:?}"
        );
        assert_eq!(
            cat.file_index.parallel_blocks.load(Ordering::Relaxed),
            if parent == tag { 7 } else { 0 }
        );
    }
    fx.cleanup();
}

#[test]
fn sized_parallel_tally_counts_warm_and_cold_unstored_tail_once() {
    let (fx, _, _) = catalog(100);
    let cat = &fx.catalog;
    sql(cat, "UPDATE files SET content_type=CASE WHEN file_id BETWEEN 32 AND 47 THEN 'videos' ELSE 'photos' END,
                extension='jpg', known_bytes=file_id*10,
                normalized_sender=CASE WHEN file_id >= 96 THEN 'tail@example.com' ELSE 'base@example.com' END;");
    store_all(cat);
    let ext = Grouping::Attribute(AttributeKey::Extension);
    let sender = Grouping::Attribute(AttributeKey::Sender);
    // An extension path would preselect candidates and bypass zone-map pruning.
    let spec = tally_spec(
        ContentType::Photos,
        vec![(Grouping::SetStatus, Some("ungrouped".into()), None)],
    );
    for known in [true, false] {
        if !known {
            sql(
                cat,
                "UPDATE files SET known_bytes=NULL WHERE file_id=100;
                UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
            );
        }
        cat.file_index.forget();
        let blocks = Blocks::read(&cat.checkout_reader().unwrap()).unwrap();
        assert_eq!(blocks.all.len(), 7);
        assert!(blocks.all[..6].iter().all(Sign::is_stored));
        assert!(!blocks.all[6].is_stored());
        let sequential = warm_tally(cat, &spec, sender, true, false);
        assert_eq!(sequential.0, 84);
        *cat.file_index.membership.lock().unwrap() = list::Membership::default();
        cat.file_index.parallel_blocks.store(0, Ordering::Relaxed);
        cat.file_index.telemetry.reset();
        assert_eq!(warm_tally(cat, &spec, sender, true, true), sequential);
        assert_eq!(
            cat.file_index.parallel_blocks.load(Ordering::Relaxed),
            if known { 6 } else { 5 }
        );
        assert_eq!(
            cat.file_index
                .telemetry
                .blocks_loaded
                .load(Ordering::Relaxed),
            6
        );
        assert_eq!(
            cat.file_index
                .telemetry
                .blocks_skipped_zone_map
                .load(Ordering::Relaxed),
            1
        );
        let mut child = spec.clone();
        child
            .path
            .push((sender, Some("tail@example.com".into()), None));
        cat.file_index.telemetry.reset();
        assert_eq!(warm_tally(cat, &child, ext, false, false).0, 5);
        assert_eq!(
            cat.file_index
                .telemetry
                .blocks_loaded
                .load(Ordering::Relaxed),
            1
        );
    }
    fx.cleanup();
}

#[test]
fn cancelled_parallel_tally_publishes_no_membership() {
    use crate::catalog::asker::Asker;
    let (fx, _, _) = catalog(100);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', extension='jpg';",
    );
    store_all(cat);
    let ext = Grouping::Attribute(AttributeKey::Extension);
    let spec = tally_spec(ContentType::Photos, vec![(ext, Some("jpg".into()), None)]);
    let sender = Grouping::Attribute(AttributeKey::Sender);
    assert_eq!(warm_tally(cat, &spec, sender, false, false).0, 100);
    assert!(!cat.file_index.membership.lock().unwrap().is_empty());
    *cat.file_index.membership.lock().unwrap() = list::Membership::default();
    cat.opt_flags
        .parallel_reduction
        .store(true, Ordering::Relaxed);
    let asker = Asker::default();
    let mut reader = cat.open_dedicated_read_connection().unwrap();
    let index = cat.file_index.clone();
    let request = asker.clone();
    reader
        .progress_handler(
            1000,
            Some(move || {
                if index.parallel_blocks.load(Ordering::Relaxed) > 0 {
                    request.leave();
                }
                request.has_left()
            }),
        )
        .unwrap();
    let list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let start = Instant::now();
    assert!(list.tally(&[sender], None).is_err());
    assert!(asker.has_left());
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(cat.file_index.membership.lock().unwrap().is_empty());
    drop(reader);
    fx.cleanup();
}

#[test]
fn cancelled_spill_merge_releases_runs_and_publishes_no_membership() {
    let (fx, _, _) = catalog(100);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', extension='jpg',
              normalized_sender='sender-' || file_id;",
    );
    store_all(cat);
    let ext = Grouping::Attribute(AttributeKey::Extension);
    let spec = tally_spec(ContentType::Photos, vec![(ext, Some("jpg".into()), None)]);
    let sender = Grouping::Attribute(AttributeKey::Sender);
    cat.opt_flags
        .membership_reuse
        .store(true, Ordering::Relaxed);
    assert_eq!(warm_tally(cat, &spec, sender, false, false).0, 100);
    *cat.file_index.membership.lock().unwrap() = list::Membership::default();

    // All blocks are warm and fit in one scan interval. The next progress check
    // with live scratch reservations is in the sorted-run merge.
    let mut reader = cat.open_dedicated_read_connection().unwrap();
    let scratch = cat.scratch.clone();
    let interrupted = Arc::new(AtomicBool::new(false));
    let signal = interrupted.clone();
    reader
        .progress_handler(
            1000,
            Some(move || {
                if scratch.reserved_bytes() > 0 {
                    signal.store(true, Ordering::Relaxed);
                    return true;
                }
                false
            }),
        )
        .unwrap();
    let list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let start = Instant::now();
    let err = list.tally_with_limit(&[sender], None, 1024).unwrap_err();
    assert!(interrupted.load(Ordering::Relaxed), "{err}");
    assert!(err.to_string().contains("interrupt"), "{err}");
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(cat.scratch.reserved_bytes(), 0);
    assert!(cat.file_index.membership.lock().unwrap().is_empty());
    drop(reader);
    fx.cleanup();
}

#[test]
fn clean_cache_admissions_only_measure_the_incoming_parts() {
    let index = FileIndex::default();
    for id in 0..128 {
        let mut held = Held::default();
        held.parts[0] = Some(Arc::new(Part::new(id * BLOCK, &[], Columns::FIRST)));
        index.keep_with_limit(id, held, usize::MAX);
    }
    let cache = index.cache();
    assert_eq!(cache.blocks.len(), 128);
    for held in cache.blocks.values() {
        assert_eq!(
            held.parts[0]
                .as_ref()
                .unwrap()
                .recounts
                .load(Ordering::Relaxed),
            1
        );
    }
}

#[test]
fn lazy_sender_and_predicate_growth_is_charged_before_eviction() {
    let index = FileIndex::default();
    let block = |id: i64| {
        let row = FileRow {
            id: id * BLOCK,
            sender: Some("Alice <alice@example.com>".into()),
            subject: Some("trip".into()),
            ..FileRow::default()
        };
        let mut held = Held::default();
        held.parts[0] = Some(Arc::new(Part::new(id * BLOCK, &[&row], Columns::FIRST)));
        held.used.store(id as u64, Ordering::Relaxed);
        held
    };
    let (old, recent, incoming) = (block(0), block(1), block(2));
    let limit = old.bytes() + recent.bytes() + incoming.bytes();
    index.keep_with_limit(0, old, limit);
    index.keep_with_limit(1, recent, limit);
    let part = index.cache().blocks[&1].parts[0].clone().unwrap();
    let initial = part.held_bytes();
    part.sender_keys();
    let with_keys = part.held_bytes();
    assert!(with_keys > initial);
    let names = part::Names {
        subject: Texts::new([Some("trip")].into_iter()),
        filename: Texts::new([None].into_iter()),
    };
    part.test(&names, true, &part::NameTest::Contains("trip".into()))
        .unwrap();
    assert!(part.held_bytes() > with_keys);
    index.keep_with_limit(2, incoming, limit);
    let cache = index.cache();
    assert!(!cache.blocks.contains_key(&0));
    assert!(cache.blocks.contains_key(&1) && cache.blocks.contains_key(&2));
    assert_eq!(
        cache.bytes,
        cache.blocks.values().map(Held::bytes).sum::<usize>()
    );
    assert!(cache.bytes <= limit);
}

#[test]
fn dirty_rebuild_recovers_truncated_first_with_posted_sizes() {
    let (fx, _, _) = catalog(48);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', known_bytes=NULL, extension='jpg';",
    );
    store_all(cat);
    sql(
        cat,
        &format!(
            "UPDATE file_index SET data=substr(data,1,8) WHERE part={};
         UPDATE files SET extension='png' WHERE file_id BETWEEN 1 AND {};",
            part_key(0, 0, Columns::FIRST),
            MANY_CHANGES + 1
        ),
    );
    let before = Blocks::read(&cat.checkout_reader().unwrap()).unwrap();
    let sign = &before.all[0];
    assert!(sign.changes.len() > MANY_CHANGES);
    assert!(Columns(sign.stored).has(Columns::POSTED));
    store_all(cat);
    let db = cat.checkout_reader().unwrap();
    let after = Blocks::read(&db).unwrap();
    let rebuilt = &after.all[0];
    assert_eq!(rebuilt.version, sign.version + 1);
    assert!(rebuilt.changes.is_empty());
    let part = stored_part(&db, 0, 0, rebuilt, Columns::FIRST.with(Columns::POSTED)).unwrap();
    assert_eq!(part.len(), BLOCK as usize - 1);
    assert_eq!(part.extension.get(0), Some("png"));
    for at in 0..part.len() {
        let size = crate::catalog::posted_size::look_up(&db, part.id(at), "").unwrap();
        assert_eq!(part.posted_col().unwrap().get(at), Some(size.unwrap_or(-1)));
    }
    drop(db);
    fx.cleanup();
}

#[test]
fn metadata_backfill_rebuilds_truncated_and_missing_populated_first() {
    let (fx, _, _) = catalog(48);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', extension='jpg';",
    );
    store_all(cat);
    let before = Blocks::read(&cat.checkout_reader().unwrap()).unwrap();
    sql(
        cat,
        &format!(
            "DELETE FROM file_index_block_meta WHERE block IN (0,1);
        UPDATE file_index SET data=substr(data,1,8) WHERE part={};
        DELETE FROM file_index WHERE part={};
        UPDATE files SET extension='png' WHERE file_id=1;",
            part_key(0, 0, Columns::FIRST),
            part_key(1, 0, Columns::FIRST)
        ),
    );
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM file_index_changes WHERE file_id=1"
        ),
        1
    );
    store_all(cat);
    let reader = cat.checkout_reader().unwrap();
    let after = Blocks::read(&reader).unwrap();
    for block in [0, 1] {
        let sign = &after.all[block];
        assert_eq!(sign.version, before.all[block].version + 1);
        assert!(sign.changes.is_empty());
        let meta = after.metas[block].as_ref().unwrap();
        assert_eq!(meta.base_version, sign.version);
        assert_ne!(meta.kinds_mask & 1, 0);
        let part = stored_part(
            &reader,
            block as i64,
            0,
            sign,
            Columns::FIRST.with(Columns::POSTED),
        )
        .unwrap();
        assert_eq!(part.len(), if block == 0 { 15 } else { 16 });
        if block == 0 {
            assert_eq!(part.extension.get(0), Some("png"));
        }
    }
    drop(reader);
    let spec = tally_spec(ContentType::Photos, vec![]);
    assert_eq!(
        warm_tally(
            cat,
            &spec,
            Grouping::Attribute(AttributeKey::Extension),
            true,
            false
        )
        .0,
        48
    );
    fx.cleanup();
}

#[test]
fn parallel_reduction_matches_sequential_with_aliases_and_rules() {
    let (fx, _, _) = catalog(100);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', known_bytes=file_id*10, post_date_utc=1700000000+file_id,
           normalized_sender=CASE file_id % 4
             WHEN 0 THEN 'Alice <alice@example.com>'
             WHEN 1 THEN 'alice@example.com (Alice)'
             WHEN 2 THEN 'Bob <bob@example.com>'
             ELSE 'Carol <carol@example.com>' END;
         UPDATE articles SET sender_id=NULL;
         DELETE FROM senders;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    cat.combine_groups(
        "sender",
        &[
            "alice <alice@example.com>".into(),
            "bob <bob@example.com>".into(),
        ],
        Some("alice <alice@example.com>"),
        Some("Alice+Bob"),
    )
    .unwrap();
    sql(
        cat,
        "INSERT INTO policy_rules(axis, target_kind, target_id, enabled) VALUES ('hide', 'logical_file', 4, 1);
         UPDATE catalog_meta SET policy_generation = policy_generation + 1;",
    );
    store_all(cat);

    let spec = PopulationSpec {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        selector: None,
        hide_known_incomplete: false,
        search_phrase: None,
        max_crosspost_groups: None,
        rules: vec![],
        now: 0,
        offset: 0,
        mode: PopulationMode::GroupedBrowse,
        path: vec![],
    };
    let sender = Grouping::Attribute(AttributeKey::Sender);
    let snapshot = |buckets: Vec<Bucket>| {
        let mut rows: Vec<_> = buckets
            .into_iter()
            .map(|b| (b.value, b.label, b.files, b.bytes, b.latest, b.predicate))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    };

    // Sequential run warms cache.
    cat.opt_flags
        .parallel_reduction
        .store(false, Ordering::Relaxed);
    let reader = cat.checkout_reader().unwrap();
    let seq_list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (seq_total, mut seq_buckets) = seq_list.tally(&[sender], None).unwrap().unwrap();
    let seq = snapshot(seq_buckets.pop().unwrap());
    drop(reader);

    // Parallel run over warm blocks must match identically.
    cat.opt_flags
        .parallel_reduction
        .store(true, Ordering::Relaxed);
    let reader = cat.checkout_reader().unwrap();
    let par_list = spec
        .indexed(&reader, &cat.file_index, false)
        .unwrap()
        .unwrap();
    let (par_total, mut par_buckets) = par_list.tally(&[sender], None).unwrap().unwrap();
    let par = snapshot(par_buckets.pop().unwrap());
    drop(reader);

    assert_eq!(par_total, seq_total);
    assert_eq!(par, seq);
    fx.cleanup();
}

#[test]
fn leaf_expansion_single_scan_reports_exact_total() {
    use crate::catalog::{
        AggregateWait,
        threaded::{ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadSortBy},
    };
    let (fx, _, _) = catalog(20);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET content_type='photos', known_bytes=10,
           normalized_sender='poster@example.com';
         UPDATE articles SET sender_id=NULL;
         DELETE FROM senders;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    store_all(cat);
    let req = ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: vec![ThreadLevelSpec {
            key: ThreadGroupKey::Sender,
            sort_by: ThreadSortBy::Count,
            direction: SortDirection::Desc,
        }],
        path: vec![],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(2),
    };
    let top = cat
        .browse_thread_nodes(&req, AggregateWait::default())
        .unwrap();
    let first_branch = &top.branches[0];
    let leaf_req = ThreadNodesRequest {
        path: vec![crate::catalog::threaded::ThreadPathSegment {
            key: ThreadGroupKey::Sender,
            value: first_branch.value.clone(),
            set_id: None,
        }],
        ..req
    };
    let page = cat
        .browse_thread_nodes(&leaf_req, AggregateWait::default())
        .unwrap();
    assert_eq!(page.files.len(), 2);
    assert!(page.next_cursor.is_some());
    assert!(page.total_is_exact);
    assert_eq!(page.total_distinct, first_branch.file_count);
    fx.cleanup();
}
