use super::checkpoints::Checkpoints;
use super::ingest::{IngestCounts, MAX_INGEST_BATCH};
use super::pace::Pace;
use super::{
    Asker, CatalogRuntimeConfig, ContainedCatalogHandle, SqliteRuntimeInfo, aggregate,
    asker::{self, Wants},
    containment, content_type_name, open_contained_read_connection,
};
use crate::blocking;
use bindiggity_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, EpochId, FileId, GroupId, MembershipId,
    ProviderEndpointId, QueryPublicationMeta, SetId,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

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

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct SelectionStats {
    pub known_bytes: u64,
    pub unknown_size_count: usize,
    pub excluded_blocked_count: usize,
    pub excluded_hidden_count: usize,
}

fn integrity_conflict(file_id: FileId, stored: &str, found: &str) -> ContractError {
    persistence(format!(
        "integrity conflict for structurally_complete file_id {}: stored hash {stored} != {found}",
        file_id.get()
    ))
}

/// Metadata for a selection manifest including chunked staging progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestStatus {
    pub state: String,
    pub action_kind: String,
    pub catalog_revision: i64,
    pub policy_generation: i64,
    pub total_files: Option<i64>,
    pub progress_done: i64,
}

pub struct SqliteCatalog {
    /// Dropped before the writer, whose close copies the log and removes it.
    pub(super) checkpoints: Checkpoints,
    handle: Mutex<ContainedCatalogHandle>,
    /// Held by whoever gets the writer next. A crawl asks for the writer again right after giving
    /// it back, and without this it would often win against someone who has waited longer.
    next_writer: Mutex<()>,
    /// How many wait for the writer in `writer`.
    waiting_writers: AtomicUsize,
    /// Held by the long write that is next, see `lock_after_others`.
    next_long_write: Mutex<()>,
    write: Mutex<Option<Write>>,
    runtime: SqliteRuntimeInfo,
    thread_revisions: Mutex<Option<ThreadRevisionState>>,
    catalog_dir: PathBuf,
    pub(super) config: CatalogRuntimeConfig,
    readers: Mutex<Readers>,
    readers_changed: Condvar,
    pub(super) aggregates: super::aggregate::Aggregates,
    pub(super) posted_sizes: Arc<super::posted_size::PostedSizes>,
    pub(super) sender_dict: Arc<super::senders::SenderDictionary>,
    pub(super) file_index: Arc<super::file_index::FileIndex>,
    pub(super) post_counts_asked: super::post_counts::Asked,
    pub(super) directory: super::directory_list::DirectoryCache,
    pub opt_flags: Arc<super::resources::OptFlags>,
    pub memory_budget: Arc<super::resources::MemoryBudget>,
    pub scratch: Arc<super::resources::ScratchSpace>,
    pub telemetry: Arc<super::resources::ScanTelemetry>,
    /// Held while something writes a second copy of the whole catalog.
    copying: Mutex<()>,
    /// `WRITABLE`, `COMPACTING` or `CLOSED`.
    writing: AtomicU8,
    /// Only used while holding the writer.
    pub(crate) messages: super::message_index::Messages,
    /// How many headers of a crawl one write takes.
    pub(crate) crawl_pace: Pace,
    /// How many files one step of the grouping takes.
    pub(super) grouping_pace: Pace,
    /// How many file IDs one step takes that joins split files.
    pub(super) rejoin_pace: Pace,
    pub(super) nzb_pace: Pace,
    /// How many files with one random name can get their real one at a time.
    pub(super) content_pace: Pace,
    /// How many blocks of files one step stores in the index.
    pub(super) file_index_pace: Pace,
}

/// A write that keeps the others waiting for this long is worth a line in the log.
const LONG_WRITE: Duration = Duration::from_secs(5);
/// A read that keeps a connection of the pool for this long is worth a line in the log.
const LONG_READ: Duration = Duration::from_secs(30);
/// Requests leave this many connections of the pool to crawls, downloads and whatever else goes
/// on in the background. Otherwise slow pages could stop all of it, and nothing would end that.
const READERS_FOR_BACKGROUND: usize = 1;
const WRITABLE: u8 = 0;
const COMPACTING: u8 = 1;
/// The catalog could not be opened again after its file was replaced.
const CLOSED: u8 = 2;

/// Starts the message of every write that is refused while the catalog is compacted.
pub const CATALOG_BUSY: &str = "CatalogBusy";

struct Readers {
    /// One entry for each connection of the pool that nobody uses. `None` is opened on demand.
    idle: Vec<Option<Connection>>,
    /// The connections of the pool that someone uses.
    used: Vec<Arc<Use>>,
    /// Read connections outside the pool.
    dedicated: usize,
    /// New readers wait, because the catalog file is being replaced.
    held: bool,
}

/// What a connection of the pool is used for.
struct Use {
    since: Instant,
    place: &'static Location<'static>,
    interrupt: rusqlite::InterruptHandle,
    /// Someone waits for the answer, and can ask again.
    asked: bool,
    ended: AtomicBool,
}

/// No connection reads the catalog while this exists. Requests for one wait.
pub(super) struct ReadersClosed<'a>(&'a SqliteCatalog);

impl Drop for ReadersClosed<'_> {
    fn drop(&mut self) {
        self.0.readers().held = false;
        self.0.readers_changed.notify_all();
    }
}

/// Counts someone who waits for the writer.
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Every write is refused at once while this exists.
pub(crate) struct WritesRefused<'a>(&'a SqliteCatalog);

impl Drop for WritesRefused<'_> {
    fn drop(&mut self) {
        let _ = self.0.writing.compare_exchange(
            COMPACTING,
            WRITABLE,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

/// A read connection of its own, for work that is too long for the pool.
pub struct DedicatedReader<'a> {
    catalog: &'a SqliteCatalog,
    conn: Option<Connection>,
}

impl std::ops::Deref for DedicatedReader<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("open reader")
    }
}

impl std::ops::DerefMut for DedicatedReader<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("open reader")
    }
}

impl Drop for DedicatedReader<'_> {
    fn drop(&mut self) {
        drop(self.conn.take());
        self.catalog.readers().dedicated -= 1;
        self.catalog.readers_changed.notify_all();
    }
}

