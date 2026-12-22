use super::ingest::{
    BatchCache, IngestCounts, IngestRecord, MAX_INGEST_BATCH, estimated_header_bytes,
};
use super::{
    CatalogRuntimeConfig, ContainedCatalogHandle, SqliteRuntimeInfo, content_type_name,
    open_contained_read_connection,
};
use bindiggity_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, EpochId, FileId, GroupId, MembershipId,
    ProviderEndpointId, QueryPublicationMeta, SetId,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};

pub(super) const MATCH_MULTIPART_FILENAME: &str = "SELECT f.file_id
FROM files f
WHERE f.display_filename IS NOT NULL
  AND f.display_filename = ?2
  AND f.normalized_sender IS ?3
  AND f.completeness != 'structurally_complete'
  AND EXISTS (
      SELECT 1
      FROM file_segments s
      CROSS JOIN article_locations l ON l.article_id = s.article_id
      WHERE s.file_id = f.file_id
        AND l.epoch_id = ?1
  )
  AND NOT EXISTS (
      SELECT 1 FROM file_segments s2
      WHERE s2.file_id = f.file_id
        AND s2.variant_id = 1
        AND s2.part_number = ?4
  )
ORDER BY f.file_id DESC
LIMIT 1";

pub(super) const MATCH_MULTIPART_SUBJECT: &str = "SELECT f.file_id
FROM files f
WHERE f.display_filename IS NULL
  AND f.normalized_subject = ?2
  AND f.normalized_sender IS ?3
  AND f.completeness != 'structurally_complete'
  AND EXISTS (
      SELECT 1
      FROM file_segments s
      CROSS JOIN article_locations l ON l.article_id = s.article_id
      WHERE s.file_id = f.file_id
        AND l.epoch_id = ?1
  )
  AND NOT EXISTS (
      SELECT 1 FROM file_segments s2
      WHERE s2.file_id = f.file_id
        AND s2.variant_id = 1
        AND s2.part_number = ?4
  )
ORDER BY f.file_id DESC
LIMIT 1";

pub(crate) fn persistence(error: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(error.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCopyRow {
    pub local_copy_id: i64,
    pub file_id: FileId,
    pub managed_rel_path: String,
    pub blake3_hex: String,
    pub byte_size: u64,
    pub state: String,
    pub verified_at_utc: i64,
}

impl LocalCopyRow {
    pub(crate) fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            local_copy_id: row.get("local_copy_id")?,
            file_id: FileId(row.get("file_id")?),
            managed_rel_path: row.get("managed_rel_path")?,
            blake3_hex: row.get("blake3_hex")?,
            byte_size: {
                let size = row.get::<_, i64>("byte_size")?;
                u64::try_from(size)
                    .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(4, size))?
            },
            state: row.get("state")?,
            verified_at_utc: row.get("verified_at_utc")?,
        })
    }
}

#[derive(Debug, Default, Serialize)]
pub struct SelectionStats {
    pub known_bytes: u64,
    pub unknown_size_count: usize,
    pub excluded_blocked_count: usize,
    pub excluded_hidden_count: usize,
}

pub struct SqliteCatalog {
    handle: Mutex<ContainedCatalogHandle>,
    thread_revisions: Mutex<Option<ThreadRevisionState>>,
    catalog_dir: PathBuf,
    pub(super) config: CatalogRuntimeConfig,
    reader_slots: Mutex<Vec<Option<Connection>>>,
    reader_available: Condvar,
}

struct ThreadRevisionState {
    revision: i64,
    floor: i64,
}

impl ThreadRevisionState {
    fn read(db: &Connection) -> rusqlite::Result<Self> {
        db.prepare_cached("SELECT revision, floor FROM temp.thread_revisions")?
            .query_row([], |row| {
                Ok(Self {
                    revision: row.get(0)?,
                    floor: row.get(1)?,
                })
            })
    }
}

pub(crate) struct CatalogWriter<'a> {
    handle: MutexGuard<'a, ContainedCatalogHandle>,
    thread_revisions: &'a Mutex<Option<ThreadRevisionState>>,
    initial_changes: Option<u64>,
}

impl std::ops::Deref for CatalogWriter<'_> {
    type Target = ContainedCatalogHandle;

    fn deref(&self) -> &Self::Target {
        &self.handle
    }
}

impl std::ops::DerefMut for CatalogWriter<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.handle
    }
}

impl Drop for CatalogWriter<'_> {
    fn drop(&mut self) {
        // Publish only committed trigger state, while this guard still excludes other writers.
        let db = &self.handle.conn;
        if db.is_autocommit() && self.initial_changes != Some(db.total_changes()) {
            let state = ThreadRevisionState::read(db).ok();
            *self
                .thread_revisions
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = state;
        }
    }
}

/// An exclusive reader checkout. Interrupt handles should only be used during this checkout.
pub struct PooledReader<'a> {
    catalog: &'a SqliteCatalog,
    conn: Option<Connection>,
}

impl std::ops::Deref for PooledReader<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("checked out reader")
    }
}

impl PooledReader<'_> {
    pub fn interrupt_handle(&self) -> rusqlite::InterruptHandle {
        self.get_interrupt_handle()
    }
}

