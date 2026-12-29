use super::Fixture;
use crate::catalog::{
    Asker, CategoryDeleteRequest, Wants, facets::*, generate_synthetic_corpus, test_support::count,
    threaded::*,
};
use crate::policies::{
    CategoryPolicyMode, CategoryPolicyRequest, PolicyEngine, parse_predicate_rule,
};
use bindiggity_contracts::*;
use serde_json::json;

fn fixture(n: usize) -> Fixture {
    let fx = Fixture::new("grouped_categories");
    fx.catalog
        .ingest_batch(&generate_synthetic_corpus(1234, n))
        .unwrap();
    fx
}
fn eq(field: AttributeKey, value: &str) -> MemberExpr {
    MemberExpr::Leaf(FieldPredicate::Eq {
        field,
        value: value.into(),
    })
}
fn facets(dimensions: Vec<FacetDimension>) -> FacetQueryRequest {
    FacetQueryRequest {
        without_sizes: false,
        scope: QueryScope::FollowedGroups,
        content_type: None,
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 3600,
        dimensions,
        limit: None,
        offset: 0,
        sort_by: None,
        ascending: false,
        containing: None,
        within: vec![],
    }
}
fn run_sql(fx: &Fixture, sql: &str) {
    fx.catalog.lock().unwrap().conn.execute_batch(sql).unwrap();
}
fn counts(group: &FacetGroup) -> Vec<(Option<&str>, u64)> {
    group
        .buckets
        .iter()
        .map(|b| (b.value.as_deref(), b.file_count))
        .collect()
}