#[derive(Debug)]
pub(super) struct ThreadRevisionState {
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
    write: &'a Mutex<Option<Write>>,
}

/// A write that is going on now, and the place in the code that began it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Write {
    pub since: Instant,
    pub place: &'static Location<'static>,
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
        let write = self.write.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(Write { since, place }) = write
            && since.elapsed() >= LONG_WRITE
        {
            let ms = since.elapsed().as_millis();
            tracing::warn!(ms, %place, "a write kept all others waiting");
        }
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

/// Triggers stay off for the lifetime of this value, on this connection only.
/// For bulk writes, which then have to maintain `file_groups` themselves.
pub(super) struct WithoutTriggers<'a>(&'a Connection);

impl<'a> WithoutTriggers<'a> {
    pub fn new(db: &'a Connection) -> rusqlite::Result<Self> {
        db.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER,
            false,
        )?;
        Ok(Self(db))
    }
}

impl Drop for WithoutTriggers<'_> {
    fn drop(&mut self) {
        // Only an invalid option can fail, and `new` has just used the same one.
        let _ = self.0.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER,
            true,
        );
    }
}

/// An exclusive reader checkout. Interrupt handles should only be used during this checkout.
pub struct PooledReader<'a> {
    catalog: &'a SqliteCatalog,
    conn: Option<Connection>,
    /// Its queries stop when their asker leaves.
    watched: bool,
    used: Option<Arc<Use>>,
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
        let reusable = reusable.and_then(|mut conn| {
            let unwatched = !self.watched || conn.progress_handler(0, None::<fn() -> bool>).is_ok();
            unwatched.then_some(conn)
        });
        let mut readers = self.catalog.readers();
        // Under the same lock, so that whoever uses the connection next is not interrupted.
        let used = self.used.take();
        if let Some(used) = &used {
            readers.used.retain(|other| !Arc::ptr_eq(other, used));
        }
        readers.idle.push(reusable);
        drop(readers);
        // Not only one, because the wait for idle readers uses the same signal.
        self.catalog.readers_changed.notify_all();
        if let Some(used) = used.filter(|used| used.since.elapsed() >= LONG_READ) {
            let (ms, place) = (used.since.elapsed().as_millis(), used.place);
            tracing::warn!(ms, %place, "a read kept one of the few connections to the catalog");
        }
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

