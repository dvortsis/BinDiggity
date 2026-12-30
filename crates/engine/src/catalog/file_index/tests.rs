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
        let (mut pop, source) = spec.build(crate::query::Drive::Scope).unwrap();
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
        let (mut pop, source) = spec.build(crate::query::Drive::Scope).unwrap();
        let table = pop.tally(&db, &source, &[sender], None).unwrap();
        let index = spec.indexed(&db, &cat.file_index, false).unwrap().unwrap();
        let indexed = index.tally(&[sender], None).unwrap().unwrap();
        for (count, levels) in [table, indexed] {
            assert_eq!(count, expected);
            assert_eq!(levels[0].len(), if expected == 9 { 3 } else { 1 });
            let alice = levels[0]
                .iter()
                .find(|b| b.value.as_deref() == Some("alice@example.com"))
                .unwrap();
            assert_eq!(alice.label, "alice <alice@example.com>");
            assert_eq!((alice.files, alice.bytes, alice.latest), (7, 148, Some(37)));
        }
    };
    check(&spec, 9);
    spec.path
        .push((sender, Some("alice@example.com".into()), None));
    check(&spec, 7);
    spec.path.clear();
    spec.selector = Some(eq(AttributeKey::Sender, "Alice <ALICE@example.com>"));
    check(&spec, 7);
    let req:ThreadNodesRequest=serde_json::from_value(serde_json::json!({
        "scope":{"scope":"followed_groups"},"content_type":"photos","hide_known_incomplete":false,
        "evaluated_at_utc_secs":0,"timezone_offset_secs":0,"levels":[{"key":"sender","sort_by":"count","direction":"desc"}],
        "path":[{"key":"sender","value":"alice@example.com"}],"leaf_sort_keys":[]
    })).unwrap();
    let page = cat.query_thread_nodes(&req, &[]).unwrap();
    assert_eq!(
        page.files
            .iter()
            .map(|f| f.file_id.get())
            .collect::<Vec<_>>(),
        [1, 2, 18, 19, 35, 36, 37]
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
    assert!(
        folders
            .iter()
            .all(|p| p == &["photos", "alice <alice@example.com>"])
    );
    assert_eq!(
        cat.senders_containing("alice", Some(ContentType::Photos), 50)
            .unwrap(),
        ["alice <alice@example.com>"]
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
        .find(|b| b.value.as_deref() == Some("alice@example.com"))
        .unwrap();
    assert_eq!(alice_bucket.count, 7);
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
        &["alice@example.com".into(), "bob@example.com".into()],
        Some("alice@example.com"),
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
        value: Some("alice@example.com".into()),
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
        let (mut pop, source) = spec.build(crate::query::Drive::Scope).unwrap();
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
