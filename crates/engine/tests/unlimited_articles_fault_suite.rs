//! Stage 4 §5 fault-injection gates for the unlimited-articles hybrid catalog.
//! Every gate drives the public coordinator API against real SQLite and
//! RocksDB roots. Faults are injected deterministically, never by timing.
use bindiggity_cold_store::{
    ColdStore, ColdStoreBudget, ColdStoreConfig, ColdStoreError, IteratorMode, WriteBatch,
    cf::{Family, LAST_APPLIED_BATCH_ID},
    codec::{
        Article, ArticleSegmentKey, Codec, Crc32Valid, Location, LocationKey, Segment, SegmentKey,
    },
};
use bindiggity_contracts::{
    AttributeKey, ContractError, EpochId, FieldPredicate, FileId, GroupId, MemberExpr,
};
use bindiggity_engine::{
    catalog::{
        SqliteCatalog,
        hybrid_coordinator::{
            ColdMutation, CrawlSubrange, HybridCoordinator, PromotedFile, RuleUpdate,
            StagedBatchPayload,
        },
        hybrid_policy::stage_policy_bridges,
        hybrid_removal::{
            advance_group_retirement_batch, assert_epoch_writable, begin_group_retirement,
            finalize_group_retirement,
        },
        lazy_singleton::{BrowsePosition, PromotionReason, read_file_segments_cold},
        lookup_tickets::{LookupResults, LookupTicketError},
        open_contained_catalog,
        published_cut::{PairedReadView, PublishedCutMeta},
    },
    storage::hybrid_backup::{
        BackupFile, HybridBackupManifest, create_matched_tier_b_backup,
        load_active_pair_descriptor, mark_reconciled, restore_matched_tier_b_backup,
    },
};
use rusqlite::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

const MANIFEST: &str = "backup_manifest.json";
const HOT_BACKUP_FILE: &str = "hot/catalog.sqlite";

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "bindiggity_stage4_{label}_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config() -> ColdStoreConfig {
    ColdStoreConfig {
        budget: ColdStoreBudget::Test,
    }
}

fn open_hybrid(hot: &Path, cold: &Path, limits: Option<(usize, usize)>) -> Arc<HybridCoordinator> {
    fs::create_dir_all(cold).unwrap();
    let store = ColdStore::open(cold, config()).unwrap();
    let catalog = Arc::new(SqliteCatalog::open(hot).unwrap());
    let coordinator = match limits {
        Some((batches, bytes)) => HybridCoordinator::with_limits(store, catalog, batches, bytes),
        None => HybridCoordinator::open(store, catalog),
    };
    Arc::new(coordinator.unwrap())
}

/// A live hybrid pair plus an independent autocommit connection used only
/// for seeding, raw fault fixtures and assertions. Fields drop in order.
struct Pair {
    c: Arc<HybridCoordinator>,
    sql: Connection,
    dir: TempDir,
}

impl Pair {
    fn hot(&self) -> PathBuf {
        self.dir.0.join("hot")
    }

    fn cold(&self) -> PathBuf {
        self.dir.0.join("cold")
    }

    /// Simulate a process restart against the same roots.
    fn reopen(self) -> Self {
        let Pair { c, sql, dir } = self;
        drop(c);
        let c = open_hybrid(&dir.0.join("hot"), &dir.0.join("cold"), None);
        Pair { c, sql, dir }
    }

    /// Close every handle on both roots and keep only the directory guard.
    fn shutdown(self) -> TempDir {
        let Pair { c, sql, dir } = self;
        drop(c);
        drop(sql);
        dir
    }
}

fn pair(label: &str) -> Pair {
    pair_with_limits(label, None)
}

fn pair_with_limits(label: &str, limits: Option<(usize, usize)>) -> Pair {
    let dir = TempDir::new(label);
    let c = open_hybrid(&dir.0.join("hot"), &dir.0.join("cold"), limits);
    let sql = open_contained_catalog(&dir.0.join("hot")).unwrap().conn;
    sql.busy_timeout(Duration::from_secs(10)).unwrap();
    // Raw inserts leave catalog_meta, and so the published cut, untouched.
    sql.execute_batch(
        "INSERT INTO provider_endpoints(endpoint_id,name,host,port,tls_mode,role,max_connections)
         VALUES(1,'sim','127.0.0.1',563,'implicit_tls','primary',4);
         INSERT INTO newsgroups(group_id,group_name,followed) VALUES(1,'alt.binaries.test',1);
         INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
         VALUES(1,1,1,1,'active',1700000000);",
    )
    .unwrap();
    Pair { c, sql, dir }
}

fn count(sql: &Connection, query: &str) -> i64 {
    sql.query_row(query, [], |r| r.get(0)).unwrap()
}

fn persistence(error: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(error.to_string())
}

fn next_payload(c: &HybridCoordinator) -> StagedBatchPayload {
    let cut = c.published().unwrap();
    StagedBatchPayload {
        catalog_uuid: cut.catalog_uuid,
        batch_id: cut.last_applied_batch_id + 1,
        ..Default::default()
    }
}

fn commit(c: &HybridCoordinator, mutations: Vec<ColdMutation>) -> PublishedCutMeta {
    c.commit_batch(next_payload(c), mutations).unwrap()
}

/// Derive the policy bridges for `changes` and publish them as one batch.
fn publish_bridged(
    c: &HybridCoordinator,
    changes: Vec<ColdMutation>,
    mut p: StagedBatchPayload,
) -> PublishedCutMeta {
    let cut = c.published().unwrap();
    p.catalog_uuid = cut.catalog_uuid;
    p.batch_id = cut.last_applied_batch_id + 1;
    p.bump_catalog_revision = true;
    c.with_paired_cut(|v| stage_policy_bridges(v, &changes, &mut p))
        .unwrap();
    c.commit_batch(p, changes).unwrap()
}

fn edge(family: Family, key: Vec<u8>, value: Option<Vec<u8>>) -> ColdMutation {
    ColdMutation { family, key, value }
}