fn all_exist(db: &Connection, ids: &[i64]) -> rusqlite::Result<bool> {
    let mut stmt = db.prepare_cached("SELECT 1 FROM files WHERE file_id=?")?;
    for id in ids {
        if !stmt.exists([id])? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Those of the files that still exist and that rules leave to the user, with their sizes.
fn eligible_files(
    db: &Connection,
    ids: &[i64],
) -> Result<(Vec<i64>, SelectionStats), ContractError> {
    let mut stats = SelectionStats::default();
    let mut eligible = Vec::new();
    for id in ids.iter().copied() {
        let size: Option<Option<i64>> = db
            .prepare_cached("SELECT known_bytes FROM files WHERE file_id=?")
            .and_then(|mut stmt| stmt.query_row([id], |r| r.get(0)).optional())
            .map_err(persistence)?;
        // The page can still show files that were deleted a moment ago.
        let Some(size) = size else {
            continue;
        };
        let permissions = crate::policies::evaluate_permissions(db, FileId(id))?;
        if !permissions.retrievable {
            stats.excluded_blocked_count += 1;
            continue;
        }
        if !permissions.visible {
            stats.excluded_hidden_count += 1;
            continue;
        }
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
    if eligible.is_empty() && !ids.is_empty() && stats == SelectionStats::default() {
        return Err(ContractError::InvalidQuery(
            "These files are no longer in the catalog.".into(),
        ));
    }
    Ok((eligible, stats))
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

fn is_newsgroup_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
}

/// Files known only from an NZB are in the newsgroups that it names. If the catalog lists none
/// of them, no list would show the file, so this adds one, without following it. A newsgroup
/// that a provider carries is preferred. Returns the newsgroup with most of the files.
pub(crate) fn list_nzb_newsgroup(
    tx: &Connection,
    files: &[i64],
) -> Result<Option<NewsgroupRow>, ContractError> {
    let mut listed = tx
        .prepare_cached("SELECT group_id FROM file_groups WHERE file_id=?1")
        .map_err(persistence)?;
    let mut named = tx
        .prepare_cached(
            "SELECT group_name FROM nzb_file_groups n WHERE file_id=?1
             ORDER BY NOT EXISTS(SELECT 1 FROM newsgroup_directory d
                                 WHERE d.group_name=n.group_name),group_name",
        )
        .map_err(persistence)?;
    let mut counts = std::collections::BTreeMap::<i64, usize>::new();
    for file in files {
        let mut groups = listed
            .query_map([file], |r| r.get(0))
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<i64>>>())
            .map_err(persistence)?;
        if groups.is_empty() {
            let names = named
                .query_map([file], |r| r.get(0))
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<String>>>())
                .map_err(persistence)?;
            let Some(name) = names.iter().find(|name| is_newsgroup_name(name)) else {
                continue;
            };
            let id = IdSpace::Group.allocate(tx)?;
            // A trigger puts every file that names this newsgroup into it.
            tx.execute(
                "INSERT INTO newsgroups(group_id,group_name,followed) VALUES(?1,?2,0)",
                params![id, name],
            )
            .map_err(persistence)?;
            crate::policies::bump_catalog_revision(tx)?;
            groups.push(id);
        }
        for group in groups {
            *counts.entry(group).or_default() += 1;
        }
    }
    let Some((group, _)) = counts
        .into_iter()
        .max_by_key(|(id, files)| (*files, std::cmp::Reverse(*id)))
    else {
        return Ok(None);
    };
    tx.query_row(
        "SELECT group_name,followed FROM newsgroups WHERE group_id=?1",
        [group],
        |r| {
            Ok(NewsgroupRow {
                group_id: GroupId(group),
                group_name: r.get(0)?,
                followed: r.get(1)?,
            })
        },
    )
    .map(Some)
    .map_err(persistence)
}

/// An existing group keeps its followed flag during crawl enrollment.
pub(super) fn ensure_group_epoch(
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

pub(super) fn checkpoint_passive(conn: &Connection) -> Result<CheckpointMetrics, ContractError> {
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

pub(super) fn validate_bounds(lo: u64, hi: u64) -> Result<(), ContractError> {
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
        WHERE epoch_id=?1 AND state IN ('processed','partial','unresolved','pruned') AND range_end>=?2 AND range_start<=?3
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

/// Connections that lists leave to others.
const READERS_FOR_LOOKUPS: usize = 2;

fn used_bytes(db: &Connection) -> Result<u64, ContractError> {
    db.query_row(
        "SELECT (page_count-freelist_count)*page_size
         FROM pragma_page_count, pragma_freelist_count, pragma_page_size",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(i64::unsigned_abs)
    .map_err(persistence)
}

/// An upgrade writes the new tables and indexes to the log first and then to the database.
/// Migration 14 took 60 to 90% of the catalog's size, measured at 1 and 10 million articles.
fn check_upgrade_space(used: u64, free: u64) -> Result<(), ContractError> {
    let needed = used + (64 << 20);
    if free < needed {
        let mb = |bytes: u64| bytes.div_ceil(1_000_000);
        return Err(persistence(format!(
            "upgrading the catalog needs {} MB of free disk space, but only {} MB is free. \
             Nothing was changed. Free up space and start again",
            mb(needed),
            free / 1_000_000
        )));
    }
    Ok(())
}

impl SqliteCatalog {
    pub fn open(catalog_dir: &Path) -> Result<Self, ContractError> {
        Self::open_with_config(catalog_dir, CatalogRuntimeConfig::default())
    }

    pub fn open_with_config(
        catalog_dir: &Path,
        config: CatalogRuntimeConfig,
    ) -> Result<Self, ContractError> {
        super::compact::finish_interrupted(catalog_dir)?;
        let checkpoints = Checkpoints::new(catalog_dir.to_owned(), config.clone());
        let (handle, thread_revisions) = Self::open_writer(catalog_dir, &config, &checkpoints)?;
        let switch = super::list_jobs::read_switch(&handle.conn)?;
        let scratch = Arc::new(super::resources::ScratchSpace::new(catalog_dir));
        let _ = scratch.ensure_clean();
        let file_index: Arc<super::file_index::FileIndex> = Default::default();
        let _ = file_index.scratch.set(Arc::clone(&scratch));
        let catalog = Self {
            checkpoints,
            runtime: handle.runtime.clone(),
            handle: Mutex::new(handle),
            next_writer: Mutex::new(()),
            waiting_writers: AtomicUsize::new(0),
            next_long_write: Mutex::new(()),
            write: Mutex::default(),
            messages: super::message_index::Messages::new(catalog_dir),
            crawl_pace: Pace::new(200, 5_000, MAX_INGEST_BATCH),
            grouping_pace: Pace::new(20, 1_000, 20_000),
            rejoin_pace: Pace::new(500, 10_000, 50_000),
            nzb_pace: Pace::new(20, 200, 5_000),
            content_pace: Pace::new(5, 50, 1_000),
            file_index_pace: Pace::new(1, 4, 64),
            thread_revisions: Mutex::new(Some(thread_revisions)),
            catalog_dir: catalog_dir.to_owned(),
            readers: Mutex::new(Readers {
                idle: (0..config.read_pool_size).map(|_| None).collect(),
                used: Vec::new(),
                dedicated: 0,
                held: false,
            }),
            readers_changed: Condvar::new(),
            copying: Mutex::new(()),
            writing: AtomicU8::new(WRITABLE),
            aggregates: super::aggregate::Aggregates::new(catalog_dir.to_owned(), config.clone()),
            posted_sizes: Default::default(),
            telemetry: Arc::clone(&file_index.telemetry),
            sender_dict: Arc::clone(&file_index.sender_dict),
            opt_flags: Arc::clone(&file_index.opt_flags),
            memory_budget: Arc::clone(&file_index.memory_budget),
            file_index,
            post_counts_asked: Default::default(),
            directory: Default::default(),
            scratch,
            config,
        };
        catalog.aggregates.set_switch(switch);
        Ok(catalog)
    }

    fn open_writer(
        catalog_dir: &Path,
        config: &CatalogRuntimeConfig,
        checkpoints: &Checkpoints,
    ) -> Result<(ContainedCatalogHandle, ThreadRevisionState), ContractError> {
        let mut handle = containment::open_configured_catalog(catalog_dir, config)?;
        let thread_revisions = Self::upgrade(&mut handle.conn, || {
            Ok(crate::storage::lifecycle::volume_space(catalog_dir)?.1)
        })?;
        checkpoints.take_over(&mut handle.conn)?;
        Ok((handle, thread_revisions))
    }

    /// Bring the catalog to the current schema in one transaction. Whatever stops it
    /// partway, a crash or a full disk included, leaves the catalog as it was.
    pub(super) fn upgrade(
        conn: &mut Connection,
        free_bytes: impl FnOnce() -> Result<u64, ContractError>,
    ) -> Result<ThreadRevisionState, ContractError> {
        Self::upgrade_to(conn, i64::MAX, free_bytes)
    }

    /// A new catalog as it was after the migration `version`.
    #[cfg(test)]
    pub(crate) fn make_older(catalog_dir: &Path, version: i64) -> Connection {
        let mut handle = super::open_contained_catalog(catalog_dir).unwrap();
        Self::upgrade_to(&mut handle.conn, version, || Ok(u64::MAX)).unwrap();
        handle.conn
    }

    /// `last` is the last migration to run, so that tests can make an older catalog.
    fn upgrade_to(
        conn: &mut Connection,
        last: i64,
        free_bytes: impl FnOnce() -> Result<u64, ContractError>,
    ) -> Result<ThreadRevisionState, ContractError> {
        // Migration 14 replaces a table that others refer to. Both settings are
        // fixed inside a transaction, so they are chosen before it.
        let replaces_tables = conn
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='message_index_owner')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(persistence)?;
        if replaces_tables {
            // The log of an upgrade that was stopped is as large as the space it needs again.
            conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .map_err(persistence)?;
            conn.execute_batch("PRAGMA foreign_keys=OFF; PRAGMA legacy_alter_table=ON;")
                .map_err(persistence)?;
        }
        let tx = conn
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
        let migrations: [(i64, &str, &str); 24] = [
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
            (
                14,
                "0014_scale_catalog",
                include_str!("../../../../migrations/0014_scale_catalog.sql"),
            ),
            (
                15,
                "0015_backup_origin",
                include_str!("../../../../migrations/0015_backup_origin.sql"),
            ),
            (
                16,
                "0016_archive_passwords",
                include_str!("../../../../migrations/0016_archive_passwords.sql"),
            ),
            (
                17,
                "0017_automatic_grouping",
                include_str!("../../../../migrations/0017_automatic_grouping.sql"),
            ),
            (
                18,
                "0018_unsettled_file_operations",
                include_str!("../../../../migrations/0018_unsettled_file_operations.sql"),
            ),
            (
                19,
                "0019_download_queue",
                include_str!("../../../../migrations/0019_download_queue.sql"),
            ),
            (
                20,
                "0020_watches_follow_sets",
                include_str!("../../../../migrations/0020_watches_follow_sets.sql"),
            ),
            (
                21,
                "0021_saved_search_words",
                include_str!("../../../../migrations/0021_saved_search_words.sql"),
            ),
            (
                super::nzb_files::MIGRATION,
                "0022_nzb_type",
                include_str!("../../../../migrations/0022_nzb_type.sql"),
            ),
            (
                23,
                "0023_file_index",
                include_str!("../../../../migrations/0023_file_index.sql"),
            ),
            (
                24,
                "0024_cleared_partials",
                include_str!("../../../../migrations/0024_cleared_partials.sql"),
            ),
            (
                25,
                "0025_content_checks",
                include_str!("../../../../migrations/0025_content_checks.sql"),
            ),
            (
                26,
                "0026_scale_aliases_and_manifests",
                include_str!("../../../../migrations/0026_scale_aliases_and_manifests.sql"),
            ),
        ];
        const MAX_SCHEMA_VERSION: i64 = 26;
        /// The last migration that rewrites large tables. Later ones need almost no space or time.
        const LAST_LARGE_MIGRATION: i64 = 14;
        if current_version > MAX_SCHEMA_VERSION {
            return Err(persistence(format!(
                "database schema version {current_version} is newer than supported version {MAX_SCHEMA_VERSION}"
            )));
        }
        let upgrading_to_v5 = current_version < 5;
        let upgrade = (!empty && current_version < LAST_LARGE_MIGRATION)
            .then(|| used_bytes(&tx))
            .transpose()?;
        if let Some(used) = upgrade {
            check_upgrade_space(used, free_bytes()?)?;
            tracing::info!(
                from = current_version,
                to = MAX_SCHEMA_VERSION,
                catalog_mb = used / 1_000_000,
                "upgrading the catalog; a large one takes several minutes. If this is \
                 stopped, nothing is lost and the next start begins the upgrade again"
            );
        }
        let started = std::time::Instant::now();
        for (version, name, sql) in migrations {
            if current_version < version && version <= last {
                if version == super::nzb_files::MIGRATION {
                    super::nzb_files::migrate(&tx, sql)?;
                } else {
                    tx.execute_batch(sql).map_err(persistence)?;
                }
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
        if upgrade.is_some() {
            tracing::info!(seconds = started.elapsed().as_secs(), "catalog upgraded");
        }
        conn.execute_batch("PRAGMA legacy_alter_table=OFF; PRAGMA foreign_keys=ON;")
            .map_err(persistence)?;
        Ok(thread_revisions)
    }

    pub(crate) fn catalog_dir(&self) -> &Path {
        &self.catalog_dir
    }

    pub(crate) fn db_path(&self) -> PathBuf {
        self.catalog_dir.join(containment::CATALOG_FILE)
    }

    fn readers(&self) -> MutexGuard<'_, Readers> {
        self.readers.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn open_dedicated_read_connection(&self) -> Result<DedicatedReader<'_>, ContractError> {
        self.open_dedicated(|| open_contained_read_connection(&self.catalog_dir, &self.config))
    }

    /// A connection of its own for work that counts or looks for something at length. It keeps
    /// neither writes nor the pages waiting, and stops once nobody waits for the result any
    /// more. It can write TEMP tables, but nothing in the catalog.
    pub(crate) fn open_counting_connection(&self) -> Result<DedicatedReader<'_>, ContractError> {
        let asker = Asker::current();
        Asker::check(asker.as_ref())?;
        let mut conn = self.open_dedicated_read_connection()?;
        // The file itself is open for reading only.
        conn.pragma_update(None, "query_only", false)
            .map_err(persistence)?;
        if let Some(asker) = asker.filter(|asker| asker.wants() != Wants::Change) {
            conn.progress_handler(aggregate::CANCEL_CHECK_OPS, Some(move || asker.has_left()))
                .map_err(persistence)?;
        }
        Ok(conn)
    }

    fn open_dedicated(
        &self,
        open: impl FnOnce() -> Result<Connection, ContractError>,
    ) -> Result<DedicatedReader<'_>, ContractError> {
        let mut readers = self
            .readers_changed
            .wait_while(self.readers(), |r| r.held)
            .unwrap_or_else(|e| e.into_inner());
        readers.dedicated += 1;
        drop(readers);
        let mut reader = DedicatedReader {
            catalog: self,
            conn: None,
        };
        reader.conn = Some(open()?);
        Ok(reader)
    }

    /// Closes every read connection. A reader in use is waited for, and readers that are asked
    /// for meanwhile wait too, but only for `TRY` at a time so that browsing never stops for long.
    pub(super) fn close_readers(
        &self,
        go_on: impl Fn() -> Result<(), ContractError>,
    ) -> Result<ReadersClosed<'_>, ContractError> {
        const TRY: Duration = Duration::from_secs(3);
        const PAUSE: Duration = Duration::from_secs(2);
        const GIVE_UP: Duration = Duration::from_secs(300);
        let started = Instant::now();
        loop {
            go_on()?;
            let mut readers = self.readers();
            readers.held = true;
            let closed = ReadersClosed(self);
            readers = self
                .readers_changed
                .wait_timeout_while(readers, TRY, |r| {
                    r.idle.len() < self.config.read_pool_size || r.dedicated > 0
                })
                .unwrap_or_else(|e| e.into_inner())
                .0;
            if readers.idle.len() == self.config.read_pool_size && readers.dedicated == 0 {
                readers.idle.iter_mut().for_each(|conn| *conn = None);
                return Ok(closed);
            }
            drop(readers);
            drop(closed);
            if started.elapsed() > GIVE_UP {
                return Err(persistence("the catalog stayed in use by a long search"));
            }
            std::thread::sleep(PAUSE);
        }
    }

    pub(crate) fn refuse_writes(&self) -> WritesRefused<'_> {
        self.writing.store(COMPACTING, Ordering::Release);
        WritesRefused(self)
    }

    /// Whether writes are refused because the catalog is being compacted.
    pub fn is_compacting(&self) -> bool {
        self.writing.load(Ordering::Acquire) == COMPACTING
    }

    fn check_writable(&self) -> Result<(), ContractError> {
        match self.writing.load(Ordering::Acquire) {
            WRITABLE => Ok(()),
            COMPACTING => Err(persistence(format!(
                "{CATALOG_BUSY}: the catalog is being compacted"
            ))),
            _ => Err(persistence(
                "the catalog is closed; it opens again when the application is restarted",
            )),
        }
    }

    /// Closes the writer, lets `replace` work on the closed files, and opens the catalog again.
    /// When that fails, `undo` puts the files back and the catalog is opened once more.
    /// Hold `ReadersClosed` and `WritesRefused`.
    pub(super) fn with_catalog_closed(
        &self,
        replace: impl FnOnce() -> Result<(), ContractError>,
        undo: impl FnOnce() -> Result<(), ContractError>,
    ) -> Result<(), ContractError> {
        let _checkpoints = self.checkpoints.close();
        let mut handle = self.handle()?;
        let unused = Connection::open_in_memory().map_err(persistence)?;
        if let Err((conn, err)) = std::mem::replace(&mut handle.conn, unused).close() {
            handle.conn = conn;
            return Err(persistence(err));
        }
        let mut reopen = || {
            let (opened, revisions) =
                Self::open_writer(&self.catalog_dir, &self.config, &self.checkpoints)?;
            *handle = opened;
            self.file_index.forget();
            *self
                .thread_revisions
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(revisions);
            Ok(())
        };
        let Err(err) = replace().and_then(|()| reopen()) else {
            return Ok(());
        };
        if let Err(fatal) = undo().and_then(|()| reopen()) {
            self.writing.store(CLOSED, Ordering::Release);
            return Err(persistence(format!(
                "{err}; the catalog could not be opened again: {fatal}"
            )));
        }
        Err(err)
    }

    /// Only one copy of the whole catalog is written at a time, because each needs its size in
    /// free space. A second request is refused, not queued.
    pub(crate) fn whole_copy(&self) -> Result<MutexGuard<'_, ()>, ContractError> {
        match self.copying.try_lock() {
            Ok(guard) => Ok(guard),
            // Nothing is guarded but the turn itself.
            Err(std::sync::TryLockError::Poisoned(err)) => Ok(err.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => Err(ContractError::InvalidQuery(
                "A copy of the full catalog is already being made. Try again when it has finished."
                    .into(),
            )),
        }
    }

    #[track_caller]
    pub fn checkout_reader(&self) -> Result<PooledReader<'_>, ContractError> {
        let place = Location::caller();
        let asker = Asker::current();
        // Lists that take long must not keep short lookups waiting, and neither may hold up
        // what goes on in the background.
        let kept_free = match &asker {
            Some(asker) if asker.wants() == Wants::List => READERS_FOR_LOOKUPS,
            Some(_) => READERS_FOR_BACKGROUND,
            None => 0,
        };
        let kept_free = kept_free.min(self.config.read_pool_size - 1);
        let mut readers = self.readers();
        while readers.held || readers.idle.len() <= kept_free {
            Asker::check(asker.as_ref())?;
            readers = blocking::waiting(|| {
                if asker.is_some() {
                    let woken = self.readers_changed.wait_timeout(readers, asker::LOOK);
                    woken.unwrap_or_else(|e| e.into_inner()).0
                } else {
                    let woken = self.readers_changed.wait(readers);
                    woken.unwrap_or_else(|e| e.into_inner())
                }
            });
        }
        Asker::check(asker.as_ref())?;
        let conn = readers.idle.pop().expect("available reader");
        drop(readers);
        // The guard returns the capacity even if opening the connection fails.
        let mut reader = PooledReader {
            catalog: self,
            conn,
            watched: false,
            used: None,
        };
        if reader.conn.is_none() {
            reader.conn = Some(open_contained_read_connection(
                &self.catalog_dir,
                &self.config,
            )?);
        }
        let used = Arc::new(Use {
            since: Instant::now(),
            place,
            interrupt: reader.interrupt_handle(),
            asked: asker.is_some(),
            ended: AtomicBool::new(false),
        });
        self.readers().used.push(Arc::clone(&used));
        reader.used = Some(used);
        if let (Some(asker), Some(conn)) = (
            asker.filter(|a| a.wants() != Wants::Change),
            &mut reader.conn,
        ) {
            conn.progress_handler(aggregate::CANCEL_CHECK_OPS, Some(move || asker.has_left()))
                .map_err(persistence)?;
            reader.watched = true;
        }
        Ok(reader)
    }

    /// When so many connections are in use that pages have to wait: ends reads for requests
    /// that have gone on for longer than this. They fail, and the page can ask again.
    pub fn end_long_reads(&self, older_than: Duration) {
        let readers = self.readers();
        if readers.idle.len() > READERS_FOR_LOOKUPS {
            return;
        }
        for used in &readers.used {
            if used.asked && used.since.elapsed() > older_than {
                if !used.ended.swap(true, Ordering::Relaxed) {
                    let (ms, place) = (used.since.elapsed().as_millis(), used.place);
                    tracing::warn!(ms, %place, "ending a read that keeps others waiting");
                }
                used.interrupt.interrupt();
            }
        }
    }

    #[track_caller]
    pub fn with_reader<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, ContractError>,
    ) -> Result<T, ContractError> {
        let reader = self.checkout_reader()?;
        f(&reader)
    }

    /// Whether a crawl alone led from one revision to the other. A still newer one may be
    /// published at any moment, and then it has to be true for that one too.
    pub(super) fn thread_revisions_allow(&self, cursor_revision: i64, revision: i64) -> bool {
        self.thread_revisions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|state| state.revision >= revision && state.floor <= cursor_revision)
    }

    /// The write that all others wait for at this moment.
    pub fn current_write(&self) -> Option<Write> {
        *self.write.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[track_caller]
    pub(crate) fn lock(&self) -> Result<CatalogWriter<'_>, ContractError> {
        self.check_writable()?;
        let writer = self.writer()?;
        // Compacting may have started while this waited for its turn.
        self.check_writable()?;
        Ok(writer)
    }

    /// Whoever panicked in the middle of a write leaves a transaction open. It is undone, so
    /// that one failure does not stop every later write until the next start.
    fn handle(&self) -> Result<MutexGuard<'_, ContainedCatalogHandle>, ContractError> {
        let handle = blocking::lock(&self.handle);
        if self.handle.is_poisoned() {
            if !handle.conn.is_autocommit() {
                handle.conn.execute_batch("ROLLBACK").map_err(persistence)?;
            }
            self.handle.clear_poison();
        }
        Ok(handle)
    }

    /// The writer, also while writes are refused.
    #[track_caller]
    pub(super) fn writer(&self) -> Result<CatalogWriter<'_>, ContractError> {
        let asked = Instant::now();
        let waiting = Waiting::new(&self.waiting_writers);
        let turn = blocking::lock(&self.next_writer);
        let handle = self.handle()?;
        drop((turn, waiting));
        if asked.elapsed() >= LONG_WRITE {
            let ms = asked.elapsed().as_millis();
            tracing::warn!(ms, place = %Location::caller(), "a change had to wait for another write");
        }
        Ok(self.writer_of(handle))
    }

    /// Like `lock`, for long writes of which many follow each other, such as the batches of the
    /// crawls. Everyone else who waits for the writer goes first. Someone who clicks a button then
    /// waits for one of them at most, however many are queued.
    #[track_caller]
    pub(crate) fn lock_after_others(&self) -> Result<CatalogWriter<'_>, ContractError> {
        const PATIENCE: Duration = Duration::from_secs(5);
        let _turn = blocking::lock(&self.next_long_write);
        let free = blocking::waiting(|| {
            let started = Instant::now();
            while started.elapsed() < PATIENCE {
                self.check_writable()?;
                if self.waiting_writers.load(Ordering::Acquire) == 0 {
                    match self.handle.try_lock() {
                        Ok(handle) => return Ok(Some(handle)),
                        Err(TryLockError::WouldBlock) => {}
                        // Someone panicked while they wrote, which `lock` puts right.
                        Err(TryLockError::Poisoned(_)) => break,
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(None)
        })?;
        match free {
            Some(handle) => {
                self.check_writable()?;
                Ok(self.writer_of(handle))
            }
            // Others came all the time. Now it takes its turn like them.
            None => self.lock(),
        }
    }

    #[track_caller]
    fn writer_of<'a>(
        &'a self,
        handle: MutexGuard<'a, ContainedCatalogHandle>,
    ) -> CatalogWriter<'a> {
        *self.write.lock().unwrap_or_else(|e| e.into_inner()) = Some(Write {
            since: Instant::now(),
            place: Location::caller(),
        });
        let initial_changes = handle
            .conn
            .is_autocommit()
            .then(|| handle.conn.total_changes());
        CatalogWriter {
            handle,
            thread_revisions: &self.thread_revisions,
            initial_changes,
            write: &self.write,
        }
    }

    /// Copies the log back into the database, as far as open reads allow. No write waits for it.
    pub fn checkpoint_passive(&self) -> Result<CheckpointMetrics, ContractError> {
        self.check_writable()?;
        let conn = self.open_dedicated(|| {
            containment::open_contained_checkpoint_connection(&self.catalog_dir, &self.config)
        })?;
        checkpoint_passive(&conn)
    }

    /// Before a batch of a crawl: gives the copying of a large log a chance to catch up.
    pub(super) fn let_checkpoint_catch_up(&self) {
        const PATIENCE: Duration = Duration::from_secs(15);
        blocking::waiting(|| self.checkpoints.catch_up(PATIENCE));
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

    /// Bytes in use by the catalog: database pages that are not free, plus the Message-ID index.
    pub fn catalog_bytes(&self) -> Result<u64, ContractError> {
        Ok(self.with_reader(used_bytes)? + self.messages.disk_bytes())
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

    /// Fails when the catalog is not open. Compacting it is not a failure: a health check that
    /// restarted the application then would only undo the work.
    pub fn runtime_info(&self) -> Result<SqliteRuntimeInfo, ContractError> {
        if !self.is_compacting() {
            self.check_writable()?;
        }
        Ok(self.runtime.clone())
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

        // Every file is checked against the rules, which takes a while for a large selection.
        // Nobody has to wait for that, unless the rules change meanwhile.
        let (mut eligible, mut stats, policy) = {
            let reader = self.checkout_reader()?;
            let tx = reader.unchecked_transaction().map_err(persistence)?;
            let meta = publication(&tx).map_err(persistence)?;
            let (eligible, stats) = eligible_files(&tx, &sorted)?;
            (eligible, stats, meta.policy_generation)
        };
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        if meta.policy_generation != policy || !all_exist(&tx, &eligible).map_err(persistence)? {
            (eligible, stats) = eligible_files(&tx, &sorted)?;
        }
        let sorted = eligible;
        let mut hasher = blake3::Hasher::new();
        hasher.update(action_kind.as_bytes());
        hasher.update(&[0]);
        for id in &sorted {
            hasher.update(&id.to_le_bytes());
        }
        let digest_hex = hasher.finalize().to_hex().to_string();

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
        self.checkout_reader()?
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
        let handle = self.checkout_reader()?;
        let tx = handle.unchecked_transaction().map_err(persistence)?;
        match Self::manifest_state(&tx, manifest_id)?.as_deref() {
            None => return Ok(Vec::new()),
            Some("ready") => {}
            Some(_) => return Err(ContractError::StaleRevision),
        }
        let mut stmt = tx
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

    fn manifest_state(db: &Connection, manifest_id: i64) -> Result<Option<String>, ContractError> {
        db.query_row(
            "SELECT state FROM selection_manifests WHERE manifest_id=?1",
            [manifest_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)
    }

    /// Keyset-paginated reader for ready selection manifests (avoids whole-Vec loads, L18).
    pub fn list_selection_manifest_items_after(
        &self,
        manifest_id: i64,
        after_file_id: i64,
        limit: usize,
    ) -> Result<Vec<FileId>, ContractError> {
        let handle = self.checkout_reader()?;
        if Self::manifest_state(&handle, manifest_id)?.as_deref() != Some("ready") {
            return Err(ContractError::StaleRevision);
        }
        let mut stmt = handle
            .prepare_cached(
                "SELECT file_id FROM selection_manifest_items
                 WHERE manifest_id=?1 AND file_id>?2
                 ORDER BY file_id LIMIT ?3",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map(params![manifest_id, after_file_id, limit as i64], |r| {
                r.get::<_, i64>(0)
            })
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

    /// Creates a durable staging manifest in `'building'` state (invisible to consumers
    /// until `finalize_staging_manifest` commits atomically).
    pub fn begin_staging_manifest(
        &self,
        action_kind: &str,
        expected_catalog_revision: i64,
        expected_policy_generation: i64,
    ) -> Result<i64, ContractError> {
        if action_kind.is_empty() {
            return Err(ContractError::InvalidQuery("empty action_kind".into()));
        }
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        tx.execute(
            "INSERT INTO selection_manifests(digest_hex,action_kind,catalog_revision,policy_generation,created_at_utc,state,total_files,progress_done)
             VALUES('',?1,?2,?3,unixepoch(),'building',NULL,0)",
            params![action_kind, expected_catalog_revision, expected_policy_generation],
        )
        .map_err(persistence)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(persistence)?;
        Ok(id)
    }

    /// Appends one bounded batch of eligible, deduplicated file IDs to a `'building'` manifest.
    /// Returns the number of newly inserted IDs.
    pub fn append_manifest_batch(
        &self,
        manifest_id: i64,
        batch: &[i64],
    ) -> Result<usize, ContractError> {
        if batch.is_empty() {
            return Ok(0);
        }
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        if Self::manifest_state(&tx, manifest_id)?.as_deref() != Some("building") {
            return Err(ContractError::StaleRevision);
        }
        let mut inserted = 0usize;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO selection_manifest_items(manifest_id,file_id) VALUES(?1,?2)",
                )
                .map_err(persistence)?;
            for &id in batch {
                inserted += stmt
                    .execute(params![manifest_id, id])
                    .map_err(persistence)?;
            }
        }
        tx.execute(
            "UPDATE selection_manifests SET progress_done = progress_done + ?2 WHERE manifest_id=?1",
            params![manifest_id, inserted as i64],
        )
        .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(inserted)
    }

    /// Atomically marks a `'building'` staging manifest `'ready'` with its deterministic digest.
    pub fn finalize_staging_manifest(
        &self,
        manifest_id: i64,
        digest_hex: &str,
        total_files: i64,
        expected_policy_generation: Option<i64>,
        expected_alias_generation: Option<i64>,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let alias_generation = super::aliases::read_alias_generation(&tx)?;
        if expected_policy_generation.is_some_and(|g| g != meta.policy_generation)
            || expected_alias_generation.is_some_and(|g| g != alias_generation)
        {
            Self::abort_staging_manifest_in(&tx, manifest_id, "failed")?;
            tx.commit().map_err(persistence)?;
            return Err(ContractError::StaleRevision);
        }
        let changed = tx
            .execute(
                "UPDATE selection_manifests
                 SET state='ready', digest_hex=?2, total_files=?3, progress_done=?3
                 WHERE manifest_id=?1 AND state='building'",
                params![manifest_id, digest_hex, total_files],
            )
            .map_err(persistence)?;
        if changed != 1 {
            return Err(ContractError::StaleRevision);
        }
        tx.commit().map_err(persistence)?;
        Ok(meta)
    }

    /// Marks an incomplete staging manifest `'cancelled'` or `'failed'` and removes its rows.
    pub fn abort_staging_manifest(
        &self,
        manifest_id: i64,
        state: &str,
    ) -> Result<(), ContractError> {
        let final_state = match state {
            "cancelled" | "failed" => state,
            _ => "cancelled",
        };
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        Self::abort_staging_manifest_in(&tx, manifest_id, final_state)?;
        tx.commit().map_err(persistence)
    }

    fn abort_staging_manifest_in(
        tx: &rusqlite::Transaction<'_>,
        manifest_id: i64,
        final_state: &str,
    ) -> Result<(), ContractError> {
        let updated = tx
            .execute(
                "UPDATE selection_manifests SET state=?2 WHERE manifest_id=?1 AND state='building'",
                params![manifest_id, final_state],
            )
            .map_err(persistence)?;
        if updated == 1 {
            tx.execute(
                "DELETE FROM selection_manifest_items WHERE manifest_id=?1",
                [manifest_id],
            )
            .map_err(persistence)?;
        }
        Ok(())
    }

    /// Returns metadata for a manifest (including `'building'` state for polling).
    pub fn manifest_status(
        &self,
        manifest_id: i64,
    ) -> Result<Option<ManifestStatus>, ContractError> {
        self.checkout_reader()?
            .query_row(
                "SELECT state, action_kind, catalog_revision, policy_generation, total_files, progress_done
                 FROM selection_manifests WHERE manifest_id=?1",
                [manifest_id],
                |r| {
                    Ok(ManifestStatus {
                        state: r.get(0)?,
                        action_kind: r.get(1)?,
                        catalog_revision: r.get(2)?,
                        policy_generation: r.get(3)?,
                        total_files: r.get(4)?,
                        progress_done: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(persistence)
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
        self.checkout_reader()?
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
        // The provider's newsgroups went with it.
        self.directory.changed();
        Ok(outcome)
    }

    pub fn ensure_followed_newsgroup(
        &self,
        endpoint_id: ProviderEndpointId,
        group_name: &str,
        followed: bool,
    ) -> Result<(GroupId, EpochId), ContractError> {
        let name = group_name.trim();
        if !is_newsgroup_name(name) {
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
        let handle = self.checkout_reader()?;
        let mut stmt = handle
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
        let handle = self.checkout_reader()?;
        let mut stmt = handle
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
        let handle = self.checkout_reader()?;
        let mut stmt = handle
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

    /// Ranges in `start..=end` that were read at least `min_age_secs` ago with
    /// numbers missing (`partial`), oldest first.
    pub fn list_partial_ranges(
        &self,
        epoch_id: EpochId,
        (start, end): (u64, u64),
        min_age_secs: i64,
        limit: usize,
    ) -> Result<Vec<(u64, u64)>, ContractError> {
        validate_bounds(start, end)?;
        self.with_reader(|db| {
            db.prepare_cached(
                "SELECT max(range_start,?2),range_end FROM crawl_ranges
                 WHERE epoch_id=?1 AND state='partial' AND range_end BETWEEN ?2 AND ?3
                   AND updated_at_utc<=unixepoch()-?4
                 ORDER BY updated_at_utc,range_start LIMIT ?5",
            )
            .and_then(|mut q| {
                q.query_map(
                    params![
                        epoch_id.get(),
                        start as i64,
                        end as i64,
                        min_age_secs,
                        limit as i64
                    ],
                    |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
                )?
                .collect()
            })
            .map_err(persistence)
        })
    }

    /// Stop looking for missing numbers that the provider has expired.
    pub fn prune_partial_ranges(&self, epoch_id: EpochId, below: u64) -> Result<(), ContractError> {
        self.lock()?
            .conn
            .execute(
                "UPDATE crawl_ranges SET state='pruned',updated_at_utc=unixepoch()
                 WHERE epoch_id=? AND state='partial' AND range_end<?",
                params![epoch_id.get(), below as i64],
            )
            .map_err(persistence)?;
        Ok(())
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
        // The owner itself may still be about to commit another range, however late.
        tx.execute(
            "DELETE FROM crawl_range_leases WHERE epoch_id=?1 AND expires_at_utc<=unixepoch()
               AND (owner_token<>?2 OR (range_end>=?3 AND range_start<=?4))",
            params![epoch_id.get(), owner, start as i64, end as i64],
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
                 WHERE epoch_id=?1 AND state IN ('processed','partial','unresolved','pruned')",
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

    /// The subject of the file's first article, exactly as it was posted.
    pub fn original_subject(&self, file_id: FileId) -> Result<Option<String>, ContractError> {
        use rusqlite::OptionalExtension;
        self.checkout_reader()?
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
        let handle = self.checkout_reader()?;
        let mut stmt = handle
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
            return Err(integrity_conflict(
                file_id,
                existing_hash.as_deref().unwrap_or_default(),
                blake3_hex,
            ));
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

    /// Records digest and size of files that were put together and verified, in one transaction
    /// with what `also` writes. Files that are gone or known to be complete are left alone.
    pub(crate) fn record_opened_files(
        &self,
        verified: &[(FileId, &str, u64)],
        also: impl FnOnce(&Connection) -> Result<(), ContractError>,
    ) -> Result<(), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut changed = 0;
        for (file_id, blake3_hex, bytes) in verified {
            changed += tx
                .prepare_cached(
                    "UPDATE files SET blake3_hex=?2, known_bytes=?3,
                        completeness='structurally_complete', availability='available'
                     WHERE file_id=?1
                       AND (completeness<>'structurally_complete' OR blake3_hex IS NULL
                         OR blake3_hex=?2 AND (known_bytes IS NOT ?3 OR availability<>'available'))",
                )
                .and_then(|mut q| q.execute(params![file_id.get(), blake3_hex, *bytes as i64]))
                .map_err(persistence)?;
        }
        if changed > 0 {
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=catalog_revision+1 WHERE id=1",
                [],
            )
            .map_err(persistence)?;
        }
        also(&tx)?;
        tx.commit().map_err(persistence)
    }

    /// Fails when `file_id` is known to be complete with another digest.
    pub(crate) fn check_digest(
        &self,
        file_id: FileId,
        blake3_hex: &str,
    ) -> Result<(), ContractError> {
        let stored: Option<String> = self
            .checkout_reader()?
            .query_row(
                "SELECT blake3_hex FROM files
                 WHERE file_id=?1 AND completeness='structurally_complete' AND blake3_hex<>?2",
                params![file_id.get(), blake3_hex],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        match stored {
            Some(stored) => Err(integrity_conflict(file_id, &stored, blake3_hex)),
            None => Ok(()),
        }
    }

    /// Forget only the saved-copy records. Files and catalog posts stay in place.
    pub fn clear_local_copies(&self, ids: &[i64]) -> Result<usize, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut cleared = 0;
        {
            let mut delete = tx
                .prepare("DELETE FROM local_copies WHERE local_copy_id=?")
                .map_err(persistence)?;
            for id in ids {
                cleared += delete.execute([id]).map_err(persistence)?;
            }
        }
        tx.commit().map_err(persistence)?;
        Ok(cleared)
    }

    pub fn list_local_copies(&self) -> Result<Vec<LocalCopyRow>, ContractError> {
        let handle = self.checkout_reader()?;
        let mut stmt = handle.prepare(
            "SELECT local_copy_id, file_id, managed_rel_path, blake3_hex, byte_size, state, verified_at_utc
             FROM local_copies ORDER BY local_copy_id DESC"
        ).map_err(persistence)?;
        stmt.query_map([], LocalCopyRow::from_row)
            .map_err(persistence)?
            .collect::<rusqlite::Result<_>>()
            .map_err(persistence)
    }

    pub fn local_copy(&self, local_copy_id: i64) -> Result<Option<LocalCopyRow>, ContractError> {
        self.checkout_reader()?
            .query_row(
                "SELECT local_copy_id, file_id, managed_rel_path, blake3_hex, byte_size, state, verified_at_utc
                 FROM local_copies WHERE local_copy_id=?",
                [local_copy_id],
                LocalCopyRow::from_row,
            )
            .optional()
            .map_err(persistence)
    }

    pub fn local_copies_of(&self, file_id: FileId) -> Result<Vec<LocalCopyRow>, ContractError> {
        let reader = self.checkout_reader()?;
        let mut stmt = reader.prepare_cached(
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
        self.checkout_reader()?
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
        self.checkout_reader()?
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
