//! Worker B catalog tests: `SqliteCatalog` runtime gates, `SRL-003` no-op ingest,
//! WAL checkpoint and `dbstat` telemetry on a deterministic synthetic corpus, and
//! the frozen `CatalogReadRepository` implementation.

use super::containment::MIN_SQLITE_VERSION_NUMBER;
use super::test_support::{count, seed_epoch, unique_temp_dir};
use super::*;
use bindiggity_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, EpochId, FileId, Projection, QueryAst,
    QueryScope, SetId,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

pub(super) struct Fixture {
    pub(super) base: PathBuf,
    pub(super) catalog: SqliteCatalog,
}

impl Fixture {
    pub(super) fn new(label: &str) -> Self {
        let base = unique_temp_dir(label);
        let catalog = SqliteCatalog::open(&base.join("catalog")).unwrap();
        seed_epoch(&catalog);
        Self { base, catalog }
    }

    pub(super) fn revision(&self) -> i64 {
        self.catalog
            .current_publication_meta()
            .unwrap()
            .catalog_revision
    }

    fn row_counts(&self) -> [i64; 4] {
        [
            count(&self.catalog, "SELECT count(*) FROM articles"),
            count(&self.catalog, "SELECT count(*) FROM article_locations"),
            count(&self.catalog, "SELECT count(*) FROM files"),
            count(&self.catalog, "SELECT count(*) FROM file_segments"),
        ]
    }