fn put_mid(mid: &[u8], article: u64) -> ColdMutation {
    edge(Family::Mid, mid.to_vec(), Some(article.encode()))
}

fn put_loc(epoch: u64, number: u64, location_id: u64, article_id: u64) -> ColdMutation {
    edge(
        Family::Loc,
        LocationKey {
            epoch_id: epoch,
            article_number: number,
        }
        .encode(),
        Some(
            Location {
                location_id,
                article_id,
                observed_at_utc: 1,
            }
            .encode(),
        ),
    )
}

fn ingest(c: &HybridCoordinator, epoch: u64, n: u64, mid: &str, subject: &str) -> FileId {
    c.ingest_opaque_singleton(
        LocationKey {
            epoch_id: epoch,
            article_number: n,
        },
        Article {
            message_id: Some(mid.as_bytes().to_owned()),
            raw_subject: subject.as_bytes().to_owned(),
            sender_id: None,
            raw_sender: Some(b"sender".to_vec()),
            post_date_utc: None,
            post_date_raw: None,
            declared_bytes: Some(10),
            flags: 0,
        },
        n as i64,
    )
    .unwrap()
}

/// A point read through the currently published snapshot.
fn cold_get(c: &HybridCoordinator, family: Family, key: &[u8]) -> Option<Vec<u8>> {
    c.with_paired_cut(|v| v.cold_snapshot.get_cf(family, key))
        .unwrap()
}

fn location_id(c: &HybridCoordinator, epoch: u64, number: u64) -> i64 {
    let key = LocationKey {
        epoch_id: epoch,
        article_number: number,
    }
    .encode();
    let bytes = cold_get(c, Family::Loc, &key).expect("published location");
    Location::decode(&bytes).unwrap().location_id as i64
}

/// The SQLite half of the cut, read inside the paired transaction itself.
fn sqlite_publication(view: &PairedReadView<'_>) -> Result<PublishedCutMeta, ContractError> {
    view.sqlite_tx
        .query_row(
            "SELECT h.catalog_uuid,h.last_applied_batch_id,c.catalog_revision,c.policy_generation
             FROM hybrid_meta h JOIN catalog_meta c ON c.id=h.id WHERE h.id=1",
            [],
            |r| {
                Ok(PublishedCutMeta {
                    catalog_uuid: r.get(0)?,
                    last_applied_batch_id: r.get::<_, i64>(1)? as u64,
                    catalog_revision: r.get(2)?,
                    policy_generation: r.get(3)?,
                })
            },
        )
        .map_err(persistence)
}

fn browse(c: &HybridCoordinator) -> (Vec<FileId>, u64) {
    let page = c
        .browse_unidentified_merged(BrowsePosition::Offset(0), 50, None)
        .unwrap();
    (
        page.items.iter().map(|row| row.file_id).collect(),
        page.total_distinct,
    )
}

fn retirement(sql: &Connection) -> (i64, i64, String) {
    sql.query_row(
        "SELECT cursor_article_number,enumeration_complete,state
         FROM group_retirement_state WHERE group_id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

// ---------------------------------------------------------------------------
// Gate 1: PublishedCut (Round 4 #1)
// ---------------------------------------------------------------------------

#[test]
fn gate1_mixed_regular_and_range_only_commits_never_yield_a_mixed_cut() {
    const BATCHES: u64 = 150;
    const READERS: usize = 3;
    const MIN_READS_PER_READER: usize = 25;
    let p = pair("mixed_cut");
    let c = &*p.c;
    let base = c.published().unwrap();
    assert_eq!(base.last_applied_batch_id, 0);
    let done = AtomicBool::new(false);
    let reads = AtomicUsize::new(0);
    let mixed = AtomicUsize::new(0);
    thread::scope(|scope| {
        let readers: Vec<_> = (0..READERS)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = 0;
                    while !done.load(Ordering::Acquire) || local < MIN_READS_PER_READER {
                        let consistent = c
                            .with_paired_cut(|view| {
                                let batch = view.cut.last_applied_batch_id;
                                let decode = |bytes: Option<Vec<u8>>| {
                                    bytes.map(|b| u64::decode(&b).unwrap())
                                };
                                let cold_batch = decode(
                                    view.cold_snapshot
                                        .get_cf(Family::Default, LAST_APPLIED_BATCH_ID)?,
                                );
                                let latest =
                                    decode(view.cold_snapshot.get_cf(Family::Mid, b"<latest>")?);
                                // Every third batch is regular. The others only
                                // advance last_applied_batch_id.
                                let regular = batch / 3;
                                Ok(sqlite_publication(view)? == view.cut
                                    && cold_batch == Some(batch)
                                    && latest == (regular > 0).then_some(regular * 3)
                                    && view.cut.catalog_revision
                                        == base.catalog_revision + regular as i64
                                    && view.cut.policy_generation == base.policy_generation)
                            })
                            .expect("paired read must never fail");
                        if !consistent {
                            mixed.fetch_add(1, Ordering::Relaxed);
                        }
                        local += 1;
                    }
                    reads.fetch_add(local, Ordering::Relaxed);
                })
            })
            .collect();
        for batch_id in 1..=BATCHES {
            let mut payload = StagedBatchPayload {
                catalog_uuid: base.catalog_uuid.clone(),
                batch_id,
                ..Default::default()
            };
            let mutations = match batch_id % 3 {
                0 => {
                    payload.bump_catalog_revision = true;
                    vec![put_mid(b"<latest>", batch_id)]
                }
                1 => {
                    payload.crawl_ranges.push(CrawlSubrange {
                        epoch_id: 1,
                        start: 1,
                        end: 1,
                        state: "processed".into(),
                    });
                    Vec::new()
                }
                // Empty batch: only the batch counter moves.
                _ => Vec::new(),
            };
            let published = c.commit_batch(payload, mutations).unwrap();
            assert_eq!(published.last_applied_batch_id, batch_id);
        }
        done.store(true, Ordering::Release);
        for reader in readers {
            reader.join().unwrap();
        }
    });
    assert_eq!(mixed.load(Ordering::Relaxed), 0, "mixed-cut reads observed");
    assert!(reads.load(Ordering::Relaxed) >= READERS * MIN_READS_PER_READER);
    let last = c.published().unwrap();
    assert_eq!(last.last_applied_batch_id, BATCHES);
    assert_eq!(
        last.catalog_revision,
        base.catalog_revision + (BATCHES / 3) as i64
    );
}

