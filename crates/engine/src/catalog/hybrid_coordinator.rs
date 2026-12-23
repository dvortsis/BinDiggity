//! Durable handoff between the cold-store WAL and the SQLite catalog.
//! Only the coordinator owns the writable cold store. Lookups pin a snapshot
//! and ticket under the same gate that serializes commit and recovery.
use super::{
    SqliteCatalog,
    lookup_tickets::{BatchDelta, Coordinate, LookupResults, LookupTicket, LookupTicketBroker},
    published_cut::{ColdSnapshot, PublishedCutMeta, pin_snapshot},
    repository::{file_id_floor, persistence, record_range},
};
use bindiggity_cold_store::{
    ColdStore, IteratorMode, WriteBatch,
    cf::{CATALOG_UUID, Family, LAST_APPLIED_BATCH_ID},
    codec::{Codec, Location, LocationKey, stage_digest},
};
use bindiggity_contracts::{ContractError, EpochId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, ContractError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdKind {
    Article,
    Location,
    File,
    Segment,
}

impl IdKind {
    fn name(self) -> &'static str {
        match self {
            Self::Article => "article_id",
            Self::Location => "location_id",
            Self::File => "file_id",
            Self::Segment => "segment_id",
        }
    }

    fn first_available(self, db: &Connection) -> Result<u64> {
        let sql = match self {
            Self::Article => "SELECT max(article_id) FROM articles",
            Self::Location => "SELECT max(location_id) FROM article_locations",
            Self::Segment => "SELECT max(segment_id) FROM file_segments",
            Self::File => return file_id_floor(db),
        };
        let highest: Option<i64> = db.query_row(sql, [], |r| r.get(0)).map_err(persistence)?;
        Ok(highest.unwrap_or(0).max(0) as u64 + 1)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PromotedFile {
    pub file_id: i64,
    pub content_type: String,
    pub display_filename: Option<String>,
    pub extension: Option<String>,
    pub normalized_sender: Option<String>,
    pub normalized_subject: Option<String>,
    pub post_date_utc: Option<i64>,
    pub known_bytes: Option<i64>,
    pub completeness: String,
    pub availability: String,
    pub blake3_hex: Option<String>,
    pub created_revision: i64,
}

impl PromotedFile {
    fn apply(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute("INSERT INTO files_fts(files_fts,rowid,display_filename,normalized_subject,normalized_sender)
            SELECT 'delete',file_id,display_filename,normalized_subject,normalized_sender FROM files WHERE file_id=?",
            [self.file_id])?;
        db.execute("INSERT INTO files(file_id,content_type,display_filename,extension,normalized_sender,
            normalized_subject,post_date_utc,known_bytes,completeness,availability,blake3_hex,created_revision)
            VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(file_id) DO UPDATE SET
            content_type=excluded.content_type,display_filename=excluded.display_filename,extension=excluded.extension,
            normalized_sender=excluded.normalized_sender,normalized_subject=excluded.normalized_subject,
            post_date_utc=excluded.post_date_utc,known_bytes=excluded.known_bytes,completeness=excluded.completeness,
            availability=excluded.availability,blake3_hex=excluded.blake3_hex",
            params![self.file_id,self.content_type,self.display_filename,self.extension,self.normalized_sender,
            self.normalized_subject,self.post_date_utc,self.known_bytes,self.completeness,self.availability,
            self.blake3_hex,self.created_revision])?;
        db.execute(
            "INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
            VALUES(?,?,?,?)",
            params![
                self.file_id,
                self.display_filename,
                self.normalized_subject,
                self.normalized_sender
            ],
        )?;
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CrawlSubrange {
    pub epoch_id: i64,
    pub start: i64,
    pub end: i64,
    pub state: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RuleUpdate {
    pub target_id: i64,
    pub rule_id: i64,
    pub present: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RetirementProgress {
    pub group_id: i64,
    pub epoch_id: i64,
    pub state: String,
    pub cursor_article_number: i64,
    pub enumeration_complete: bool,
}

/// Captured before Step A removes the source records. Aggregate and rule
/// changes for their files are carried explicitly alongside these identities.
#[derive(Debug, Serialize, Deserialize)]
pub struct PrunedLocation {
    pub epoch_id: i64,
    pub article_number: i64,
    pub location_id: i64,
    pub article_id: i64,
    pub file_ids: Vec<i64>,
    pub segment_ids: Vec<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct StagedBatchPayload {
    pub catalog_uuid: String,
    pub batch_id: u64,
    pub bump_catalog_revision: bool,
    pub bump_policy_generation: bool,
    pub promoted_files: Vec<PromotedFile>,
    /// (file_id, epoch_id, signed count change)
    pub file_epoch_deltas: Vec<(i64, i64, i64)>,
    /// (epoch_id, signed count change)
    pub unpromoted_epoch_deltas: Vec<(i64, i64)>,
    pub crawl_ranges: Vec<CrawlSubrange>,
    pub policy_ruled_locations: Vec<RuleUpdate>,
    pub policy_affected_file_rules: Vec<RuleUpdate>,
    pub retirement_progress: Vec<RetirementProgress>,
    pub pre_delete_prune_identities: Vec<PrunedLocation>,
    /// Unreferenced promoted files removed with their last retiring sources.
    /// Applied after every other input so no same-batch change recreates them.
    #[serde(default)]
    pub deleted_file_ids: Vec<i64>,
}

impl StagedBatchPayload {
    fn apply(&self, db: &Connection) -> Result<()> {
        for file in &self.promoted_files {
            file.apply(db).map_err(persistence)?;
        }
        for &(file, epoch, change) in &self.file_epoch_deltas {
            db.execute(
                "INSERT OR IGNORE INTO file_epochs VALUES(?,?,0)",
                params![file, epoch],
            )
            .map_err(persistence)?;
            db.execute(
                "UPDATE file_epochs SET distinct_loc_count=distinct_loc_count+?
                WHERE file_id=? AND epoch_id=?",
                params![change, file, epoch],
            )
            .map_err(persistence)?;
            db.execute(
                "DELETE FROM file_epochs WHERE file_id=? AND epoch_id=? AND distinct_loc_count=0",
                params![file, epoch],
            )
            .map_err(persistence)?;
        }
        for &(epoch, change) in &self.unpromoted_epoch_deltas {
            db.execute(
                "INSERT OR IGNORE INTO unpromoted_epoch_counts VALUES(?,0)",
                [epoch],
            )
            .map_err(persistence)?;
            db.execute(
                "UPDATE unpromoted_epoch_counts SET unpromoted_count=unpromoted_count+?
                WHERE epoch_id=?",
                params![change, epoch],
            )
            .map_err(persistence)?;
        }
        for range in &self.crawl_ranges {
            record_range(
                db,
                EpochId(range.epoch_id),
                range.start,
                range.end,
                &range.state,
            )?;
        }
        for update in &self.policy_ruled_locations {
            let sql = if update.present {
                "INSERT OR IGNORE INTO policy_ruled_locations VALUES(?,?)"
            } else {
                "DELETE FROM policy_ruled_locations WHERE location_id=? AND rule_id=?"
            };
            db.execute(sql, params![update.target_id, update.rule_id])
                .map_err(persistence)?;
        }
        for update in &self.policy_affected_file_rules {
            let sql = if update.present {
                "INSERT OR IGNORE INTO policy_affected_file_rules VALUES(?,?)"
            } else {
                "DELETE FROM policy_affected_file_rules WHERE file_id=? AND rule_id=?"
            };
            db.execute(sql, params![update.target_id, update.rule_id])
                .map_err(persistence)?;
        }
        for prune in &self.pre_delete_prune_identities {
            db.execute(
                "DELETE FROM policy_ruled_locations WHERE location_id=?",
                [prune.location_id],
            )
            .map_err(persistence)?;
        }
        for r in &self.retirement_progress {
            db.execute("INSERT INTO group_retirement_state(group_id,epoch_id,state,cursor_article_number,enumeration_complete)
                VALUES(?,?,?,?,?) ON CONFLICT(group_id) DO UPDATE SET epoch_id=excluded.epoch_id,state=excluded.state,
                cursor_article_number=excluded.cursor_article_number,enumeration_complete=excluded.enumeration_complete,
                updated_at_utc=unixepoch()",params![r.group_id,r.epoch_id,r.state,r.cursor_article_number,r.enumeration_complete]).map_err(persistence)?;
        }
        for &file in &self.deleted_file_ids {
            // External-content FTS needs the old values before the row goes.
            db.execute("INSERT INTO files_fts(files_fts,rowid,display_filename,normalized_subject,normalized_sender)
                SELECT 'delete',file_id,display_filename,normalized_subject,normalized_sender FROM files WHERE file_id=?",
                [file]).map_err(persistence)?;
            for sql in [
                "DELETE FROM file_epochs WHERE file_id=?",
                "DELETE FROM policy_affected_file_rules WHERE file_id=?",
                "DELETE FROM files WHERE file_id=?",
            ] {
                db.execute(sql, [file]).map_err(persistence)?;
            }
        }
        Ok(())
    }
}

/// None deletes a key. The default and staging families belong to the protocol.
pub struct ColdMutation {
    pub family: Family,
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct Stage {
    payload: StagedBatchPayload,
    delta: BatchDelta,
    deleted_lookup_keys: bool,
}

impl Stage {
    fn encode(&self) -> Result<Vec<u8>> {
        let body = serde_json::to_vec(self).map_err(persistence)?;
        let mut frame = Vec::with_capacity(32 + body.len());
        frame.extend_from_slice(stage_digest(&body).as_bytes());
        frame.extend(body);
        Ok(frame)
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let (digest, body) = bytes
            .split_at_checked(32)
            .ok_or_else(|| persistence("truncated stage digest"))?;
        if stage_digest(body).as_bytes() != digest {
            return Err(persistence("stage digest mismatch"));
        }
        serde_json::from_slice(body).map_err(persistence)
    }
}

pub use super::published_cut::PublishedCutMeta as Published;

pub(crate) fn publication(db: &Connection) -> Result<Option<Published>> {
    db.query_row(
        "SELECT h.catalog_uuid,h.last_applied_batch_id,c.catalog_revision,c.policy_generation
        FROM hybrid_meta h JOIN catalog_meta c ON c.id=h.id WHERE h.id=1",
        [],
        |r| {
            let batch: i64 = r.get(1)?;
            Ok(Published {
                catalog_uuid: r.get(0)?,
                last_applied_batch_id: u64::try_from(batch)
                    .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, batch))?,
                catalog_revision: r.get(2)?,
                policy_generation: r.get(3)?,
            })
        },
    )
    .optional()
    .map_err(persistence)
}

/// Step B's SQL body. The commit and its replay run it in an IMMEDIATE
/// transaction; preflight runs it in a savepoint that is always rolled back.
fn apply_step_b(db: &Connection, payload: &StagedBatchPayload) -> Result<Published> {
    let changed = db
        .execute(
            "UPDATE hybrid_meta SET last_applied_batch_id=?1,updated_at_utc=unixepoch()
            WHERE id=1 AND catalog_uuid=?2 AND last_applied_batch_id=?1-1",
            params![
                i64::try_from(payload.batch_id).map_err(persistence)?,
                payload.catalog_uuid
            ],
        )
        .map_err(persistence)?;
    if changed != 1 {
        return Err(persistence(
            "Step B catalog UUID or batch sequence mismatch",
        ));
    }
    payload.apply(db)?;
    db.execute("UPDATE catalog_meta SET catalog_revision=catalog_revision+?,policy_generation=policy_generation+?
        WHERE id=1",params![payload.bump_catalog_revision,payload.bump_policy_generation]).map_err(persistence)?;
    publication(db)?.ok_or_else(|| persistence("missing catalog publication"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EpochFence {
    Enforce,
    RetirementCleanup,
}

#[derive(Default)]
pub(super) struct Writer {
    published_batch: Option<u64>,
    pending: Option<u64>,
    ids: HashMap<IdKind, Range<u64>>,
}

pub struct HybridCoordinator {
    pub(super) cold: Arc<ColdStore>,
    pub(super) catalog: Arc<SqliteCatalog>,
    pub(super) pub_latch: RwLock<PublishedCutMeta>,
    pub(super) published_snapshot: Mutex<Arc<dyn ColdSnapshot>>,
    broker: Arc<LookupTicketBroker>,
    writer: RwLock<Writer>,
    frozen_for_enospc: AtomicBool,
    jobs_paused: AtomicBool,
}

impl HybridCoordinator {
    pub fn open(cold: ColdStore, catalog: Arc<SqliteCatalog>) -> Result<Self> {
        Self::with_limits(
            cold,
            catalog,
            super::lookup_tickets::DEFAULT_MAX_BATCHES,
            super::lookup_tickets::DEFAULT_MAX_BYTES,
        )
    }

    pub fn with_limits(
        cold: ColdStore,
        catalog: Arc<SqliteCatalog>,
        max_batches: usize,
        max_bytes: usize,
    ) -> Result<Self> {
        let cold = Arc::new(cold);
        let paused = {
            let db = catalog.lock()?;
            let has_gate: bool = db.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='hybrid_restore_gate')",
                [], |r| r.get(0),
            ).map_err(persistence)?;
            has_gate
                && db
                    .conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM hybrid_restore_gate)",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(persistence)?
        };
        let this = Self {
            published_snapshot: Mutex::new(pin_snapshot(cold.clone())),
            cold,
            catalog,
            broker: Arc::new(LookupTicketBroker::new(0, max_batches, max_bytes)),
            writer: RwLock::default(),
            pub_latch: RwLock::default(),
            frozen_for_enospc: AtomicBool::new(true),
            jobs_paused: AtomicBool::new(paused),
        };
        this.recover_on_startup()?;
        Ok(this)
    }

    pub(super) fn writer(&self) -> Result<RwLockWriteGuard<'_, Writer>> {
        self.writer
            .write()
            .map_err(|_| persistence("hybrid writer poisoned"))
    }

    pub(super) fn reader(&self) -> Result<RwLockReadGuard<'_, Writer>> {
        self.writer
            .read()
            .map_err(|_| persistence("hybrid writer poisoned"))
    }

    pub fn frozen_for_enospc(&self) -> bool {
        self.frozen_for_enospc.load(Ordering::Acquire)
    }

    pub(super) fn require_healthy(&self) -> Result<()> {
        if self.jobs_paused() {
            return Err(persistence(
                "restored pair is paused pending reconciliation",
            ));
        }
        if self.frozen_for_enospc() {
            return Err(persistence("hybrid writer frozen pending local recovery"));
        }
        Ok(())
    }

    pub fn pending_batch_id(&self) -> Result<Option<u64>> {
        Ok(self.reader()?.pending)
    }

    pub fn jobs_paused(&self) -> bool {
        self.jobs_paused.load(Ordering::Acquire)
    }

    pub fn rocks_seq(&self) -> u64 {
        self.cold.latest_sequence_number()
    }

    /// Run only the capture phase under the commit/recovery fence.
    pub(crate) fn at_backup_boundary<'a, T>(
        &'a self,
        capture: impl FnOnce(&'a SqliteCatalog, &ColdStore) -> Result<T>,
    ) -> Result<T> {
        let writer = self.writer()?;
        self.require_healthy()?;
        if writer.pending.is_some() {
            return Err(persistence("pending hybrid batch at backup boundary"));
        }
        capture(&self.catalog, &self.cold)
    }

    /// Caller has completed reconciliation and authorization for this restored pair.
    pub fn mark_reconciled(&self, descriptor_path: &std::path::Path) -> Result<()> {
        let _writer = self.writer()?;
        let db = self.catalog.lock()?;
        crate::storage::hybrid_backup::finish_reconciliation(
            descriptor_path,
            &db.conn,
            &db.catalog_dir,
            &self.cold,
        )?;
        self.jobs_paused.store(false, Ordering::Release);
        Ok(())
    }

    pub fn published(&self) -> Result<Published> {
        self.pub_latch
            .read()
            .map(|cut| cut.clone())
            .map_err(|_| persistence("publication latch poisoned"))
    }

    pub fn ticket_broker(&self) -> &LookupTicketBroker {
        &self.broker
    }

    /// Both MultiGets see the ticket's batch, even if the writer commits while
    /// they are running. Validate the result and commit what depends on it in
    /// one writer critical section: use [`Self::commit_with_lookup`].
    pub fn lookup(
        &self,
        mids: &[Vec<u8>],
        coordinates: &[Coordinate],
    ) -> Result<(LookupTicket, LookupResults)> {
        let (ticket, snapshot) = {
            let _read = self.reader()?;
            self.require_healthy()?;
            (
                self.broker.issue_ticket().map_err(persistence)?,
                self.cold.snapshot(),
            )
        };
        let keys: Vec<_> = coordinates
            .iter()
            .map(|&(epoch_id, article_number)| {
                LocationKey {
                    epoch_id,
                    article_number,
                }
                .encode()
            })
            .collect();
        let mid_cf = self.cold.cf_handle(Family::Mid);
        let loc_cf = self.cold.cf_handle(Family::Loc);
        let articles = snapshot.multi_get_cf(mids.iter().map(|key| (&mid_cf, key)));
        let locations = snapshot.multi_get_cf(keys.iter().map(|key| (&loc_cf, key)));
        let read_results = (|| -> Result<LookupResults> {
            let mut results = LookupResults::default();
            for (mid, value) in mids.iter().zip(articles) {
                let article = value
                    .map_err(persistence)?
                    .as_deref()
                    .map(u64::decode)
                    .transpose()
                    .map_err(persistence)?;
                results.mid_to_article.insert(mid.clone(), article);
            }
            for (&coordinate, value) in coordinates.iter().zip(locations) {
                let location = value
                    .map_err(persistence)?
                    .as_deref()
                    .map(Location::decode)
                    .transpose()
                    .map_err(persistence)?;
                results
                    .loc_to_article
                    .insert(coordinate, location.map(|loc| loc.article_id));
            }
            Ok(results)
        })();
        match read_results {
            Ok(results) => Ok((ticket, results)),
            Err(error) => {
                self.broker.release_ticket(ticket.ticket_id);
                Err(error)
            }
        }
    }

    pub fn allocate_id(&self, kind: IdKind) -> Result<u64> {
        let mut writer = self.writer()?;
        self.require_healthy()?;
        self.allocate_locked(&mut writer, kind)
    }

    pub(super) fn allocate_locked(&self, writer: &mut Writer, kind: IdKind) -> Result<u64> {
        let range = writer.ids.entry(kind).or_insert(0..0);
        if let Some(id) = range.next() {
            return Ok(id);
        }
        let mut handle = self.catalog.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let (next, size): (i64, i64) = tx
            .query_row(
                "SELECT next_id,block_size FROM id_reservations WHERE kind=?",
                [kind.name()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persistence)?;
        let first = (next as u64).max(kind.first_available(&tx)?);
        let end = first
            .checked_add(size as u64)
            .ok_or_else(|| persistence("ID reservation exhausted"))?;
        tx.execute(
            "UPDATE id_reservations SET next_id=? WHERE kind=?",
            params![i64::try_from(end).map_err(persistence)?, kind.name()],
        )
        .map_err(persistence)?;
        if kind == IdKind::File {
            tx.execute(
                "UPDATE settings SET effective_value_json=?,updated_at_utc=unixepoch()
                WHERE key='monotonic_file_id_floor'",
                [end.to_string()],
            )
            .map_err(persistence)?;
        }
        tx.commit().map_err(persistence)?;
        *range = first + 1..end;
        Ok(first)
    }

    fn step_a(
        &self,
        stage: &mut Stage,
        mutations: Vec<ColdMutation>,
        uuid: Uuid,
    ) -> Result<WriteBatch> {
        let mut batch = WriteBatch::default();
        for ColdMutation { family, key, value } in mutations {
            if matches!(family, Family::Default | Family::Stage) {
                return Err(persistence("reserved cold-store column family"));
            }
            let cf = self.cold.cf_handle(family);
            if let Some(value) = value {
                batch.put_cf(&cf, &key, &value);
                match family {
                    Family::Mid => stage
                        .delta
                        .mid_to_article
                        .push((key, u64::decode(&value).map_err(persistence)?)),
                    Family::Loc => {
                        let coord = LocationKey::decode(&key).map_err(persistence)?;
                        let loc = Location::decode(&value).map_err(persistence)?;
                        stage
                            .delta
                            .loc_to_article
                            .push(((coord.epoch_id, coord.article_number), loc.article_id));
                    }
                    _ => {}
                }
            } else {
                stage.deleted_lookup_keys |= matches!(family, Family::Mid | Family::Loc);
                batch.delete_cf(&cf, key);
            }
        }
        let id = stage.payload.batch_id.to_be_bytes();
        batch.put_cf(&self.cold.cf_handle(Family::Stage), id, stage.encode()?);
        batch.put(CATALOG_UUID, uuid.as_bytes());
        batch.put(LAST_APPLIED_BATCH_ID, id);
        Ok(batch)
    }

    pub fn commit_batch(
        &self,
        payload: StagedBatchPayload,
        mutations: Vec<ColdMutation>,
    ) -> Result<Published> {
        self.commit_batch_with_hook(payload, mutations, || Ok(()))
    }

    /// Fault-injection point for the crash suite. The hook runs after all
    /// Step B changes and immediately before COMMIT. An I/O error rolls the
    /// transaction back and leaves the synced Step A available for replay.
    pub fn commit_batch_with_hook(
        &self,
        payload: StagedBatchPayload,
        mutations: Vec<ColdMutation>,
        before_sqlite_commit: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<Published> {
        self.require_healthy()?;
        let mut writer = self.writer()?;
        self.require_healthy()?;
        self.commit_locked(&mut writer, payload, mutations, before_sqlite_commit)
    }

    /// Every ingest, promotion, policy and caller batch enters here. The
    /// retiring/pruned epoch fence runs under the caller's writer guard.
    pub(super) fn commit_locked(
        &self,
        writer: &mut Writer,
        payload: StagedBatchPayload,
        mutations: Vec<ColdMutation>,
        before_sqlite_commit: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<Published> {
        self.commit_fenced(
            writer,
            EpochFence::Enforce,
            payload,
            mutations,
            before_sqlite_commit,
        )
    }

    /// Only the retirement protocol itself (begin, cursor prune and finalize)
    /// may write into the epochs of a retiring group.
    pub(super) fn commit_retirement_locked(
        &self,
        writer: &mut Writer,
        payload: StagedBatchPayload,
        mutations: Vec<ColdMutation>,
        before_sqlite_commit: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<Published> {
        self.commit_fenced(
            writer,
            EpochFence::RetirementCleanup,
            payload,
            mutations,
            before_sqlite_commit,
        )
    }

    /// Validate a ticket's lookups and publish the batch derived from them
    /// under one writer guard, so no other batch can publish in between. The
    /// builder receives the overlaid results and the current publication.
    /// The ticket is released on every outcome. An invalidated ticket returns
    /// `StaleRevision`: repeat the lookup.
    pub fn commit_with_lookup(
        &self,
        ticket: &LookupTicket,
        results: &mut LookupResults,
        build: impl FnOnce(
            &LookupResults,
            &Published,
        ) -> Result<(StagedBatchPayload, Vec<ColdMutation>)>,
    ) -> Result<Published> {
        let outcome = (|| -> Result<Published> {
            let mut writer = self.writer()?;
            self.require_healthy()?;
            self.broker
                .validate_and_overlay(ticket, results)
                .map_err(|_| ContractError::StaleRevision)?;
            let (payload, mutations) = build(results, &self.published()?)?;
            self.commit_locked(&mut writer, payload, mutations, || Ok(()))
        })();
        self.broker.release_ticket(ticket.ticket_id);
        outcome
    }

    /// Fence check and a dry run of Step B in a savepoint on the writer
    /// connection, rolled back before Step A. A rejected or invalid batch
    /// returns its error here and never leaves a stage behind to freeze on.
    fn preflight(
        &self,
        fence: EpochFence,
        payload: &StagedBatchPayload,
        mutations: &[ColdMutation],
    ) -> Result<()> {
        let snapshot = self
            .published_snapshot
            .lock()
            .map_err(|_| persistence("published snapshot poisoned"))?
            .clone();
        let mut handle = self.catalog.lock()?;
        let mut savepoint = handle.conn.savepoint().map_err(persistence)?;
        let checked = (|| -> Result<()> {
            if fence == EpochFence::Enforce {
                super::hybrid_removal::assert_sources_writable(
                    &savepoint,
                    snapshot.as_ref(),
                    payload,
                    mutations,
                )?;
            }
            apply_step_b(&savepoint, payload)?;
            Ok(())
        })();
        // ROLLBACK TO, then RELEASE: nothing from the dry run survives.
        savepoint.rollback().map_err(persistence)?;
        savepoint.commit().map_err(persistence)?;
        checked
    }

    fn commit_fenced(
        &self,
        writer: &mut Writer,
        fence: EpochFence,
        payload: StagedBatchPayload,
        mutations: Vec<ColdMutation>,
        before_sqlite_commit: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<Published> {
        let previous = self.published()?;
        let id = payload.batch_id;
        if payload.catalog_uuid != previous.catalog_uuid
            || previous.last_applied_batch_id.checked_add(1) != Some(id)
            || id > i64::MAX as u64
        {
            return Err(persistence("invalid catalog UUID or batch sequence"));
        }
        let uuid = Uuid::parse_str(&payload.catalog_uuid).map_err(persistence)?;
        self.preflight(fence, &payload, &mutations)?;
        let mut stage = Stage {
            payload,
            delta: BatchDelta {
                batch_id: id,
                ..Default::default()
            },
            deleted_lookup_keys: false,
        };
        let batch = self.step_a(&mut stage, mutations, uuid)?;
        // A failed sync can have an ambiguous outcome. Gate reads and further
        // writes until both durable counters and the stage have been reconciled.
        writer.pending = Some(id);
        let result = (|| {
            self.cold.write_batch_sync(batch).map_err(persistence)?;
            let published = self.step_b(&stage.payload, before_sqlite_commit)?;
            self.finish(writer, Some(stage), published)
        })();
        if result.is_err() {
            self.frozen_for_enospc.store(true, Ordering::Release);
        }
        result
    }

    fn step_b(
        &self,
        payload: &StagedBatchPayload,
        before_commit: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<Published> {
        let mut handle = self.catalog.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let published = apply_step_b(&tx, payload)?;
        before_commit().map_err(persistence)?;
        self.commit_publication(tx, &published)?;
        Ok(published)
    }

    // The writer gate excludes any further Step A until this snapshot has
    // been pinned. Readers take the two locks in the same order.
    fn commit_publication(
        &self,
        tx: rusqlite::Transaction<'_>,
        published: &Published,
    ) -> Result<()> {
        let mut cut = self
            .pub_latch
            .write()
            .map_err(|_| persistence("publication latch poisoned"))?;
        let mut snapshot = self
            .published_snapshot
            .lock()
            .map_err(|_| persistence("published snapshot poisoned"))?;
        tx.commit().map_err(persistence)?;
        let old = std::mem::replace(&mut *snapshot, pin_snapshot(self.cold.clone()));
        *cut = published.clone();
        drop(snapshot);
        drop(cut);
        drop(old);
        Ok(())
    }

    fn finish(
        &self,
        writer: &mut Writer,
        stage: Option<Stage>,
        published: Published,
    ) -> Result<Published> {
        let id = published.last_applied_batch_id;
        let previous = writer.published_batch;
        if let Some(stage) = stage {
            let mut batch = WriteBatch::default();
            batch.delete_cf(&self.cold.cf_handle(Family::Stage), id.to_be_bytes());
            self.cold.write_batch_sync(batch).map_err(persistence)?;
            if previous != Some(id) {
                let rebase = previous.and_then(|p| p.checked_add(1)) != Some(id)
                    || stage.deleted_lookup_keys;
                self.broker.publish(stage.delta, rebase);
            }
        } else if previous != Some(id) {
            self.broker.reset(id);
        }
        writer.pending = None;
        writer.published_batch = Some(id);
        self.frozen_for_enospc.store(false, Ordering::Release);
        Ok(published)
    }

    fn read_stage(&self) -> Result<Option<(u64, Stage)>> {
        let mut rows = self.cold.iterator_cf(Family::Stage, IteratorMode::Start);
        let Some((key, value)) = rows.next().transpose().map_err(persistence)? else {
            return Ok(None);
        };
        if rows.next().transpose().map_err(persistence)?.is_some() {
            return Err(persistence("multiple staged batches"));
        }
        let id = u64::decode(&key).map_err(persistence)?;
        let stage = Stage::decode(&value)?;
        if id == 0 || stage.payload.batch_id != id || stage.delta.batch_id != id {
            return Err(persistence("staged batch identity mismatch"));
        }
        Ok(Some((id, stage)))
    }

    pub fn recover_on_startup(&self) -> Result<Published> {
        let mut writer = self.writer()?;
        self.frozen_for_enospc.store(true, Ordering::Release);
        let metadata = |key| {
            self.cold
                .get_cf(Family::Default, key)
                .map_err(persistence)?
                .ok_or_else(|| persistence("missing cold catalog metadata"))
        };
        let uuid = Uuid::from_slice(&metadata(CATALOG_UUID)?)
            .map_err(persistence)?
            .to_string();
        let cold_id = u64::decode(&metadata(LAST_APPLIED_BATCH_ID)?).map_err(persistence)?;
        let staged = self.read_stage()?;
        let current = {
            let mut handle = self.catalog.lock()?;
            let tx = handle
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(persistence)?;
            if staged.is_none() && cold_id == 0 {
                tx.execute("INSERT INTO hybrid_meta(id,catalog_uuid) VALUES(1,?) ON CONFLICT(id) DO NOTHING", [&uuid]).map_err(persistence)?;
            }
            let p = publication(&tx)?
                .ok_or_else(|| persistence("unbound SQLite catalog with nonempty cold store"))?;
            if p.catalog_uuid != uuid {
                return Err(persistence("SQLite and cold catalog UUID mismatch"));
            }
            if p.last_applied_batch_id == cold_id {
                self.commit_publication(tx, &p)?;
            } else {
                tx.commit().map_err(persistence)?;
            }
            p
        };
        let last = current.last_applied_batch_id;
        match staged {
            None if last == cold_id => self.finish(&mut writer, None, current),
            Some((id, stage)) if id == cold_id && stage.payload.catalog_uuid == uuid => {
                writer.pending = Some(id);
                let published = if last == id {
                    current
                } else if last.checked_add(1) == Some(id) {
                    self.step_b(&stage.payload, || Ok(()))?
                } else {
                    return Err(persistence("staged batch gap or stale stage"));
                };
                self.finish(&mut writer, Some(stage), published)
            }
            _ => Err(persistence(
                "cold metadata and staged batch UUID or batch ID mismatch",
            )),
        }
    }

    pub fn replay_pending_local(&self) -> Result<Published> {
        self.recover_on_startup()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
    use bindiggity_cold_store::{ColdStoreBudget, ColdStoreConfig};
    use std::path::PathBuf;

    pub(in crate::catalog) struct Fixture(PathBuf);

    impl Fixture {
        pub(in crate::catalog) fn new() -> Self {
            Self(unique_temp_dir("hybrid"))
        }

        pub(in crate::catalog) fn open(&self) -> Result<HybridCoordinator> {
            let cold_path = self.0.join("cold");
            std::fs::create_dir_all(&cold_path).unwrap();
            let cold = ColdStore::open(
                &cold_path,
                ColdStoreConfig {
                    budget: ColdStoreBudget::Test,
                },
            )
            .map_err(persistence)?;
            HybridCoordinator::open(
                cold,
                Arc::new(SqliteCatalog::open(&self.0.join("catalog"))?),
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn payload(c: &HybridCoordinator, id: u64) -> StagedBatchPayload {
        StagedBatchPayload {
            catalog_uuid: c.published().unwrap().catalog_uuid,
            batch_id: id,
            ..Default::default()
        }
    }

    fn promoted(name: &str) -> PromotedFile {
        PromotedFile {
            file_id: 8,
            content_type: "archives".into(),
            display_filename: Some(name.into()),
            extension: None,
            normalized_sender: None,
            normalized_subject: None,
            post_date_utc: None,
            known_bytes: Some(4),
            completeness: "unknown".into(),
            availability: "unknown".into(),
            blake3_hex: None,
            created_revision: 2,
        }
    }

    fn mutations() -> Vec<ColdMutation> {
        vec![
            ColdMutation {
                family: Family::Mid,
                key: b"<A>".to_vec(),
                value: Some(42u64.encode()),
            },
            ColdMutation {
                family: Family::Loc,
                key: LocationKey {
                    epoch_id: 1,
                    article_number: 10,
                }
                .encode(),
                value: Some(
                    Location {
                        location_id: 22,
                        article_id: 42,
                        observed_at_utc: 1,
                    }
                    .encode(),
                ),
            },
        ]
    }

    #[test]
    fn reservations_burn_unused_ids_across_reopen() {
        let fixture = Fixture::new();
        let kinds = [
            IdKind::Article,
            IdKind::Location,
            IdKind::File,
            IdKind::Segment,
        ];
        let c = fixture.open().unwrap();
        for kind in kinds {
            assert_eq!(c.allocate_id(kind).unwrap(), 1);
            assert_eq!(c.allocate_id(kind).unwrap(), 2);
        }
        drop(c);
        let c = fixture.open().unwrap();
        for kind in kinds {
            assert_eq!(c.allocate_id(kind).unwrap(), 100_001);
        }
        // Exercise a refill at the block boundary in the same process.
        for id in 100_002..=200_001 {
            assert_eq!(c.allocate_id(IdKind::File).unwrap(), id);
        }
    }

    #[test]
    fn clean_commit_applies_every_hot_input_and_publishes_delta() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let (ticket, mut results) = c.lookup(&[b"<A>".to_vec()], &[(1, 10)]).unwrap();
        let mut p = payload(&c, 1);
        p.bump_catalog_revision = true;
        p.bump_policy_generation = true;
        p.promoted_files.push(promoted("oldname"));
        p.file_epoch_deltas.push((8, 1, 2));
        p.unpromoted_epoch_deltas.push((1, 3));
        p.policy_ruled_locations.push(RuleUpdate {
            target_id: 22,
            rule_id: 4,
            present: true,
        });
        p.policy_affected_file_rules.push(RuleUpdate {
            target_id: 8,
            rule_id: 4,
            present: true,
        });
        p.crawl_ranges.push(CrawlSubrange {
            epoch_id: 1,
            start: 1,
            end: 20,
            state: "processed".into(),
        });
        p.retirement_progress.push(RetirementProgress {
            group_id: 1,
            epoch_id: 1,
            state: "retiring".into(),
            cursor_article_number: 10,
            enumeration_complete: false,
        });
        let published = c.commit_batch(p, mutations()).unwrap();
        assert_eq!(
            (
                published.last_applied_batch_id,
                published.catalog_revision,
                published.policy_generation
            ),
            (1, 2, 2)
        );
        assert!(c.read_stage().unwrap().is_none());
        c.broker
            .validate_and_overlay(&ticket, &mut results)
            .unwrap();
        assert_eq!(results.loc_to_article[&(1, 10)], Some(42));
        assert_eq!(results.coordinate_conflict(b"<A>", (1, 10)), Some(false));
        assert_eq!(
            count(
                &c.catalog,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'oldname'"
            ),
            1
        );
        assert_eq!(
            count(&c.catalog, "SELECT distinct_loc_count FROM file_epochs"),
            2
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT unpromoted_count FROM unpromoted_epoch_counts"
            ),
            3
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT cursor_article_number FROM group_retirement_state"
            ),
            10
        );
        assert_eq!(
            count(&c.catalog, "SELECT location_id FROM policy_ruled_locations"),
            22
        );
        assert_eq!(
            count(&c.catalog, "SELECT file_id FROM policy_affected_file_rules"),
            8
        );

        let mut p = payload(&c, 2);
        p.promoted_files.push(promoted("newname"));
        p.file_epoch_deltas.push((8, 1, -2));
        p.unpromoted_epoch_deltas.push((1, -1));
        p.policy_affected_file_rules.push(RuleUpdate {
            target_id: 8,
            rule_id: 4,
            present: false,
        });
        p.crawl_ranges.push(CrawlSubrange {
            epoch_id: 1,
            start: 5,
            end: 10,
            state: "pruned".into(),
        });
        p.pre_delete_prune_identities.push(PrunedLocation {
            epoch_id: 1,
            article_number: 10,
            location_id: 22,
            article_id: 42,
            file_ids: vec![8],
            segment_ids: vec![],
        });
        // Batch 1 marked the group retiring. This prune batch is the
        // retirement protocol's own cleanup, the only writer the fence admits.
        let prune = vec![ColdMutation {
            family: Family::Loc,
            key: LocationKey {
                epoch_id: 1,
                article_number: 10,
            }
            .encode(),
            value: None,
        }];
        let mut writer = c.writer().unwrap();
        c.commit_retirement_locked(&mut writer, p, prune, || Ok(()))
            .unwrap();
        drop(writer);
        assert_eq!(
            count(
                &c.catalog,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'oldname'"
            ),
            0
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'newname'"
            ),
            1
        );
        assert_eq!(count(&c.catalog, "SELECT count(*) FROM file_epochs"), 0);
        assert_eq!(
            count(
                &c.catalog,
                "SELECT unpromoted_count FROM unpromoted_epoch_counts"
            ),
            2
        );
        assert_eq!(
            count(&c.catalog, "SELECT count(*) FROM policy_ruled_locations"),
            0
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT count(*) FROM policy_affected_file_rules"
            ),
            0
        );
        assert_eq!(count(&c.catalog, "SELECT count(*) FROM crawl_ranges"), 3);
        assert!(ticket.invalidation_flag.load(Ordering::Acquire));
    }

    #[test]
    fn enospc_rolls_back_freezes_and_replays_locally() {
        for restart in [false, true] {
            let fixture = Fixture::new();
            let mut c = fixture.open().unwrap();
            let mut p = payload(&c, 1);
            p.bump_catalog_revision = true;
            p.file_epoch_deltas.push((3, 1, 2));
            let (ticket, mut results) = c.lookup(&[], &[(1, 10)]).unwrap();
            assert!(matches!(
                c.commit_batch_with_hook(p, mutations(), || Err(
                    std::io::ErrorKind::StorageFull.into()
                )),
                Err(ContractError::Persistence(_))
            ));
            assert!(c.frozen_for_enospc());
            assert_eq!(c.pending_batch_id().unwrap(), Some(1));
            assert!(c.read_stage().unwrap().is_some());
            assert_eq!(count(&c.catalog, "SELECT count(*) FROM file_epochs"), 0);
            assert_eq!(c.published().unwrap().last_applied_batch_id, 0);
            assert!(c.commit_batch(payload(&c, 2), vec![]).is_err());
            assert!(c.lookup(&[], &[(1, 10)]).is_err());
            c.broker
                .validate_and_overlay(&ticket, &mut results)
                .unwrap();
            assert_eq!(results.loc_to_article[&(1, 10)], None);
            if restart {
                drop(c);
                c = fixture.open().unwrap();
            } else {
                c.replay_pending_local().unwrap();
                c.broker
                    .validate_and_overlay(&ticket, &mut results)
                    .unwrap();
                assert_eq!(results.loc_to_article[&(1, 10)], Some(42));
            }
            assert_eq!(
                c.lookup(&[], &[(1, 10)]).unwrap().1.loc_to_article[&(1, 10)],
                Some(42)
            );
            assert!(!c.frozen_for_enospc());
            assert_eq!(c.pending_batch_id().unwrap(), None);
            assert!(c.read_stage().unwrap().is_none());
            assert_eq!(
                count(&c.catalog, "SELECT distinct_loc_count FROM file_epochs"),
                2
            );
            assert_eq!(c.replay_pending_local().unwrap().catalog_revision, 2);
        }
    }

    #[test]
    fn invalid_step_b_is_rejected_before_step_a_without_freezing() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let before = c.published().unwrap();
        let mut p = payload(&c, 1);
        p.bump_catalog_revision = true;
        p.file_epoch_deltas.push((3, 1, -1)); // violates distinct_loc_count >= 0
        assert!(matches!(
            c.commit_batch(p, mutations()),
            Err(ContractError::Persistence(_))
        ));
        assert!(!c.frozen_for_enospc());
        assert_eq!(c.pending_batch_id().unwrap(), None);
        assert!(c.read_stage().unwrap().is_none());
        assert_eq!(c.published().unwrap(), before);
        assert!(c.cold.get_cf(Family::Mid, b"<A>").unwrap().is_none());
        assert_eq!(count(&c.catalog, "SELECT count(*) FROM file_epochs"), 0);
        assert_eq!(
            count(&c.catalog, "SELECT last_applied_batch_id FROM hybrid_meta"),
            0
        );
        let mut p = payload(&c, 1);
        p.bump_catalog_revision = true;
        let published = c.commit_batch(p, mutations()).unwrap();
        assert_eq!(
            (published.last_applied_batch_id, published.catalog_revision),
            (1, before.catalog_revision + 1)
        );
    }

    #[test]
    fn lookup_validation_and_commit_share_one_writer_guard() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let (ticket, mut results) = c.lookup(&[b"<A>".to_vec()], &[(1, 10)]).unwrap();
        let published = c
            .commit_with_lookup(&ticket, &mut results, |found, cut| {
                assert_eq!(found.mid_to_article[b"<A>".as_slice()], None);
                assert_eq!(found.loc_to_article[&(1, 10)], None);
                Ok((
                    StagedBatchPayload {
                        catalog_uuid: cut.catalog_uuid.clone(),
                        batch_id: cut.last_applied_batch_id + 1,
                        ..Default::default()
                    },
                    mutations(),
                ))
            })
            .unwrap();
        assert_eq!(published.last_applied_batch_id, 1);
        // The ticket was released with its commit and cannot be replayed.
        assert!(matches!(
            c.commit_with_lookup(&ticket, &mut results, |_, _| unreachable!()),
            Err(ContractError::StaleRevision)
        ));
        assert_eq!(c.published().unwrap(), published);
    }

    fn seed_stage(c: &HybridCoordinator, p: StagedBatchPayload) {
        let id = p.batch_id;
        let stage = Stage {
            payload: p,
            delta: BatchDelta {
                batch_id: id,
                ..Default::default()
            },
            deleted_lookup_keys: false,
        };
        let mut batch = WriteBatch::default();
        batch.put_cf(
            &c.cold.cf_handle(Family::Stage),
            id.to_be_bytes(),
            stage.encode().unwrap(),
        );
        batch.put(LAST_APPLIED_BATCH_ID, id.to_be_bytes());
        c.cold.write_batch_sync(batch).unwrap();
    }

    #[test]
    fn committed_stage_is_cleared_without_reapplying_counts() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let mut p = payload(&c, 1);
        p.file_epoch_deltas.push((3, 1, 1));
        p.bump_catalog_revision = true;
        c.commit_batch(p, vec![]).unwrap();
        let mut p = payload(&c, 1);
        p.file_epoch_deltas.push((3, 1, 1));
        p.bump_catalog_revision = true;
        seed_stage(&c, p);
        drop(c);
        let c = fixture.open().unwrap();
        assert!(c.read_stage().unwrap().is_none());
        assert_eq!(c.published().unwrap().catalog_revision, 2);
        assert_eq!(
            count(&c.catalog, "SELECT distinct_loc_count FROM file_epochs"),
            1
        );
    }

    #[test]
    fn competing_writer_cannot_replace_a_pending_stage() {
        use std::{sync::mpsc::sync_channel, thread};

        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let first = payload(&c, 1);
        let second = payload(&c, 2);
        let (staged_tx, staged_rx) = sync_channel(0);
        let (resume_tx, resume_rx) = sync_channel(0);
        thread::scope(|scope| {
            let coordinator = &c;
            let pending = scope.spawn(move || {
                coordinator.commit_batch_with_hook(first, mutations(), || {
                    staged_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                    Err(std::io::ErrorKind::StorageFull.into())
                })
            });
            staged_rx.recv().unwrap();
            let competing = scope.spawn(|| c.commit_batch(second, Vec::new()));
            assert_eq!(c.read_stage().unwrap().unwrap().0, 1);
            resume_tx.send(()).unwrap();
            assert!(pending.join().unwrap().is_err());
            assert!(competing.join().unwrap().is_err());
        });
        assert_eq!(c.read_stage().unwrap().unwrap().0, 1);
        c.replay_pending_local().unwrap();
        assert_eq!(
            c.commit_batch(payload(&c, 2), vec![])
                .unwrap()
                .last_applied_batch_id,
            2
        );
    }

    #[test]
    fn startup_rejects_gaps_mismatches_multiple_stages_and_corruption() {
        for fault in [
            "gap",
            "stage_uuid",
            "cold_uuid",
            "multiple",
            "digest",
            "missing_stage",
        ] {
            let fixture = Fixture::new();
            let c = fixture.open().unwrap();
            let mut p = payload(&c, if fault == "gap" { 2 } else { 1 });
            if fault == "stage_uuid" {
                p.catalog_uuid = Uuid::new_v4().to_string();
            }
            seed_stage(&c, p);
            let mut batch = WriteBatch::default();
            match fault {
                "cold_uuid" => batch.put(CATALOG_UUID, Uuid::new_v4().as_bytes()),
                "multiple" => seed_stage(&c, payload(&c, 2)),
                "digest" => batch.put_cf(&c.cold.cf_handle(Family::Stage), 1u64.encode(), [0; 64]),
                "missing_stage" => batch.delete_cf(&c.cold.cf_handle(Family::Stage), 1u64.encode()),
                _ => {}
            }
            c.cold.write_batch_sync(batch).unwrap();
            assert!(matches!(
                c.recover_on_startup(),
                Err(ContractError::Persistence(_))
            ));
            assert!(c.frozen_for_enospc());
            assert_eq!(
                count(&c.catalog, "SELECT last_applied_batch_id FROM hybrid_meta"),
                0
            );
            drop(c);
            assert!(matches!(fixture.open(), Err(ContractError::Persistence(_))));
        }
    }
}