    pub(super) fn cleanup(self) {
        let Self { base, catalog } = self;
        drop(catalog);
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn directory_search_aggregates_servers_and_uses_only_local_observations() {
    use crate::nntp::ActiveGroupEntry;
    use bindiggity_contracts::{GroupId, ProviderEndpointId};
    let fx = Fixture::new("directory");
    let cat = &fx.catalog;
    let entry = |name: &str, low, high| ActiveGroupEntry {
        group_name: name.into(),
        low,
        high,
        estimated_articles: high - low + 1,
        status: "y".into(),
    };
    let a = ProviderEndpointId(1);
    let b = cat
        .upsert_provider_endpoint(
            None,
            &ProviderEndpointInput {
                name: "fill".into(),
                host: "localhost".into(),
                role: "fill".into(),
                tls_mode: "implicit_tls".into(),
                port: 563,
                max_connections: 1,
            },
        )
        .unwrap()
        .endpoint_id;
    let name = "alt.binaries.test";
    cat.upsert_directory_entries(
        a,
        &[entry(name, 5, 10), entry("alt.empty", 1, 1)],
        &HashMap::from([(name.into(), "Family Photos".into())]),
        true,
    )
    .unwrap();
    cat.upsert_directory_entries(b, &[entry(name, 2, 20)], &HashMap::new(), true)
        .unwrap();
    let empty = cat.list_newsgroups_enriched().unwrap();
    assert!(empty[0].catalog_stats.is_none());
    assert_eq!(empty[0].endpoint_ids, [a, b]);
    let mut q = DirectorySearchQuery {
        q: Some("TEST photoS".into()),
        min_articles: Some(18),
        followed_only: true,
        crawled_only: true,
        ..Default::default()
    };
    assert_eq!(cat.search_group_directory(&q).unwrap().total, 0);
    cat.ingest_batch(&generate_synthetic_corpus(1, 2)).unwrap();
    let result = cat.search_group_directory(&q).unwrap();
    assert_eq!(result.total, 1);
    let g = &result.items[0];
    assert_eq!(
        (g.low_water, g.high_water, g.estimated_articles),
        (2, 20, 19)
    );
    assert_eq!(
        g.catalog_stats,
        Some(GroupCatalogStats {
            total_files: 2,
            photos: 2,
            videos: 0,
            archives: 0,
            nzb: 0,
            unidentified: 0
        })
    );
    assert_eq!(g.endpoint_ids, [a, b]);
    q.endpoint_id = Some(b);
    assert_eq!(cat.search_group_directory(&q).unwrap().total, 0);
    let rev = fx.revision();
    cat.set_group_followed(GroupId(1), false).unwrap();
    assert_eq!(fx.revision(), rev + 1);
    cat.upsert_directory_entries(a, &[entry(name, 1, 3)], &HashMap::new(), false)
        .unwrap();
    let page = cat
        .search_group_directory(&DirectorySearchQuery {
            sort: DirectorySort::IndexedFilesDesc,
            limit: 1,
            offset: 1,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].group_name, "alt.empty");
    assert!(page.items[0].catalog_stats.is_none());
    cat.upsert_directory_entries(a, &[entry(name, 22, 31)], &HashMap::new(), true)
        .unwrap();
    let rows = cat
        .search_group_directory(&DirectorySearchQuery {
            endpoint_id: Some(a),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(rows.total, 1);
    assert_eq!(rows.items[0].description.as_deref(), Some("Family Photos"));
    assert_eq!(rows.items[0].high_water, 31);
    cat.upsert_directory_entries(a, &[], &HashMap::new(), true)
        .unwrap();
    assert_eq!(
        cat.search_group_directory(&Default::default())
            .unwrap()
            .total,
        1
    );
    fx.cleanup();
}

#[test]
fn directory_search_follows_every_change_of_the_lists() {
    use crate::nntp::ActiveGroupEntry;
    use bindiggity_contracts::ProviderEndpointId;
    let fx = Fixture::new("directory_changes");
    let cat = &fx.catalog;
    let entry = |name: &str, count, status: &str| ActiveGroupEntry {
        group_name: name.into(),
        low: 1,
        high: count,
        estimated_articles: count,
        status: status.into(),
    };
    let search = |q: &str, sort, endpoint_id| {
        let query = DirectorySearchQuery {
            q: Some(q.into()),
            sort,
            endpoint_id,
            ..Default::default()
        };
        let page = cat.search_group_directory(&query).unwrap();
        assert_eq!(page.total, page.items.len() as u64);
        let names: Vec<String> = page.items.into_iter().map(|g| g.group_name).collect();
        names.join(" ")
    };
    let most = DirectorySort::EstimatedArticlesDesc;
    assert_eq!(search("", most, None), "");
    let a = ProviderEndpointId(1);
    let b = cat
        .upsert_provider_endpoint(
            None,
            &ProviderEndpointInput {
                name: "second".into(),
                host: "localhost".into(),
                role: "primary".into(),
                tls_mode: "implicit_tls".into(),
                port: 563,
                max_connections: 1,
            },
        )
        .unwrap()
        .endpoint_id;
    let about = |name: &str, text: &str| HashMap::from([(name.to_owned(), text.to_owned())]);
    let first = [
        entry("alt.Trains", 5, "y"),
        entry("alt.b", 9, "y"),
        entry("alt.c", 9, "m"),
    ];
    cat.upsert_directory_entries(a, &first, &about("alt.b", "Narrow gauge"), true)
        .unwrap();
    assert_eq!(search("", most, None), "alt.b alt.c alt.Trains");
    assert_eq!(
        search("", DirectorySort::NameAsc, None),
        "alt.Trains alt.b alt.c"
    );
    assert_eq!(search("TRAINS", most, None), "alt.Trains");
    assert_eq!(search("gauge ALT", most, None), "alt.b");
    assert_eq!(search("gauge trains", most, None), "");
    assert_eq!(search("%", most, None), "", "no wildcards");

    let second = [entry("alt.Trains", 50, "n"), entry("alt.d", 1, "y")];
    cat.upsert_directory_entries(b, &second, &about("alt.Trains", "Steam"), true)
        .unwrap();
    assert_eq!(search("", most, None), "alt.Trains alt.b alt.c alt.d");
    assert_eq!(search("", most, Some(a)), "alt.b alt.c alt.Trains");
    assert_eq!(search("steam", most, None), "alt.Trains");
    assert_eq!(
        search("steam", most, Some(a)),
        "",
        "only the other one says so"
    );
    let trains = cat
        .search_group_directory(&DirectorySearchQuery {
            limit: 1,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(trains.total, 4);
    assert_eq!(trains.items[0].endpoint_ids, [a, b]);
    assert_eq!(trains.items[0].posting_status, "n");

    cat.delete_provider_endpoint(b).unwrap();
    assert_eq!(search("", most, None), "alt.b alt.c alt.Trains");
    fx.cleanup();
}

#[test]
fn directory_suggestions_put_the_closest_names_first() {
    use crate::nntp::ActiveGroupEntry;
    use bindiggity_contracts::ProviderEndpointId;
    let fx = Fixture::new("directory_suggestions");
    let cat = &fx.catalog;
    let entries = [
        ("trains", 1),
        ("trains.steam", 5),
        ("trains.diesel", 7),
        ("alt.binaries.trains", 100),
        ("alt.model-trains", 200),
        ("alt.upstrains", 900),
        ("alt.rails", 5000),
        ("alt.boats", 9000),
    ]
    .map(|(name, count)| ActiveGroupEntry {
        group_name: name.into(),
        low: 1,
        high: count,
        estimated_articles: count,
        status: "y".into(),
    });
    let about = HashMap::from([("alt.rails".to_owned(), "Trains and rails".to_owned())]);
    cat.upsert_directory_entries(ProviderEndpointId(1), &entries, &about, true)
        .unwrap();
    let suggest = |q: &str| {
        let query = DirectorySearchQuery {
            q: Some(q.into()),
            sort: DirectorySort::BestMatch,
            ..Default::default()
        };
        let page = cat.search_group_directory(&query).unwrap();
        let names: Vec<String> = page.items.into_iter().map(|g| g.group_name).collect();
        names.join(" ")
    };
    assert_eq!(
        suggest("Trains"),
        "trains trains.diesel trains.steam alt.model-trains alt.binaries.trains alt.upstrains alt.rails"
    );
    assert_eq!(
        suggest("alt trains"),
        "alt.model-trains alt.binaries.trains alt.upstrains alt.rails",
        "as close as the word that fits worst"
    );
    assert_eq!(suggest("alt.b"), "alt.boats alt.binaries.trains");
    fx.cleanup();
}

/// The group list and the browse pages take their numbers from the same counters.
#[test]
fn group_file_numbers_match_the_stored_files() {
    let fx = Fixture::new("group_numbers");
    let cat = &fx.catalog;
    cat.ingest_batch(&generate_synthetic_corpus(1, 40)).unwrap();
    let groups = cat.list_newsgroups_enriched().unwrap();
    let stats = groups[0].catalog_stats.clone().unwrap();
    let kinds: [u64; 4] = cat
        .with_reader(|db| {
            db.query_row(
                "SELECT count(DISTINCT f.file_id) FILTER(WHERE f.content_type='photos'),
                        count(DISTINCT f.file_id) FILTER(WHERE f.content_type='videos'),
                        count(DISTINCT f.file_id) FILTER(WHERE f.content_type='archives'),
                        count(DISTINCT f.file_id) FILTER(WHERE f.content_type='unidentified')
                 FROM article_locations JOIN file_segments USING(article_id) JOIN files f USING(file_id)",
                [],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?].map(|n: i64| n as u64)),
            )
            .map_err(|e| bindiggity_contracts::ContractError::Persistence(e.to_string()))
        })
        .unwrap();
    assert!(stats.total_files > 0);
    assert_eq!(
        [
            stats.photos,
            stats.videos,
            stats.archives,
            stats.unidentified
        ],
        kinds
    );
    assert_eq!(stats.total_files, kinds.iter().sum::<u64>());
    fx.cleanup();
}

#[test]
fn group_removal_preserves_crossposts_unlocated_files_and_protections() {
    use bindiggity_contracts::GroupId;
    for force in [false, true] {
        let fx = Fixture::new("removal");
        let cat = &fx.catalog;
        cat.ingest_batch(&generate_synthetic_corpus(1, 5)).unwrap();
        cat.lock().unwrap().conn.execute_batch("INSERT INTO newsgroups VALUES(2,'alt.other',1);
            INSERT INTO numbering_epochs VALUES(2,1,2,1,'active',0);
            INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc) VALUES(2,2,2,0);
            DELETE FROM article_locations WHERE article_id=5;
            INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) VALUES('file',3,'keep',0);
            INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',0),(2,'photos',0),(3,'photos',0);
            INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,1,0,'inferred'),(2,1,0,'inferred'),(2,2,1,'inferred');
            INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc) VALUES(4,'downloads/a','00',10,'finalized',0);
            INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','source_observation',1),('hide','membership',1),('block','real_set',1);
            INSERT INTO policy_rule_exceptions(rule_id,target_kind,target_id,created_at_utc) VALUES(1,'logical_file',1,0);
            INSERT INTO crawl_ranges(epoch_id,range_start,range_end,state,updated_at_utc) VALUES(1,1,5,'processed',0);").unwrap();
        cat.lock().unwrap().conn.execute_batch(r#"INSERT INTO articles(article_id,message_id,raw_subject) VALUES(9,'<supplement@test>','part two');
            INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end) VALUES(1,9,2,0,3);
            INSERT INTO durable_jobs(kind,state,payload_json,created_at_utc,updated_at_utc) VALUES
            ('file_download','queued','{"file_id":"1"}',0,0),('file_retrieve','paused','{"file_id":2}',0,0),
            ('file_download','running','{"file_id":3}',0,0),('header_crawl','queued','{"group_id":"1"}',0,0),
            ('header_crawl','queued','{"epoch_id":"2"}',0,0)"#).unwrap();
        let id = GroupId(1);
        let plan = cat.plan_group_removal(id).unwrap();
        assert_eq!(
            (
                plan.exclusive_files,
                plan.shared_files_preserved,
                plan.exclusive_articles,
                plan.emptied_sets
            ),
            (3, 1, 4, 1)
        );
        assert_eq!(
            (
                plan.protected_files,
                plan.bookmarked_files,
                plan.local_copies_count,
                plan.local_copies_bytes
            ),
            (2, 1, 1, 10)
        );
        let (_, epochs, files) = cat.group_removal_scope(id).unwrap();
        assert_eq!(epochs, [EpochId(1)]);
        assert_eq!(files, [FileId(1), FileId(2), FileId(3), FileId(4)]);
        let meta = cat.current_publication_meta().unwrap();
        assert!(cat.execute_group_removal(id, true, false).is_err());
        assert_eq!(cat.current_publication_meta().unwrap(), meta);
        // A failed filesystem operation rolls back metadata and durable cancellations together.
        assert!(
            cat.execute_group_removal_checked(id, true, true, |_| Err(ContractError::Persistence(
                "unlink failed".into()
            )))
            .is_err()
        );
        assert_eq!(
            count(
                cat,
                "SELECT count(*) FROM durable_jobs WHERE state='cancelled'"
            ),
            0
        );
        assert_eq!(count(cat, "SELECT count(*) FROM local_copies"), 1);
        let result = cat.execute_group_removal(id, force, force).unwrap();
        assert_eq!(
            count(
                cat,
                "SELECT count(*) FROM durable_jobs WHERE job_id IN (1,4) AND state='cancelled'"
            ),
            2
        );
        assert_eq!(
            count(
                cat,
                "SELECT count(*) FROM durable_jobs WHERE job_id=2 AND state='paused'"
            ),
            1
        );
        assert_eq!(
            count(
                cat,
                "SELECT count(*) FROM durable_jobs WHERE job_id=3 AND state='running'"
            ),
            i64::from(!force)
        );
        assert_eq!(
            count(
                cat,
                "SELECT count(*) FROM durable_jobs WHERE job_id=5 AND state='queued'"
            ),
            1
        );
        for job in [1, 4] {
            assert!(matches!(
                crate::jobs::JobStore(cat).retry(bindiggity_contracts::JobId(job)),
                Err(ContractError::InvalidQuery(_))
            ));
        }
        assert_eq!(
            count(cat, "SELECT count(*) FROM articles WHERE article_id=9"),
            0
        );
        let expected = if force {
            vec![FileId(1), FileId(3), FileId(4)]
        } else {
            vec![FileId(1)]
        };
        assert_eq!(result.deleted_file_ids, expected);
        assert_eq!(result.deleted_articles, expected.len() + 1);
        assert_eq!(result.deleted_sets, 1);
        assert_eq!(result.deleted_local_paths.len(), usize::from(force));
        assert_eq!(result.meta.policy_generation, meta.policy_generation + 1);
        assert_eq!(
            count(cat, "SELECT count(*) FROM files WHERE file_id IN (2,5)"),
            2
        );
        assert_eq!(
            count(cat, "SELECT count(*) FROM sets WHERE set_id IN (2,3)"),
            2
        );
        assert_eq!(
            count(cat, "SELECT count(*) FROM pragma_foreign_key_check"),
            0
        );
        assert_eq!(count(cat, "SELECT count(*) FROM crawl_ranges"), 0);
        fx.cleanup();
    }
}

#[test]
fn singleton_gate_and_branch_are_evaluated_on_one_eligible_file() {
    use crate::query::{QueryInputs, compile_browse};
    use bindiggity_contracts::{
        AttributeKey, FieldPredicate, MemberExpr, MembershipId, SetGateExpr,
    };
    let fx = Fixture::new("singleton_gate");
    let cat = &fx.catalog;
    let mut corpus = generate_synthetic_corpus(4, 3);
    for (i, r) in corpus.iter_mut().enumerate() {
        r.known_bytes = Some((i + 1) as i64);
    }
    cat.ingest_batch(&corpus).unwrap();
    cat.upsert_set_with_members(
        SetId(1),
        "album",
        ContentType::Photos,
        &[(MembershipId(1), FileId(1), 0)],
    )
    .unwrap();
    cat.lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','real_set',1)",
            [],
        )
        .unwrap();
    let threshold = |n| {
        MemberExpr::Leaf(FieldPredicate::GteI64 {
            field: AttributeKey::SizeBytes,
            value: n,
        })
    };
    let branch = threshold(2);
    let mut query = ast(Projection::Sets, 10);
    query.include_singletons_in_sets = true;
    query.set_gate = Some(SetGateExpr::AllMembersNonEmpty(threshold(3)));
    let inputs = QueryInputs {
        branch: Some(&branch),
        unbounded: true,
        ..Default::default()
    };
    let request = compile_browse(&query, &inputs).unwrap();
    let result = cat.execute_browse_sets(&request, 0, None).unwrap();
    assert_eq!(result.total_distinct, 1);
    assert!(matches!(&result.items[0],BrowseSetItem::Singleton(f) if f.file_id==FileId(3)));
    query.set_gate = None;
    let result = cat
        .execute_browse_sets(
            &compile_browse(&query, &QueryInputs::default()).unwrap(),
            0,
            None,
        )
        .unwrap();
    assert_eq!(result.total_distinct, 3);
    query.scope = QueryScope::Set(SetId(1));
    assert_eq!(
        cat.execute_browse_sets(&compile_browse(&query, &inputs).unwrap(), 0, None)
            .unwrap()
            .total_distinct,
        0
    );
    fx.cleanup();
}