// ---------------------------------------------------------------------------
// Gate 2: delayed / evicted lookup tickets (Round 4 #2)
// ---------------------------------------------------------------------------

#[test]
fn gate2_evicted_tickets_are_invalidated_and_live_tickets_resolve_conflicts() {
    // 600-byte Message-IDs: one delta fits in 1 KiB, two never do. The other
    // configuration evicts purely on the delta count.
    let long_mid = |tag: u8| {
        let mut mid = vec![b'm'; 600];
        mid[0] = b'<';
        mid[1] = tag;
        mid[599] = b'>';
        mid
    };
    for (label, max_batches, max_bytes) in [("count", 1, usize::MAX), ("bytes", 64, 1024)] {
        let p = pair_with_limits(&format!("tickets_{label}"), Some((max_batches, max_bytes)));
        let c = &*p.c;
        let (mid1, mid2, unknown) = (long_mid(b'1'), long_mid(b'2'), b"<unknown>".to_vec());
        let mids = [mid1.clone(), mid2.clone(), unknown.clone()];
        let coords = [(1, 10), (1, 11)];

        let (stale, mut first) = c.lookup(&mids, &coords).unwrap();
        assert_eq!(stale.base_batch_id, 0, "{label}");
        commit(c, vec![put_mid(&mid1, 41), put_loc(1, 10, 21, 41)]);
        // Batch 1 was retained: the ticket is live and overlays it exactly.
        assert!(!stale.invalidation_flag.load(Ordering::Acquire), "{label}");
        c.ticket_broker()
            .validate_and_overlay(&stale, &mut first)
            .unwrap();
        assert_eq!(first.mid_to_article[mid1.as_slice()], Some(41));
        assert_eq!(first.loc_to_article[&(1, 10)], Some(41));
        assert_eq!(first.loc_to_article[&(1, 11)], None);
        assert_eq!(first.coordinate_conflict(&mid1, (1, 10)), Some(false));
        assert_eq!(first.coordinate_conflict(&unknown, (1, 10)), Some(true));
        assert_eq!(first.coordinate_conflict(&unknown, (1, 11)), Some(false));

        let (boundary, _) = c.lookup(&mids, &coords).unwrap();
        assert_eq!(boundary.base_batch_id, 1, "{label}");
        let before_eviction = commit(c, vec![put_mid(&mid2, 42), put_loc(1, 11, 22, 42)]);
        // Retiring batch 1's delta flags every ticket that could depend on it.
        for ticket in [&stale, &boundary] {
            assert!(ticket.invalidation_flag.load(Ordering::Acquire), "{label}");
        }
        // A late validation is rejected instead of returning an overlay that
        // silently lacks the evicted batch, and leaves the results untouched.
        let mut late = LookupResults::default();
        late.loc_to_article.insert((1, 10), None);
        assert_eq!(
            c.ticket_broker().validate_and_overlay(&stale, &mut late),
            Err(LookupTicketError::Invalidated),
            "{label}"
        );
        assert_eq!(late.loc_to_article[&(1, 10)], None);
        let (_, mut boundary_results) = c.lookup(&mids, &coords).unwrap();
        assert!(matches!(
            c.commit_with_lookup(&boundary, &mut boundary_results, |_, _| unreachable!()),
            Err(ContractError::StaleRevision)
        ));
        assert_eq!(c.published().unwrap(), before_eviction);

        // A fresh ticket detects the exact coordinate conflict via the
        // resolved article_id and commits under the same writer guard.
        let (live, mut found) = c
            .lookup(&[mid2.clone(), unknown.clone()], &[(1, 11), (1, 12)])
            .unwrap();
        assert_eq!(live.base_batch_id, 2);
        let published = c
            .commit_with_lookup(&live, &mut found, |found, cut| {
                assert_eq!(found.loc_to_article[&(1, 11)], Some(42));
                assert_eq!(found.coordinate_conflict(&mid2, (1, 11)), Some(false));
                assert_eq!(found.coordinate_conflict(&unknown, (1, 11)), Some(true));
                assert_eq!(found.coordinate_conflict(&unknown, (1, 12)), Some(false));
                Ok((
                    StagedBatchPayload {
                        catalog_uuid: cut.catalog_uuid.clone(),
                        batch_id: cut.last_applied_batch_id + 1,
                        ..Default::default()
                    },
                    vec![put_mid(&unknown, 77), put_loc(1, 12, 23, 77)],
                ))
            })
            .unwrap();
        assert_eq!(published.last_applied_batch_id, 3);
        // The ticket was released with its commit and cannot be replayed.
        assert_eq!(
            c.ticket_broker()
                .validate_and_overlay(&live, &mut LookupResults::default()),
            Err(LookupTicketError::Invalidated)
        );
        let (_, after) = c
            .lookup(std::slice::from_ref(&unknown), &[(1, 12)])
            .unwrap();
        assert_eq!(after.mid_to_article[unknown.as_slice()], Some(77));
        assert_eq!(after.loc_to_article[&(1, 12)], Some(77));
    }
}

// ---------------------------------------------------------------------------
// Gate 3: multi-edge policy_affected_file_rules (Round 4 #3)
// ---------------------------------------------------------------------------

