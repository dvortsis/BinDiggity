use bindiggity_contracts::{
    AttributeKey, ContentType, EpochId, FieldPredicate, MemberExpr, Projection, QueryAst,
    QueryScope, SortDirection,
};
use bindiggity_engine::{
    catalog::{
        CatalogRuntimeConfig, CrawlCandidate, SqliteCatalog,
        facets::{FacetDimension, FacetQueryRequest},
        open_contained_catalog,
        threaded::{ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadSortBy},
    },
    jobs::crawl::isolate_unresolved_subranges,
    policies::{PolicyEngine, PolicySyncDelta},
    query::{QueryInputs, compile_browse},
};
use std::{collections::BTreeSet, path::PathBuf, sync::mpsc, thread, time::Duration};

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("clean up gate catalog");
    }
}

fn fixture() -> (TempDir, SqliteCatalog, EpochId) {
    let dir = TempDir(std::env::temp_dir().join(format!("phase1-gate-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&dir.0).unwrap();
    let catalog = SqliteCatalog::open(&dir.0).unwrap();
    let (_, _, epoch) = catalog
        .ensure_provider_group_epoch("gate", "gate.invalid", 563, "alt.gate")
        .unwrap();
    (dir, catalog, epoch)
}

fn append(catalog: &SqliteCatalog, epoch: EpochId, lo: i64, hi: i64) {
    let rows: Vec<_> = (lo..=hi)
        .map(|n| {
            let sender = if n % 3 == 0 { "blocked" } else { "visible" };
            let name = format!("gate-{n}.jpg");
            CrawlCandidate {
                message_id: Some(format!("<gate-{n}@gate.invalid>")),
                raw_subject: format!("\"{name}\" yEnc (1/1)"),
                base_subject: name.clone(),
                sender: Some(sender.into()),
                post_date_utc: Some(1_700_000_000 + n),
                declared_bytes: Some(1024),
                article_number: n,
                observed_at_utc: 1_700_000_000 + n,
                filename: Some(name),
                content_type: ContentType::Photos,
                part_number: 1,
                total_parts: 1,
                range_start: 0,
                range_end: 1023,
            }
        })
        .collect();
    let counts = catalog
        .ingest_crawl_batch(epoch, lo as u64, hi as u64, "processed", &rows)
        .unwrap();
    assert_eq!(counts.inserted, rows.len());
}

#[test]
fn wal_readers_browse_facets_and_threads_during_crawl() {
    let (_dir, cat, epoch) = fixture();
    append(&cat, epoch, 1, 10);
    let ast = QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: false,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size: 10,
    };
    let browse = compile_browse(
        &ast,
        &QueryInputs {
            unbounded: true,
            ..Default::default()
        },
    )
    .unwrap();
    let facets = FacetQueryRequest {
        without_sizes: false,
        scope: ast.scope.clone(),
        content_type: Some(ast.content_type),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        dimensions: vec![FacetDimension::Extension],
        limit: Some(1),
        offset: 0,
        sort_by: None,
        ascending: false,
        containing: None,
        within: vec![],
    };
    let threads = ThreadNodesRequest {
        scope: ast.scope,
        content_type: Some(ast.content_type),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: vec![ThreadLevelSpec {
            key: ThreadGroupKey::Extension,
            sort_by: ThreadSortBy::Label,
            direction: SortDirection::Asc,
        }],
        path: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(1),
        within: vec![],
    };
    // Pin one WAL reader across commits. The public queries must use the other pool slot
    // and see complete batches, even while this original snapshot remains readable.
    let reader = cat.checkout_reader().unwrap();
    let snapshot = reader.unchecked_transaction().unwrap();
    let count = || {
        snapshot
            .query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(count(), 10);
    thread::scope(|scope| {
        let (first_commit, committed) = mpsc::channel();
        let (reads_done, finish_crawl) = mpsc::channel();
        let cat = &cat;
        let writer = scope.spawn(move || {
            for batch in 0..20 {
                if batch == 19 {
                    finish_crawl.recv().unwrap();
                }
                let lo = 11 + batch * 50;
                append(cat, epoch, lo, lo + 49);
                if batch == 0 {
                    first_commit.send(()).unwrap();
                }
            }
        });
        committed
            .recv_timeout(Duration::from_secs(3))
            .expect("a writer must commit with an open WAL snapshot");
        let files = cat.execute_file_query_page(&browse, 0).unwrap();
        let counts = cat.compute_facets(&facets, &[]).unwrap();
        let tree = cat.query_thread_nodes(&threads, &[]).unwrap();
        for total in [
            files.total_distinct,
            counts.total_matching,
            tree.branches[0].file_count,
        ] {
            assert!((60..=960).contains(&total));
            assert_eq!((total - 10) % 50, 0);
        }
        assert_eq!(files.items.len(), 10);
        assert_eq!(
            counts.facets[0].buckets[0].file_count,
            counts.total_matching
        );
        assert_eq!(tree.total_distinct, 1);
        reads_done.send(()).unwrap();
        writer.join().unwrap();
    });
    assert_eq!(count(), 10);
    snapshot.commit().unwrap();
    assert_eq!(
        cat.execute_file_query_page(&browse, 0)
            .unwrap()
            .total_distinct,
        1010
    );
}

#[test]
fn out_of_order_coverage_backward_steps_and_one_bad_line() {
    let (_dir, cat, epoch) = fixture();
    for (lo, hi) in [(71, 80), (31, 40), (51, 60)] {
        cat.ingest_crawl_batch(epoch, lo, hi, "processed", &[])
            .unwrap();
    }
    assert_eq!(
        cat.plan_missing_forward_ranges(epoch, 1, 90, 10, 10)
            .unwrap(),
        [(1, 10), (11, 20), (21, 30), (41, 50), (61, 70), (81, 90)]
    );
    assert_eq!(
        cat.plan_backward_ranges(epoch, 1, 90, 15, 10).unwrap(),
        [(61, 70), (46, 50)]
    );
    let isolated = isolate_unresolved_subranges(21, 30, &[24]);
    assert_eq!(
        isolated,
        [
            (21, 23, "processed"),
            (24, 24, "unresolved"),
            (25, 30, "processed")
        ]
    );
    cat.ingest_crawl_subranges(epoch, &isolated, &[]).unwrap();
    assert_eq!(cat.list_unresolved_ranges(epoch, 10).unwrap(), [(24, 24)]);
    assert_eq!(
        cat.plan_backward_ranges(epoch, 1, 90, 35, 10).unwrap(),
        [(61, 70), (41, 50), (11, 20), (6, 10)]
    );
}

#[test]
fn append_only_policy_delta_matches_full_evaluation() {
    let (_dir, cat, epoch) = fixture();
    append(&cat, epoch, 1, 9);
    let policy = PolicyEngine(&cat);
    let predicate = MemberExpr::Leaf(FieldPredicate::Eq {
        field: AttributeKey::Sender,
        value: "blocked".into(),
    });
    policy
        .create_rule(
            "block",
            "predicate",
            None,
            Some(&serde_json::to_string(&predicate).unwrap()),
        )
        .unwrap();
    let PolicySyncDelta::FullRebuild {
        cursor,
        blocked_file_ids,
    } = policy.sync_blocked_file_ids(None).unwrap()
    else {
        panic!("expected initial rebuild")
    };
    assert_eq!(blocked_file_ids.len(), 3);
    append(&cat, epoch, 10, 18);
    let PolicySyncDelta::Incremental {
        newly_blocked_file_ids,
        unblocked_file_ids,
        ..
    } = policy
        .sync_blocked_file_ids_for_appended_only(Some(cursor), Some(&[]))
        .unwrap()
    else {
        panic!("append must produce an incremental delta")
    };
    assert_eq!(newly_blocked_file_ids.len(), 3);
    assert!(unblocked_file_ids.is_empty());
    let cached: BTreeSet<_> = blocked_file_ids
        .into_iter()
        .chain(newly_blocked_file_ids)
        .collect();
    assert_eq!(
        Vec::from_iter(cached),
        policy.list_effective_blocked_file_ids().unwrap()
    );
}

#[test]
fn schema_durability_and_disk_reserve() {
    let (dir, cat, epoch) = fixture();
    let writer = open_contained_catalog(&dir.0).unwrap();
    for (sql, expected) in [
        ("SELECT max(version) FROM schema_migrations", 26),
        ("PRAGMA synchronous", 2),
        ("PRAGMA foreign_keys", 1),
        ("PRAGMA trusted_schema", 0),
    ] {
        assert_eq!(
            writer
                .conn
                .query_row(sql, [], |r| r.get::<_, i64>(0))
                .unwrap(),
            expected,
            "{sql}"
        );
    }
    drop(writer);
    cat.check_ingest_disk_reserve(0, 1).unwrap();
    drop(cat);
    let constrained = SqliteCatalog::open_with_config(
        &dir.0,
        CatalogRuntimeConfig {
            min_free_bytes: u64::MAX,
            ..Default::default()
        },
    )
    .unwrap();
    let error = constrained
        .ingest_crawl_batch(epoch, 1, 1, "processed", &[])
        .unwrap_err();
    assert!(error.to_string().contains("including reserve"), "{error}");
    assert!(constrained.covered_ranges(epoch, 1, 1).unwrap().is_empty());
}