#[test]
fn unique_file_pages_and_buckets_match_first_row_deduplication() {
    use crate::catalog::{interface::SqlParam, read::unique_file_query};
    use crate::query::{QueryInputs, compile_browse};

    let fx = fixture(5);
    run_sql(&fx, "UPDATE files SET extension=NULL WHERE file_id=2");
    let mut ast = super::ast(Projection::Files, 2);
    ast.sort_keys.push(SortKey {
        field: AttributeKey::PostDateUtc,
        direction: SortDirection::Desc,
        null_ordering: NullOrdering::UnknownLast,
    });
    let inputs = QueryInputs {
        inline_predicate_rules: Some(vec![]),
        unbounded: true,
        ..Default::default()
    };
    let fast = compile_browse(&ast, &inputs).unwrap();
    assert!(unique_file_query(&fast));
    // The wrapper preserves the compiled order but has no compiler provenance.
    let mut fallback = fast.clone();
    fallback.sql = format!(
        "SELECT * FROM ({}) ORDER BY post_date_utc DESC, file_id",
        fast.sql
    );
    assert!(!unique_file_query(&fallback));
    // Identical SQL with caller-supplied, repeated facts can multiply files.
    let mut duplicates = fast.clone();
    *duplicates
        .params
        .iter_mut()
        .find(|p| matches!(p, SqlParam::Text(s) if s == "[]"))
        .unwrap() = SqlParam::Text("[[5,null,0,0],[5,null,0,0]]".into());
    assert!(!unique_file_query(&duplicates));
    let mut different_rows = fast.clone();
    different_rows.sql = format!("WITH source AS ({}), copies AS (SELECT 0 AS copy UNION ALL SELECT 1)
        SELECT file_id, content_type, display_filename, CASE copy WHEN 0 THEN extension ELSE 'later' END AS extension,
               normalized_sender, normalized_subject, post_date_utc, known_bytes, completeness, availability,
               is_personally_hidden, is_personally_blocked
        FROM source CROSS JOIN copies ORDER BY post_date_utc DESC, file_id, copy", fast.sql);
    let page = |query, offset| {
        fx.catalog
            .execute_file_query_page_with_hierarchy(
                query,
                offset,
                None,
                &[AttributeKey::Extension],
                10,
            )
            .unwrap()
    };
    for (offset, ids, next) in [
        (0, vec![5, 4], Some("2")),
        (2, vec![3, 2], Some("4")),
        (4, vec![1], None),
        (5, vec![], None),
        (9, vec![], None),
        (u64::MAX, vec![], None),
    ] {
        let expected = page(&fast, offset);
        assert_eq!(
            expected
                .page
                .items
                .iter()
                .map(|f| f.file_id.get())
                .collect::<Vec<_>>(),
            ids
        );
        assert_eq!(expected.page.total_distinct, 5);
        assert_eq!(expected.page.next_cursor.as_deref(), next);
        for other in [&fallback, &duplicates, &different_rows] {
            assert_eq!(page(other, offset), expected);
        }
    }
    let bounded = compile_browse(
        &ast,
        &QueryInputs {
            inline_predicate_rules: Some(vec![]),
            ..Default::default()
        },
    )
    .unwrap();
    let partial = page(&bounded, 1).page;
    assert_eq!(partial.total_distinct, 2);
    assert_eq!(partial.items.len(), 1);
    assert_eq!(partial.items[0].file_id, FileId(4));
    assert!(page(&bounded, 2).page.items.is_empty());
    let meta = page(&fast, 0).page.meta;
    for query in [&fast, &duplicates] {
        for stale in [
            (meta.catalog_revision - 1, meta.policy_generation),
            (meta.catalog_revision, meta.policy_generation + 1),
        ] {
            assert!(matches!(
                fx.catalog
                    .execute_file_query_page_with_hierarchy(query, 2, Some(stale), &[], 10),
                Err(ContractError::StaleRevision)
            ));
        }
    }
    ast.content_type = ContentType::Videos;
    let empty = compile_browse(&ast, &inputs).unwrap();
    let mut empty_fallback = empty.clone();
    empty_fallback.sql = format!("SELECT * FROM ({})", empty.sql);
    assert_eq!(page(&empty, 0), page(&empty_fallback, 0));
    assert_eq!(page(&empty, 0).page.total_distinct, 0);
    fx.cleanup();
}

#[test]
fn contextual_siblings_keep_independent_constraints_and_literal_search() {
    use FacetDimension::*;
    let fx = fixture(6);
    run_sql(
        &fx,
        "UPDATE files SET normalized_sender='sam',normalized_subject='hello world';
        UPDATE files SET extension='png' WHERE file_id=2;
        UPDATE files SET content_type='videos' WHERE file_id=3;
        UPDATE files SET content_type='archives' WHERE file_id=4;
        UPDATE files SET content_type='unidentified' WHERE file_id=5;
        UPDATE files SET normalized_sender='pat',completeness='known_incomplete' WHERE file_id=6;
        INSERT INTO files_fts(files_fts) VALUES('rebuild')",
    );
    let mut req = facets(vec![ContentType, Extension, Sender]);
    req.member_selector = Some(MemberExpr::And(vec![
        eq(AttributeKey::Extension, "jpg"),
        eq(AttributeKey::Sender, "sam"),
    ]));
    req.content_type = Some(bindiggity_contracts::ContentType::Photos);
    let result = fx.catalog.compute_facets(&req, &[]).unwrap();
    assert_eq!(result.total_matching, 1);
    assert_eq!(
        counts(&result.facets[0]),
        vec![
            (Some("archives"), 1),
            (Some("photos"), 1),
            (Some("unidentified"), 1),
            (Some("videos"), 1),
            (Some("nzb"), 0),
        ]
    );
    assert_eq!(
        counts(&result.facets[1]),
        vec![(Some("jpg"), 1), (Some("png"), 1)]
    );
    assert_eq!(
        counts(&result.facets[2]),
        vec![(Some("pat"), 1), (Some("sam"), 1)]
    );
    req.search_phrase = Some("hello world".into());
    req.hide_known_incomplete = true;
    assert_eq!(
        fx.catalog.compute_facets(&req, &[]).unwrap().facets[2]
            .buckets
            .len(),
        1
    );
    req.search_phrase = Some("hello\" OR world".into());
    assert_eq!(
        fx.catalog.compute_facets(&req, &[]).unwrap().total_matching,
        0
    );
    fx.cleanup();
}

#[test]
fn canonical_ranges_partition_boundaries_and_local_midnight() {
    use FacetDimension::*;
    let fx = fixture(11);
    let data = [
        (Some(-86400), Some(0)),
        (Some(-86401), Some(999999)),
        (Some(-604800), Some(1000000)),
        (Some(-604801), Some(9999999)),
        (Some(-2592000), Some(10000000)),
        (Some(-2592001), Some(99999999)),
        (Some(-7776000), Some(100000000)),
        (Some(-7776001), Some(999999999)),
        (Some(-3600), Some(1000000000)),
        (Some(-3601), Some(1000000001)),
        (None, None),
    ];
    for (i, (date, size)) in data.into_iter().enumerate() {
        fx.catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE files SET post_date_utc=?1,known_bytes=?2 WHERE file_id=?3",
                rusqlite::params![date, size, i as i64 + 1],
            )
            .unwrap();
    }
    let req = facets(vec![
        AgeBucket,
        SizeBucket,
        DateDay,
        Availability,
        Completeness,
        SetStatus,
    ]);
    let result = fx.catalog.compute_facets(&req, &[]).unwrap();
    for group in &result.facets {
        assert_eq!(group.buckets.iter().map(|b| b.file_count).sum::<u64>(), 11);
        for b in &group.buckets {
            if group.dimension == SetStatus {
                assert!(b.predicate.is_none());
                continue;
            }
            let p = parse_predicate_rule(
                &serde_json::to_string(b.predicate.as_ref().unwrap()).unwrap(),
            )
            .unwrap();
            let mut selected = facets(vec![]);
            selected.member_selector = Some(p);
            assert_eq!(
                fx.catalog
                    .compute_facets(&selected, &[])
                    .unwrap()
                    .total_matching,
                b.file_count,
                "{:?} {}",
                group.dimension,
                b.label
            );
        }
    }
    assert_eq!(
        counts(&result.facets[0]),
        vec![
            (Some("24h"), 3),
            (Some("30d"), 2),
            (Some("7d"), 2),
            (Some("90d"), 2),
            (None, 1),
            (Some("older"), 1)
        ]
    );
    let day = result.facets[2]
        .buckets
        .iter()
        .find(|b| b.value.as_deref() == Some("1970-01-01"))
        .unwrap();
    assert_eq!(
        day.predicate,
        Some(MemberExpr::And(vec![
            MemberExpr::Leaf(FieldPredicate::GteI64 {
                field: AttributeKey::PostDateUtc,
                value: -3600
            }),
            MemberExpr::Leaf(FieldPredicate::LteI64 {
                field: AttributeKey::PostDateUtc,
                value: 82799
            })
        ]))
    );
    fx.cleanup();
}