#[test]
fn gate3_affected_rule_pair_survives_until_its_last_matching_edge_is_removed() {
    let p = pair("multi_edge");
    let c = &*p.c;
    let file = ingest(c, 1, 11, "<one>", "one");
    let other = ingest(c, 1, 12, "<two>", "two");
    assert!(
        c.promote_singleton(file, PromotionReason::UserAction)
            .unwrap()
    );
    let segment = |id| {
        c.with_paired_cut(|v| read_file_segments_cold(v, id))
            .unwrap()
            .remove(0)
    };
    let (first_key, first) = segment(file);
    let (_, two) = segment(other);
    // Edge 2: a second part of F backed by the other article.
    let second_key = SegmentKey {
        part_number: 2,
        ..first_key.clone()
    };
    let second = Segment {
        segment_id: 100,
        article_id: two.article_id,
        range_start: 0,
        range_end: 9,
        crc32_valid: Crc32Valid::Unknown,
    };
    let reverse = |s: &Segment| {
        ArticleSegmentKey {
            article_id: s.article_id,
            segment_id: s.segment_id,
        }
        .encode()
    };
    let (l1, l2) = (location_id(c, 1, 11), location_id(c, 1, 12));
    p.sql
        .execute(
            "INSERT INTO policy_rules(rule_id,axis,target_kind,target_id)
             VALUES(7,'block','source_observation',?1)",
            [l1],
        )
        .unwrap();
    publish_bridged(
        c,
        vec![
            edge(Family::Seg, second_key.encode(), Some(second.encode())),
            edge(Family::ArtSeg, reverse(&second), Some(second_key.encode())),
        ],
        StagedBatchPayload {
            policy_ruled_locations: [l1, l2]
                .into_iter()
                .map(|target_id| RuleUpdate {
                    target_id,
                    rule_id: 7,
                    present: true,
                })
                .collect(),
            ..Default::default()
        },
    );
    let affected = || {
        count(
            &p.sql,
            &format!(
                "SELECT count(*) FROM policy_affected_file_rules WHERE rule_id=7 AND file_id={}",
                file.get()
            ),
        )
    };
    let located = || {
        count(
            &p.sql,
            &format!(
                "SELECT coalesce(sum(distinct_loc_count),0) FROM file_epochs WHERE file_id={}",
                file.get()
            ),
        )
    };
    let remove = |key: &SegmentKey, s: &Segment| {
        publish_bridged(
            c,
            vec![
                edge(Family::Seg, key.encode(), None),
                edge(Family::ArtSeg, reverse(s), None),
            ],
            StagedBatchPayload::default(),
        )
    };
    assert_eq!((affected(), located()), (1, 2));
    assert!(!c.authorize_file_now(file).unwrap().allowed);

    remove(&first_key, &first);
    assert_eq!(
        (affected(), located()),
        (1, 1),
        "(F, R) must survive edge 2"
    );
    assert!(!c.authorize_file_now(file).unwrap().allowed);

    remove(&second_key, &second);
    assert_eq!((affected(), located()), (0, 0), "last edge removes (F, R)");
    assert!(c.authorize_file_now(file).unwrap().allowed);
}

// ---------------------------------------------------------------------------
// Gate 4: enrichment-triggered revocation without policy_generation (Round 4 #4)
// ---------------------------------------------------------------------------

#[test]
fn gate4_enrichment_revokes_immediately_without_a_policy_generation_bump() {
    let p = pair("enrichment");
    let c = &*p.c;
    let rule = MemberExpr::Leaf(FieldPredicate::Eq {
        field: AttributeKey::Sender,
        value: "restricted".into(),
    });
    p.sql
        .execute(
            "INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('block','predicate',?1)",
            [serde_json::to_string(&rule).unwrap()],
        )
        .unwrap();
    let file = ingest(c, 1, 11, "<a>", "ordinary");
    assert!(
        c.promote_singleton(file, PromotionReason::UserAction)
            .unwrap()
    );
    let allowed = c.authorize_file_now(file).unwrap();
    let stream_check = p.c.clone().stream_authorizer();
    assert!(allowed.allowed && stream_check(file));
    let enriched = PromotedFile {
        file_id: file.get(),
        content_type: "unidentified".into(),
        display_filename: Some("enriched".into()),
        extension: None,
        normalized_sender: Some("restricted".into()),
        normalized_subject: Some("ordinary".into()),
        post_date_utc: None,
        known_bytes: Some(10),
        completeness: "unknown".into(),
        availability: "unknown".into(),
        blake3_hex: None,
        created_revision: 1,
    };
    let published = publish_bridged(
        c,
        Vec::new(),
        StagedBatchPayload {
            promoted_files: vec![enriched],
            ..Default::default()
        },
    );
    assert_eq!(published.policy_generation, allowed.policy_generation);
    assert!(published.catalog_revision > allowed.catalog_revision);
    let denied = c.authorize_file_now(file).unwrap();
    assert_eq!(denied.policy_generation, allowed.policy_generation);
    assert_eq!(denied.catalog_revision, published.catalog_revision);
    assert!(!denied.allowed);
    assert!(denied.reason.is_some());
    assert!(!stream_check(file), "live stream authorizer must deny");
}

// ---------------------------------------------------------------------------
// Gate 5: mid-prune crash recovery (Round 4 #5)
// ---------------------------------------------------------------------------

