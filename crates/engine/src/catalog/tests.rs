//! Worker B catalog tests: `SqliteCatalog` runtime gates, `SRL-003` no-op ingest,
//! WAL checkpoint and `dbstat` telemetry on a deterministic synthetic corpus, and
//! the frozen `CatalogReadRepository` implementation.

use super::containment::MIN_SQLITE_VERSION_NUMBER;
use super::test_support::{count, seed_epoch, unique_temp_dir};
use super::*;
use schmooze_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, EpochId, FileId, Projection, QueryAst,
    QueryScope, SetId,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

struct Fixture {
    base: PathBuf,
    catalog: SqliteCatalog,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let base = unique_temp_dir(label);
        let catalog = SqliteCatalog::open(&base.join("catalog")).unwrap();
        seed_epoch(&catalog);
        Self { base, catalog }
    }

    fn revision(&self) -> i64 {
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

    fn cleanup(self) {
        let Self { base, catalog } = self;
        drop(catalog);
        let _ = std::fs::remove_dir_all(base);
    }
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
        4
    );
    for table in [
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
            "schema 4 table {table} missing"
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
        9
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
        4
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
    let video_members = fx
        .catalog
        .list_eligible_members(SetId(1), ContentType::Videos)
        .unwrap();
    assert_eq!(video_members.len(), 1);
    assert_eq!(video_members[0].1.file_id, FileId(6));

    assert!(
        fx.catalog
            .evaluate_tri_predicate_sql_check(schmooze_contracts::TriBool::True)
    );
    assert!(
        !fx.catalog
            .evaluate_tri_predicate_sql_check(schmooze_contracts::TriBool::Unknown)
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