#[test]
fn visible_sources_memberships_and_rule_scoped_exceptions() {
    let fx = fixture(3);
    run_sql(&fx,"INSERT INTO sets(set_id,content_type,set_tag,created_revision) VALUES(1,'photos','fav',1),(2,'photos','fav',1);
        INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,1,0,'inferred'),(1,2,1,'inferred'),(1,3,2,'inferred'),(2,1,0,'inferred');
        DELETE FROM article_locations WHERE article_id=3;
        INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc) VALUES(1,1,44,0)");
    let policy = PolicyEngine(&fx.catalog);
    let (source, _) = policy
        .create_rule("hide", "source_observation", Some(2), None)
        .unwrap();
    let (membership, _) = policy
        .create_rule("hide", "membership", Some(2), None)
        .unwrap();
    let mut req = facets(vec![FacetDimension::GroupName, FacetDimension::SetTag]);
    req.scope = QueryScope::Set(SetId(1));
    let r = fx.catalog.compute_facets(&req, &[]).unwrap();
    assert_eq!(r.total_matching, 2);
    assert_eq!(
        counts(&r.facets[0]),
        vec![(None, 1), (Some("alt.binaries.test"), 1)]
    );
    assert_eq!(counts(&r.facets[1]), vec![(Some("fav"), 2)]);
    policy.add_exception(membership, "membership", 2).unwrap();
    policy
        .add_exception(source, "source_observation", 2)
        .unwrap();
    let (rule, _) = policy
        .create_rule(
            "block",
            "predicate",
            None,
            Some(&serde_json::to_string(&eq(AttributeKey::SetTag, "fav")).unwrap()),
        )
        .unwrap();
    policy.add_exception(rule, "logical_file", 2).unwrap();
    let rules = policy.query_predicate_rules().unwrap().1;
    let r = fx.catalog.compute_facets(&req, &rules).unwrap();
    assert_eq!(r.total_matching, 1);
    assert_eq!(counts(&r.facets[0]), vec![(Some("alt.binaries.test"), 1)]);
    let (set_rule, _) = policy
        .create_rule("hide", "real_set", Some(1), None)
        .unwrap();
    assert_eq!(
        fx.catalog
            .compute_facets(&req, &rules)
            .unwrap()
            .total_matching,
        0
    );
    policy.add_exception(set_rule, "real_set", 1).unwrap();
    assert_eq!(
        fx.catalog
            .compute_facets(&req, &rules)
            .unwrap()
            .total_matching,
        1
    );
    fx.cleanup();
}

fn threads(keys: &[ThreadGroupKey]) -> ThreadNodesRequest {
    ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: None,
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: keys
            .iter()
            .map(|&key| ThreadLevelSpec {
                key,
                sort_by: ThreadSortBy::Label,
                direction: SortDirection::Asc,
            })
            .collect(),
        path: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(1),
        within: vec![],
    }
}

#[test]
fn threaded_cursor_continues_across_ingest_and_expires_at_policy_change() {
    let fx = fixture(3);
    let mut req = threads(&[ThreadGroupKey::Extension]);
    req.path.push(ThreadPathSegment {
        key: ThreadGroupKey::Extension,
        value: Some("jpg".into()),
        set_id: None,
    });
    let first = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
    assert_eq!(first.files[0].file_id, FileId(1));
    req.cursor = Some(first.next_cursor.unwrap());
    let mut corpus = generate_synthetic_corpus(1234, 5);
    let mut extra_part = corpus.pop().unwrap();
    extra_part.file_id = FileId(1);
    extra_part.part_number = 2;
    fx.catalog.ingest_batch(&[corpus.pop().unwrap()]).unwrap();
    fx.catalog.ingest_batch(&[extra_part]).unwrap();
    let second = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
    assert_eq!(
        second.meta.catalog_revision,
        first.meta.catalog_revision + 2
    );
    assert_eq!(second.meta.policy_generation, first.meta.policy_generation);
    assert_eq!(second.total_distinct, 4);
    assert_eq!(second.files[0].file_id, FileId(2));
    assert_eq!(
        second.next_cursor,
        Some(format!(
            "{}:{}:2",
            second.meta.catalog_revision, second.meta.policy_generation
        ))
    );
    run_sql(
        &fx,
        "UPDATE catalog_meta SET policy_generation=policy_generation+1",
    );
    for cursor in [req.cursor.take(), second.next_cursor] {
        req.cursor = cursor;
        assert!(matches!(
            fx.catalog.query_thread_nodes(&req, &[]),
            Err(ContractError::StaleRevision)
        ));
    }
    fx.cleanup();
}
#[test]
fn ingest_invalidates_branch_attribute_and_release_ordinal_pages() {
    use ThreadGroupKey::{Extension, ReleaseSet};
    let fx = fixture(3);
    run_sql(&fx, "UPDATE files SET extension='png' WHERE file_id=3;
        INSERT INTO sets(set_id,title,content_type,created_revision) VALUES(1,'release','photos',1);
        INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,1,1,'inferred'),(1,2,0,'inferred')");
    let mut branches = threads(&[Extension]);
    branches.levels[0].sort_by = ThreadSortBy::Count;
    let mut sorted = threads(&[Extension]);
    sorted.path.push(ThreadPathSegment {
        key: Extension,
        value: Some("jpg".into()),
        set_id: None,
    });
    sorted.leaf_sort_keys.push(SortKey {
        field: AttributeKey::PostDateUtc,
        direction: SortDirection::Desc,
        null_ordering: NullOrdering::UnknownLast,
    });
    let mut ordinals = threads(&[ReleaseSet]);
    ordinals.path.push(ThreadPathSegment {
        key: ReleaseSet,
        value: Some("release".into()),
        set_id: Some(SetId(1)),
    });
    let mut requests = [branches, sorted, ordinals];
    for req in &mut requests {
        req.cursor = Some(
            fx.catalog
                .query_thread_nodes(req, &[])
                .unwrap()
                .next_cursor
                .unwrap(),
        );
        fx.catalog.query_thread_nodes(req, &[]).unwrap();
    }
    let new_file = generate_synthetic_corpus(1234, 4).pop().unwrap();
    fx.catalog.ingest_batch(&[new_file]).unwrap();
    for req in requests {
        assert!(matches!(
            fx.catalog.query_thread_nodes(&req, &[]),
            Err(ContractError::StaleRevision)
        ));
    }
    fx.cleanup();
}