#[test]
fn a_query_inside_one_set_reads_only_its_members() {
    use crate::query::{QueryInputs, compile_browse};
    use bindiggity_contracts::MembershipId;
    let fx = Fixture::new("set_scope_plan");
    let cat = &fx.catalog;
    cat.ingest_batch(&generate_synthetic_corpus(4, 3)).unwrap();
    let members = [
        (MembershipId(1), FileId(2), 0),
        (MembershipId(2), FileId(3), 1),
    ];
    cat.upsert_set_with_members(SetId(1), "album", ContentType::Photos, &members)
        .unwrap();
    for projection in [Projection::Files, Projection::Sets] {
        let mut query = ast(projection, 4);
        query.scope = QueryScope::Set(SetId(1));
        let request = compile_browse(&query, &QueryInputs::default()).unwrap();
        let handle = cat.lock().unwrap();
        let plan = crate::query::execute(
            &handle.conn,
            &CompiledQueryRequest {
                sql: format!("EXPLAIN QUERY PLAN {}", request.sql),
                ..request.clone()
            },
            |r| r.get::<_, String>(3),
        )
        .unwrap();
        let files: Vec<_> = plan.iter().filter(|d| d.contains(" raw")).collect();
        assert!(!files.is_empty(), "{plan:?}");
        assert!(
            files.iter().all(|d| d.contains("rowid=?")),
            "a set's files are found by ID: {files:?}"
        );
        drop(handle);
        let total = match projection {
            Projection::Files => {
                cat.execute_file_query_page(&request, 0)
                    .unwrap()
                    .total_distinct
            }
            Projection::Sets => {
                cat.execute_browse_sets(&request, 0, None)
                    .unwrap()
                    .total_distinct
            }
        };
        assert_eq!(
            total,
            if projection == Projection::Files {
                2
            } else {
                1
            }
        );
    }
    fx.cleanup();
}