impl Drop for PooledReader<'_> {
    fn drop(&mut self) {
        // Closing a connection also rolls back an abandoned transaction.
        let reusable = self.conn.take().filter(|c| c.is_autocommit());
        let mut slots = self
            .catalog
            .reader_slots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots.push(reusable);
        self.catalog.reader_available.notify_one();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct CheckpointMetrics {
    pub busy: bool,
    pub wal_frames: i64,
    pub checkpointed_frames: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpointInput {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub role: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderDeleteOutcome {
    Deleted,
    DisabledInUse,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpointRow {
    pub endpoint_id: ProviderEndpointId,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub role: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewsgroupRow {
    pub group_id: GroupId,
    pub group_name: String,
    pub followed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSegmentRef {
    pub segment_id: i64,
    pub message_id: String,
    pub part_number: i64,
    pub range_start: u64,
    pub range_end: u64,
    pub variant_id: i64,
    pub declared_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrawlCandidate {
    pub message_id: Option<String>,
    pub raw_subject: String,
    pub base_subject: String,
    pub sender: Option<String>,
    pub post_date_utc: Option<i64>,
    pub declared_bytes: Option<i64>,
    pub article_number: i64,
    pub observed_at_utc: i64,
    pub filename: Option<String>,
    pub content_type: ContentType,
    pub part_number: i64,
    pub total_parts: u32,
    pub range_start: i64,
    pub range_end: i64,
}

pub(crate) fn publication(conn: &Connection) -> rusqlite::Result<QueryPublicationMeta> {
    conn.query_row(
        "SELECT catalog_revision,policy_generation FROM catalog_meta WHERE id=1",
        [],
        |r| {
            Ok(QueryPublicationMeta {
                semantic_version: CURRENT_SEMANTIC_VERSION,
                catalog_revision: r.get(0)?,
                policy_generation: r.get(1)?,
            })
        },
    )
}

pub(crate) fn current_manifest_action(db: &Connection, id: i64) -> Result<String, ContractError> {
    let (action,revision,generation):(String,i64,i64)=db.query_row("SELECT action_kind,catalog_revision,policy_generation FROM selection_manifests WHERE manifest_id=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(persistence)?;
    let meta = publication(db).map_err(persistence)?;
    if revision != meta.catalog_revision || generation != meta.policy_generation {
        return Err(ContractError::StaleRevision);
    }
    Ok(action)
}
/// Floors are the first available IDs. Decimal JSON can represent i64::MAX + 1.
#[derive(Clone, Copy)]
enum IdSpace {
    File,
    Group,
    Epoch,
}

impl IdSpace {
    fn key(self) -> &'static str {
        match self {
            Self::File => "monotonic_file_id_floor",
            Self::Group => "monotonic_group_id_floor",
            Self::Epoch => "monotonic_epoch_id_floor",
        }
    }

    fn floor(self, db: &Connection, include_history: bool) -> Result<u64, ContractError> {
        let saved: Option<String> = db
            .query_row(
                "SELECT effective_value_json FROM settings WHERE key=?",
                [self.key()],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        let history = include_history || saved.is_none();
        let saved = saved
            .map(|s| s.parse::<u64>().map_err(persistence))
            .transpose()?
            .unwrap_or(1);
        let sql = match (self, history) {
            (Self::File, false) => "SELECT max(file_id) FROM files",
            (Self::Group, false) => "SELECT max(group_id) FROM newsgroups",
            (Self::Epoch, false) => "SELECT max(epoch_id) FROM numbering_epochs",
            (Self::File, true) => "SELECT max(id) FROM (
                SELECT max(file_id) id FROM files UNION ALL SELECT max(file_id) FROM local_copies
                UNION ALL SELECT max(file_id) FROM selection_manifest_items
                UNION ALL SELECT max(file_id) FROM filesystem_operations
                UNION ALL SELECT max(file_id) FROM archive_entries
                UNION ALL SELECT max(target_id) FROM policy_rules WHERE target_kind='logical_file'
                UNION ALL SELECT max(CAST(json_extract(payload_json,'$.file_id') AS INTEGER))
                    FROM durable_jobs WHERE kind IN ('file_download','file_retrieve') AND json_valid(payload_json))",
            (Self::Group, true) => "SELECT max(id) FROM (
                SELECT max(group_id) id FROM newsgroups UNION ALL SELECT max(group_id) FROM numbering_epochs
                UNION ALL SELECT max(CAST(json_extract(payload_json,'$.group_id') AS INTEGER))
                    FROM durable_jobs WHERE kind='header_crawl' AND json_valid(payload_json))",
            (Self::Epoch, true) => "SELECT max(id) FROM (
                SELECT max(epoch_id) id FROM numbering_epochs UNION ALL SELECT max(epoch_id) FROM crawl_ranges
                UNION ALL SELECT max(CAST(json_extract(payload_json,'$.epoch_id') AS INTEGER))
                    FROM durable_jobs WHERE kind='header_crawl' AND json_valid(payload_json))",
        };
        let largest: Option<i64> = db.query_row(sql, [], |r| r.get(0)).map_err(persistence)?;
        let floor = saved.max(largest.unwrap_or(0).max(0) as u64 + 1);
        if history {
            self.persist(db, floor)?;
        }
        Ok(floor)
    }

    fn persist(self, db: &Connection, floor: u64) -> Result<(), ContractError> {
        db.execute("INSERT INTO settings(key,effective_value_json,updated_at_utc) VALUES(?,?,unixepoch())
            ON CONFLICT(key) DO UPDATE SET effective_value_json=excluded.effective_value_json,updated_at_utc=excluded.updated_at_utc
            WHERE settings.effective_value_json<>excluded.effective_value_json",params![self.key(),floor.to_string()]).map_err(persistence)?;
        Ok(())
    }

    fn allocate(self, db: &Connection) -> Result<i64, ContractError> {
        let floor = self.floor(db, false)?;
        let id = i64::try_from(floor).map_err(|_| persistence("catalog IDs exhausted"))?;
        self.persist(db, floor + 1)?;
        Ok(id)
    }
}

pub(crate) fn file_id_floor(db: &Connection) -> Result<u64, ContractError> {
    IdSpace::File.floor(db, false)
}

pub(crate) fn allocate_file_id(next: &mut u64) -> Result<FileId, ContractError> {
    let id = i64::try_from(*next).map_err(|_| persistence("file IDs exhausted"))?;
    *next += 1;
    Ok(FileId(id))
}

/// Called under the writer transaction after allocation or before deletion.
pub(crate) fn preserve_file_id_floor(db: &Connection) -> Result<(), ContractError> {
    IdSpace::File.persist(db, file_id_floor(db)?)
}

/// Preserve existing IDs even when the rows predate the normal allocator.
pub(super) fn preserve_group_epoch_floors(db: &Connection) -> Result<(), ContractError> {
    for space in [IdSpace::Group, IdSpace::Epoch] {
        space.persist(db, space.floor(db, false)?)?;
    }
    Ok(())
}

/// An existing group keeps its followed flag during crawl enrollment.
fn ensure_group_epoch(
    db: &Connection,
    endpoint: i64,
    name: &str,
    followed: Option<bool>,
) -> Result<(i64, i64), ContractError> {
    let existing: Option<i64> = db
        .query_row(
            "SELECT group_id FROM newsgroups WHERE group_name=?",
            [name],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?;
    let group = if let Some(id) = existing {
        if let Some(flag) = followed {
            let changed = db
                .execute(
                    "UPDATE newsgroups SET followed=?1 WHERE group_id=?2 AND followed<>?1",
                    params![flag, id],
                )
                .map_err(persistence)?;
            if changed > 0 {
                crate::policies::bump_catalog_revision(db)?;
            }
        }
        id
    } else {
        let id = IdSpace::Group.allocate(db)?;
        db.execute(
            "INSERT INTO newsgroups(group_id,group_name,followed) VALUES(?,?,?)",
            params![id, name, followed.unwrap_or(true)],
        )
        .map_err(persistence)?;
        crate::policies::bump_catalog_revision(db)?;
        id
    };
    let active: Option<i64> = db.query_row("SELECT epoch_id FROM numbering_epochs WHERE endpoint_id=? AND group_id=? AND status='active' ORDER BY epoch_seq DESC LIMIT 1",
        [endpoint,group], |r| r.get(0)).optional().map_err(persistence)?;
    if let Some(epoch) = active {
        return Ok((group, epoch));
    }
    let epoch = IdSpace::Epoch.allocate(db)?;
    db.execute("INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
        SELECT ?1,?2,?3,coalesce(max(epoch_seq),0)+1,'active',unixepoch() FROM numbering_epochs WHERE endpoint_id=?2 AND group_id=?3",
        [epoch,endpoint,group]).map_err(persistence)?;
    Ok((group, epoch))
}

fn checkpoint_passive(conn: &Connection) -> Result<CheckpointMetrics, ContractError> {
    conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
        Ok(CheckpointMetrics {
            busy: r.get(0)?,
            wal_frames: r.get(1)?,
            checkpointed_frames: r.get(2)?,
        })
    })
    .map_err(persistence)
}

fn crawl_speed_key(endpoint: ProviderEndpointId) -> String {
    format!("crawl_headers_per_second.{}", endpoint.get())
}

fn validate_bounds(lo: u64, hi: u64) -> Result<(), ContractError> {
    if lo == 0 || lo > hi || hi > i64::MAX as u64 {
        return Err(persistence("invalid crawl range bounds"));
    }
    Ok(())
}

// Replace exactly [lo,hi], retaining both outside fragments and their original retry timestamps.
pub(super) fn record_range(
    db: &Connection,
    epoch: EpochId,
    lo: i64,
    hi: i64,
    state: &str,
) -> Result<(), ContractError> {
    let mut q = db
        .prepare_cached(
            "SELECT range_id,range_start,range_end,state,updated_at_utc
        FROM crawl_ranges WHERE epoch_id=?1 AND range_end>=?2 AND range_start<=?3",
        )
        .map_err(persistence)?;
    let overlaps = q
        .query_map(params![epoch.get(), lo, hi], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(persistence)?;
    let mut insert = db.prepare_cached("INSERT INTO crawl_ranges(epoch_id,range_start,range_end,state,updated_at_utc) VALUES(?,?,?,?,?)").map_err(persistence)?;
    for (id, start, end, old_state, updated) in overlaps {
        db.prepare_cached("DELETE FROM crawl_ranges WHERE range_id=?")
            .and_then(|mut q| q.execute([id]))
            .map_err(persistence)?;
        if start < lo {
            insert
                .execute(params![epoch.get(), start, lo - 1, old_state, updated])
                .map_err(persistence)?;
        }
        if end > hi {
            insert
                .execute(params![epoch.get(), hi + 1, end, old_state, updated])
                .map_err(persistence)?;
        }
    }
    db.prepare_cached("INSERT INTO crawl_ranges(epoch_id,range_start,range_end,state,updated_at_utc) VALUES(?,?,?,?,unixepoch())")
        .and_then(|mut q| q.execute(params![epoch.get(),lo,hi,state])).map_err(persistence)?;
    Ok(())
}

fn coverage(
    db: &Connection,
    epoch: EpochId,
    low: u64,
    high: u64,
    include_leases: bool,
) -> Result<Vec<(u64, u64)>, ContractError> {
    let mut q = db.prepare_cached("SELECT range_start,range_end FROM crawl_ranges
        WHERE epoch_id=?1 AND state IN ('processed','unresolved','pruned') AND range_end>=?2 AND range_start<=?3
        UNION ALL SELECT range_start,range_end FROM crawl_range_leases
        WHERE ?4 AND epoch_id=?1 AND expires_at_utc>unixepoch() AND range_end>=?2 AND range_start<=?3
        ORDER BY 1,2").map_err(persistence)?;
    let mut merged: Vec<(u64, u64)> = Vec::new();
    let mut rows = q
        .query(params![
            epoch.get(),
            low as i64,
            high as i64,
            include_leases
        ])
        .map_err(persistence)?;
    while let Some(row) = rows.next().map_err(persistence)? {
        let lo = low.max(row.get::<_, i64>(0).map_err(persistence)? as u64);
        let hi = high.min(row.get::<_, i64>(1).map_err(persistence)? as u64);
        if let Some((_, end)) = merged.last_mut().filter(|(_, end)| lo <= *end + 1) {
            *end = (*end).max(hi);
        } else {
            merged.push((lo, hi));
        }
    }
    Ok(merged)
}

impl SqliteCatalog {
    pub fn open(catalog_dir: &Path) -> Result<Self, ContractError> {
        Self::open_with_config(catalog_dir, CatalogRuntimeConfig::default())
    }

    pub fn open_with_config(
        catalog_dir: &Path,
        config: CatalogRuntimeConfig,
    ) -> Result<Self, ContractError> {
        let mut handle = super::containment::open_configured_catalog(catalog_dir, &config)?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let empty: bool = tx
            .query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get(0)
            })
            .map_err(persistence)?;
        let mut current_version: i64 = if empty {
            0
        } else {
            tx.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |r| r.get(0),
            )
            .map_err(persistence)?
        };
        let migrations: [(i64, &str, &str); 11] = [
            (
                1,
                "0001_init",
                include_str!("../../../../migrations/0001_init.sql"),
            ),
            (
                2,
                "0002_durable_jobs",
                include_str!("../../../../migrations/0002_durable_jobs.sql"),
            ),
            (
                3,
                "0003_grouping_and_browsing",
                include_str!("../../../../migrations/0003_grouping_and_browsing.sql"),
            ),
            (
                4,
                "0004_complete_product",
                include_str!("../../../../migrations/0004_complete_product.sql"),
            ),
            (
                5,
                "0005_directory_facets_threading",
                include_str!("../../../../migrations/0005_directory_facets_threading.sql"),
            ),
            (
                6,
                "0006_file_segments_article_idx",
                include_str!("../../../../migrations/0006_file_segments_article_idx.sql"),
            ),
            (
                7,
                "0007_crawl_ingest_indexes",
                include_str!("../../../../migrations/0007_crawl_ingest_indexes.sql"),
            ),
            (
                8,
                "0008_unlimited_phase1",
                include_str!("../../../../migrations/0008_unlimited_phase1.sql"),
            ),
            (
                9,
                "0009_hybrid_cold_store",
                include_str!("../../../../migrations/0009_hybrid_cold_store.sql"),
            ),
            (
                12,
                "0012_downloads",
                include_str!("../../../../migrations/0012_downloads.sql"),
            ),
            (
                13,
                "0013_accounts_watches_presets",
                include_str!("../../../../migrations/0013_accounts_watches_presets.sql"),
            ),
        ];
        const MAX_SCHEMA_VERSION: i64 = 13;
        if current_version > MAX_SCHEMA_VERSION {
            return Err(persistence(format!(
                "database schema version {current_version} is newer than supported version {MAX_SCHEMA_VERSION}"
            )));
        }
        let upgrading_to_v5 = current_version < 5;
        for (version, name, sql) in migrations {
            if current_version < version {
                tx.execute_batch(sql).map_err(persistence)?;
                tx.execute(
                    "INSERT INTO schema_migrations VALUES (?1,?2,unixepoch())",
                    params![version, name],
                )
                .map_err(persistence)?;
                current_version = version;
            }
        }
        if upgrading_to_v5 {
            tx.execute("INSERT INTO settings(key,effective_value_json,updated_at_utc)
                SELECT 'legacy_file_job_retry_floor',CAST(coalesce(max(job_id),0) AS TEXT),unixepoch()
                FROM durable_jobs WHERE kind IN ('file_download','file_retrieve') AND state IN ('failed','cancelled')",[])
                .map_err(persistence)?;
        } else {
            // Interim v5 databases already allocated monotonic IDs. Keep their v5 jobs retryable.
            tx.execute(
                "INSERT OR IGNORE INTO settings(key,effective_value_json,updated_at_utc)
                VALUES('legacy_file_job_retry_floor','0',unixepoch())",
                [],
            )
            .map_err(persistence)?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS pending_local_deletions (
    managed_rel_path TEXT PRIMARY KEY,
    local_copy_id INTEGER,
    expected_blake3_hex TEXT NOT NULL,
    expected_size INTEGER NOT NULL CHECK (expected_size >= 0),
    created_at_utc INTEGER NOT NULL
) STRICT;",
            )
            .map_err(persistence)?;
        }
        // Early v5 builds stored only the file floor. Repair all three together
        // so legacy job history is scanned just once, under the migration lock.
        let seeded: bool = tx.query_row(
            "SELECT count(*)=3 FROM settings WHERE key IN ('monotonic_file_id_floor','monotonic_group_id_floor','monotonic_epoch_id_floor')",
            [], |r|r.get(0)).map_err(persistence)?;
        if upgrading_to_v5 || !seeded {
            for space in [IdSpace::File, IdSpace::Group, IdSpace::Epoch] {
                space.floor(&tx, true)?;
            }
        }
        publication(&tx).map_err(persistence)?;
        super::threaded::initialize_thread_revisions(&tx).map_err(persistence)?;
        let thread_revisions = ThreadRevisionState::read(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(Self {
            handle: Mutex::new(handle),
            thread_revisions: Mutex::new(Some(thread_revisions)),
            catalog_dir: catalog_dir.to_owned(),
            reader_slots: Mutex::new((0..config.read_pool_size).map(|_| None).collect()),
            reader_available: Condvar::new(),
            config,
        })
    }

    pub fn open_dedicated_read_connection(&self) -> Result<Connection, ContractError> {
        open_contained_read_connection(&self.catalog_dir, &self.config)
    }

    pub fn checkout_reader(&self) -> Result<PooledReader<'_>, ContractError> {
        let slots = self
            .reader_slots
            .lock()
            .map_err(|_| persistence("reader pool poisoned"))?;
        let mut slots = self
            .reader_available
            .wait_while(slots, |s| s.is_empty())
            .map_err(|_| persistence("reader pool poisoned"))?;
        let conn = slots.pop().expect("available reader slot");
        drop(slots);
        // The guard returns the capacity even if opening the connection fails.
        let mut reader = PooledReader {
            catalog: self,
            conn,
        };
        if reader.conn.is_none() {
            reader.conn = Some(self.open_dedicated_read_connection()?);
        }
        Ok(reader)
    }

    pub fn with_reader<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, ContractError>,
    ) -> Result<T, ContractError> {
        let reader = self.checkout_reader()?;
        f(&reader)
    }

    pub(super) fn thread_revisions_allow(&self, cursor_revision: i64, revision: i64) -> bool {
        self.thread_revisions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|state| state.revision == revision && state.floor <= cursor_revision)
    }

    pub(crate) fn lock(&self) -> Result<CatalogWriter<'_>, ContractError> {
        let handle = self
            .handle
            .lock()
            .map_err(|_| persistence("catalog lock poisoned"))?;
        let initial_changes = handle
            .conn
            .is_autocommit()
            .then(|| handle.conn.total_changes());
        Ok(CatalogWriter {
            handle,
            thread_revisions: &self.thread_revisions,
            initial_changes,
        })
    }

    /// One passive attempt. Readers may leave frames outstanding for the next maintenance cycle.
    pub fn checkpoint_passive(&self) -> Result<CheckpointMetrics, ContractError> {
        checkpoint_passive(&self.lock()?.conn)
    }

    /// Check outstanding WAL frames without performing any checkpoint work below the threshold.
    pub fn passive_checkpoint_if_needed(
        &self,
        wal_frame_threshold: i64,
    ) -> Result<Option<CheckpointMetrics>, ContractError> {
        if wal_frame_threshold < 0 {
            return Err(persistence("negative WAL checkpoint threshold"));
        }
        let handle = self.lock()?;
        let outstanding: i64 = handle
            .conn
            .query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |r| {
                Ok(r.get::<_, i64>(1)? - r.get::<_, i64>(2)?)
            })
            .map_err(persistence)?;
        if outstanding < wal_frame_threshold {
            return Ok(None);
        }
        checkpoint_passive(&handle.conn).map(Some)
    }

    pub fn check_ingest_disk_reserve(
        &self,
        min_free_bytes: u64,
        incoming_bytes: u64,
    ) -> Result<(), ContractError> {
        let (_, free) = crate::storage::lifecycle::volume_space(&self.catalog_dir)?;
        // Allow one copy in the DB and one in the WAL, plus its header and frame overhead.
        let required = u128::from(min_free_bytes)
            + 2 * u128::from(incoming_bytes)
            + u128::from(incoming_bytes.div_ceil(4096)) * 24
            + 32;
        if u128::from(free) < required {
            return Err(persistence(format!(
                "catalog volume has {free} bytes free; ingest requires {required} including reserve"
            )));
        }
        Ok(())
    }

    /// Bytes the catalog holds now, without pages waiting to be reused.
    pub fn catalog_bytes(&self) -> Result<u64, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT (page_count - freelist_count) * page_size
                 FROM pragma_page_count, pragma_freelist_count, pragma_page_size",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|bytes| bytes.max(0) as u64)
            .map_err(persistence)
    }

    /// Headers per second that crawls from this provider reached lately.
    pub fn crawl_speed(&self, endpoint: ProviderEndpointId) -> Result<Option<u64>, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT CAST(effective_value_json AS INTEGER) FROM settings WHERE key=?",
                [crawl_speed_key(endpoint)],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(persistence)
        })
        .map(|speed| speed.and_then(|n| u64::try_from(n).ok()).filter(|&n| n > 0))
    }

    /// Remember the speed of a crawl, averaged with what earlier ones reached.
    pub fn record_crawl_speed(
        &self,
        endpoint: ProviderEndpointId,
        per_second: u64,
    ) -> Result<(), ContractError> {
        let known = self.crawl_speed(endpoint)?;
        let speed = known
            .map_or(per_second, |old| old.midpoint(per_second))
            .max(1);
        self.lock()?
            .conn
            .execute(
                "INSERT INTO settings(key,effective_value_json,updated_at_utc) VALUES(?1,?2,unixepoch())
                 ON CONFLICT(key) DO UPDATE SET effective_value_json=?2,updated_at_utc=unixepoch()",
                params![crawl_speed_key(endpoint), speed.to_string()],
            )
            .map(|_| ())
            .map_err(persistence)
    }

    /// Free bytes on the volume that holds the catalog.
    pub fn volume_free_bytes(&self) -> Result<u64, ContractError> {
        Ok(crate::storage::lifecycle::volume_space(&self.catalog_dir)?.1)
    }

    /// The numbering epoch in use for a group at one provider, if it was ever followed.
    pub fn active_epoch(
        &self,
        endpoint_id: ProviderEndpointId,
        group_name: &str,
    ) -> Result<Option<EpochId>, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT e.epoch_id FROM numbering_epochs e JOIN newsgroups g USING(group_id)
                 WHERE e.endpoint_id=? AND g.group_name=? AND e.status='active'
                 ORDER BY e.epoch_seq DESC LIMIT 1",
                params![endpoint_id.get(), group_name],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)
        })
        .map(|id| id.and_then(EpochId::new))
    }

    /// Actual allocated B-tree bytes, including indexes and FTS shadow tables.
    pub fn dbstat_bytes(&self) -> Result<Vec<(String, u64)>, ContractError> {
        let handle = self.lock()?;
        handle
            .conn
            .prepare("SELECT name,sum(pgsize) FROM dbstat GROUP BY name ORDER BY name")
            .and_then(|mut stmt| {
                stmt.query_map([], |r| {
                    let name: String = r.get(0)?;
                    let bytes: i64 = r.get(1)?;
                    Ok((name, u64::try_from(bytes).unwrap_or(0)))
                })?
                .collect()
            })
            .map_err(persistence)
    }

    pub fn runtime_info(&self) -> Result<SqliteRuntimeInfo, ContractError> {
        Ok(self.lock()?.runtime.clone())
    }

    /// Idempotently enrolls a provider endpoint, newsgroup, and active epoch for ingestion.
    pub fn ensure_provider_group_epoch(
        &self,
        provider_name: &str,
        host: &str,
        port: u16,
        group_name: &str,
    ) -> Result<(ProviderEndpointId, GroupId, EpochId), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;

        let endpoint_raw: i64 = match tx
            .query_row(
                "SELECT endpoint_id FROM provider_endpoints WHERE name=?1 AND host=?2 AND port=?3 LIMIT 1",
                params![provider_name, host, i64::from(port)],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?
        {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO provider_endpoints(name,host,port,tls_mode,role,max_connections)
                     VALUES(?1,?2,?3,'implicit_tls','primary',4)",
                    params![provider_name, host, i64::from(port)],
                )
                .map_err(persistence)?;
                tx.last_insert_rowid()
            }
        };

        let (group_raw, epoch_raw) = ensure_group_epoch(&tx, endpoint_raw, group_name, None)?;
        tx.commit().map_err(persistence)?;
        Ok((
            ProviderEndpointId::new(endpoint_raw)
                .ok_or_else(|| persistence("invalid endpoint_id"))?,
            GroupId::new(group_raw).ok_or_else(|| persistence("invalid group_id"))?,
            EpochId::new(epoch_raw).ok_or_else(|| persistence("invalid epoch_id"))?,
        ))
    }

    /// Persists an enabled personal `block` rule on `file_id` and advances `policy_generation`.
    pub fn record_personal_block(
        &self,
        file_id: FileId,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        tx.execute(
            "INSERT INTO policy_rules(axis,target_kind,target_id,enabled,rule_revision)
             SELECT 'block','logical_file',?1,1,1
             WHERE NOT EXISTS (
                 SELECT 1 FROM policy_rules
                 WHERE axis='block' AND target_kind='logical_file' AND target_id=?1 AND enabled=1
             )",
            [file_id.get()],
        )
        .map_err(persistence)?;
        tx.execute(
            "UPDATE catalog_meta SET policy_generation=policy_generation+1 WHERE id=1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(meta)
    }

    pub fn list_blocked_file_ids(&self) -> Result<Vec<FileId>, ContractError> {
        crate::policies::PolicyEngine(self).list_effective_blocked_file_ids()
    }

    /// Freezes a deduplicated canonical set of `file_ids` into `selection_manifests`.
    pub fn create_selection_manifest(
        &self,
        action_kind: &str,
        file_ids: &[FileId],
    ) -> Result<(i64, String, QueryPublicationMeta), ContractError> {
        let (id, digest, meta, _) = self.create_selection_summary(action_kind, file_ids)?;
        Ok((id, digest, meta))
    }

    pub fn create_selection_summary(
        &self,
        action_kind: &str,
        file_ids: &[FileId],
    ) -> Result<(i64, String, QueryPublicationMeta, SelectionStats), ContractError> {
        if action_kind.is_empty() {
            return Err(ContractError::InvalidQuery("empty action_kind".into()));
        }
        let mut sorted: Vec<i64> = file_ids.iter().map(|id| id.get()).collect();
        sorted.sort_unstable();
        sorted.dedup();

        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;

        let mut stats = SelectionStats::default();
        let mut eligible = Vec::new();
        for id in sorted {
            let permissions = crate::policies::evaluate_permissions(&tx, FileId(id))?;
            if !permissions.retrievable {
                stats.excluded_blocked_count += 1;
                continue;
            }
            if !permissions.visible {
                stats.excluded_hidden_count += 1;
                continue;
            }
            let size: Option<i64> = tx
                .query_row("SELECT known_bytes FROM files WHERE file_id=?", [id], |r| {
                    r.get(0)
                })
                .map_err(persistence)?;
            if let Some(size) = size {
                stats.known_bytes = stats
                    .known_bytes
                    .checked_add(size as u64)
                    .ok_or_else(|| persistence("selection size overflow"))?;
            } else {
                stats.unknown_size_count += 1;
            }
            eligible.push(id);
        }
        let sorted = eligible;
        let mut hasher = blake3::Hasher::new();
        hasher.update(action_kind.as_bytes());
        hasher.update(&[0]);
        for id in &sorted {
            hasher.update(&id.to_le_bytes());
        }
        let digest_hex = hasher.finalize().to_hex().to_string();

        let meta = publication(&tx).map_err(persistence)?;
        tx.execute(
            "INSERT INTO selection_manifests(digest_hex,action_kind,catalog_revision,policy_generation,created_at_utc)
             VALUES(?1,?2,?3,?4,unixepoch())",
            params![digest_hex, action_kind, meta.catalog_revision, meta.policy_generation],
        )
        .map_err(persistence)?;
        let manifest_id = tx.last_insert_rowid();
        {
            let mut stmt = tx
                .prepare("INSERT INTO selection_manifest_items(manifest_id,file_id) VALUES(?1,?2)")
                .map_err(persistence)?;
            for id in &sorted {
                stmt.execute(params![manifest_id, id])
                    .map_err(persistence)?;
            }
        }
        tx.commit().map_err(persistence)?;
        Ok((manifest_id, digest_hex, meta, stats))
    }

    pub fn selection_action(&self, id: i64) -> Result<Option<String>, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT action_kind FROM selection_manifests WHERE manifest_id=?",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)
    }

    pub fn list_selection_manifest_items(
        &self,
        manifest_id: i64,
    ) -> Result<Vec<FileId>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT file_id FROM selection_manifest_items WHERE manifest_id=?1 ORDER BY file_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([manifest_id], |r| r.get::<_, i64>(0))
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(
                FileId::new(row.map_err(persistence)?)
                    .ok_or_else(|| persistence("invalid file_id in manifest"))?,
            );
        }
        Ok(out)
    }

    pub fn upsert_set_with_members(
        &self,
        set_id: SetId,
        title: &str,
        content_type: ContentType,
        members: &[(MembershipId, FileId, i64)],
    ) -> Result<(), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let rev = publication(&tx).map_err(persistence)?.catalog_revision;
        tx.execute(
            "INSERT INTO sets(set_id,title,content_type,set_tag,created_revision)
             VALUES(?1,?2,?3,NULL,?4)
             ON CONFLICT(set_id) DO UPDATE SET title=excluded.title",
            params![set_id.0, title, content_type_name(content_type), rev],
        )
        .map_err(persistence)?;
        for (mid, fid, ordinal) in members {
            tx.execute(
                "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin)
                 VALUES(?1,?2,?3,?4,'inferred')
                 ON CONFLICT(set_id,file_id) DO NOTHING",
                params![mid.get(), set_id.0, fid.get(), ordinal],
            )
            .map_err(persistence)?;
        }
        tx.commit().map_err(persistence)
    }

    pub fn record_publishing_intent(
        &self,
        op_id: &str,
        file_id: FileId,
        dest_rel_path: &str,
        payload: &[u8],
        dev_or_vol: &str,
        ino_or_file_id: &str,
    ) -> Result<(), ContractError> {
        let expected_blake3_hex = blake3::hash(payload).to_hex().to_string();
        let expected_size = i64::try_from(payload.len()).map_err(persistence)?;
        self.lock()?
            .conn
            .execute(
                "INSERT INTO filesystem_operations
                 (op_id,file_id,staging_rel_path,dest_root_kind,dest_rel_path,expected_blake3_hex,expected_size,staged_dev_or_vol,staged_ino_or_file_id,state,updated_at_utc)
                 VALUES (?1,?2,?3,'downloads',?4,?5,?6,?7,?8,'publishing',1)",
                params![
                    op_id,
                    file_id.get(),
                    format!(".inflight/{op_id}"),
                    dest_rel_path,
                    expected_blake3_hex,
                    expected_size,
                    dev_or_vol,
                    ino_or_file_id,
                ],
            )
            .map_err(persistence)?;
        Ok(())
    }

    pub fn count_local_copies_matching(&self, like_pattern: &str) -> Result<i64, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT COUNT(*) FROM local_copies WHERE managed_rel_path LIKE ?1",
                [like_pattern],
                |r| r.get(0),
            )
            .map_err(persistence)
    }

    pub fn upsert_provider_endpoint(
        &self,
        endpoint_id: Option<ProviderEndpointId>,
        input: &ProviderEndpointInput,
    ) -> Result<ProviderEndpointRow, ContractError> {
        let name = input.name.trim();
        let host = input.host.trim();
        if name.is_empty()
            || name.chars().count() > 128
            || host.is_empty()
            || host.len() > 253
            || host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "/\\?#@".contains(c))
            || (host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err())
            || input.port == 0
            || input.max_connections > 64
            || !matches!(input.tls_mode.as_str(), "implicit_tls" | "starttls")
            || !matches!(input.role.as_str(), "primary" | "fill" | "disabled")
        {
            return Err(ContractError::InvalidQuery(
                "invalid provider endpoint".into(),
            ));
        }
        let handle = self.lock()?;
        let endpoint_id = if let Some(id) = endpoint_id {
            let changed = handle
                .conn
                .execute(
                    "UPDATE provider_endpoints SET name=?1,host=?2,port=?3,tls_mode=?4,role=?5,
                 max_connections=?6,config_generation=config_generation+1 WHERE endpoint_id=?7",
                    params![
                        name,
                        host,
                        input.port,
                        input.tls_mode,
                        input.role,
                        input.max_connections,
                        id.get()
                    ],
                )
                .map_err(persistence)?;
            if changed == 0 {
                return Err(ContractError::InvalidQuery(
                    "provider endpoint not found".into(),
                ));
            }
            id
        } else {
            handle.conn.execute(
                "INSERT INTO provider_endpoints(name,host,port,tls_mode,role,max_connections,config_generation)
                 VALUES(?1,?2,?3,?4,?5,?6,1)",
                params![name, host, input.port, input.tls_mode, input.role, input.max_connections]
            ).map_err(persistence)?;
            ProviderEndpointId::new(handle.conn.last_insert_rowid())
                .ok_or_else(|| persistence("invalid endpoint_id"))?
        };
        Ok(ProviderEndpointRow {
            endpoint_id,
            name: name.into(),
            host: host.into(),
            port: input.port,
            tls_mode: input.tls_mode.clone(),
            role: input.role.clone(),
            max_connections: input.max_connections,
        })
    }

    pub fn delete_provider_endpoint(
        &self,
        endpoint_id: ProviderEndpointId,
    ) -> Result<ProviderDeleteOutcome, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let ids = [endpoint_id.get()];
        let in_use: Option<bool> = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM numbering_epochs WHERE endpoint_id=?1)
             FROM provider_endpoints WHERE endpoint_id=?1",
                ids,
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        let outcome = match in_use {
            None => ProviderDeleteOutcome::NotFound,
            Some(false) => {
                tx.execute("DELETE FROM provider_endpoints WHERE endpoint_id=?1", ids)
                    .map_err(persistence)?;
                ProviderDeleteOutcome::Deleted
            }
            Some(true) => {
                tx.execute(
                    "UPDATE provider_endpoints SET role='disabled',max_connections=0,
                            config_generation=config_generation+1 WHERE endpoint_id=?1",
                    ids,
                )
                .map_err(persistence)?;
                ProviderDeleteOutcome::DisabledInUse
            }
        };
        tx.commit().map_err(persistence)?;
        Ok(outcome)
    }

    pub fn ensure_followed_newsgroup(
        &self,
        endpoint_id: ProviderEndpointId,
        group_name: &str,
        followed: bool,
    ) -> Result<(GroupId, EpochId), ContractError> {
        let name = group_name.trim();
        if name.is_empty()
            || name.len() > 255
            || name.starts_with('.')
            || name.ends_with('.')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
        {
            return Err(ContractError::InvalidQuery("invalid newsgroup name".into()));
        }
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let id = endpoint_id.get();
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM provider_endpoints WHERE endpoint_id=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        if !exists {
            return Err(ContractError::InvalidQuery(
                "provider endpoint not found".into(),
            ));
        }
        let (group, epoch) = ensure_group_epoch(&tx, id, name, Some(followed))?;
        tx.commit().map_err(persistence)?;
        Ok((
            GroupId::new(group).ok_or_else(|| persistence("invalid group_id"))?,
            EpochId::new(epoch).ok_or_else(|| persistence("invalid epoch_id"))?,
        ))
    }

    pub fn list_provider_endpoints(&self) -> Result<Vec<ProviderEndpointRow>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT endpoint_id,name,host,port,tls_mode,role,max_connections
                 FROM provider_endpoints ORDER BY endpoint_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, host, port, tls_mode, role, max_conn) = row.map_err(persistence)?;
            out.push(ProviderEndpointRow {
                endpoint_id: ProviderEndpointId::new(id)
                    .ok_or_else(|| persistence("invalid endpoint_id"))?,
                name,
                host,
                port: u16::try_from(port).map_err(persistence)?,
                tls_mode,
                role,
                max_connections: u32::try_from(max_conn).map_err(persistence)?,
            });
        }
        Ok(out)
    }

    pub fn list_newsgroups(&self) -> Result<Vec<NewsgroupRow>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare("SELECT group_id,group_name,followed FROM newsgroups ORDER BY group_id")
            .map_err(persistence)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? != 0,
                ))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, group_name, followed) = row.map_err(persistence)?;
            out.push(NewsgroupRow {
                group_id: GroupId::new(id).ok_or_else(|| persistence("invalid group_id"))?,
                group_name,
                followed,
            });
        }
        Ok(out)
    }

    pub fn list_unresolved_ranges(
        &self,
        epoch_id: EpochId,
        limit: usize,
    ) -> Result<Vec<(u64, u64)>, ContractError> {
        let limit_i64 = i64::try_from(limit).map_err(persistence)?;
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT range_start, range_end
                 FROM crawl_ranges
                 WHERE epoch_id=?1 AND state='unresolved'
                 ORDER BY updated_at_utc ASC, range_start ASC
                 LIMIT ?2",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map(params![epoch_id.get(), limit_i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (lo, hi) = row.map_err(persistence)?;
            out.push((
                u64::try_from(lo).map_err(persistence)?,
                u64::try_from(hi).map_err(persistence)?,
            ));
        }
        Ok(out)
    }

    pub fn mark_unresolved_range_pruned(
        &self,
        epoch_id: EpochId,
        range_start: u64,
        range_end: u64,
    ) -> Result<(), ContractError> {
        let lo = i64::try_from(range_start).map_err(persistence)?;
        let hi = i64::try_from(range_end).map_err(persistence)?;
        self.lock()?
            .conn
            .execute(
                "UPDATE crawl_ranges
                 SET state='pruned', updated_at_utc=unixepoch()
                 WHERE epoch_id=?1 AND range_start=?2 AND range_end=?3 AND state='unresolved'",
                params![epoch_id.get(), lo, hi],
            )
            .map_err(persistence)?;
        Ok(())
    }

    pub fn covered_ranges(
        &self,
        epoch_id: EpochId,
        window_start: u64,
        window_end: u64,
    ) -> Result<Vec<(u64, u64)>, ContractError> {
        validate_bounds(window_start, window_end)?;
        self.with_reader(|db| coverage(db, epoch_id, window_start, window_end, false))
    }

    pub fn plan_missing_forward_ranges(
        &self,
        epoch_id: EpochId,
        low: u64,
        high: u64,
        chunk_size: u64,
        max_chunks: usize,
    ) -> Result<Vec<(u64, u64)>, ContractError> {
        validate_bounds(low, high)?;
        if chunk_size == 0 {
            return Err(persistence("crawl chunk size must be positive"));
        }
        let occupied = self.with_reader(|db| coverage(db, epoch_id, low, high, true))?;
        let mut chunks = Vec::new();
        let mut cursor = low;
        for (start, end) in occupied.into_iter().chain([(high + 1, high)]) {
            while cursor < start {
                if chunks.len() == max_chunks {
                    return Ok(chunks);
                }
                let last = cursor.saturating_add(chunk_size - 1).min(start - 1);
                chunks.push((cursor, last));
                cursor = last + 1;
            }
            cursor = end + 1;
        }
        Ok(chunks)
    }

    pub fn plan_backward_ranges(
        &self,
        epoch_id: EpochId,
        low: u64,
        high: u64,
        count: u64,
        chunk_size: u64,
    ) -> Result<Vec<(u64, u64)>, ContractError> {
        validate_bounds(low, high)?;
        if chunk_size == 0 {
            return Err(persistence("crawl chunk size must be positive"));
        }
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        // Older gaps count as history too, so start below the newest record.
        let newest: Option<i64> = tx
            .query_row(
                "SELECT max(range_end) FROM crawl_ranges WHERE epoch_id=?",
                [epoch_id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        let mut cursor = high.min(newest.map_or(high, |n| n as u64));
        let mut chunks = Vec::new();
        if cursor >= low && count > 0 {
            let occupied = coverage(&tx, epoch_id, low, cursor, true)?;
            let mut remaining = count;
            for (start, end) in occupied.into_iter().rev().chain([(low, low - 1)]) {
                while cursor > end && remaining > 0 {
                    let len = remaining.min(chunk_size).min(cursor - end);
                    chunks.push((cursor + 1 - len, cursor));
                    cursor -= len;
                    remaining -= len;
                }
                if remaining == 0 {
                    break;
                }
                cursor = start - 1;
            }
        }
        tx.commit().map_err(persistence)?;
        Ok(chunks)
    }

    pub fn claim_crawl_lease(
        &self,
        epoch_id: EpochId,
        start: u64,
        end: u64,
        owner: &str,
        ttl_secs: i64,
    ) -> Result<bool, ContractError> {
        validate_bounds(start, end)?;
        if ttl_secs <= 0 || owner.trim().is_empty() {
            return Err(persistence("invalid crawl lease owner or TTL"));
        }
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        tx.execute(
            "DELETE FROM crawl_range_leases WHERE epoch_id=? AND expires_at_utc<=unixepoch()",
            [epoch_id.get()],
        )
        .map_err(persistence)?;
        let claimed = tx.execute("INSERT INTO crawl_range_leases(epoch_id,range_start,range_end,owner_token,expires_at_utc)
            SELECT ?1,?2,?3,?4,unixepoch()+?5 WHERE NOT EXISTS (
                SELECT 1 FROM crawl_range_leases WHERE epoch_id=?1 AND range_end>=?2 AND range_start<=?3)",
            params![epoch_id.get(), start as i64, end as i64, owner, ttl_secs]).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(claimed != 0)
    }

    pub fn release_crawl_lease(
        &self,
        epoch_id: EpochId,
        start: u64,
        end: u64,
        owner: &str,
    ) -> Result<bool, ContractError> {
        validate_bounds(start, end)?;
        let removed = self.lock()?.conn.execute("DELETE FROM crawl_range_leases WHERE epoch_id=? AND range_start=? AND range_end=? AND owner_token=?",
            params![epoch_id.get(), start as i64, end as i64,owner]).map_err(persistence)?;
        Ok(removed != 0)
    }

    /// Return the number of redundant rows removed. Keep the oldest retry timestamp in each interval.
    pub fn coalesce_adjacent_crawl_ranges(
        &self,
        epoch_id: EpochId,
    ) -> Result<usize, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        // Running MAX (rather than LAG) also joins intervals nested inside longer ranges.
        let groups = tx.prepare("WITH ends AS (
                SELECT *,max(range_end) OVER (PARTITION BY state ORDER BY range_start,range_id ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING) prev
                FROM crawl_ranges WHERE epoch_id=?),
            islands AS (SELECT *,sum(CASE WHEN prev IS NULL OR range_start-1>prev THEN 1 ELSE 0 END)
                OVER (PARTITION BY state ORDER BY range_start,range_id) island FROM ends)
            SELECT state,min(range_id),min(range_start),max(range_end),min(updated_at_utc) FROM islands
            GROUP BY state,island HAVING count(*)>1")
            .and_then(|mut q| q.query_map([epoch_id.get()], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()).map_err(persistence)?;
        let mut removed = 0;
        for (state, id, lo, hi, updated) in groups {
            removed += tx.execute("DELETE FROM crawl_ranges WHERE epoch_id=?1 AND state=?2 AND range_start BETWEEN ?3 AND ?4 AND range_id<>?5", params![epoch_id.get(),state,lo,hi,id]).map_err(persistence)?;
            tx.execute("UPDATE crawl_ranges SET range_start=?,range_end=?,updated_at_utc=? WHERE range_id=?",params![lo,hi,updated,id]).map_err(persistence)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(removed)
    }

    pub fn next_new_crawl_start(&self, epoch_id: EpochId) -> Result<Option<u64>, ContractError> {
        let max_hi: Option<i64> = self
            .lock()?
            .conn
            .query_row(
                "SELECT MAX(range_end) FROM crawl_ranges
                 WHERE epoch_id=?1 AND state IN ('processed','unresolved','pruned')",
                [epoch_id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        max_hi
            .map(|hi| {
                u64::try_from(hi)
                    .map(|v| v.saturating_add(1))
                    .map_err(persistence)
            })
            .transpose()
    }

    pub fn ingest_crawl_batch(
        &self,
        epoch_id: EpochId,
        range_start: u64,
        range_end: u64,
        range_state: &str,
        candidates: &[CrawlCandidate],
    ) -> Result<IngestCounts, ContractError> {
        self.ingest_crawl_subranges(
            epoch_id,
            &[(range_start, range_end, range_state)],
            candidates,
        )
    }

    pub fn ingest_crawl_subranges(
        &self,
        epoch_id: EpochId,
        subranges: &[(u64, u64, &str)],
        candidates: &[CrawlCandidate],
    ) -> Result<IngestCounts, ContractError> {
        if candidates.len() > MAX_INGEST_BATCH {
            return Err(persistence(format!(
                "ingest batch exceeds {MAX_INGEST_BATCH} observations"
            )));
        }
        let mut ranges = subranges.to_vec();
        ranges.sort_unstable_by_key(|r| r.0);
        let mut previous_end = 0;
        for &(lo, hi, state) in &ranges {
            validate_bounds(lo, hi)?;
            if lo <= previous_end
                || !matches!(
                    state,
                    "unscanned" | "partial" | "processed" | "unresolved" | "pruned"
                )
            {
                return Err(persistence(
                    "overlapping subranges or unknown crawl range state",
                ));
            }
            previous_end = hi;
        }
        for candidate in candidates {
            let n = u64::try_from(candidate.article_number).map_err(persistence)?;
            if !ranges
                .get(ranges.partition_point(|r| r.1 < n))
                .is_some_and(|r| r.0 <= n)
            {
                return Err(persistence("article outside recorded crawl subranges"));
            }
        }
        let mut handle = self.lock()?;
        let header_bytes: u64 = candidates
            .iter()
            .map(|r| {
                estimated_header_bytes(
                    &r.raw_subject,
                    r.message_id.as_deref(),
                    r.sender.as_deref(),
                    r.filename.as_deref(),
                ) + r.base_subject.len() as u64
            })
            .sum();
        self.check_ingest_disk_reserve(
            self.config.min_free_bytes,
            header_bytes.saturating_add(128 * ranges.len() as u64),
        )?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let revision = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        let mut next_file_id = file_id_floor(&tx)?;
        let mut counts = IngestCounts::default();
        let mut cache = BatchCache::default();
        let mut replays = std::collections::HashMap::new();
        for cand in candidates {
            let norm_subject = cand.base_subject.to_lowercase();
            let norm_sender = cand.sender.as_deref().map(str::to_lowercase);

            // Replay the stored byte range because NNTP OVER byte counts are advisory
            // (RFC 3977 section 8.3.2).
            let replay_key = (cand.article_number, cand.part_number);
            let existing_replay = match replays.get(&replay_key) {
                Some(stored) => Some(*stored),
                None => tx
                    .prepare_cached(
                        "SELECT fs.file_id, fs.range_start, fs.range_end
                     FROM article_locations al
                     JOIN file_segments fs ON fs.article_id = al.article_id
                     WHERE al.epoch_id = ?1
                       AND al.article_number = ?2
                       AND fs.variant_id = 1
                       AND fs.part_number = ?3
                     ORDER BY fs.segment_id
                     LIMIT 1",
                    )
                    .and_then(|mut q| {
                        q.query_row(
                            params![epoch_id.get(), cand.article_number, cand.part_number],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()
                    })
                    .map_err(persistence)?,
            };

            let (file_id, range_start_val, range_end_val) =
                if let Some((fid, rs, re)) = existing_replay {
                    (
                        FileId::new(fid).ok_or_else(|| persistence("invalid file_id"))?,
                        rs,
                        re,
                    )
                } else if cand.total_parts > 1 {
                    let (query, key) = match cand.filename.as_deref() {
                        Some(filename) => (MATCH_MULTIPART_FILENAME, filename),
                        None => (MATCH_MULTIPART_SUBJECT, norm_subject.as_str()),
                    };
                    let matched: Option<i64> = tx
                        .prepare_cached(query)
                        .and_then(|mut q| {
                            q.query_row(
                                params![
                                    epoch_id.get(),
                                    key,
                                    norm_sender.as_deref(),
                                    cand.part_number
                                ],
                                |r| r.get(0),
                            )
                            .optional()
                        })
                        .map_err(persistence)?;
                    let file_id = if let Some(fid) = matched {
                        FileId::new(fid).ok_or_else(|| persistence("invalid file_id"))?
                    } else {
                        allocate_file_id(&mut next_file_id)?
                    };
                    (file_id, cand.range_start, cand.range_end)
                } else {
                    (
                        allocate_file_id(&mut next_file_id)?,
                        cand.range_start,
                        cand.range_end,
                    )
                };

            let record = IngestRecord {
                message_id: cand.message_id.clone(),
                subject: cand.raw_subject.clone(),
                sender: cand.sender.clone(),
                post_date_utc: cand.post_date_utc,
                declared_bytes: cand.declared_bytes,
                epoch_id,
                article_number: cand.article_number,
                observed_at_utc: cand.observed_at_utc,
                file_id,
                filename: cand.filename.clone(),
                content_type: cand.content_type,
                known_bytes: (cand.total_parts == 1)
                    .then_some(cand.declared_bytes)
                    .flatten(),
                part_number: cand.part_number,
                range_start: range_start_val,
                range_end: range_end_val,
            };
            let before = tx.total_changes();
            cache.ingest_one(&tx, &record, revision, Some(&norm_subject))?;
            replays.insert(replay_key, (file_id.get(), range_start_val, range_end_val));
            if tx.total_changes() == before {
                counts.ignored += 1;
            } else {
                counts.inserted += 1;
            }
        }

        if counts.inserted > 0 {
            preserve_file_id_floor(&tx)?;
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
        }

        for (start, end, state) in ranges {
            record_range(&tx, epoch_id, start as i64, end as i64, state)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(counts)
    }

    /// The subject of the file's first article, exactly as it was posted.
    pub fn original_subject(&self, file_id: FileId) -> Result<Option<String>, ContractError> {
        use rusqlite::OptionalExtension;
        self.lock()?
            .conn
            .query_row(
                "SELECT a.raw_subject FROM file_segments s JOIN articles a USING(article_id)
                 WHERE s.file_id=?1 ORDER BY s.variant_id, s.part_number LIMIT 1",
                [file_id.get()],
                |row| row.get(0),
            )
            .optional()
            .map_err(persistence)
    }

    pub fn get_file_segments(&self, file_id: FileId) -> Result<Vec<FileSegmentRef>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT s.segment_id,a.message_id,s.part_number,s.range_start,s.range_end,s.variant_id,a.declared_bytes
                 FROM file_segments s
                 JOIN articles a ON a.article_id=s.article_id
                 WHERE s.file_id=?1 AND a.message_id IS NOT NULL
                 ORDER BY s.variant_id, s.part_number, s.segment_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([file_id.get()], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                ))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (segment_id, message_id, part_number, rs, re, variant_id, decl) =
                row.map_err(persistence)?;
            out.push(FileSegmentRef {
                segment_id,
                message_id,
                part_number,
                range_start: u64::try_from(rs).map_err(persistence)?,
                range_end: u64::try_from(re).map_err(persistence)?,
                variant_id,
                declared_bytes: decl
                    .map(|v| u64::try_from(v).map_err(persistence))
                    .transpose()?,
            });
        }
        Ok(out)
    }

    pub fn mark_file_reconstructed(
        &self,
        file_id: FileId,
        blake3_hex: &str,
        known_bytes: u64,
        completeness: &str,
        availability: &str,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let bytes_i64 = i64::try_from(known_bytes).map_err(persistence)?;
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let existing: Option<(Option<String>, String)> = tx
            .query_row(
                "SELECT blake3_hex, completeness FROM files WHERE file_id=?1",
                [file_id.get()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(persistence)?;
        let Some((existing_hash, existing_completeness)) = existing else {
            return Err(persistence(format!("unknown file_id {}", file_id.get())));
        };
        if existing_completeness == "structurally_complete"
            && existing_hash.as_deref().is_some_and(|h| h != blake3_hex)
        {
            return Err(persistence(format!(
                "integrity conflict for structurally_complete file_id {}: stored hash {} != {}",
                file_id.get(),
                existing_hash.as_deref().unwrap_or_default(),
                blake3_hex
            )));
        }
        let changed = tx
            .execute(
                "UPDATE files
                 SET blake3_hex=?2, known_bytes=?3, completeness=?4, availability=?5
                 WHERE file_id=?1",
                params![
                    file_id.get(),
                    blake3_hex,
                    bytes_i64,
                    completeness,
                    availability
                ],
            )
            .map_err(persistence)?;
        if changed == 0 {
            return Err(persistence(format!("unknown file_id {}", file_id.get())));
        }
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision=catalog_revision+1 WHERE id=1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(meta)
    }

    pub fn list_local_copies(&self) -> Result<Vec<LocalCopyRow>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle.conn.prepare(
            "SELECT local_copy_id, file_id, managed_rel_path, blake3_hex, byte_size, state, verified_at_utc
             FROM local_copies ORDER BY local_copy_id DESC"
        ).map_err(persistence)?;
        stmt.query_map([], LocalCopyRow::from_row)
            .map_err(persistence)?
            .collect::<rusqlite::Result<_>>()
            .map_err(persistence)
    }

    pub fn local_copies_of(&self, file_id: FileId) -> Result<Vec<LocalCopyRow>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle.conn.prepare_cached(
            "SELECT local_copy_id, file_id, managed_rel_path, blake3_hex, byte_size, state, verified_at_utc
             FROM local_copies WHERE file_id=? ORDER BY local_copy_id DESC"
        ).map_err(persistence)?;
        stmt.query_map([file_id.get()], LocalCopyRow::from_row)
            .map_err(persistence)?
            .collect::<rusqlite::Result<_>>()
            .map_err(persistence)
    }

    pub fn get_file_display_filename(
        &self,
        file_id: FileId,
    ) -> Result<Option<String>, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT display_filename FROM files WHERE file_id=?1",
                [file_id.get()],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(persistence)
    }

    pub fn get_local_copy_for_path(
        &self,
        file_id: FileId,
        managed_rel_path: &str,
    ) -> Result<Option<String>, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT managed_rel_path FROM local_copies
                 WHERE file_id=?1 AND managed_rel_path=?2 AND state='finalized'
                 LIMIT 1",
                params![file_id.get(), managed_rel_path],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)
    }
}