#[test]
fn lazy_three_level_rearrangement_release_identity_ordinals_and_stale_pages() {
    use ThreadGroupKey::*;
    let fx = fixture(4);
    run_sql(&fx,"UPDATE files SET normalized_subject=CASE WHEN file_id=1 THEN 'Album[1/10] yEnc' ELSE 'Album (2/10) YENC' END;
        UPDATE files SET normalized_sender=CASE WHEN file_id<=2 THEN 'a' ELSE 'b' END;
        INSERT INTO sets(set_id,title,content_type,created_revision) VALUES(3,'same','photos',1),(8,'same','photos',1);
        INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(3,1,1,'inferred'),(3,2,0,'inferred'),(8,1,0,'inferred')");
    for keys in [
        [SubjectPattern, Sender, ReleaseSet],
        [ReleaseSet, SubjectPattern, Sender],
    ] {
        let mut req = threads(&keys);
        for key in keys {
            let res = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
            assert_eq!(res.kind, "branches");
            let b = &res.branches[0];
            assert_eq!(b.key, key);
            if key == SubjectPattern {
                assert_eq!(b.label, "Album");
            }
            if key == ReleaseSet {
                assert_eq!(b.set_id, Some(SetId(3)));
                assert_eq!(b.file_count, 2);
            }
            req.path.push(ThreadPathSegment {
                key,
                value: b.value.clone(),
                set_id: b.set_id,
            });
        }
        let r = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
        assert_eq!((r.kind.as_str(), r.total_distinct), ("files", 2));
        assert_eq!(r.files[0].set_id, Some(SetId(3)));
        assert_eq!(r.files[0].group_names, ["alt.binaries.test"]);
        assert_eq!(
            r.files[0].file_id,
            FileId(if keys[2] == ReleaseSet { 2 } else { 1 })
        );
        req.cursor = r.next_cursor;
        let page = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
        assert_ne!(r.files[0].file_id, page.files[0].file_id);
        assert!(page.next_cursor.is_none());
        run_sql(
            &fx,
            "UPDATE catalog_meta SET catalog_revision=catalog_revision+1",
        );
        assert!(matches!(
            fx.catalog.query_thread_nodes(&req, &[]),
            Err(ContractError::StaleRevision)
        ));
    }
    let mut req = threads(&[ReleaseSet]);
    req.path.push(ThreadPathSegment {
        key: Sender,
        value: None,
        set_id: None,
    });
    assert!(matches!(
        fx.catalog.query_thread_nodes(&req, &[]),
        Err(ContractError::InvalidQuery(_))
    ));
    fx.cleanup();
}

/// The files of one group that no predicate can name.
#[test]
fn a_group_is_deleted_hidden_or_blocked_exactly_as_it_is_shown() {
    let fx = fixture(6);
    let db = &fx.catalog;
    run_sql(
        &fx,
        "UPDATE files SET normalized_sender=CASE WHEN file_id<=4 THEN 'anna' ELSE 'ben' END,
             normalized_subject=CASE WHEN file_id<=2 THEN 'lantern walk '||file_id||'.jpg' ELSE 'harbour view ['||file_id||'/12]' END,
             display_filename=NULL;
         INSERT INTO files_fts(files_fts) VALUES('rebuild');
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let policy = PolicyEngine(db);
    let segment = |key, value: Option<String>| ThreadPathSegment {
        key,
        value,
        set_id: None,
    };
    let pattern = crate::grouping::subject_pattern(Some("harbour view [3/12]"), None);
    let mut req = CategoryDeleteRequest {
        scope: QueryScope::FollowedGroups,
        content_type: None,
        predicates: vec![],
        delete_local_copies: None,
        include_protected: None,
        confirmed: Some(true),
        within: vec![
            segment(ThreadGroupKey::Sender, Some("anna".into())),
            segment(ThreadGroupKey::SubjectPattern, pattern),
        ],
        search_phrase: None,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        block_predicates: vec![eq(AttributeKey::Sender, "anna")],
    };
    assert_eq!(db.plan_category_delete(&req).unwrap().eligible_files, 2);
    req.search_phrase = Some("lantern".into());
    assert_eq!(db.plan_category_delete(&req).unwrap().eligible_files, 0);
    req.search_phrase = None;

    // Counting does not wait for a write, and none waits for it.
    let hold = db.lock().unwrap();
    assert_eq!(db.plan_category_delete(&req).unwrap().eligible_files, 2);
    drop(hold);
    // It ends when nobody waits for the count any more.
    let asker = Asker::new(Wants::List);
    asker.leave();
    let left = Asker::during(Some(asker), || db.plan_category_delete(&req));
    assert!(left.is_err());

    let done = db
        .execute_category_delete(&req, |_| Ok(Vec::new()))
        .unwrap();
    assert_eq!(done.deleted_file_ids, [FileId(3), FileId(4)]);
    assert_eq!(done.block_rule_ids.len(), 1);
    let retrievable = |id| (policy.evaluate_file_permissions(FileId(id)).unwrap()).retrievable;
    assert!(!retrievable(1) && retrievable(5));
    // Blocking the same sender again adds nothing.
    req.within.truncate(1);
    let again = db
        .execute_category_delete(&req, |_| Ok(Vec::new()))
        .unwrap();
    assert_eq!((again.deleted_files, again.block_rule_ids.len()), (2, 0));
    req.within.clear();
    assert!(db.plan_category_delete(&req).is_err(), "nothing is chosen");

    let mut rule = CategoryPolicyRequest {
        action: "block".into(),
        file_ids: vec![FileId(5), FileId(6), FileId(999)],
        ..Default::default()
    };
    policy
        .create_rule("block", "logical_file", Some(6), None)
        .unwrap();
    let made = policy.apply_category_policy(&rule).unwrap();
    assert_eq!(
        made.rule_ids.len(),
        1,
        "one was blocked before, one is gone"
    );
    assert!(!retrievable(5) && !retrievable(6));
    let (deleted, meta) = policy.delete_rules(&made.rule_ids).unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(meta.policy_generation, made.meta.policy_generation + 1);
    assert!(retrievable(5) && !retrievable(6));
    rule.predicates = vec![eq(AttributeKey::Sender, "ben")];
    assert!(policy.apply_category_policy(&rule).is_err());
    fx.cleanup();
}

#[test]
fn category_policy_validates_and_counts_overlaps_once() {
    let fx = fixture(3);
    let policy = PolicyEngine(&fx.catalog);
    let mut req = CategoryPolicyRequest {
        action: "hide".into(),
        predicates: vec![
            eq(AttributeKey::ContentType, "photos"),
            eq(AttributeKey::Extension, "jpg"),
        ],
        mode: CategoryPolicyMode::PerCategory,
        ..Default::default()
    };
    let before = policy.query_predicate_rules().unwrap().0;
    let r = policy.apply_category_policy(&req).unwrap();
    assert_eq!(
        (r.rule_ids.len(), r.affected_files, r.meta.policy_generation),
        (2, Some(3), before.policy_generation + 1)
    );
    for id in r.rule_ids {
        policy.delete_rule(id.get()).unwrap();
    }
    req.mode = CategoryPolicyMode::Combined;
    req.action = "block".into();
    let r = policy.apply_category_policy(&req).unwrap();
    assert_eq!((r.rule_ids.len(), r.affected_files), (1, Some(3)));
    assert!(
        !policy
            .evaluate_file_permissions(FileId(1))
            .unwrap()
            .retrievable
    );
    req.action = "protect".into();
    assert!(policy.apply_category_policy(&req).is_err());
    req.action = "hide".into();
    req.predicates.clear();
    assert!(policy.apply_category_policy(&req).is_err());
    assert_eq!(policy.query_predicate_rules().unwrap().0, r.meta);
    let bad = json!({"action":"hide","predicates":[{"node":"leaf","value":{"op":"is_unknown","field":"sender","spam":true}}]});
    assert!(serde_json::from_value::<CategoryPolicyRequest>(bad).is_err());
    fx.cleanup();
}

#[test]
fn category_delete_respects_protections_commits_jobs_and_cleans_only_orphans() {
    let fx = fixture(7);
    let db = &fx.catalog;
    run_sql(
        &fx,
        r#"INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc) VALUES(1,'downloads/a','00',99,'finalized',0);
        INSERT INTO sets(set_id,title,content_type,sequence_locked,created_revision) VALUES(1,'protected','photos',1,1),(2,'remove','photos',0,1);
        INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,2,0,'inferred'),(2,4,0,'inferred'),(2,5,1,'inferred');
        INSERT INTO articles(article_id,message_id,raw_subject) VALUES(99,'<orphan@test>','orphan'),(100,'<shared@test>','shared');
        INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end) VALUES(4,99,2,0,0),(4,100,3,0,0),(2,100,2,0,0);
        INSERT INTO durable_jobs(kind,state,payload_json,created_at_utc,updated_at_utc) VALUES('file_download','paused','{"file_id":"4"}',0,0),('file_retrieve','queued','{"file_id":1}',0,0);"#,
    );
    db.upsert_bookmark("file", 3, "saved", None).unwrap();
    let policy = PolicyEngine(db);
    let (target, _) = policy
        .create_rule("auto_delete", "real_set", Some(2), None)
        .unwrap();
    policy.add_exception(target, "logical_file", 7).unwrap();
    policy
        .create_rule("block", "logical_file", Some(4), None)
        .unwrap();
    policy
        .create_rule("protect", "logical_file", Some(6), None)
        .unwrap();
    db.create_selection_manifest("download", &[FileId(7)])
        .unwrap();
    let mut req = CategoryDeleteRequest {
        scope: QueryScope::FollowedGroups,
        content_type: None,
        predicates: vec![eq(AttributeKey::Extension, "jpg")],
        delete_local_copies: None,
        include_protected: None,
        confirmed: None,
        within: vec![],
        search_phrase: None,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        block_predicates: vec![],
    };
    let plan = db.plan_category_delete(&req).unwrap();
    assert_eq!(
        (
            plan.matching_files,
            plan.eligible_files,
            plan.skipped_protected_files,
            plan.affected_sets
        ),
        (7, 2, 5, 1)
    );
    assert_eq!((plan.local_copies_count, plan.local_copies_bytes), (1, 99));
    assert!(
        db.execute_category_delete(&req, |_| Ok(Vec::new()))
            .is_err()
    );
    req.confirmed = Some(true);
    let before = policy.query_predicate_rules().unwrap().0;
    run_sql(&fx,"CREATE TABLE deletion_hold(file_id INTEGER REFERENCES files(file_id) DEFERRABLE INITIALLY DEFERRED);
        INSERT INTO deletion_hold VALUES(4)");
    assert!(matches!(
        db.execute_category_delete(&req, |_| Ok(Vec::new())),
        Err(ContractError::Persistence(_))
    ));
    assert_eq!(count(db, "SELECT count(*) FROM files"), 7);
    assert_eq!(
        count(
            db,
            "SELECT count(*) FROM durable_jobs WHERE state='cancelled'"
        ),
        0
    );
    assert_eq!(policy.query_predicate_rules().unwrap().0, before);
    run_sql(&fx, "DROP TABLE deletion_hold");
    let removed = db
        .execute_category_delete(&req, |p| {
            assert!(p.is_empty());
            Ok(Vec::new())
        })
        .unwrap();
    assert_eq!(removed.meta.policy_generation, before.policy_generation + 1);
    assert_eq!(
        (
            removed.deleted_files,
            removed.deleted_sets,
            removed.deleted_articles
        ),
        (2, 1, 1)
    );
    assert_eq!(removed.cancelled_jobs, [JobId(1)]);
    assert_eq!(
        count(db, "SELECT count(*) FROM articles WHERE article_id=100"),
        1
    );
    assert_eq!(count(db, "SELECT count(*) FROM policy_rule_exceptions"), 0);
    req.include_protected = Some(true);
    assert_eq!(db.plan_category_delete(&req).unwrap().eligible_files, 4);
    req.delete_local_copies = Some(true);
    let failed = db.execute_category_delete(&req, |_| {
        Err(ContractError::UnsafePathRedirection("refused".into()))
    });
    assert!(failed.is_err());
    assert_eq!(count(db, "SELECT count(*) FROM files"), 5);
    let r = db
        .execute_category_delete(&req, |p| {
            assert_eq!(p.len(), 1);
            assert_eq!(p[0].managed_rel_path, "downloads/a");
            Ok(Vec::new())
        })
        .unwrap();
    assert_eq!(
        (r.deleted_files, r.deleted_sets, r.cancelled_jobs),
        (5, 1, vec![JobId(2)])
    );
    assert_eq!(
        count(db, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    assert_eq!(
        db.lock()
            .unwrap()
            .conn
            .query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    run_sql(
        &fx,
        "INSERT INTO files_fts(files_fts,rank) VALUES('integrity-check',1)",
    );
    fx.cleanup();
}

#[test]
fn ordered_branch_and_leaf_pages_preserve_nulls_and_six_level_paths() {
    use ThreadGroupKey::*;
    let fx = fixture(4);
    run_sql(
        &fx,
        "UPDATE files SET post_date_utc=0,known_bytes=8,extension='jpg';
        UPDATE files SET extension=NULL,known_bytes=NULL,post_date_utc=NULL WHERE file_id=1;
        UPDATE file_segments SET range_start=0,range_end=0 WHERE file_id=1;
        UPDATE files SET extension='png',known_bytes=9,post_date_utc=100 WHERE file_id=2",
    );
    let mut req = threads(&[Extension]);
    req.page_size = Some(200);
    for (metric, first) in [
        (ThreadSortBy::Count, "jpg"),
        (ThreadSortBy::TotalBytes, "jpg"),
        (ThreadSortBy::LatestDate, "png"),
        (ThreadSortBy::Label, "png"),
    ] {
        req.levels[0].direction = SortDirection::Desc;
        req.levels[0].sort_by = metric;
        let page = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
        assert_eq!(page.branches[0].value.as_deref(), Some(first));
        if matches!(metric, ThreadSortBy::Label | ThreadSortBy::LatestDate) {
            assert!(page.branches.last().unwrap().value.is_none());
        }
    }
    req = threads(&[
        ContentType,
        GroupName,
        DateMonth,
        SizeBucket,
        Completeness,
        Availability,
    ]);
    for spec in req.levels.clone() {
        let response = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
        let b = &response.branches[0];
        assert_eq!(b.key, spec.key);
        if b.key == DateMonth {
            assert_eq!(b.value.as_deref(), Some("1970-01"));
        }
        req.path.push(ThreadPathSegment {
            key: b.key,
            value: b.value.clone(),
            set_id: b.set_id,
        });
    }
    req.leaf_sort_keys = vec![SortKey {
        field: AttributeKey::SizeBytes,
        direction: SortDirection::Desc,
        null_ordering: NullOrdering::UnknownLast,
    }];
    let res = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
    assert_eq!(res.total_distinct, 3);
    assert_eq!(res.files[0].file_id, FileId(2));
    req.cursor = Some(format!(
        "{}:{}:100",
        res.meta.catalog_revision, res.meta.policy_generation
    ));
    let beyond = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
    assert_eq!(beyond.total_distinct, 3);
    assert!(beyond.files.is_empty());
    req.path.clear();
    let beyond = fx.catalog.query_thread_nodes(&req, &[]).unwrap();
    assert_eq!(beyond.total_distinct, 1);
    assert!(beyond.branches.is_empty());
    for bad in [
        "1:1:-1",
        "-1:1:0",
        "1:-1:0",
        "-0:1:0",
        "1:1:+1",
        "na",
        "1:1:0:0",
        "1::0",
        ":1:0",
        "1:1:",
        "1:1",
        " 1:1:0",
        "1:1:0 ",
        "9223372036854775808:1:0",
        "1:9223372036854775808:0",
        "1:1:9223372036854775808",
    ] {
        req.cursor = Some(bad.into());
        assert!(matches!(
            fx.catalog.query_thread_nodes(&req, &[]),
            Err(ContractError::InvalidQuery(_))
        ));
    }
    for (rev, policy) in [
        (res.meta.catalog_revision + 1, res.meta.policy_generation),
        (res.meta.catalog_revision, res.meta.policy_generation + 1),
    ] {
        req.cursor = Some(format!("{rev}:{policy}:0"));
        assert!(matches!(
            fx.catalog.query_thread_nodes(&req, &[]),
            Err(ContractError::StaleRevision)
        ));
    }
    req.cursor = None;
    req.levels.push(req.levels[0].clone());
    assert!(fx.catalog.query_thread_nodes(&req, &[]).is_err());
    req.levels.clear();
    assert!(fx.catalog.query_thread_nodes(&req, &[]).is_err());
    fx.cleanup();
}

#[test]
fn date_buckets_never_turn_known_extreme_or_leap_dates_into_unknown() {
    let fx = fixture(4);
    run_sql(&fx,"UPDATE files SET post_date_utc=CASE file_id WHEN 1 THEN -9223372036854775808 WHEN 2 THEN 9223372036854775807
        WHEN 3 THEN 1709164800 END");
    let mut req = facets(vec![FacetDimension::DateDay]);
    req.timezone_offset_secs = 0;
    let result = fx.catalog.compute_facets(&req, &[]).unwrap();
    assert_eq!(result.facets[0].buckets.len(), 4);
    assert!(
        result.facets[0]
            .buckets
            .iter()
            .any(|b| b.value.as_deref() == Some("2024-02-29"))
    );
    req.dimensions.clear();
    for b in &result.facets[0].buckets {
        req.member_selector = b.predicate.clone();
        assert_eq!(
            fx.catalog.compute_facets(&req, &[]).unwrap().total_matching,
            1
        );
    }
    fx.cleanup();
}

#[test]
fn enqueue_rechecks_target_after_category_deletion_commits() {
    use crate::jobs::{JobKind, JobStore};
    use std::sync::mpsc::channel;
    let fx = fixture(1);
    let cat = &fx.catalog;
    let req = CategoryDeleteRequest {
        scope: QueryScope::FollowedGroups,
        content_type: None,
        predicates: vec![eq(AttributeKey::Extension, "jpg")],
        delete_local_copies: None,
        include_protected: None,
        confirmed: Some(true),
        within: vec![],
        search_phrase: None,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        block_predicates: vec![],
    };
    let (deleting, started) = channel();
    let (enqueueing, ready) = channel();
    std::thread::scope(|threads| {
        let delete = threads.spawn(move || {
            cat.execute_category_delete(&req, |_| {
                deleting.send(()).unwrap();
                ready.recv().unwrap();
                Ok(Vec::new())
            })
        });
        started.recv().unwrap();
        enqueueing.send(()).unwrap();
        assert!(matches!(
            JobStore(cat).enqueue(JobKind::FileDownload, r#"{"file_id":"1"}"#, None, 1),
            Err(ContractError::InvalidQuery(_))
        ));
        assert_eq!(delete.join().unwrap().unwrap().deleted_files, 1);
    });
    assert_eq!(count(cat, "SELECT count(*) FROM durable_jobs"), 0);
    fx.cleanup();
}

#[test]
fn v4_upgrade_reserves_retired_ids_from_job_history() {
    use crate::catalog::{
        CrawlCandidate, SqliteCatalog,
        test_support::{open_v4_catalog, unique_temp_dir},
    };
    use crate::jobs::JobStore;
    let dir = unique_temp_dir("upgrade_v4_jobs");
    {
        let h = open_v4_catalog(&dir);
        h.conn.execute_batch(r#"INSERT INTO files(file_id,content_type,completeness,availability,created_revision) VALUES(83,'photos','unknown','unknown',1);
            INSERT INTO durable_jobs(kind,state,payload_json,created_at_utc,updated_at_utc) VALUES
            ('file_download','cancelled','{"file_id":"83"}',0,0),
            ('header_crawl','cancelled','{"group_id":"23","epoch_id":58,"group_name":"alt.retired"}',0,0),
            ('file_retrieve','failed','invalid legacy payload',0,0);
            DELETE FROM files WHERE file_id=83;"#).unwrap();
    }
    let db = SqliteCatalog::open(&dir).unwrap();
    for (key, expected) in [
        ("monotonic_file_id_floor", 84),
        ("monotonic_group_id_floor", 24),
        ("monotonic_epoch_id_floor", 59),
    ] {
        assert_eq!(
            db.lock()
                .unwrap()
                .conn
                .query_row(
                    "SELECT CAST(effective_value_json AS INTEGER) FROM settings WHERE key=?",
                    [key],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            expected
        );
    }
    let (_, group, epoch) = db
        .ensure_provider_group_epoch("new", "news.example", 563, "alt.new")
        .unwrap();
    assert!(group.get() > 23 && epoch.get() > 58);
    let post = CrawlCandidate {
        message_id: Some("<new@test>".into()),
        raw_subject: "new.jpg".into(),
        base_subject: "new.jpg".into(),
        sender: None,
        post_date_utc: None,
        declared_bytes: Some(1),
        article_number: 1,
        observed_at_utc: 0,
        filename: Some("new.jpg".into()),
        content_type: ContentType::Photos,
        part_number: 1,
        total_parts: 1,
        range_start: 0,
        range_end: 0,
    };
    db.ingest_crawl_batch(epoch, 1, 1, "processed", &[post])
        .unwrap();
    assert!(count(&db, "SELECT file_id FROM files") > 83);
    assert!(matches!(
        JobStore(&db).retry(JobId(1)),
        Err(ContractError::InvalidQuery(_))
    ));
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn category_partial_unlink_commits_only_verified_copies_and_eligible_files() {
    use crate::{
        jobs::{JobKind, JobState, JobStore},
        policies::unlink_verified_copies,
        storage::PrivateRootManager,
    };
    let fx = fixture(3);
    let db = &fx.catalog;
    let root = PrivateRootManager::open(&fx.base.join("root")).unwrap();
    let expected = blake3::hash(b"old").to_hex().to_string();
    for (id, name, data) in [
        (1, "changed", b"new"),
        (1, "sibling", b"old"),
        (2, "other", b"old"),
    ] {
        let rel = format!("downloads/{name}");
        std::fs::write(root.path().join(&rel), data).unwrap();
        db.lock().unwrap().conn.execute("INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
            VALUES(?,?,?,3,'finalized',0)",rusqlite::params![id,rel,expected]).unwrap();
    }
    let store = JobStore(db);
    let survivor = store
        .enqueue(JobKind::FileRetrieve, r#"{"file_id":"1"}"#, None, 2)
        .unwrap();
    let deleted = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":"2"}"#, None, 2)
        .unwrap();
    let req = CategoryDeleteRequest {
        scope: QueryScope::FollowedGroups,
        content_type: None,
        predicates: vec![eq(AttributeKey::Extension, "jpg")],
        confirmed: Some(true),
        delete_local_copies: Some(true),
        include_protected: None,
        within: vec![],
        search_phrase: None,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        block_predicates: vec![],
    };
    let execute = || {
        db.execute_category_delete(&req, |copies| Ok(unlink_verified_copies(&root, copies)))
            .unwrap()
    };
    let partial = execute();
    assert_eq!(partial.failed_local_paths, ["downloads/changed"]);
    assert_eq!(partial.deleted_file_ids, [FileId(2), FileId(3)]);
    let copies = db.list_local_copies().unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].managed_rel_path, "downloads/changed");
    assert_eq!(
        store.get(survivor).unwrap().unwrap().state,
        JobState::Queued
    );
    assert_eq!(
        store.get(deleted).unwrap().unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        std::fs::read(root.path().join("downloads/changed")).unwrap(),
        b"new"
    );
    assert!(!root.path().join("downloads/sibling").exists());
    assert!(!root.path().join("downloads/other").exists());
    let revision = fx.revision();
    assert_eq!(execute().deleted_files, 0);
    assert_eq!(fx.revision(), revision);
    std::fs::write(root.path().join("downloads/changed"), b"old").unwrap();
    let retry = execute();
    assert!(retry.failed_local_paths.is_empty());
    assert_eq!(retry.deleted_file_ids, [FileId(1)]);
    assert!(db.list_local_copies().unwrap().is_empty());
    assert_eq!(
        count(db, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    drop(root);
    fx.cleanup();
}

#[test]
fn every_local_delete_commits_its_intent_before_disk_unlink() {
    use crate::{policies::unlink_verified_copies, storage::PrivateRootManager};
    for action in ["single", "selection", "group", "category"] {
        let fx = fixture(1);
        let db = &fx.catalog;
        let root = PrivateRootManager::open(&fx.base.join("root")).unwrap();
        let path = root.path().join("downloads/test.jpg");
        std::fs::write(&path, b"bytes").unwrap();
        db.lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO local_copies
            (file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
            VALUES(1,'downloads/test.jpg',?,5,'finalized',0)",
                [blake3::hash(b"bytes").to_hex().as_str()],
            )
            .unwrap();
        // Abort finalization after the physical unlink; the first transaction must survive.
        run_sql(
            &fx,
            "CREATE TRIGGER interrupt_finalization BEFORE DELETE ON pending_local_deletions
            BEGIN SELECT RAISE(ABORT,'simulated interruption'); END;",
        );
        let policy = PolicyEngine(db);
        let result = match action {
            "single" => policy.delete_local_copy(&root, 1).map(|_| ()),
            "selection" => {
                let (manifest, _, _) = db
                    .create_selection_manifest("delete_local_copy", &[FileId(1)])
                    .unwrap();
                policy
                    .delete_selection_local_copies(&root, manifest, |_, _| true)
                    .map(|_| ())
            }
            "group" => db
                .execute_group_removal_checked(GroupId(1), true, true, |copies| {
                    Ok(unlink_verified_copies(&root, copies))
                })
                .map(|_| ()),
            "category" => db
                .execute_category_delete(
                    &CategoryDeleteRequest {
                        scope: QueryScope::FollowedGroups,
                        content_type: None,
                        predicates: vec![eq(AttributeKey::Extension, "jpg")],
                        confirmed: Some(true),
                        include_protected: None,
                        delete_local_copies: Some(true),
                        within: vec![],
                        search_phrase: None,
                        evaluated_at_utc_secs: 0,
                        timezone_offset_secs: 0,
                        block_predicates: vec![],
                    },
                    |copies| Ok(unlink_verified_copies(&root, copies)),
                )
                .map(|_| ()),
            _ => unreachable!(),
        };
        assert!(
            matches!(result,Err(ContractError::Persistence(ref msg)) if msg.contains("simulated interruption")),
            "{action}: {result:?}"
        );
        assert!(!path.exists(), "{action}");
        assert_eq!(
            count(db, "SELECT count(*) FROM pending_local_deletions"),
            1,
            "{action}"
        );
        assert_eq!(
            count(
                db,
                "SELECT count(*) FROM local_copies WHERE state='finalized'"
            ),
            1
        );
        run_sql(&fx, "DROP TRIGGER interrupt_finalization");
        let recovered = policy.recover_pending_local_deletions(&root).unwrap();
        assert_eq!(recovered.deleted_file_ids, [FileId(1)]);
        assert_eq!(count(db, "SELECT count(*) FROM pending_local_deletions"), 0);
        assert_eq!(count(db, "SELECT count(*) FROM local_copies"), 0);
        assert_eq!(
            db.plan_group_removal(GroupId(1)).unwrap().exclusive_files,
            1
        );
        drop(root);
        fx.cleanup();
    }
}

#[test]
fn a_deletion_in_steps_checks_each_file_again_and_leaves_newer_ones() {
    use crate::catalog::{StepLimit, UnfinishedDeletion};
    let fx = fixture(6);
    let db = &fx.catalog;
    let mut req: CategoryDeleteRequest = serde_json::from_value(serde_json::json!({
        "scope": {"scope": "followed_groups"}, "confirmed": true,
        "predicates": [{"node": "leaf",
            "value": {"op": "eq", "field": "extension", "value": "jpg"}}],
    }))
    .unwrap();
    let files = db.category_files(&req, FileId(5)).unwrap().file_ids;
    assert_eq!(files, [1, 2, 3, 4, 5].map(FileId));

    let step = |files| StepLimit {
        files,
        articles: 1_000,
    };
    let batch = db.category_delete_batch(&files, false, step(2)).unwrap();
    assert_eq!(batch.files, 2);
    let small = StepLimit {
        files: 100,
        articles: 1,
    };
    // At least one file, however many articles it has.
    let batch = db.category_delete_batch(&files, false, small).unwrap();
    assert_eq!(batch.files, 1);

    let delete = |req: &_, files: &_| {
        db.delete_category_files(req, files, |copies| {
            assert!(copies.is_empty());
            Ok(Vec::new())
        })
    };
    assert_eq!(delete(&req, &files[..2]).unwrap().deleted_files, 2);
    // What changes between the steps counts: a bookmark, and a file that is gone already.
    run_sql(
        &fx,
        "INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) VALUES('file',4,'mine',1)",
    );
    let rest = delete(&req, &files[1..]).unwrap();
    assert_eq!(rest.deleted_file_ids, [3, 5].map(FileId));
    assert_eq!(rest.skipped_protected_files, 1);
    assert_eq!(count(db, "SELECT count(*) FROM files"), 2);

    // The note outlives a restart, but settings from a backup do not bring it to another catalog.
    req.include_protected = Some(true);
    let note = UnfinishedDeletion {
        request: req,
        up_to: FileId(5),
        label: Some("jpg".into()),
    };
    db.note_deletion("a", Some(&note)).unwrap();
    db.note_deletion("b", Some(&note)).unwrap();
    db.note_deletion("a", None).unwrap();
    let noted = db.unfinished_deletions().unwrap();
    assert_eq!(noted.keys().collect::<Vec<_>>(), ["b"]);
    let noted = &noted["b"];
    assert_eq!(
        (noted.up_to, noted.label.as_deref()),
        (FileId(5), Some("jpg"))
    );
    assert_eq!(noted.request.include_protected, Some(true));
    fx.cleanup();
}