#[test]
fn schema_five_upgrades_existing_searches_in_place() {
    let base = unique_temp_dir("schema_five_upgrade");
    let path = base.join("catalog");
    let handle = open_contained_catalog(&path).unwrap();
    for (i, sql) in [
        include_str!("../../../../migrations/0001_init.sql"),
        include_str!("../../../../migrations/0002_durable_jobs.sql"),
        include_str!("../../../../migrations/0003_grouping_and_browsing.sql"),
        include_str!("../../../../migrations/0004_complete_product.sql"),
    ]
    .iter()
    .enumerate()
    {
        handle.conn.execute_batch(sql).unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO schema_migrations VALUES(?,'old',0)",
                [(i + 1) as i64],
            )
            .unwrap();
    }
    let query = serde_json::to_string(&ast(Projection::Files, 3)).unwrap();
    handle
        .conn
        .execute(
            "INSERT INTO saved_searches VALUES(9,'original',?,'list',0,0)",
            [&query],
        )
        .unwrap();
    handle
        .conn
        .execute_batch("INSERT INTO backup_receipts VALUES(1,'tier_a','old.json','00',1,4,0);")
        .unwrap();
    drop(handle);
    let catalog = SqliteCatalog::open(&path).unwrap();
    let origin = crate::storage::lifecycle::list_backup_receipts(&catalog).unwrap()[0].origin;
    assert_eq!(
        origin,
        crate::storage::lifecycle::BackupOrigin::Manual,
        "a backup from before 0015 is never removed automatically"
    );
    let searches = catalog.list_saved_searches().unwrap();
    assert_eq!(searches[0].search_id, 9);
    assert_eq!(searches[0].thread_config_json, None);
    catalog
        .upsert_saved_search_with_thread_config(
            Some(9),
            "original",
            &query,
            "list",
            Some("{}"),
            None,
        )
        .unwrap();
    assert_eq!(
        catalog.list_saved_searches().unwrap()[0]
            .thread_config_json
            .as_deref(),
        Some("{}")
    );
    assert_eq!(
        count(&catalog, "SELECT max(version) FROM schema_migrations"),
        25
    );
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn an_upgrade_that_cannot_finish_changes_nothing() {
    let base = unique_temp_dir("upgrade_interrupted");
    let path = base.join("catalog");
    let mut handle = super::test_support::open_v4_catalog(&path);
    handle
        .conn
        .execute_batch(
            "INSERT INTO newsgroups(group_id,group_name,followed) VALUES(1,'alt.binaries.test',1);
             INSERT INTO articles(article_id,message_id,raw_subject)
             WITH n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5000)
             SELECT i, '<'||i||'@t>', 'subject '||i FROM n;",
        )
        .unwrap();
    let state = |db: &rusqlite::Connection| -> (i64, i64, String) {
        db.query_row(
            "SELECT (SELECT max(version) FROM schema_migrations),
                    (SELECT count(*) FROM sqlite_schema),
                    (SELECT group_concat(article_id||message_id||raw_subject) FROM articles)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    let old = state(&handle.conn);
    assert_eq!(old.0, 4);

    let err = SqliteCatalog::upgrade(&mut handle.conn, || Ok(1 << 20)).unwrap_err();
    assert!(err.to_string().contains("free disk space"), "{err}");
    assert_eq!(state(&handle.conn), old);

    // A limit on the database's size fails the same way as a full disk, each time later.
    let pages: i64 = handle
        .conn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap();
    let mut failures = 0;
    for limit in (pages..).step_by(7) {
        handle
            .conn
            .query_row(&format!("PRAGMA max_page_count={limit}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        let Err(err) = SqliteCatalog::upgrade(&mut handle.conn, || Ok(u64::MAX)) else {
            break;
        };
        assert!(err.to_string().contains("full"), "{limit}: {err}");
        assert_eq!(state(&handle.conn), old);
        failures += 1;
    }
    assert!(failures > 5, "{failures}");
    drop(handle);

    let catalog = SqliteCatalog::open(&path).unwrap();
    assert!(count(&catalog, "PRAGMA foreign_keys") == 1);
    let new = state(&catalog.lock().unwrap().conn);
    assert_eq!((new.0, &new.2), (25, &old.2));
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn removal_protects_predicates_locked_members_manifests_and_pending_writes() {
    use bindiggity_contracts::GroupId;
    let fx = Fixture::new("protected_removal");
    let cat = &fx.catalog;
    cat.ingest_batch(&generate_synthetic_corpus(2, 5)).unwrap();
    let (rule, _) = crate::policies::PolicyEngine(cat)
        .create_rule(
            "protect",
            "predicate",
            None,
            Some(r#"{"node":"leaf","value":{"op":"eq","field":"content_type","value":"photos"}}"#),
        )
        .unwrap();
    for id in 2..=5 {
        crate::policies::PolicyEngine(cat)
            .add_exception(rule, "logical_file", id)
            .unwrap();
    }
    cat.create_selection_manifest("download", &[FileId(2)])
        .unwrap();
    cat.record_publishing_intent("pending", FileId(3), "pending.jpg", b"x", "vol", "ino")
        .unwrap();
    cat.lock().unwrap().conn.execute_batch("INSERT INTO sets(set_id,content_type,sequence_locked,created_revision) VALUES(1,'photos',1,0);
        INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,4,0,'inferred');").unwrap();
    assert_eq!(
        cat.plan_group_removal(GroupId(1)).unwrap().protected_files,
        4
    );
    assert_eq!(
        cat.execute_group_removal(GroupId(1), false, false)
            .unwrap()
            .deleted_file_ids,
        [FileId(5)]
    );
    fx.cleanup();
}

fn pragma_i64(catalog: &SqliteCatalog, name: &str) -> i64 {
    count(catalog, &format!("PRAGMA {name}"))
}

#[test]
fn provider_updates_and_deletes_preserve_numbering_history() {
    let fx = Fixture::new("provider_crud");
    let cat = &fx.catalog;
    let mut input = ProviderEndpointInput {
        name: " secondary ".into(),
        host: "news.example".into(),
        port: 119,
        tls_mode: "starttls".into(),
        role: "fill".into(),
        max_connections: 2,
    };
    let row = cat.upsert_provider_endpoint(None, &input).unwrap();
    assert_eq!(row.name, "secondary");
    let id = row.endpoint_id;
    input.max_connections = 0;
    assert_eq!(
        cat.upsert_provider_endpoint(Some(id), &input)
            .unwrap()
            .max_connections,
        0
    );
    assert_eq!(
        count(
            cat,
            "SELECT config_generation FROM provider_endpoints WHERE name='secondary'"
        ),
        2
    );
    assert_eq!(
        cat.delete_provider_endpoint(id).unwrap(),
        ProviderDeleteOutcome::Deleted
    );
    assert_eq!(
        cat.delete_provider_endpoint(id).unwrap(),
        ProviderDeleteOutcome::NotFound
    );
    assert!(matches!(
        cat.upsert_provider_endpoint(Some(id), &input),
        Err(ContractError::InvalidQuery(_))
    ));
    assert!(matches!(
        cat.ensure_followed_newsgroup(id, "alt.valid", true),
        Err(ContractError::InvalidQuery(_))
    ));
    let id = cat.list_provider_endpoints().unwrap()[0].endpoint_id;
    let (group, first) = cat
        .ensure_followed_newsgroup(id, " alt.new+1 ", true)
        .unwrap();
    assert_eq!(
        cat.ensure_followed_newsgroup(id, "alt.new+1", false)
            .unwrap(),
        (group, first)
    );
    assert!(
        !cat.list_newsgroups()
            .unwrap()
            .iter()
            .find(|g| g.group_id == group)
            .unwrap()
            .followed
    );
    cat.lock()
        .unwrap()
        .conn
        .execute(
            "UPDATE numbering_epochs SET status='obsolete' WHERE epoch_id=?1",
            [first.get()],
        )
        .unwrap();
    let (_, second) = cat
        .ensure_followed_newsgroup(id, "alt.new+1", true)
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(
        cat.delete_provider_endpoint(id).unwrap(),
        ProviderDeleteOutcome::DisabledInUse
    );
    let disabled = &cat.list_provider_endpoints().unwrap()[0];
    assert_eq!(disabled.role, "disabled");
    assert_eq!(disabled.max_connections, 0);
    for invalid in ["", ".alt", "alt.", "a/b", "a b", "非", &"a".repeat(256)] {
        assert!(matches!(
            cat.ensure_followed_newsgroup(id, invalid, true),
            Err(ContractError::InvalidQuery(_))
        ));
    }
    for host in ["", "a/b", "127.0.0.1:119", "a b", "a\0b", &"a".repeat(254)] {
        input.host = host.into();
        assert!(matches!(
            cat.upsert_provider_endpoint(None, &input),
            Err(ContractError::InvalidQuery(_))
        ));
    }
    fx.cleanup();
}

#[test]
fn sqlite_catalog_enforces_runtime_version_and_mandatory_pragmas() {
    let fx = Fixture::new("pragmas");
    {
        let handle = fx.catalog.lock().unwrap();
        assert!(handle.runtime.version_number >= MIN_SQLITE_VERSION_NUMBER);
        assert!(handle.runtime.has_fts5);
        assert!(handle.runtime.has_dbstat);
        let journal: String = handle
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert!(
            journal.eq_ignore_ascii_case("wal"),
            "journal_mode={journal}"
        );
    }
    assert!(rusqlite::version_number() >= MIN_SQLITE_VERSION_NUMBER);
    assert_eq!(
        pragma_i64(&fx.catalog, "synchronous"),
        2,
        "synchronous=FULL"
    );
    assert_eq!(pragma_i64(&fx.catalog, "foreign_keys"), 1);
    assert_eq!(pragma_i64(&fx.catalog, "trusted_schema"), 0);

    // Ordered migrations are applied exactly once and the initial publication is revision 1.
    assert_eq!(
        count(&fx.catalog, "SELECT count(*) FROM schema_migrations"),
        23
    );
    for table in [
        "newsgroup_directory",
        "saved_searches",
        "bookmarks",
        "virtual_scopes",
        "settings",
        "automation_switches",
        "policy_rule_exceptions",
        "decision_evidence",
        "backup_receipts",
        "archive_entries",
    ] {
        assert_eq!(
            count(
                &fx.catalog,
                &format!(
                    "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = '{table}'"
                ),
            ),
            1,
            "schema 5 table {table} missing"
        );
    }
    // Destructive and connectivity-affecting automation is seeded off.
    for switch in [
        "offline_mode",
        "pause_all",
        "auto_delete_on_block",
        "auto_extract",
    ] {
        assert_eq!(
            count(
                &fx.catalog,
                &format!("SELECT enabled FROM automation_switches WHERE switch_key = '{switch}'"),
            ),
            0,
            "automation switch {switch} must default to disabled"
        );
    }
    assert_eq!(
        count(&fx.catalog, "SELECT count(*) FROM automation_switches"),
        12
    );
    let meta = fx.catalog.current_publication_meta().unwrap();
    assert_eq!(meta.semantic_version, CURRENT_SEMANTIC_VERSION);
    assert_eq!(meta.catalog_revision, 1);
    assert_eq!(meta.policy_generation, 1);

    // Foreign keys are live: a location for an unknown epoch is rejected.
    let mut orphan = generate_synthetic_corpus(3, 1).remove(0);
    orphan.epoch_id = EpochId(99);
    assert!(matches!(
        fx.catalog.ingest_batch(&[orphan]),
        Err(ContractError::Persistence(_))
    ));
    assert_eq!(fx.revision(), 1);
    fx.cleanup();
}

#[test]
fn sqlite_catalog_reopen_preserves_schema_and_revision() {
    let fx = Fixture::new("reopen");
    let corpus = generate_synthetic_corpus(5, 10);
    fx.catalog.ingest_batch(&corpus).unwrap();
    assert_eq!(fx.revision(), 2);
    let Fixture { base, catalog } = fx;
    drop(catalog);

    let reopened = SqliteCatalog::open(&base.join("catalog")).unwrap();
    assert_eq!(
        count(&reopened, "SELECT count(*) FROM schema_migrations"),
        23
    );
    assert_eq!(
        reopened
            .current_publication_meta()
            .unwrap()
            .catalog_revision,
        2
    );
    let again = reopened.ingest_batch(&corpus).unwrap();
    assert_eq!(
        again,
        IngestCounts {
            inserted: 0,
            ignored: 10
        }
    );
    drop(reopened);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn synthetic_corpus_is_deterministic_and_seed_sensitive() {
    let a = generate_synthetic_corpus(42, 64);
    assert_eq!(a, generate_synthetic_corpus(42, 64));
    assert_ne!(a, generate_synthetic_corpus(43, 64));
    // A longer corpus with the same seed extends, never perturbs, the shorter one.
    let longer = generate_synthetic_corpus(42, 128);
    assert_eq!(&a[..], &longer[..64]);
    for (i, r) in a.iter().enumerate() {
        let n = i as i64 + 1;
        assert_eq!(r.article_number, n);
        assert_eq!(r.file_id, FileId(n));
        assert_eq!(r.epoch_id, EpochId(1));
        assert!(r.range_end >= r.range_start);
        assert_eq!(r.known_bytes, Some(r.range_end + 1));
    }
}

#[test]
fn ingest_batch_reingest_is_strict_noop_srl_003() {
    let fx = Fixture::new("srl003");
    let corpus = generate_synthetic_corpus(0xC0FFEE, 600);
    let first = fx.catalog.ingest_batch(&corpus[..500]).unwrap();
    assert_eq!(
        first,
        IngestCounts {
            inserted: 500,
            ignored: 0
        }
    );
    let second = fx.catalog.ingest_batch(&corpus[500..]).unwrap();
    assert_eq!(
        second,
        IngestCounts {
            inserted: 100,
            ignored: 0
        }
    );
    assert_eq!(fx.revision(), 3);
    let rows = fx.row_counts();
    assert_eq!(rows, [600, 600, 600, 600]);

    // Re-ingesting identical records: inserted == 0, ignored == N, revision and rows unchanged.
    for chunk in corpus.chunks(500) {
        let again = fx.catalog.ingest_batch(chunk).unwrap();
        assert_eq!(
            again,
            IngestCounts {
                inserted: 0,
                ignored: chunk.len()
            }
        );
    }
    assert_eq!(fx.revision(), 3);
    assert_eq!(fx.row_counts(), rows);

    // An empty batch is also a no-op.
    assert_eq!(
        fx.catalog.ingest_batch(&[]).unwrap(),
        IngestCounts::default()
    );
    assert_eq!(fx.revision(), 3);

    // Duplicates inside one batch: first observation inserts, the duplicate is ignored.
    let fresh = generate_synthetic_corpus(0xC0FFEE, 601).remove(600);
    let dup = fx
        .catalog
        .ingest_batch(&[fresh.clone(), fresh.clone()])
        .unwrap();
    assert_eq!(
        dup,
        IngestCounts {
            inserted: 1,
            ignored: 1
        }
    );
    assert_eq!(fx.revision(), 4);

    // A second part of an existing logical file adds only a segment and its source article.
    let mut part2 = fresh.clone();
    part2.message_id = Some("<part2.c0ffee@corpus.invalid>".into());
    part2.article_number = 602;
    part2.part_number = 2;
    part2.range_start = fresh.range_end + 1;
    part2.range_end = fresh.range_end + 1024;
    let before = fx.row_counts();
    assert_eq!(
        fx.catalog
            .ingest_batch(std::slice::from_ref(&part2))
            .unwrap(),
        IngestCounts {
            inserted: 1,
            ignored: 0
        }
    );
    assert_eq!(
        fx.row_counts(),
        [before[0] + 1, before[1] + 1, before[2], before[3] + 1]
    );
    assert_eq!(fx.revision(), 5);
    assert_eq!(
        fx.catalog
            .ingest_batch(std::slice::from_ref(&part2))
            .unwrap(),
        IngestCounts {
            inserted: 0,
            ignored: 1
        }
    );
    assert_eq!(fx.revision(), 5);
    fx.cleanup();
}

#[test]
fn ingest_batch_conflicts_fail_closed_and_roll_back() {
    let fx = Fixture::new("ingest_conflict");
    let corpus = generate_synthetic_corpus(9, 20);
    fx.catalog.ingest_batch(&corpus[..10]).unwrap();
    let rows = fx.row_counts();
    let revision = fx.revision();

    // Same (epoch, article number) observed with a different Message-ID.
    let mut renumbered = corpus[0].clone();
    renumbered.message_id = Some("<other@corpus.invalid>".into());
    // A valid new record precedes the conflict in the same batch and must roll back with it.
    let err = fx
        .catalog
        .ingest_batch(&[corpus[10].clone(), renumbered])
        .unwrap_err();
    assert!(matches!(err, ContractError::Persistence(_)), "{err:?}");
    assert_eq!(fx.row_counts(), rows);
    assert_eq!(fx.revision(), revision);

    // Same file part claimed by a different source article.
    let mut segment = corpus[11].clone();
    segment.file_id = corpus[0].file_id;
    let err = fx.catalog.ingest_batch(&[segment]).unwrap_err();
    assert!(matches!(err, ContractError::Persistence(_)), "{err:?}");
    assert_eq!(fx.row_counts(), rows);
    assert_eq!(fx.revision(), revision);

    // Oversized batches are rejected before any write.
    let big = generate_synthetic_corpus(10, MAX_INGEST_BATCH + 1);
    assert!(fx.catalog.ingest_batch(&big).is_err());
    assert_eq!(fx.row_counts(), rows);
    assert_eq!(fx.revision(), revision);
    fx.cleanup();
}

#[test]
fn synthetic_corpus_10k_checkpoint_passive_and_dbstat_telemetry() {
    const ARTICLES: usize = 10_000;
    const BATCH: usize = 500;
    let fx = Fixture::new("corpus10k");
    let corpus = generate_synthetic_corpus(0x5EED, ARTICLES);

    let started = Instant::now();
    for chunk in corpus.chunks(BATCH) {
        let counts = fx.catalog.ingest_batch(chunk).unwrap();
        assert_eq!(
            counts,
            IngestCounts {
                inserted: chunk.len(),
                ignored: 0
            }
        );
    }
    let ingest_elapsed = started.elapsed();
    assert_eq!(fx.revision(), 1 + (ARTICLES / BATCH) as i64);
    assert_eq!(fx.row_counts(), [ARTICLES as i64; 4]);

    // With no concurrent readers one passive attempt checkpoints every WAL frame.
    let checkpoint = fx.catalog.checkpoint_passive().unwrap();
    assert!(!checkpoint.busy, "{checkpoint:?}");
    assert!(checkpoint.wal_frames > 0, "{checkpoint:?}");
    assert_eq!(checkpoint.checkpointed_frames, checkpoint.wal_frames);

    // FTS index is populated for every logical file.
    let probe = &corpus[41];
    let token = probe
        .filename
        .as_deref()
        .unwrap()
        .trim_start_matches("photo-")
        .trim_end_matches(".jpg")
        .to_owned();
    let hit: i64 = fx
        .catalog
        .lock()
        .unwrap()
        .conn
        .query_row(
            "SELECT rowid FROM files_fts WHERE files_fts MATCH ?1",
            [format!("\"{token}\"")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hit, probe.file_id.get());

    let stats: HashMap<String, u64> = fx.catalog.dbstat_bytes().unwrap().into_iter().collect();
    for table in [
        "articles",
        "article_locations",
        "files",
        "file_segments",
        "files_fts_data",
        "files_fts_idx",
        "idx_files_type_id",
    ] {
        assert!(
            stats.get(table).copied().unwrap_or(0) > 0,
            "dbstat missing allocation for {table}: {stats:?}"
        );
    }
    let total: u64 = stats.values().sum();
    let fts: u64 = stats
        .iter()
        .filter(|(name, _)| name.starts_with("files_fts"))
        .map(|(_, bytes)| bytes)
        .sum();
    println!(
        "Worker B corpus: {ARTICLES} articles ingested in {ingest_elapsed:?} \
         ({BATCH}/tx); checkpoint {checkpoint:?}; dbstat total={total} B, fts={fts} B, files={} B",
        stats["files"]
    );

    // Re-ingesting the full corpus at scale is a strict no-op.
    let revision = fx.revision();
    for chunk in corpus.chunks(BATCH) {
        assert_eq!(
            fx.catalog.ingest_batch(chunk).unwrap(),
            IngestCounts {
                inserted: 0,
                ignored: chunk.len()
            }
        );
    }
    assert_eq!(fx.revision(), revision);
    assert_eq!(fx.row_counts(), [ARTICLES as i64; 4]);
    let again = fx.catalog.checkpoint_passive().unwrap();
    assert!(!again.busy);
    assert_eq!(again.checkpointed_frames, again.wal_frames);
    fx.cleanup();
}

fn ast(projection: Projection, page_size: u32) -> QueryAst {
    QueryAst {
        semantic_version: CURRENT_SEMANTIC_VERSION,
        content_type: ContentType::Photos,
        projection,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: Vec::new(),
        sort_keys: Vec::new(),
        include_singletons_in_sets: false,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size,
    }
}

const FILE_SQL: &str = "SELECT file_id,content_type,display_filename,extension,normalized_sender,
        normalized_subject,post_date_utc,known_bytes,completeness,availability,
        0 AS is_personally_hidden,0 AS is_personally_blocked
    FROM files WHERE content_type=?1 ORDER BY file_id";

const SET_SQL: &str = "SELECT s.set_id,s.title,s.content_type,s.set_tag,
        count(m.file_id) AS total_authorized_count,count(m.file_id) AS eligible_count,
        count(m.file_id) AS matching_count
    FROM sets s LEFT JOIN set_members m ON m.set_id=s.set_id
    GROUP BY s.set_id ORDER BY s.set_id";

#[test]
fn catalog_read_repository_pages_files_sets_and_eligible_members() {
    let fx = Fixture::new("read_repo");
    let mut corpus = generate_synthetic_corpus(77, 6);
    corpus[5].content_type = ContentType::Videos;
    corpus[5].filename = Some("clip.MKV".into());
    fx.catalog.ingest_batch(&corpus).unwrap();
    fx.catalog
        .lock()
        .unwrap()
        .conn
        .execute_batch(
            "INSERT INTO sets(set_id,title,content_type,set_tag,created_revision)
             VALUES(1,'Holiday','photos','tag-a',2),(2,'Empty','photos',NULL,2);
             INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin) VALUES
                (10,1,3,2,'inferred'),(11,1,1,0,'inferred'),(12,1,2,1,'user_confirmed'),
                (13,1,6,3,'inferred');
             INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','logical_file',2);",
        )
        .unwrap();
    let meta = fx.catalog.current_publication_meta().unwrap();

    // Files projection: snapshot meta, distinct total and a bounded first page.
    let request = CompiledQueryRequest {
        ast: ast(Projection::Files, 2),
        sql: FILE_SQL.into(),
        params: vec![SqlParam::Text("photos".into())],
    };
    let page = fx.catalog.execute_file_query(&request).unwrap();
    assert_eq!(page.meta, meta);
    assert_eq!(page.total_distinct, 5);
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next_cursor.as_deref(), Some("2"));
    for row in &page.items {
        assert_eq!(row.content_type, ContentType::Photos);
        let source = &corpus[(row.file_id.get() - 1) as usize];
        assert_eq!(row.display_filename, source.filename);
        assert_eq!(row.extension.as_deref(), Some("jpg"));
        assert_eq!(
            row.normalized_subject.as_deref(),
            Some(source.subject.to_lowercase().as_str())
        );
        assert_eq!(row.known_bytes, source.known_bytes.map(|b| b as u64));
        assert_eq!(row.completeness, "unknown");
        assert!(!row.is_personally_hidden && !row.is_personally_blocked);
    }
    let full = fx
        .catalog
        .execute_file_query(&CompiledQueryRequest {
            ast: ast(Projection::Files, 100),
            ..request.clone()
        })
        .unwrap();
    assert_eq!(full.items.len(), 5);
    assert_eq!(full.next_cursor, None);
    let mut ids: Vec<i64> = full.items.iter().map(|r| r.file_id.get()).collect();
    ids.sort_unstable();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
    let videos = fx
        .catalog
        .execute_file_query(&CompiledQueryRequest {
            ast: ast(Projection::Files, 10),
            sql: FILE_SQL.into(),
            params: vec![SqlParam::Text("videos".into())],
        })
        .unwrap();
    assert_eq!(videos.total_distinct, 1);
    assert_eq!(videos.items[0].extension.as_deref(), Some("mkv"));

    // Invalid version, projection or page size are rejected before touching SQL.
    let mut wrong_version = request.clone();
    wrong_version.ast.semantic_version = CURRENT_SEMANTIC_VERSION + 1;
    let mut zero_page = request.clone();
    zero_page.ast.page_size = 0;
    for bad in [wrong_version, zero_page] {
        assert!(matches!(
            fx.catalog.execute_file_query(&bad),
            Err(ContractError::InvalidQuery(_))
        ));
    }
    assert!(matches!(
        fx.catalog.execute_set_query(&request),
        Err(ContractError::InvalidQuery(_))
    ));

    // Sets projection.
    let sets = fx
        .catalog
        .execute_set_query(&CompiledQueryRequest {
            ast: ast(Projection::Sets, 10),
            sql: SET_SQL.into(),
            params: Vec::new(),
        })
        .unwrap();
    assert_eq!(sets.meta, meta);
    assert_eq!(sets.total_distinct, 2);
    let holiday = sets
        .items
        .iter()
        .find(|s| s.set_id == SetId(1))
        .expect("set 1");
    assert_eq!(holiday.title.as_deref(), Some("Holiday"));
    assert_eq!(holiday.set_tag.as_deref(), Some("tag-a"));
    assert_eq!(holiday.content_type, ContentType::Photos);
    assert_eq!(holiday.total_authorized_count, 4);
    let empty = sets.items.iter().find(|s| s.set_id == SetId(2)).unwrap();
    assert_eq!(empty.total_authorized_count, 0);

    // Eligible members: ordinal order, hidden file and other content types excluded.
    let members = fx
        .catalog
        .list_eligible_members(SetId(1), ContentType::Photos)
        .unwrap();
    let got: Vec<(i64, i64, i64)> = members
        .iter()
        .map(|(m, f)| {
            assert_eq!(m.set_id, SetId(1));
            assert_eq!(m.file_id, f.file_id);
            (m.membership_id.get(), m.file_id.get(), m.ordinal)
        })
        .collect();
    assert_eq!(got, [(11, 1, 0), (10, 3, 2)]);
    // Rules that go by the sender or name count too, and so do exceptions to any rule.
    let shown = || -> Vec<i64> {
        let rows = fx
            .catalog
            .list_eligible_members(SetId(1), ContentType::Photos);
        rows.unwrap().iter().map(|(_, f)| f.file_id.get()).collect()
    };
    let rules = crate::policies::PolicyEngine(&fx.catalog);
    let name = corpus[2].filename.as_deref().unwrap();
    let body =
        serde_json::json!({"node":"leaf","value":{"op":"eq","field":"filename","value":name}});
    let (rule, _) = rules
        .create_rule("block", "predicate", None, Some(&body.to_string()))
        .unwrap();
    assert_eq!(shown(), [1]);
    let first = fx
        .catalog
        .eligible_members(SetId(1), ContentType::Photos, 1, Some(5));
    assert!(first.unwrap().is_empty());
    rules.add_exception(rule, "logical_file", 3).unwrap();
    assert_eq!(shown(), [1, 3]);
    rules.add_exception(1, "logical_file", 2).unwrap();
    assert_eq!(shown(), [1, 2, 3]);
    let video_members = fx
        .catalog
        .list_eligible_members(SetId(1), ContentType::Videos)
        .unwrap();
    assert_eq!(video_members.len(), 1);
    assert_eq!(video_members[0].1.file_id, FileId(6));

    assert!(
        fx.catalog
            .evaluate_tri_predicate_sql_check(bindiggity_contracts::TriBool::True)
    );
    assert!(
        !fx.catalog
            .evaluate_tri_predicate_sql_check(bindiggity_contracts::TriBool::Unknown)
    );

    // Distinct deduplication MUST preserve caller `ORDER BY` (even when inner query starts with CTE + emits duplicate rows).
    let dup_ordered = fx
        .catalog
        .execute_file_query(&CompiledQueryRequest {
            ast: ast(Projection::Files, 3),
            sql: "WITH expanded AS (
                    SELECT f.file_id,f.content_type,f.display_filename,f.extension,f.normalized_sender,
                           f.normalized_subject,f.post_date_utc,f.known_bytes,f.completeness,f.availability,
                           0 AS is_personally_hidden,0 AS is_personally_blocked
                    FROM files f JOIN file_segments s USING(file_id)
                    WHERE f.content_type='photos'
                    ORDER BY f.file_id DESC
                  )
                  SELECT * FROM expanded ORDER BY file_id DESC"
                .into(),
            params: Vec::new(),
        })
        .unwrap();
    let desc_ids: Vec<i64> = dup_ordered.items.iter().map(|r| r.file_id.get()).collect();
    assert_eq!(desc_ids, [5, 4, 3]);
    assert_eq!(dup_ordered.total_distinct, 5);
    fx.cleanup();
}

#[path = "stage2_tests.rs"]
mod stage2;

#[test]
fn ingest_crawl_batch_replay_ignores_advisory_byte_drift_and_rejects_message_id_change() {
    let fx = Fixture::new("crawl_replay");
    let mut candidate = CrawlCandidate {
        message_id: Some("<first@example.test>".into()),
        raw_subject: "photo.jpg (1/2)".into(),
        base_subject: "photo.jpg".into(),
        sender: None,
        post_date_utc: None,
        declared_bytes: Some(100),
        article_number: 1,
        observed_at_utc: 1700000000,
        filename: Some("photo.jpg".into()),
        content_type: ContentType::Photos,
        part_number: 1,
        total_parts: 2,
        range_start: 0,
        range_end: 100,
    };
    let ingest = |candidate: &CrawlCandidate| {
        fx.catalog.ingest_crawl_batch(
            EpochId(1),
            1,
            1,
            "processed",
            std::slice::from_ref(candidate),
        )
    };
    assert_eq!(ingest(&candidate).unwrap().inserted, 1);
    candidate.declared_bytes = Some(108);
    candidate.range_end = 108;
    assert_eq!(
        ingest(&candidate).unwrap(),
        IngestCounts {
            inserted: 0,
            ignored: 1
        }
    );
    assert_eq!(
        count(&fx.catalog, "SELECT range_end FROM file_segments"),
        100
    );
    candidate.message_id = Some("<other@example.test>".into());
    assert!(
        matches!(ingest(&candidate), Err(ContractError::Persistence(msg))
        if msg == "article number belongs to another message in this epoch")
    );
    fx.cleanup();
}

#[test]
fn crawl_multipart_lookup_uses_partial_indexes_without_epoch_scan() {
    use super::crawl_ingest::{MATCH_MULTIPART_FILENAME, MATCH_MULTIPART_SUBJECT};
    let fx = Fixture::new("crawl_match_plan");
    let handle = fx.catalog.lock().unwrap();
    for (query, key, sender, index) in [
        (
            MATCH_MULTIPART_FILENAME,
            "photo.jpg",
            Some("poster"),
            "idx_files_match_filename",
        ),
        (
            MATCH_MULTIPART_FILENAME,
            "photo.jpg",
            None,
            "idx_files_match_filename",
        ),
        (
            MATCH_MULTIPART_SUBJECT,
            "photo",
            Some("poster"),
            "idx_files_match_subject",
        ),
    ] {
        let mut stmt = handle
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap();
        let details = stmt
            .query_map(rusqlite::params![1, key, sender, 2], |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(details.iter().any(|d| d.contains(index)), "{details:?}");
        let segments = details.iter().position(|d| d.starts_with("SEARCH s "));
        let locations = details.iter().position(|d| d.starts_with("SEARCH l "));
        assert!(
            matches!((segments, locations), (Some(s), Some(l)) if s < l),
            "{details:?}"
        );
        for forbidden in ["(epoch_id=?)", "SCAN", "USE TEMP B-TREE"] {
            assert!(
                details.iter().all(|d| !d.contains(forbidden)),
                "{details:?}"
            );
        }
    }
    drop(handle);
    fx.cleanup();
}

#[test]
fn runtime_page_size_cache_and_disk_admission() {
    for size in [4096, 8192] {
        let dir = unique_temp_dir("runtime_config");
        let config = CatalogRuntimeConfig {
            page_size: size,
            reader_cache_kib: 2048,
            writer_cache_kib: 4096,
            min_free_bytes: u64::MAX,
            ..Default::default()
        };
        let cat = SqliteCatalog::open_with_config(&dir, config).unwrap();
        assert_eq!(pragma_i64(&cat, "page_size"), i64::from(size));
        assert_eq!(pragma_i64(&cat, "cache_size"), -4096);
        assert_eq!(pragma_i64(&cat, "temp_store"), 1);
        let reader = cat.checkout_reader().unwrap();
        for (name, value) in [
            ("page_size", i64::from(size)),
            ("cache_size", -2048),
            ("query_only", 1),
            ("foreign_keys", 1),
            ("trusted_schema", 0),
            ("read_uncommitted", 0),
            ("temp_store", 1),
        ] {
            assert_eq!(
                reader
                    .pragma_query_value(None, name, |r| r.get::<_, i64>(0))
                    .unwrap(),
                value
            );
        }
        drop(reader);
        assert!(matches!(
            cat.check_ingest_disk_reserve(u64::MAX, 4096),
            Err(ContractError::Persistence(_))
        ));
        assert!(matches!(
            cat.ingest_batch(&[]),
            Err(ContractError::Persistence(_))
        ));
        let copied = cat.checkpoint_passive().unwrap();
        assert!(!copied.busy && copied.checkpointed_frames == copied.wal_frames);
        drop(cat);
        let reopened = SqliteCatalog::open_with_config(
            &dir,
            CatalogRuntimeConfig {
                page_size: if size == 8192 { 4096 } else { 8192 },
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(pragma_i64(&reopened, "page_size"), i64::from(size));
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }
    let dir = unique_temp_dir("bad_page_size");
    assert!(
        SqliteCatalog::open_with_config(
            &dir,
            CatalogRuntimeConfig {
                page_size: 16384,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(!dir.join("catalog.db").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn browse_threads_and_facets_see_committed_data_while_writer_is_active() {
    use super::facets::{FacetDimension, FacetQueryRequest};
    use super::threaded::{ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadSortBy};
    use crate::query::{QueryInputs, compile_browse};
    use bindiggity_contracts::{AttributeKey, SortDirection};
    use std::{sync::mpsc, time::Duration};

    let fx = Fixture::new("concurrent_browse");
    let cat = &fx.catalog;
    cat.ingest_batch(&generate_synthetic_corpus(42, 2)).unwrap();
    let expected_meta = cat.current_publication_meta().unwrap();
    let ast = ast(Projection::Files, 1);
    let browse = compile_browse(
        &ast,
        &QueryInputs {
            unbounded: true,
            ..Default::default()
        },
    )
    .unwrap();
    let threads = ThreadNodesRequest {
        scope: ast.scope.clone(),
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
    let facets = FacetQueryRequest {
        without_sizes: false,
        scope: ast.scope,
        content_type: Some(ast.content_type),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        dimensions: vec![FacetDimension::Extension],
        limit: None,
        offset: 0,
        sort_by: None,
        ascending: false,
        containing: None,
        within: vec![],
    };
    std::thread::scope(|scope| {
        let mut writer = cat.lock().unwrap();
        let tx = writer
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        tx.execute("UPDATE newsgroups SET followed=0", []).unwrap();
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision=catalog_revision+1",
            [],
        )
        .unwrap();

        let (done, finished) = mpsc::channel();
        let query = scope.spawn(move || {
            let files = cat
                .execute_file_query_page_with_hierarchy(
                    &browse,
                    0,
                    None,
                    &[AttributeKey::Extension],
                    4,
                )
                .unwrap();
            assert_eq!(files.page.meta, expected_meta);
            assert_eq!(files.page.total_distinct, 2);
            assert_eq!(files.page.items.len(), 1);
            assert_eq!(files.hierarchy[0].1[0].count, 2);
            done.send(()).unwrap();
            let counts = cat.compute_facets(&facets, &[]).unwrap();
            assert_eq!(counts.meta, expected_meta);
            assert_eq!(counts.total_matching, 2);
            assert_eq!(counts.facets[0].buckets[0].file_count, 2);
            done.send(()).unwrap();
            let tree = cat.query_thread_nodes(&threads, &[]).unwrap();
            assert_eq!(tree.meta, expected_meta);
            assert_eq!(tree.branches[0].file_count, 2);
            done.send(()).unwrap();
        });
        let result = ["browse", "facets", "threads"]
            .into_iter()
            .try_for_each(|api| {
                finished
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(|err| (api, err))
            });
        // Release both locks before the scope joins a regressed, blocked reader.
        tx.rollback().unwrap();
        drop(writer);
        query.join().unwrap();
        result.expect("reads must finish while the writer is active");
    });
    fx.cleanup();
}

#[test]
fn independent_readers_bound_checkout_and_interrupt_one_query() {
    use std::sync::{Arc, Barrier, mpsc};
    use std::time::Duration;
    let base = unique_temp_dir("reader_pool");
    let config = super::CatalogRuntimeConfig {
        read_pool_size: 2,
        ..Default::default()
    };
    let catalog = SqliteCatalog::open_with_config(&base.join("catalog"), config).unwrap();
    seed_epoch(&catalog);
    let fx = Fixture { base, catalog };
    let cat = &fx.catalog;
    let writer = cat.lock().unwrap();
    let reader = cat.checkout_reader().unwrap();
    let other = cat.checkout_reader().unwrap();
    assert_eq!(
        reader
            .execute("DELETE FROM newsgroups", [])
            .unwrap_err()
            .sqlite_error_code(),
        Some(rusqlite::ErrorCode::ReadOnly)
    );
    let entered = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    let interrupt = reader.interrupt_handle();
    let (start, started) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            start.send(()).unwrap();
            cat.with_reader(|c| {
                assert!(c.is_autocommit());
                done.send(()).unwrap();
                Ok(())
            })
            .unwrap();
        });
        started.recv().unwrap();
        assert!(matches!(
            finished.recv_timeout(Duration::from_millis(30)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        other.execute_batch("BEGIN DEFERRED").unwrap();
        drop(other);
        finished.recv_timeout(Duration::from_secs(5)).unwrap();

        let gate = Arc::clone(&entered);
        let release = Arc::clone(&resume);
        reader
            .create_scalar_function(
                "pause_scan",
                0,
                rusqlite::functions::FunctionFlags::SQLITE_UTF8,
                move |_| {
                    gate.wait();
                    release.wait();
                    Ok(1)
                },
            )
            .unwrap();
        scope.spawn(move || {
            entered.wait();
            interrupt.interrupt();
            resume.wait();
        });
        let err = reader.query_row("WITH RECURSIVE n(x) AS (SELECT pause_scan() UNION ALL SELECT x+1 FROM n WHERE x<1000) SELECT sum(x) FROM n", [], |r| r.get::<_,i64>(0)).unwrap_err();
        assert_eq!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::OperationInterrupted)
        );
    });
    drop(reader);
    drop(writer);
    fx.cleanup();
}

#[test]
fn crawl_plans_fill_crash_gaps_and_respect_owned_leases() {
    let fx = Fixture::new("range_planning");
    let cat = &fx.catalog;
    let epoch = EpochId(1);
    assert_eq!(
        cat.plan_backward_ranges(epoch, 1, 100, 7, 3).unwrap(),
        [(98, 100), (95, 97), (94, 94)]
    );
    assert!(cat.claim_crawl_lease(epoch, 30, 39, "crashed", 60).unwrap());
    assert!(!cat.claim_crawl_lease(epoch, 39, 40, "other", 60).unwrap());
    assert!(!cat.release_crawl_lease(epoch, 30, 39, "other").unwrap());
    cat.ingest_crawl_batch(epoch, 40, 49, "processed", &[])
        .unwrap();
    cat.ingest_crawl_batch(epoch, 52, 54, "pruned", &[])
        .unwrap();
    assert_eq!(
        cat.covered_ranges(epoch, 41, 53).unwrap(),
        [(41, 49), (52, 53)]
    );
    assert_eq!(
        cat.plan_missing_forward_ranges(epoch, 30, 56, 10, 4)
            .unwrap(),
        [(50, 51), (55, 56)]
    );
    assert_eq!(
        cat.plan_backward_ranges(epoch, 20, 90, 12, 4).unwrap(),
        [(50, 51), (26, 29), (22, 25), (20, 21)]
    );
    cat.lock()
        .unwrap()
        .conn
        .execute(
            "UPDATE crawl_range_leases SET expires_at_utc=unixepoch()",
            [],
        )
        .unwrap();
    assert_eq!(
        cat.plan_missing_forward_ranges(epoch, 30, 56, 6, 2)
            .unwrap(),
        [(30, 35), (36, 39)]
    );
    assert!(
        cat.claim_crawl_lease(epoch, 30, 39, "replacement", 60)
            .unwrap()
    );
    assert!(!cat.release_crawl_lease(epoch, 30, 39, "crashed").unwrap());
    assert!(
        cat.release_crawl_lease(epoch, 30, 39, "replacement")
            .unwrap()
    );
    assert_eq!(
        cat.plan_backward_ranges(epoch, 36, 90, 50, 3).unwrap(),
        [(50, 51), (37, 39), (36, 36)]
    );
    assert!(cat.plan_missing_forward_ranges(epoch, 1, 10, 0, 1).is_err());
    fx.cleanup();
}

#[test]
fn a_late_crawl_keeps_its_other_ranges_when_it_claims_the_next() {
    let fx = Fixture::new("late_leases");
    let cat = &fx.catalog;
    let epoch = EpochId(1);
    assert!(cat.claim_crawl_lease(epoch, 30, 39, "crawl", 60).unwrap());
    assert!(cat.claim_crawl_lease(epoch, 60, 69, "gone", 60).unwrap());
    let expire = "UPDATE crawl_range_leases SET expires_at_utc=unixepoch()";
    cat.lock().unwrap().conn.execute(expire, []).unwrap();
    assert!(cat.claim_crawl_lease(epoch, 20, 29, "crawl", 60).unwrap());
    assert!(cat.release_crawl_lease(epoch, 30, 39, "crawl").unwrap());
    assert!(!cat.release_crawl_lease(epoch, 60, 69, "gone").unwrap());
    fx.cleanup();
}

#[test]
fn exact_subrange_states_sender_dictionary_and_atomic_replay() {
    let fx = Fixture::new("subrange_batch");
    let cat = &fx.catalog;
    let epoch = EpochId(1);
    let ranges = [
        (100, 149, "processed"),
        (150, 150, "unresolved"),
        (151, 199, "processed"),
    ];
    let first = CrawlCandidate {
        message_id: Some("<one@test>".into()),
        raw_subject: "s".into(),
        base_subject: "s".into(),
        sender: Some("POSTER".into()),
        post_date_utc: None,
        declared_bytes: Some(12),
        article_number: 100,
        observed_at_utc: 1,
        filename: None,
        content_type: ContentType::Unidentified,
        part_number: 1,
        total_parts: 1,
        range_start: 0,
        range_end: 11,
    };
    let second = CrawlCandidate {
        article_number: 151,
        message_id: Some("<two@test>".into()),
        sender: Some("poster".into()),
        ..first.clone()
    };
    let replay = CrawlCandidate {
        range_end: 30,
        ..first.clone()
    };
    let conflict = CrawlCandidate {
        message_id: Some("<wrong@test>".into()),
        ..replay.clone()
    };
    assert!(
        cat.ingest_crawl_subranges(epoch, &ranges, &[first.clone(), conflict])
            .is_err()
    );
    assert_eq!(fx.row_counts(), [0; 4]);
    assert_eq!(count(cat, "SELECT count(*) FROM senders"), 0);
    assert!(cat.covered_ranges(epoch, 1, 200).unwrap().is_empty());

    cat.ingest_crawl_batch(epoch, 95, 205, "unresolved", &[])
        .unwrap();
    assert_eq!(
        cat.ingest_crawl_subranges(epoch, &ranges, &[first, replay, second])
            .unwrap(),
        IngestCounts {
            inserted: 2,
            ignored: 1
        }
    );
    assert_eq!(count(cat, "SELECT count(*) FROM senders"), 1);
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM articles JOIN senders USING(sender_id) WHERE normalized_sender='poster'"
        ),
        2
    );
    assert_eq!(count(cat, "SELECT max(range_end) FROM file_segments"), 11);
    let mut unresolved = cat.list_unresolved_ranges(epoch, 10).unwrap();
    unresolved.sort_unstable();
    assert_eq!(unresolved, [(95, 99), (150, 150), (200, 205)]);
    assert_eq!(cat.covered_ranges(epoch, 90, 210).unwrap(), [(95, 205)]);
    cat.ingest_crawl_batch(epoch, 150, 150, "processed", &[])
        .unwrap();
    // Add legacy overlapping and nested intervals to the adjacent processed runs.
    cat.lock()
        .unwrap()
        .conn
        .execute_batch(
            "INSERT INTO crawl_ranges(epoch_id,range_start,range_end,state,updated_at_utc)
        VALUES(1,125,160,'processed',0),(1,130,135,'processed',0)",
        )
        .unwrap();
    assert_eq!(cat.coalesce_adjacent_crawl_ranges(epoch).unwrap(), 4);
    assert_eq!(cat.coalesce_adjacent_crawl_ranges(epoch).unwrap(), 0);
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM crawl_ranges WHERE state='processed' AND range_start=100 AND range_end=199"
        ),
        1
    );
    assert_eq!(count(cat, "SELECT count(*) FROM crawl_ranges"), 3);
    fx.cleanup();
}

#[test]
fn a_panic_in_the_middle_of_a_write_undoes_it_and_stops_no_later_one() {
    use crate::jobs::{JobKind, JobStore};
    let fx = Fixture::new("poisoned_writer");
    let store = JobStore(&fx.catalog);
    let queue = || store.enqueue(JobKind::GroupingRefresh, "{}", None, 1);
    queue().unwrap();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let writer = fx.catalog.lock().unwrap();
        writer
            .conn
            .execute_batch("BEGIN IMMEDIATE; DELETE FROM durable_jobs")
            .unwrap();
        panic!("while the catalog is written");
    }));
    assert!(panicked.is_err());
    queue().unwrap();
    assert_eq!(store.list().unwrap().len(), 2);
    fx.cleanup();
}

#[test]
fn deleting_the_downloads_of_a_group_needs_no_other_choice() {
    use crate::catalog::test_support::add_file;
    use bindiggity_contracts::GroupId;
    let fx = Fixture::new("group_downloads");
    let cat = &fx.catalog;
    for id in 1..=4 {
        add_file(cat, id, "photos", &format!("{id}.jpg"));
    }
    let sql = "INSERT INTO local_copies(local_copy_id,file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
        VALUES(1,1,'downloads/1','00',1,'finalized',0),(2,2,'downloads/2','00',1,'finalized',0);";
    cat.lock().unwrap().conn.execute_batch(sql).unwrap();
    // This file is downloaded and also bookmarked.
    cat.upsert_bookmark("file", 2, "saved", None).unwrap();
    let copies = |copies: &[crate::catalog::LocalCopyRow]| -> Vec<i64> {
        copies.iter().map(|copy| copy.local_copy_id).collect()
    };
    assert_eq!(copies(&cat.group_copies(GroupId(1)).unwrap()), [1, 2]);
    let mut deleted = Vec::new();
    cat.execute_group_removal_checked(GroupId(1), false, true, |found| {
        deleted = copies(found);
        Ok(Vec::new())
    })
    .unwrap();
    assert_eq!(deleted, [1]);
    assert_eq!(count(cat, "SELECT sum(file_id) FROM files"), 2);
    fx.cleanup();
}