#[test]
fn gate5_mid_prune_failure_recovers_locally_and_finalizes_only_after_enumeration() {
    let mut p = pair("mid_prune");
    p.sql
        .execute_batch(
            "INSERT INTO newsgroups(group_id,group_name) VALUES(2,'outside');
             INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
             VALUES(2,1,2,1,'active',0),(3,1,1,2,'obsolete',0);",
        )
        .unwrap();
    let c = &*p.c;
    let shared = ingest(c, 2, 1, "<shared>", "canonical");
    let exclusive = ingest(c, 1, 1, "<exclusive>", "exclusive");
    // A differing header at (1,2) is kept as a cf_loc_override.
    assert_eq!(ingest(c, 1, 2, "<shared>", "observation"), shared);
    assert!(
        c.promote_singleton(shared, PromotionReason::UserAction)
            .unwrap()
    );
    // The bookmark protects the shared file and its observation evidence.
    p.sql
        .execute(
            "INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc)
             VALUES('file',?1,'saved',0)",
            [shared.get()],
        )
        .unwrap();
    let cross = ingest(c, 1, 3, "<cross>", "crosspost");
    assert_eq!(ingest(c, 2, 3, "<cross>", "crosspost"), cross);
    let obsolete = ingest(c, 3, 1, "<obsolete>", "earlier epoch");
    let override_key = LocationKey {
        epoch_id: 1,
        article_number: 2,
    }
    .encode();
    assert!(cold_get(c, Family::LocOverride, &override_key).is_some());
    let (items, total) = browse(c);
    assert!(items.contains(&exclusive) && items.contains(&obsolete));
    assert_eq!(total, 4);

    // Begin: every epoch of group 1 leaves browse and authorization at once.
    let before = c.published().unwrap();
    begin_group_retirement(c, GroupId(1), EpochId(1)).unwrap();
    assert!(c.published().unwrap().catalog_revision > before.catalog_revision);
    assert!(!c.authorize_file_now(exclusive).unwrap().allowed);
    assert!(!c.authorize_file_now(obsolete).unwrap().allowed);
    assert!(c.authorize_file_now(shared).unwrap().allowed);
    assert!(c.authorize_file_now(cross).unwrap().allowed);
    assert_eq!(browse(c), (vec![shared], 1));
    for epoch in [EpochId(1), EpochId(3)] {
        assert!(assert_epoch_writable(&p.sql, epoch).is_err());
    }
    let fenced = c.published().unwrap();
    for epoch in [1, 3] {
        assert!(
            c.commit_policy_batch(next_payload(c), vec![put_loc(epoch, 99, 500, 500)])
                .is_err()
        );
    }
    assert_eq!(c.published().unwrap(), fenced);

    // Retirement batch 1 completes normally.
    let first = advance_group_retirement_batch(c, GroupId(1), 1).unwrap();
    assert_eq!(first.observations, 1);
    assert!(!first.enumeration_complete);
    assert_eq!(retirement(&p.sql), (1, 0, "retiring".to_owned()));
    assert!(finalize_group_retirement(c, GroupId(1)).is_err());

    // Phase A: a genuine ENOSPC from the public Step B hook freezes the writer.
    // Neither retirement entry point may advance while frozen.
    let frozen_at = c.published().unwrap();
    assert!(matches!(
        c.commit_batch_with_hook(next_payload(c), Vec::new(), || Err(
            std::io::ErrorKind::StorageFull.into()
        )),
        Err(ContractError::Persistence(_))
    ));
    assert!(c.frozen_for_enospc());
    assert_eq!(
        c.pending_batch_id().unwrap(),
        Some(frozen_at.last_applied_batch_id + 1)
    );
    assert!(advance_group_retirement_batch(c, GroupId(1), 1).is_err());
    assert!(finalize_group_retirement(c, GroupId(1)).is_err());
    assert_eq!(c.published().unwrap(), frozen_at);
    assert!(!c.authorize_file_now(exclusive).unwrap().allowed);
    c.replay_pending_local().unwrap();
    assert!(!c.frozen_for_enospc());
    assert_eq!(retirement(&p.sql), (1, 0, "retiring".to_owned()));

    // Phase B: retirement batch 2 itself fails at Step B's COMMIT, after its
    // Step A (including cf_stage) was synced. A deferred foreign key violation
    // is invisible to the rolled-back preflight savepoint and only fails the
    // real COMMIT: the exact point at which a disk-full COMMIT would fail.
    p.sql
        .execute_batch(
            "CREATE TABLE stage4_fault_anchor(id INTEGER PRIMARY KEY);
             CREATE TABLE stage4_fault_full(
                 anchor INTEGER REFERENCES stage4_fault_anchor(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER stage4_fault_step_b AFTER UPDATE ON hybrid_meta
             BEGIN INSERT INTO stage4_fault_full(anchor) VALUES(1); END;",
        )
        .unwrap();
    let before_b = c.published().unwrap();
    let error = advance_group_retirement_batch(c, GroupId(1), 1).unwrap_err();
    assert!(matches!(error, ContractError::Persistence(_)), "{error:?}");
    assert!(c.frozen_for_enospc());
    assert_eq!(
        c.pending_batch_id().unwrap(),
        Some(before_b.last_applied_batch_id + 1)
    );
    assert_eq!(c.published().unwrap(), before_b);
    assert_eq!(count(&p.sql, "SELECT count(*) FROM stage4_fault_full"), 0);
    assert_eq!(retirement(&p.sql), (1, 0, "retiring".to_owned()));
    assert!(finalize_group_retirement(c, GroupId(1)).is_err());
    // Space is available again; replay the synced stage without any refetch.
    p.sql
        .execute_batch(
            "DROP TRIGGER stage4_fault_step_b;
             DROP TABLE stage4_fault_full;
             DROP TABLE stage4_fault_anchor;",
        )
        .unwrap();
    let replayed = c.replay_pending_local().unwrap();
    assert_eq!(
        replayed.last_applied_batch_id,
        before_b.last_applied_batch_id + 1
    );
    assert!(!c.frozen_for_enospc());
    assert_eq!(c.pending_batch_id().unwrap(), None);
    assert_eq!(retirement(&p.sql), (2, 0, "retiring".to_owned()));
    assert!(finalize_group_retirement(c, GroupId(1)).is_err());

    // The durable cursor also survives a restart.
    p = p.reopen();
    let c = &*p.c;
    assert_eq!(retirement(&p.sql), (2, 0, "retiring".to_owned()));
    assert!(finalize_group_retirement(c, GroupId(1)).is_err());
    let mut batches = 0;
    while !advance_group_retirement_batch(c, GroupId(1), 1)
        .unwrap()
        .enumeration_complete
    {
        batches += 1;
        assert!(batches < 16, "retirement enumeration must terminate");
    }
    let (_, complete, state) = retirement(&p.sql);
    assert_eq!((complete, state.as_str()), (1, "retiring"));
    // The cross-posted article and the protected override outlive enumeration.
    assert!(cold_get(c, Family::LocOverride, &override_key).is_some());
    assert!(cold_get(c, Family::Mid, b"<cross>").is_some());

    finalize_group_retirement(c, GroupId(1)).unwrap();
    assert_eq!(retirement(&p.sql).2, "pruned");
    assert!(c.authorize_file_now(shared).unwrap().allowed);
    assert!(c.authorize_file_now(cross).unwrap().allowed);
    assert!(!c.authorize_file_now(exclusive).unwrap().allowed);
    assert!(cold_get(c, Family::Mid, b"<shared>").is_some());
    assert!(cold_get(c, Family::Mid, b"<cross>").is_some());
    assert!(cold_get(c, Family::Mid, b"<exclusive>").is_none());
    assert!(cold_get(c, Family::Mid, b"<obsolete>").is_none());
    assert!(cold_get(c, Family::LocOverride, &override_key).is_some());
    assert_eq!(
        count(
            &p.sql,
            "SELECT distinct_loc_count FROM file_epochs WHERE epoch_id=2"
        ),
        1
    );
    assert_eq!(
        count(
            &p.sql,
            "SELECT unpromoted_count FROM unpromoted_epoch_counts WHERE epoch_id=2"
        ),
        1
    );
    // DeleteRange emptied every source and browse key of the pruned group.
    let pruned = c
        .with_paired_cut(|v| {
            let mut empty = true;
            for epoch in [1u64, 3] {
                for family in [Family::Loc, Family::Unpromoted] {
                    empty &= v
                        .cold_snapshot
                        .prefix(family, &epoch.encode())
                        .next()
                        .is_none();
                }
            }
            Ok(empty)
        })
        .unwrap();
    assert!(pruned);
    let (items, _) = browse(c);
    assert!(items.contains(&shared) && items.contains(&cross));
    assert!(!items.contains(&exclusive) && !items.contains(&obsolete));
    // Finalization is idempotent.
    finalize_group_retirement(c, GroupId(1)).unwrap();
    assert_eq!(retirement(&p.sql).2, "pruned");
}

// ---------------------------------------------------------------------------
// Gate 6: simulated ENOSPC on Step B
// ---------------------------------------------------------------------------

#[test]
fn gate6_enospc_on_step_b_freezes_hides_the_stage_and_replays_locally() {
    let p = pair("step_b_enospc");
    let (hot, cold) = (p.hot(), p.cold());
    let c = &*p.c;
    let old = c.published().unwrap();
    let mut payload = next_payload(c);
    payload.bump_catalog_revision = true;
    payload.file_epoch_deltas.push((3, 1, 2));
    let staged = vec![put_mid(b"<pending>", 42), put_loc(1, 10, 22, 42)];
    let stage_key = 1u64.encode();
    let assert_invisible = || {
        c.with_paired_cut(|view| {
            assert_eq!(view.cut, old);
            assert_eq!(sqlite_publication(view)?, old);
            assert_eq!(view.cold_snapshot.get_cf(Family::Mid, b"<pending>")?, None);
            assert_eq!(view.cold_snapshot.get_cf(Family::Stage, &stage_key)?, None);
            Ok(())
        })
        .unwrap()
    };
    let result = c.commit_batch_with_hook(payload, staged, || {
        // Step A is synced and Step B is applied but uncommitted.
        assert_invisible();
        Err(std::io::ErrorKind::StorageFull.into())
    });
    assert!(matches!(result, Err(ContractError::Persistence(_))));
    assert!(c.frozen_for_enospc());
    assert_eq!(c.pending_batch_id().unwrap(), Some(1));
    assert_invisible();
    assert_eq!(c.published().unwrap(), old);
    assert_eq!(count(&p.sql, "SELECT count(*) FROM file_epochs"), 0);
    assert_eq!(
        count(&p.sql, "SELECT last_applied_batch_id FROM hybrid_meta"),
        0
    );
    // The frozen writer admits no batch and issues no lookup ticket.
    assert!(c.commit_batch(next_payload(c), Vec::new()).is_err());
    assert!(c.lookup(&[], &[(1, 10)]).is_err());

    // Local-only replay: no payload or mutation is supplied again.
    let replayed = c.replay_pending_local().unwrap();
    assert_eq!(replayed.last_applied_batch_id, 1);
    assert_eq!(replayed.catalog_revision, old.catalog_revision + 1);
    assert!(!c.frozen_for_enospc());
    assert_eq!(c.pending_batch_id().unwrap(), None);
    assert_eq!(
        count(
            &p.sql,
            "SELECT distinct_loc_count FROM file_epochs WHERE file_id=3"
        ),
        2
    );
    assert_eq!(cold_get(c, Family::Mid, b"<pending>"), Some(42u64.encode()));
    let (_, found) = c.lookup(&[b"<pending>".to_vec()], &[(1, 10)]).unwrap();
    assert_eq!(found.mid_to_article[b"<pending>".as_slice()], Some(42));
    assert_eq!(found.loc_to_article[&(1, 10)], Some(42));
    // Replay is idempotent.
    assert_eq!(c.replay_pending_local().unwrap(), replayed);
    assert_eq!(
        count(
            &p.sql,
            "SELECT distinct_loc_count FROM file_epochs WHERE file_id=3"
        ),
        2
    );

    // cf_stage was cleared durably.
    let dir = p.shutdown();
    {
        let store = ColdStore::open_read_only(&cold, config()).unwrap();
        assert!(
            store
                .iterator_cf(Family::Stage, IteratorMode::Start)
                .next()
                .is_none()
        );
        assert_eq!(
            store
                .get_cf(Family::Default, LAST_APPLIED_BATCH_ID)
                .unwrap(),
            Some(1u64.encode())
        );
    }
    let c = open_hybrid(&hot, &cold, None);
    assert_eq!(c.published().unwrap(), replayed);
    assert!(!c.frozen_for_enospc());
    assert_eq!(commit(&c, Vec::new()).last_applied_batch_id, 2);
    drop(c);
    drop(dir);
}

// ---------------------------------------------------------------------------
// Gate 7: symlink / junction containment (Proof-1 parity)
// ---------------------------------------------------------------------------

/// `target` is relative to the parent of `link`. Windows uses an NTFS
/// junction, which needs no symbolic-link privilege.
fn redirect_directory(link: &Path, target: &str) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let parent = link.parent().unwrap();
        let name = link.file_name().unwrap().to_str().unwrap();
        let target = target.replace('/', "\\");
        let output = std::process::Command::new("cmd")
            .current_dir(parent)
            .args(["/d", "/c", "mklink", "/J", name, target.as_str()])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn external_sentinel(base: &Path) -> PathBuf {
    let external = base.join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("sentinel"), b"external data").unwrap();
    external
}

fn assert_external_intact(external: &Path) {
    assert_eq!(
        fs::read(external.join("sentinel")).unwrap(),
        b"external data"
    );
    assert_eq!(fs::read_dir(external).unwrap().count(), 1);
}

fn unsafe_redirection<T>(result: Result<T, ColdStoreError>) -> bool {
    matches!(result, Err(ColdStoreError::UnsafePathRedirection(_)))
}

#[test]
fn gate7_redirected_cold_roots_and_checkpoints_are_rejected_without_touching_the_target() {
    let base = TempDir::new("containment");
    let external = external_sentinel(&base.0);

    // The cold root itself, and a root beneath a redirected ancestor.
    let alias = base.0.join("alias");
    redirect_directory(&alias, "external");
    assert!(unsafe_redirection(ColdStore::open(&alias, config())));
    assert!(unsafe_redirection(ColdStore::open_read_only(
        &alias,
        config()
    )));
    assert!(unsafe_redirection(ColdStore::open(
        &alias.join("cold"),
        config()
    )));
    assert_external_intact(&external);

    // A redirected database member inside an otherwise ordinary root.
    let db = base.0.join("db");
    drop(ColdStore::open(&db, config()).unwrap());
    fs::remove_file(db.join("CURRENT")).unwrap();
    redirect_directory(&db.join("CURRENT"), "../external");
    assert!(unsafe_redirection(ColdStore::open(&db, config())));
    assert!(unsafe_redirection(ColdStore::open_read_only(&db, config())));
    assert_external_intact(&external);

    // The checkpoint namespace of a live store.
    let live = base.0.join("live");
    let store = ColdStore::open(&live, config()).unwrap();
    redirect_directory(&live.join("checkpoints"), "../external");
    assert!(unsafe_redirection(
        store.create_checkpoint(&live.join("checkpoints").join("snapshot"))
    ));
    drop(store);
    assert_external_intact(&external);

    // A pre-planted checkpoint staging name in a real namespace.
    let staged = base.0.join("staged");
    let store = ColdStore::open(&staged, config()).unwrap();
    let namespace = staged.join("checkpoints");
    fs::create_dir(&namespace).unwrap();
    redirect_directory(&namespace.join("snapshot.tmp"), "../../external");
    assert!(unsafe_redirection(
        store.create_checkpoint(&namespace.join("snapshot"))
    ));
    assert!(!namespace.join("snapshot").exists());
    // An unredirected name in the same namespace still works.
    store.create_checkpoint(&namespace.join("clean")).unwrap();
    assert!(namespace.join("clean").join("CURRENT").is_file());
    drop(store);
    assert_external_intact(&external);

    // The recursive scan rejects every redirection in the tree.
    assert!(unsafe_redirection(ColdStore::verify_no_reparse_tree(
        &base.0
    )));
    assert_external_intact(&external);
}

#[test]
fn gate7_tier_b_backup_and_restore_never_write_through_a_redirection() {
    let p = pair("containment_tier_b");
    let (hot, cold) = (p.hot(), p.cold());
    let external = external_sentinel(&p.dir.0);
    let alias = p.dir.0.join("alias");
    redirect_directory(&alias, "external");
    let c = &*p.c;
    commit(c, vec![put_mid(b"<a@x>", 1)]);
    assert!(create_matched_tier_b_backup(c, &hot, &cold, &alias.join("backup")).is_err());
    assert_external_intact(&external);
    let backup = p.dir.0.join("backup");
    create_matched_tier_b_backup(c, &hot, &cold, &backup).unwrap();
    let descriptor = p.dir.0.join("descriptor").join("pair.json");
    for (new_hot, new_cold) in [
        (alias.join("hot"), p.dir.0.join("fresh").join("cold")),
        (p.dir.0.join("fresh").join("hot"), alias.join("cold")),
    ] {
        assert!(restore_matched_tier_b_backup(&backup, &new_hot, &new_cold, &descriptor).is_err());
        assert!(!descriptor.exists());
        assert_external_intact(&external);
    }
}

// ---------------------------------------------------------------------------
// Gate 8: dual-root Tier B backup & restore to fresh roots (Round 4 #6)
// ---------------------------------------------------------------------------

fn assert_restore_rejected(base: &Path, backup: &Path, reason: &str) {
    let target = base.join("rejected");
    let descriptor = base.join("rejected_descriptor").join("pair.json");
    let error = restore_matched_tier_b_backup(
        backup,
        &target.join("hot"),
        &target.join("cold"),
        &descriptor,
    )
    .unwrap_err();
    assert!(
        format!("{error:?}").contains(reason),
        "expected {reason:?}, got {error:?}"
    );
    assert!(!descriptor.exists());
    assert!(listing(&target).is_empty(), "{:?}", listing(&target));
}

fn flip_last_byte(path: &Path) {
    let mut bytes = fs::read(path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(path, bytes).unwrap();
}

#[test]
fn gate8_dual_root_backup_restores_to_fresh_roots_behind_one_paused_descriptor() {
    let p = pair("tier_b");
    let (hot, cold) = (p.hot(), p.cold());
    let c = &*p.c;
    let mut payload = next_payload(c);
    payload.bump_catalog_revision = true;
    payload.file_epoch_deltas.push((3, 1, 2));
    c.commit_batch(payload, vec![put_mid(b"<a@x>", 1), put_loc(1, 10, 22, 1)])
        .unwrap();
    let pinned = c.published().unwrap();
    let seq = c.rocks_seq();
    let base = p.dir.0.clone();
    let backups = ["backup", "backup_tampered", "backup_staged"].map(|name| base.join(name));
    let manifests: Vec<HybridBackupManifest> = backups
        .iter()
        .map(|dest| create_matched_tier_b_backup(c, &hot, &cold, dest).unwrap())
        .collect();
    for manifest in &manifests {
        assert!(manifest.declared_clean);
        assert_eq!(
            (
                &manifest.catalog_uuid,
                manifest.last_applied_batch_id,
                manifest.catalog_revision,
                manifest.policy_generation,
                manifest.rocks_seq
            ),
            (
                &pinned.catalog_uuid,
                1,
                pinned.catalog_revision,
                pinned.policy_generation,
                seq
            )
        );
        assert_eq!(manifest.hot_file.rel_path, HOT_BACKUP_FILE);
    }
    assert_eq!(listing(&backups[0]), [MANIFEST, "cold", "hot"]);

    // Lose both original roots.
    let dir = p.shutdown();
    fs::remove_dir_all(&hot).unwrap();
    fs::remove_dir_all(&cold).unwrap();
    assert!(!hot.exists() && !cold.exists());

    // Tampered checksums are rejected before anything is installed.
    let tampered = &backups[1];
    let entry = manifests[1]
        .cold_files
        .iter()
        .find(|f| f.byte_size > 0)
        .unwrap();
    flip_last_byte(&tampered.join(&entry.rel_path));
    assert_restore_rejected(
        &base,
        tampered,
        "restored cold checkpoint files differ from the manifest",
    );
    flip_last_byte(&tampered.join(HOT_BACKUP_FILE));
    assert_restore_rejected(
        &base,
        tampered,
        "restored catalog differs from the manifest",
    );

    // A consistent-looking backup whose checkpoint carries a cf_stage entry.
    let staged_cold = backups[2].join("cold");
    let mut staged = manifests[2].clone();
    {
        let store = ColdStore::open(&staged_cold, config()).unwrap();
        let mut batch = WriteBatch::default();
        batch.put_cf(
            &store.cf_handle(Family::Stage),
            1u64.to_be_bytes(),
            b"stage",
        );
        store.write_batch_sync(batch).unwrap();
        staged.rocks_seq = store.latest_sequence_number();
    }
    staged.cold_files = fs::read_dir(&staged_cold)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let bytes = fs::read(entry.path()).unwrap();
            BackupFile {
                rel_path: format!("cold/{}", entry.file_name().to_str().unwrap()),
                byte_size: bytes.len() as u64,
                blake3_hex: blake3::hash(&bytes).to_hex().to_string(),
            }
        })
        .collect();
    staged.cold_files.sort();
    fs::write(
        backups[2].join(MANIFEST),
        serde_json::to_vec_pretty(&staged).unwrap(),
    )
    .unwrap();
    assert_restore_rejected(&base, &backups[2], "staged batch");

    // Restore the clean backup into two completely fresh roots.
    let (new_hot, new_cold) = (
        base.join("restored").join("hot"),
        base.join("restored").join("cold"),
    );
    let descriptor_dir = base.join("descriptor");
    let descriptor = descriptor_dir.join("pair.json");
    let restored_pair =
        restore_matched_tier_b_backup(&backups[0], &new_hot, &new_cold, &descriptor).unwrap();
    assert!(restored_pair.jobs_paused && restored_pair.needs_reconciliation);
    assert_eq!(
        (
            &restored_pair.catalog_uuid,
            restored_pair.last_applied_batch_id,
            restored_pair.catalog_revision,
            restored_pair.policy_generation,
            restored_pair.rocks_seq
        ),
        (
            &pinned.catalog_uuid,
            1,
            pinned.catalog_revision,
            pinned.policy_generation,
            seq
        )
    );
    // One atomically published descriptor, no temporaries or scratch roots.
    assert_eq!(listing(&descriptor_dir), ["pair.json"]);
    assert_eq!(
        load_active_pair_descriptor(&descriptor).unwrap(),
        restored_pair
    );
    assert_eq!(listing(&base.join("restored")), ["cold", "hot"]);
    assert_eq!(listing(&new_hot), ["catalog.db"]);
    assert!(!listing(&new_cold).is_empty());
    assert!(restore_matched_tier_b_backup(&backups[0], &new_hot, &new_cold, &descriptor).is_err());
    assert_eq!(
        load_active_pair_descriptor(&descriptor).unwrap(),
        restored_pair
    );

    let restored = open_hybrid(&new_hot, &new_cold, None);
    assert!(restored.jobs_paused());
    assert_eq!(restored.published().unwrap(), pinned);
    assert_eq!(restored.rocks_seq(), seq);
    assert!(restored.lookup(&[], &[]).is_err());
    assert!(
        restored
            .commit_batch(next_payload(&restored), Vec::new())
            .is_err()
    );
    // Both halves of the pinned cut are intact.
    restored
        .with_paired_cut(|view| {
            assert_eq!(view.cut, pinned);
            assert_eq!(sqlite_publication(view)?, pinned);
            assert_eq!(
                view.cold_snapshot.get_cf(Family::Mid, b"<a@x>")?,
                Some(1u64.encode())
            );
            let located: i64 = view
                .sqlite_tx
                .query_row(
                    "SELECT distinct_loc_count FROM file_epochs WHERE file_id=3",
                    [],
                    |r| r.get(0),
                )
                .map_err(persistence)?;
            assert_eq!(located, 2);
            Ok(())
        })
        .unwrap();
    let reconciled = mark_reconciled(&restored, &descriptor).unwrap();
    assert!(!reconciled.jobs_paused && !reconciled.needs_reconciliation);
    assert!(!restored.jobs_paused());
    assert_eq!(listing(&descriptor_dir), ["pair.json"]);
    let (_, found) = restored.lookup(&[b"<a@x>".to_vec()], &[(1, 10)]).unwrap();
    assert_eq!(found.mid_to_article[b"<a@x>".as_slice()], Some(1));
    assert_eq!(found.loc_to_article[&(1, 10)], Some(1));
    assert_eq!(
        commit(&restored, vec![put_mid(b"<after@x>", 9)]).last_applied_batch_id,
        2
    );
    drop(restored);
    drop(dir);
}
