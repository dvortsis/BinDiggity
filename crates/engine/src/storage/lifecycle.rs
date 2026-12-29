//! Storage lifecycle: disk/catalog diagnostics, Tier B (`rusqlite::backup` snapshot) and Tier A
//! (portable JSON of user intent) backups with receipts, and validated Tier A restore.
//!
//! Backups are staged as `.tier?-<uuid>.tmp` inside `<root>/backups` and published with the same
//! no-clobber hard-link + unlink pattern as the root marker, so a crash never leaves a partially
//! written file under a final name.

use super::directory::{Directory, OpenMode};
use super::{PrivateRootManager, persist, random_uuid};
use crate::accounts::{BANDWIDTH_KEY, BandwidthPolicy};
use crate::catalog::maintenance::{BookmarkRow, SavedSearchRow, parse_query_ast};
use crate::catalog::{SqliteCatalog, interface::CatalogReadRepository};
use crate::jobs::coordinator::{AutomationSwitchRow, KNOWN_SWITCHES, PROFILE_KEY, ResourceProfile};
use crate::jobs::schedule::{SCHEDULE_KEY, WorkSchedule};
use crate::media::playback::{self, PlaybackPolicy};
use crate::presets::{PresetInput, Presets};
use crate::watches::{WatchInput, Watches};
use bindiggity_contracts::ContractError;
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const BACKUPS_DIR: &str = "backups";
const TIER_A_FORMAT_VERSION: u32 = 1;
const MAX_RESTORABLE_SCHEMA_VERSION: i64 = 25;
/// From this version on, NZB files have a type of their own.
const NZB_TYPE_SCHEMA_VERSION: i64 = 22;
const BACKUP_PAGES_PER_STEP: i32 = 256;
const MAX_BACKUP_BUSY_RETRIES: u32 = 2_000;
pub(super) const MAX_TIER_A_BUNDLE_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageDiagnostics {
    pub root_path: String,
    pub root_uuid: String,
    pub volume_total_bytes: u64,
    pub volume_free_bytes: u64,
    pub downloads_free_bytes: Option<u64>,
    pub cache_free_bytes: Option<u64>,
    pub catalog_db_bytes: u64,
    pub catalog_wal_bytes: u64,
    pub catalog_shm_bytes: u64,
    pub media_memory_cache_bytes: u64,
    pub sqlite_page_size: u64,
    pub sqlite_page_count: u64,
    pub sqlite_freelist_count: u64,
    pub dbstat_allocated_bytes: u64,
}

/// What only a look at every file, or at many places in the catalog, can tell. On a slow drive
/// it takes minutes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageContents {
    pub downloads_bytes: u64,
    pub cache_dir_bytes: u64,
    pub staging_bytes: u64,
    pub backups_bytes: u64,
    pub scratch_bytes: u64,
    pub logs_bytes: u64,
    pub article_count: u64,
    pub file_count: u64,
    pub estimated_bytes_per_article: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupReceiptRow {
    pub receipt_id: i64,
    pub tier: String,
    pub rel_path: String,
    pub blake3_hex: String,
    pub byte_size: u64,
    pub schema_version: i64,
    pub created_at_utc: i64,
    pub origin: BackupOrigin,
}

/// Who asked for a backup. Automatic ones may be removed when newer ones replace them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupOrigin {
    Manual,
    Auto,
}

impl BackupOrigin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Auto => "auto",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierARestoreResult {
    pub restored_searches: usize,
    pub restored_bookmarks: usize,
    pub restored_scopes: usize,
    pub restored_rules: usize,
    pub restored_settings: usize,
    pub restored_switches: usize,
    #[serde(default)]
    pub restored_watches: usize,
    #[serde(default)]
    pub restored_presets: usize,
}

// ---------------------------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------------------------

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn is_link_or_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// Sum of regular-file sizes below `path` without following symlinks, junctions or reparse points.
/// Entries that vanish or cannot be read mid-walk are skipped; diagnostics are best-effort.
pub(crate) fn tree_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            continue;
        };
        if is_link_or_reparse(&meta) {
            continue;
        }
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            let Ok(entries) = std::fs::read_dir(&current) else {
                continue;
            };
            stack.extend(entries.flatten().map(|entry| entry.path()));
        }
    }
    total
}

pub(crate) fn regular_file_bytes(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link_or_reparse(&meta) => meta.len(),
        _ => 0,
    }
}

/// `(total_bytes, free_bytes_available_to_caller)` of the volume holding `path`.
#[cfg(windows)]
pub(crate) fn volume_space(path: &Path) -> Result<(u64, u64), ContractError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut available, mut total, mut total_free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide` is NUL-terminated and outlives the call; all out-pointers are valid u64s.
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, &mut total_free) };
    if ok == 0 {
        return Err(persist(std::io::Error::last_os_error()));
    }
    Ok((total, available))
}

/// `(total_bytes, free_bytes_available_to_caller)` of the volume holding `path`.
#[cfg(unix)]
// Field widths differ across Unix targets (e.g. `fsblkcnt_t` is 32-bit on macOS), so the
// widening casts are required on some targets and no-ops on others.
#[allow(clippy::unnecessary_cast)]
pub(crate) fn volume_space(path: &Path) -> Result<(u64, u64), ContractError> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(persist)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c_path` is NUL-terminated and `stat` is only read after statvfs reports success.
    let stat = unsafe {
        if libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return Err(persist(std::io::Error::last_os_error()));
        }
        stat.assume_init()
    };
    let fragment = stat.f_frsize as u64;
    Ok((
        (stat.f_blocks as u64).saturating_mul(fragment),
        (stat.f_bavail as u64).saturating_mul(fragment),
    ))
}

/// Free space below which automatic work stops, so requested downloads and the catalog keep room.
pub(crate) const LOW_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Whether automatic work should stop writing to the volume holding `path`.
pub fn disk_is_low(path: &Path) -> bool {
    let floor = if crate::qol::custom_free_space_enabled() {
        crate::qol::crawl_free_reserve_bytes()
    } else {
        LOW_DISK_BYTES
    };
    volume_space(path).is_ok_and(|(_, free)| free < floor)
}

/// Whether downloads should wait because the downloads volume is below a custom free-space floor.
pub fn downloads_disk_is_low(path: &Path) -> bool {
    crate::qol::custom_free_space_enabled()
        && volume_space(path)
            .is_ok_and(|(_, free)| free < crate::qol::download_free_reserve_bytes())
}

/// Whether the volume holding the catalog has room for more older posts.
pub fn room_for_history(free_bytes: u64) -> bool {
    free_bytes >= crate::qol::crawl_free_reserve_bytes()
}

/// Tables whose IDs span more than this are counted from a sample.
const EXACT_COUNT_IDS: i64 = 5_000_000;

/// Number of rows: exact for ordinary catalogs, and for huge ones an estimate from 1,000
/// evenly spaced runs of 200 IDs, because an exact count reads the whole table.
fn count_rows(db: &rusqlite::Connection, table: &str, id: &str) -> Result<u64, ContractError> {
    let get = |sql: String, args: &[i64]| -> Result<i64, ContractError> {
        db.query_row(&sql, rusqlite::params_from_iter(args), |r| {
            r.get::<_, Option<i64>>(0)
        })
        .map(Option::unwrap_or_default)
        .map_err(persist)
    };
    let min = get(format!("SELECT min({id}) FROM {table}"), &[])?;
    let max = get(format!("SELECT max({id}) FROM {table}"), &[])?;
    let span = max - min + 1;
    if span <= EXACT_COUNT_IDS {
        return get(format!("SELECT count(*) FROM {table}"), &[]).map(to_u64);
    }
    let sampled = get(
        format!(
            "WITH RECURSIVE run(n) AS (SELECT 0 UNION ALL SELECT n+1 FROM run WHERE n<999)
             SELECT sum((SELECT count(*) FROM {table} WHERE {id} BETWEEN ?1+n*?2 AND ?1+n*?2+199)) FROM run"
        ),
        &[min, span / 1000],
    )?;
    Ok(to_u64(
        (i128::from(span) * i128::from(sampled) / 200_000) as i64,
    ))
}

/// Pages in the catalog: their size, how many there are and how many of them are free.
fn catalog_pages(db: &rusqlite::Connection) -> Result<(u64, u64, u64), ContractError> {
    let pragma = |sql: &str| -> Result<u64, ContractError> {
        db.query_row(sql, [], |r| r.get::<_, i64>(0))
            .map(to_u64)
            .map_err(persist)
    };
    Ok((
        pragma("PRAGMA page_size")?,
        pragma("PRAGMA page_count")?,
        pragma("PRAGMA freelist_count")?,
    ))
}

/// Every page that is not free belongs to a table or an index.
fn allocated_bytes((page_size, page_count, free): (u64, u64, u64)) -> u64 {
    page_count.saturating_sub(free).saturating_mul(page_size)
}

/// The catalog's file, its log and the index of the log.
fn catalog_file_bytes(catalog: &SqliteCatalog) -> [u64; 3] {
    let db_path = catalog.db_path();
    ["", "-wal", "-shm"].map(|suffix| {
        let mut name = db_path.as_os_str().to_owned();
        name.push(suffix);
        regular_file_bytes(Path::new(&name))
    })
}

/// What the catalog takes on the disk.
pub fn catalog_disk_bytes(catalog: &SqliteCatalog) -> u64 {
    catalog_file_bytes(catalog).into_iter().sum()
}

/// What is known in a moment. [`collect_storage_contents`] has the rest.
pub fn collect_storage_diagnostics(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    media_memory_cache_bytes: u64,
) -> Result<StorageDiagnostics, ContractError> {
    let base = root.path();
    let (volume_total_bytes, volume_free_bytes) = volume_space(base)?;
    let pages = catalog.with_reader(catalog_pages)?;
    let [catalog_db_bytes, catalog_wal_bytes, catalog_shm_bytes] = catalog_file_bytes(catalog);
    Ok(StorageDiagnostics {
        root_path: base.display().to_string(),
        root_uuid: root.root_uuid().to_owned(),
        volume_total_bytes,
        volume_free_bytes,
        downloads_free_bytes: volume_space(root.downloads_path()).ok().map(|v| v.1),
        cache_free_bytes: volume_space(root.cache_path()).ok().map(|v| v.1),
        catalog_db_bytes,
        catalog_wal_bytes,
        catalog_shm_bytes,
        media_memory_cache_bytes,
        sqlite_page_size: pages.0,
        sqlite_page_count: pages.1,
        sqlite_freelist_count: pages.2,
        dbstat_allocated_bytes: allocated_bytes(pages),
    })
}

/// Measures the folders and counts what is in the catalog.
pub fn collect_storage_contents(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
) -> Result<StorageContents, ContractError> {
    let (allocated, article_count, file_count) = {
        // Not one of the few connections that the pages share.
        let db = catalog.open_dedicated_read_connection()?;
        (
            allocated_bytes(catalog_pages(&db)?),
            count_rows(&db, "articles", "article_id")?,
            count_rows(&db, "files", "file_id")?,
        )
    };
    let folder = |name: &str| tree_bytes(&root.path().join(name));
    Ok(StorageContents {
        downloads_bytes: tree_bytes(root.downloads_path()),
        cache_dir_bytes: tree_bytes(root.cache_path()),
        staging_bytes: folder("staging"),
        backups_bytes: folder(BACKUPS_DIR),
        scratch_bytes: folder("scratch"),
        logs_bytes: folder("logs"),
        article_count,
        file_count,
        estimated_bytes_per_article: allocated.checked_div(article_count).unwrap_or(0),
    })
}

// ---------------------------------------------------------------------------------------------
// Receipts and publication helpers
// ---------------------------------------------------------------------------------------------

const RECEIPT_COLUMNS: &str =
    "receipt_id,tier,rel_path,blake3_hex,byte_size,schema_version,created_at_utc,origin";

fn receipt_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BackupReceiptRow> {
    Ok(BackupReceiptRow {
        receipt_id: r.get(0)?,
        tier: r.get(1)?,
        rel_path: r.get(2)?,
        blake3_hex: r.get(3)?,
        byte_size: to_u64(r.get(4)?),
        schema_version: r.get(5)?,
        created_at_utc: r.get(6)?,
        origin: match r.get_ref(7)?.as_str()? {
            "auto" => BackupOrigin::Auto,
            _ => BackupOrigin::Manual,
        },
    })
}

/// Records a published backup. Without its receipt nobody would find the file again, so the
/// file goes if the receipt cannot be written.
fn record_receipt(
    catalog: &SqliteCatalog,
    dir: &Directory,
    tier: &str,
    rel_path: &str,
    (blake3_hex, byte_size): (String, u64),
    origin: BackupOrigin,
) -> Result<BackupReceiptRow, ContractError> {
    let insert = || {
        let size = i64::try_from(byte_size).map_err(persist)?;
        catalog
            .lock()?
            .conn
            .query_row(
                &format!(
                    "INSERT INTO backup_receipts(tier,rel_path,blake3_hex,byte_size,schema_version,created_at_utc,origin)
                     SELECT ?1,?2,?3,?4,COALESCE(MAX(version),0),unixepoch(),?5 FROM schema_migrations
                     RETURNING {RECEIPT_COLUMNS}"
                ),
                params![tier, rel_path, blake3_hex, size, origin.as_str()],
                receipt_from_row,
            )
            .map_err(persist)
    };
    insert().inspect_err(|_| {
        let _ = dir.remove(rel_path);
    })
}

pub fn list_backup_receipts(
    catalog: &SqliteCatalog,
) -> Result<Vec<BackupReceiptRow>, ContractError> {
    let reader = catalog.checkout_reader()?;
    let mut stmt = reader
        .prepare(&format!(
            "SELECT {RECEIPT_COLUMNS} FROM backup_receipts ORDER BY created_at_utc DESC, receipt_id DESC"
        ))
        .map_err(persist)?;
    stmt.query_map([], receipt_from_row)
        .and_then(|rows| rows.collect())
        .map_err(persist)
}

/// Opens `<root>/backups` through the handle-anchored, non-following directory chain.
pub(super) fn backups_directory(
    root: &PrivateRootManager,
) -> Result<Arc<Directory>, ContractError> {
    root.directory.child(BACKUPS_DIR, true)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// `(temporary_leaf, final_leaf)` for one backup attempt.
fn backup_names(
    tmp_prefix: &str,
    final_prefix: &str,
    extension: &str,
) -> Result<(String, String), ContractError> {
    let id = random_uuid()?;
    let short = &id[..8];
    Ok((
        format!(".{tmp_prefix}-{id}.tmp"),
        format!("{final_prefix}-{}-{short}.{extension}", unix_now()),
    ))
}

/// Hashes the staged file, fsyncs it, and gives it its final name without replacing a file.
fn hash_sync_publish(
    dir: &Directory,
    tmp_leaf: &str,
    final_leaf: &str,
    stop: &AtomicBool,
) -> Result<(String, u64), ContractError> {
    let mut file = dir
        .leaf(tmp_leaf, OpenMode::Lock)?
        .ok_or_else(|| persist("staged backup vanished"))?;
    let digest = hash_file(&mut file, stop)?;
    file.sync_all().map_err(persist)?;
    drop(file);
    super::rename_new(dir, tmp_leaf, final_leaf)?;
    Ok(digest)
}

/// Digest and size of the rest of `file`.
pub(super) fn hash_file(
    file: &mut std::fs::File,
    stop: &AtomicBool,
) -> Result<(String, u64), ContractError> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        go_on(stop)?;
        let n = file.read(&mut buf).map_err(persist)?;
        if n == 0 {
            return Ok((hasher.finalize().to_hex().to_string(), size));
        }
        hasher.update(&buf[..n]);
        size = size.saturating_add(n as u64);
    }
}

fn go_on(stop: &AtomicBool) -> Result<(), ContractError> {
    if stop.load(Ordering::Acquire) {
        return Err(persist("the backup was stopped"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Tier B: consistent SQLite snapshot
// ---------------------------------------------------------------------------------------------

fn snapshot_into(
    catalog: &SqliteCatalog,
    dst_path: &Path,
    stop: &Arc<AtomicBool>,
    copied: &dyn Fn(CopyProgress),
) -> Result<(), ContractError> {
    let mut reader = catalog.open_dedicated_read_connection()?;
    let snapshot = reader
        .transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)
        .map_err(persist)?;
    snapshot
        .query_row("SELECT 1 FROM catalog_meta WHERE id=1", [], |_| Ok(()))
        .map_err(persist)?;
    copy_pinned_snapshot(&snapshot, dst_path, stop, copied)?;
    snapshot.commit().map_err(persist)
}

/// How far a full backup is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyProgress {
    pub bytes: u64,
    /// `None` once everything is copied and the copy is being checked.
    pub total: Option<u64>,
}

pub(super) fn copy_pinned_snapshot(
    snapshot: &Connection,
    dst_path: &Path,
    stop: &Arc<AtomicBool>,
    copied: &dyn Fn(CopyProgress),
) -> Result<(), ContractError> {
    let page_size: i64 = snapshot
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .map_err(persist)?;
    let size = |pages: i32| to_u64(i64::from(pages) * page_size);
    let mut dst = Connection::open_with_flags(
        dst_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(persist)?;
    dst.execute_batch("PRAGMA synchronous=FULL;")
        .map_err(persist)?;
    {
        let backup = Backup::new(snapshot, &mut dst).map_err(persist)?;
        let mut retries = 0u32;
        loop {
            go_on(stop)?;
            match backup.step(BACKUP_PAGES_PER_STEP).map_err(persist)? {
                StepResult::Done => {
                    let bytes = size(backup.progress().pagecount);
                    copied(CopyProgress { bytes, total: None });
                    break;
                }
                StepResult::More => {
                    let now = backup.progress();
                    copied(CopyProgress {
                        bytes: size(now.pagecount - now.remaining),
                        total: Some(size(now.pagecount)),
                    });
                }
                _ => {
                    retries += 1;
                    if retries > MAX_BACKUP_BUSY_RETRIES {
                        return Err(persist("catalog stayed busy during Tier B backup"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
    }
    // Reading first makes the destination re-parse page 1, which was copied verbatim and so carries
    // the live catalog's WAL header flag. Switching to DELETE then rewrites it into a self-contained
    // rollback-journal database that opens without `-wal`/`-shm` sidecars.
    let stopped = stop.clone();
    dst.progress_handler(100_000, Some(move || stopped.load(Ordering::Acquire)))
        .map_err(persist)?;
    let check: String = dst
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(persist)?;
    if check != "ok" {
        return Err(persist(format!("snapshot quick_check failed: {check}")));
    }
    let mode: String = dst
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .map_err(persist)?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(persist(format!("snapshot journal_mode stayed {mode}")));
    }
    dst.close().map_err(|(_, e)| persist(e))
}

/// Best-effort removal of SQLite sidecars SQLite may leave beside a staged snapshot.
fn remove_sqlite_sidecars(dir: &Directory, tmp_leaf: &str) {
    for suffix in ["-journal", "-wal", "-shm"] {
        let _ = dir.remove(&format!("{tmp_leaf}{suffix}"));
    }
}

pub fn create_tier_b_backup(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
) -> Result<(BackupReceiptRow, String), ContractError> {
    back_up_catalog(
        root,
        catalog,
        BackupOrigin::Manual,
        &Arc::default(),
        &|_| {},
    )
}

/// Bytes that must be free before a full backup starts: a copy of every page, and the reserve
/// that keeps crawls and downloads going.
pub fn full_backup_space(catalog: &SqliteCatalog) -> Result<u64, ContractError> {
    Ok(full_backup_bytes(catalog)? + LOW_DISK_BYTES)
}

/// How large a full backup is now.
pub fn full_backup_bytes(catalog: &SqliteCatalog) -> Result<u64, ContractError> {
    catalog.with_reader(|db| {
        db.query_row(
            "SELECT page_count*page_size FROM pragma_page_count, pragma_page_size",
            [],
            |r| r.get(0),
        )
        .map(to_u64)
        .map_err(persist)
    })
}

/// A full copy of the catalog. `stop` ends it early and leaves nothing behind.
/// `copied` hears often how far it is.
pub fn back_up_catalog(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    origin: BackupOrigin,
    stop: &Arc<AtomicBool>,
    copied: &dyn Fn(CopyProgress),
) -> Result<(BackupReceiptRow, String), ContractError> {
    let _copying = catalog.whole_copy()?;
    let dir = backups_directory(root)?;
    let (tmp_leaf, final_leaf) = backup_names("tierb", "catalog-tier-b", "sqlite")?;
    // Create the staging file exclusively (owner-only, never following links) before SQLite opens it.
    drop(
        dir.leaf(&tmp_leaf, OpenMode::New)?
            .ok_or_else(|| persist("could not stage Tier B backup"))?,
    );
    let staged = root.path().join(BACKUPS_DIR).join(&tmp_leaf);
    let published = snapshot_into(catalog, &staged, stop, copied)
        .and_then(|()| hash_sync_publish(&dir, &tmp_leaf, &final_leaf, stop));
    remove_sqlite_sidecars(&dir, &tmp_leaf);
    let digest = published.inspect_err(|_| {
        let _ = dir.remove(&tmp_leaf);
    })?;
    let receipt = record_receipt(catalog, &dir, "tier_b", &final_leaf, digest, origin)?;
    Ok((receipt, final_leaf))
}

/// Result of [`restore_tier_b_backup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TierBRestore {
    pub blake3_hex: String,
    pub byte_size: u64,
    pub catalog_revision: i64,
    /// Directory under the private root holding the replaced catalog, if there was one.
    pub previous_catalog: Option<String>,
}

const CATALOG_FILES: [&str; 3] = ["catalog.db", "catalog.db-wal", "catalog.db-shm"];

/// Replaces the catalog with a Tier B snapshot. The engine must be stopped: holding `root`
/// proves that, because it owns the exclusive engine lock.
///
/// The snapshot is copied next to the live catalog, checked, and opened (which also applies any
/// newer migrations) before the live catalog is touched. The replaced catalog is kept under
/// `backups/`, and a failure at any point leaves a usable catalog in place.
pub fn restore_tier_b_backup(
    root: &PrivateRootManager,
    snapshot: &Path,
    expected_blake3: Option<&str>,
) -> Result<TierBRestore, ContractError> {
    let catalog_dir = root.path().join("catalog");
    let stage_leaf = format!("restore-{}", random_uuid()?);
    let catalog_handle = root.directory.child("catalog", true)?;
    // Created owner-only by `child`; released so Windows can later remove it.
    drop(catalog_handle.child(&stage_leaf, true)?);
    let stage = catalog_dir.join(&stage_leaf);
    let result = stage_snapshot(
        root,
        &catalog_handle,
        &stage_leaf,
        &stage,
        snapshot,
        expected_blake3,
    )
    .and_then(|(blake3_hex, byte_size, catalog_revision)| {
        let previous_catalog = swap_catalog(root, &catalog_dir, &stage)?;
        catalog_handle.sync()?;
        Ok(TierBRestore {
            blake3_hex,
            byte_size,
            catalog_revision,
            previous_catalog,
        })
    });
    let _ = std::fs::remove_dir_all(&stage);
    result
}

fn stage_snapshot(
    root: &PrivateRootManager,
    catalog_handle: &Arc<Directory>,
    stage_leaf: &str,
    stage: &Path,
    snapshot: &Path,
    expected_blake3: Option<&str>,
) -> Result<(String, u64, i64), ContractError> {
    let mut source = std::fs::File::open(snapshot).map_err(persist)?;
    let mut hasher = blake3::Hasher::new();
    let mut byte_size = 0u64;
    {
        let dir = catalog_handle.child(stage_leaf, false)?;
        let mut target = dir
            .leaf(CATALOG_FILES[0], OpenMode::New)?
            .ok_or_else(|| persist("could not stage the snapshot"))?;
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let n = source.read(&mut buffer).map_err(persist)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
            target.write_all(&buffer[..n]).map_err(persist)?;
            byte_size += n as u64;
        }
        target.sync_all().map_err(persist)?;
    }
    let blake3_hex = hasher.finalize().to_hex().to_string();
    if expected_blake3.is_some_and(|want| !want.trim().eq_ignore_ascii_case(&blake3_hex)) {
        return Err(persist(format!(
            "snapshot digest mismatch: file is {blake3_hex}"
        )));
    }
    {
        let conn = Connection::open_with_flags(
            stage.join(CATALOG_FILES[0]),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(persist)?;
        let check: String = conn
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(|e| persist(format!("not a readable catalog snapshot: {e}")))?;
        if check != "ok" {
            return Err(persist(format!("snapshot quick_check failed: {check}")));
        }
        // `SqliteCatalog::open` would initialise an empty database, so ask for a real catalog.
        conn.query_row("SELECT 1 FROM catalog_meta WHERE id=1", [], |_| Ok(()))
            .map_err(|_| persist("file is not a BinDiggity catalog snapshot"))?;
    }
    // Refuses a newer schema, applies missing migrations, and proves the runtime can open it.
    let catalog = SqliteCatalog::open(stage)?;
    root.check_downloads_identity(&catalog)?;
    let revision = catalog.current_publication_meta()?.catalog_revision;
    // Closing every catalog connection folds the WAL back in. Leaving WAL mode then gives a
    // single self-contained file, so the swap is one rename.
    drop(catalog);
    let conn = Connection::open_with_flags(
        stage.join(CATALOG_FILES[0]),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(persist)?;
    let mode: String = conn
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .map_err(persist)?;
    // The index of Message-IDs beside the live catalog may hold articles that this catalog
    // numbers differently. Under a new name it no longer belongs to it and is made anew.
    conn.execute(
        "UPDATE message_index_owner SET token=lower(hex(randomblob(16)))",
        [],
    )
    .map_err(persist)?;
    conn.close().map_err(|(_, e)| persist(e))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(persist(format!(
            "staged catalog journal_mode stayed {mode}"
        )));
    }
    Ok((blake3_hex, byte_size, revision))
}

/// Writes what is only in the write-ahead log into the catalog file, so that the file alone is
/// the whole catalog. Without that, an interruption between removing the log and putting the
/// restored file in place would lose the latest changes of the catalog that is still there.
fn fold_log(catalog_dir: &Path) -> rusqlite::Result<()> {
    let conn = Connection::open_with_flags(
        catalog_dir.join(CATALOG_FILES[0]),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))?;
    conn.close().map_err(|(_, e)| e)
}

/// Keeps the current catalog under `backups/`, then renames the staged one over it.
fn swap_catalog(
    root: &PrivateRootManager,
    catalog_dir: &Path,
    stage: &Path,
) -> Result<Option<String>, ContractError> {
    let live = catalog_dir.join(CATALOG_FILES[0]);
    let mut previous = None;
    if live.try_exists().map_err(persist)? {
        // A damaged catalog is a reason to restore, so it must not stop this. Its files are
        // kept as they are.
        if let Err(err) = fold_log(catalog_dir) {
            tracing::warn!(error = %err, "the replaced catalog keeps its write-ahead log");
        }
        let leaf = format!("replaced-catalog-{}-{}", unix_now(), random_uuid()?);
        let backups = backups_directory(root)?;
        let keep_handle = backups.child(&leaf, true)?;
        let keep = root.path().join(BACKUPS_DIR).join(&leaf);
        for name in CATALOG_FILES {
            let from = catalog_dir.join(name);
            if !from.try_exists().map_err(persist)? {
                continue;
            }
            // A hard link costs no space or time for a very large catalog. Fall back to a
            // copy when `backups/` is on another volume, or the drive has no hard links.
            if std::fs::hard_link(&from, keep.join(name)).is_err() {
                std::fs::copy(&from, keep.join(name)).map_err(persist)?;
                std::fs::File::options()
                    .write(true)
                    .open(keep.join(name))
                    .and_then(|f| f.sync_all())
                    .map_err(persist)?;
            }
        }
        keep_handle.sync()?;
        backups.sync()?;
        previous = Some(format!("{BACKUPS_DIR}/{leaf}"));
        // The old WAL must never be replayed into the restored database.
        for name in &CATALOG_FILES[1..] {
            match std::fs::remove_file(catalog_dir.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(persist(e)),
                _ => {}
            }
        }
    }
    std::fs::rename(stage.join(CATALOG_FILES[0]), &live).map_err(persist)?;
    Ok(previous)
}

// ---------------------------------------------------------------------------------------------
// Tier A: portable user-intent bundle
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ScopeEntry {
    name: String,
    query_ast_json: String,
    last_reviewed_revision: i64,
    created_at_utc: i64,
    updated_at_utc: i64,
    #[serde(default)]
    search_phrase: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PolicyRuleEntry {
    rule_id: i64,
    axis: String,
    target_kind: String,
    target_id: Option<i64>,
    predicate_json: Option<String>,
    enabled: bool,
    rule_revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PolicyRuleExceptionEntry {
    rule_id: i64,
    target_kind: String,
    target_id: i64,
    created_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SettingEntry {
    key: String,
    user_value_json: Option<String>,
    profile_name: String,
    effective_value_json: String,
    updated_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct NewsgroupEntry {
    group_name: String,
    followed: bool,
}

/// Non-secret endpoint configuration only; credentials never leave `<root>/credentials`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ProviderEndpointEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    endpoint_id: Option<i64>,
    name: String,
    host: String,
    port: i64,
    tls_mode: String,
    role: String,
    max_connections: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SetEntry {
    set_id: i64,
    title: Option<String>,
    content_type: String,
    user_confirmed: bool,
    membership_locked: bool,
    sequence_locked: bool,
    set_tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SetMemberEntry {
    set_id: i64,
    file_id: i64,
    ordinal: i64,
    origin: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct GroupingRejectionEntry {
    group_key: String,
    file_id: i64,
    rejected_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct TierABundle {
    format_version: u32,
    schema_version: i64,
    exported_at_utc: i64,
    saved_searches: Vec<SavedSearchRow>,
    bookmarks: Vec<BookmarkRow>,
    virtual_scopes: Vec<ScopeEntry>,
    policy_rules: Vec<PolicyRuleEntry>,
    policy_rule_exceptions: Vec<PolicyRuleExceptionEntry>,
    settings: Vec<SettingEntry>,
    #[serde(default)]
    pub usenet_qol: Option<crate::qol::UsenetQolSettings>,
    automation_switches: Vec<AutomationSwitchRow>,
    newsgroups: Vec<NewsgroupEntry>,
    provider_endpoints: Vec<ProviderEndpointEntry>,
    sets: Vec<SetEntry>,
    set_members: Vec<SetMemberEntry>,
    grouping_rejections: Vec<GroupingRejectionEntry>,
    #[serde(default)]
    watches: Vec<WatchEntry>,
    #[serde(default)]
    destination_presets: Vec<PresetInput>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WatchEntry {
    enabled: bool,
    watch: WatchInput,
}

/// Runs `sql` and maps every row through serde from a `{column: value}` JSON object.
/// Integer columns named in `bool_columns` (SQLite `0`/`1` flags) become JSON booleans.
fn select_json<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    bool_columns: &[&str],
) -> Result<Vec<T>, ContractError> {
    let mut stmt = conn.prepare(sql).map_err(persist)?;
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let mut rows = stmt.query([]).map_err(persist)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(persist)? {
        let mut object = serde_json::Map::with_capacity(names.len());
        for (i, name) in names.iter().enumerate() {
            let value = match row.get_ref(i).map_err(persist)? {
                rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                rusqlite::types::ValueRef::Integer(n) if bool_columns.contains(&name.as_str()) => {
                    serde_json::Value::Bool(n != 0)
                }
                rusqlite::types::ValueRef::Integer(n) => serde_json::Value::from(n),
                rusqlite::types::ValueRef::Real(f) => serde_json::Value::from(f),
                rusqlite::types::ValueRef::Text(t) => {
                    serde_json::Value::from(String::from_utf8_lossy(t).into_owned())
                }
                rusqlite::types::ValueRef::Blob(_) => {
                    return Err(persist(format!("unexpected blob in column {name}")));
                }
            };
            object.insert(name.clone(), value);
        }
        out.push(serde_json::from_value(serde_json::Value::Object(object)).map_err(persist)?);
    }
    Ok(out)
}

fn export_watches(conn: &Connection) -> Result<Vec<WatchEntry>, ContractError> {
    let rows: Vec<(bool, String, String, Option<String>, bool)> = conn
        .prepare(
            "SELECT enabled,name,query_ast_json,search_phrase,include_existing
             FROM watches ORDER BY name",
        )
        .and_then(|mut q| {
            q.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect()
        })
        .map_err(persist)?;
    rows.into_iter()
        .map(|(enabled, name, ast, search_phrase, include_existing)| {
            Ok(WatchEntry {
                enabled,
                watch: WatchInput {
                    name,
                    query_ast: serde_json::from_str(&ast).map_err(persist)?,
                    search_phrase,
                    include_existing,
                },
            })
        })
        .collect()
}

/// Settings that were never changed have no row. The backup names their defaults, so that
/// restoring it also takes back a change made later.
fn unchanged_settings(saved: &[SettingEntry]) -> Vec<SettingEntry> {
    let balanced = ResourceProfile::Balanced;
    let defaults = [
        (PROFILE_KEY, json!(balanced.base_limits())),
        (BANDWIDTH_KEY, json!(BandwidthPolicy::default())),
        (SCHEDULE_KEY, json!(WorkSchedule::default())),
        (playback::POLICY_KEY, json!(PlaybackPolicy::default())),
        (
            super::backup_upkeep::POLICY_KEY,
            json!(super::backup_upkeep::BackupPolicy::default()),
        ),
    ];
    defaults
        .into_iter()
        .filter(|(key, _)| saved.iter().all(|setting| setting.key != *key))
        .map(|(key, value)| SettingEntry {
            key: key.into(),
            user_value_json: None,
            profile_name: balanced.as_str().into(),
            effective_value_json: value.to_string(),
            updated_at_utc: unix_now(),
        })
        .collect()
}

fn export_bundle(conn: &Connection) -> Result<TierABundle, ContractError> {
    let schema_version: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
            [],
            |r| r.get(0),
        )
        .map_err(persist)?;
    let mut settings: Vec<SettingEntry> = select_json(
            conn,
            "SELECT key,user_value_json,profile_name,effective_value_json,updated_at_utc
             FROM settings WHERE key NOT IN ('usenet_qol','storage_downloads_identity','monotonic_file_id_floor','monotonic_group_id_floor','monotonic_epoch_id_floor','legacy_file_job_retry_floor','download_history','backup_status','catalog_retention','crawl_read_back','crawl_numbering_checked','crawl_group_bounds','catalog_rejoin_early_parts','catalog_nzb_names','catalog_content_search','catalog_grouping_rules','catalog_compact_speed','catalog_post_counts') ORDER BY key",
            &[],
        )?;
    settings.extend(unchanged_settings(&settings));
    let qol = crate::qol::load(conn)?;
    let mut provider_endpoints: Vec<ProviderEndpointEntry> = select_json(
        conn,
        "SELECT endpoint_id,name,host,port,tls_mode,role,max_connections
             FROM provider_endpoints ORDER BY endpoint_id",
        &[],
    )?;
    for endpoint in &mut provider_endpoints {
        endpoint.endpoint_id = endpoint
            .endpoint_id
            .filter(|id| qol.provider_routing.overrides.contains_key(id));
    }
    Ok(TierABundle {
        usenet_qol: Some(qol),
        format_version: TIER_A_FORMAT_VERSION,
        schema_version,
        exported_at_utc: unix_now(),
        saved_searches: select_json(
            conn,
            "SELECT search_id,name,query_ast_json,presentation,created_at_utc,updated_at_utc,thread_config_json,search_phrase
             FROM saved_searches ORDER BY search_id",
            &[],
        )?,
        bookmarks: select_json(
            conn,
            "SELECT bookmark_id,target_kind,target_id,label,note,created_at_utc
             FROM bookmarks ORDER BY bookmark_id",
            &[],
        )?,
        virtual_scopes: select_json(
            conn,
            "SELECT name,query_ast_json,last_reviewed_revision,created_at_utc,updated_at_utc,search_phrase
             FROM virtual_scopes ORDER BY scope_id",
            &[],
        )?,
        policy_rules: select_json(
            conn,
            "SELECT rule_id,axis,target_kind,target_id,predicate_json,enabled=1 AS enabled,rule_revision
             FROM policy_rules ORDER BY rule_id",
            &["enabled"],
        )?,
        policy_rule_exceptions: select_json(
            conn,
            "SELECT rule_id,target_kind,target_id,created_at_utc
             FROM policy_rule_exceptions ORDER BY exception_id",
            &[],
        )?,
        settings,
        automation_switches: select_json(
            conn,
            "SELECT switch_key,enabled=1 AS enabled,updated_at_utc
             FROM automation_switches ORDER BY switch_key",
            &["enabled"],
        )?,
        newsgroups: select_json(
            conn,
            "SELECT group_name,followed=1 AS followed FROM newsgroups ORDER BY group_id",
            &["followed"],
        )?,
        provider_endpoints,
        sets: select_json(
            conn,
            "SELECT set_id,title,content_type,user_confirmed=1 AS user_confirmed,
                    membership_locked=1 AS membership_locked,sequence_locked=1 AS sequence_locked,set_tag
             FROM sets
             WHERE user_confirmed=1
                OR set_id IN (SELECT set_id FROM set_members WHERE origin='user_confirmed')
             ORDER BY set_id",
            &["user_confirmed", "membership_locked", "sequence_locked"],
        )?,
        set_members: select_json(
            conn,
            "SELECT set_id,file_id,ordinal,origin FROM set_members
             WHERE origin='user_confirmed'
                OR set_id IN (SELECT set_id FROM sets WHERE user_confirmed=1)
             ORDER BY set_id,ordinal,file_id",
            &[],
        )?,
        grouping_rejections: select_json(
            conn,
            "SELECT group_key,file_id,rejected_at_utc FROM grouping_rejections
             ORDER BY group_key,file_id",
            &[],
        )?,
        watches: export_watches(conn)?,
        destination_presets: select_json(
            conn,
            "SELECT name,path_template,collision,priority FROM destination_presets ORDER BY name",
            &[],
        )?,
    })
}

pub fn create_tier_a_backup(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
) -> Result<(BackupReceiptRow, String), ContractError> {
    back_up_settings(root, catalog, BackupOrigin::Manual)
}

/// A portable copy of what the user made: searches, rules, settings and the like.
pub fn back_up_settings(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    origin: BackupOrigin,
) -> Result<(BackupReceiptRow, String), ContractError> {
    let bundle = {
        // Not the writer: on a slow drive this takes a while, and a crawl would wait for it.
        let mut reader = catalog.open_dedicated_read_connection()?;
        // One read transaction so every table reflects the same catalog state.
        let tx = reader
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(persist)?;
        let bundle = export_bundle(&tx)?;
        tx.rollback().map_err(persist)?;
        bundle
    };
    let bundle_json = serde_json::to_string_pretty(&bundle).map_err(persist)?;

    let dir = backups_directory(root)?;
    let (tmp_leaf, final_leaf) = backup_names("tiera", "tier-a", "json")?;
    let mut file = dir
        .leaf(&tmp_leaf, OpenMode::New)?
        .ok_or_else(|| persist("could not stage Tier A backup"))?;
    let written = file
        .write_all(bundle_json.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(persist);
    drop(file);
    let published = written
        .and_then(|()| hash_sync_publish(&dir, &tmp_leaf, &final_leaf, &AtomicBool::new(false)));
    let digest = published.inspect_err(|_| {
        let _ = dir.remove(&tmp_leaf);
    })?;
    let receipt = record_receipt(catalog, &dir, "tier_a", &final_leaf, digest, origin)?;
    Ok((receipt, bundle_json))
}

fn invalid_bundle(reason: impl std::fmt::Display) -> ContractError {
    ContractError::InvalidQuery(format!("invalid Tier A bundle: {reason}"))
}

fn require_json(field: &str, value: &str) -> Result<(), ContractError> {
    serde_json::from_str::<serde_json::Value>(value)
        .map(drop)
        .map_err(|e| invalid_bundle(format!("{field} is not JSON: {e}")))
}

fn require_text(field: &str, value: &str) -> Result<(), ContractError> {
    if value.trim().is_empty() || value.chars().count() > 4000 {
        return Err(invalid_bundle(format!(
            "{field} must be 1..=4000 characters"
        )));
    }
    Ok(())
}

/// Validates every restorable item before any mutation.
fn validate_bundle(bundle: &TierABundle) -> Result<(), ContractError> {
    if bundle.format_version != TIER_A_FORMAT_VERSION {
        return Err(invalid_bundle(format!(
            "unsupported format_version {}",
            bundle.format_version
        )));
    }
    if !(1..=MAX_RESTORABLE_SCHEMA_VERSION).contains(&bundle.schema_version) {
        return Err(invalid_bundle(format!(
            "unsupported schema_version {}",
            bundle.schema_version
        )));
    }
    for s in &bundle.saved_searches {
        require_text("saved search name", &s.name)?;
        require_text("saved search presentation", &s.presentation)?;
        parse_query_ast(&s.query_ast_json)?;
    }
    for b in &bundle.bookmarks {
        if !matches!(b.target_kind.as_str(), "file" | "set") {
            return Err(invalid_bundle(format!(
                "bookmark target kind {}",
                b.target_kind
            )));
        }
        require_text("bookmark label", &b.label)?;
    }
    for w in &bundle.watches {
        crate::watches::validated(&w.watch).map_err(invalid_bundle)?;
    }
    for p in &bundle.destination_presets {
        crate::presets::validate(p).map_err(invalid_bundle)?;
    }
    for v in &bundle.virtual_scopes {
        require_text("virtual scope name", &v.name)?;
        parse_query_ast(&v.query_ast_json)?;
    }
    let mut rule_ids = HashSet::new();
    for r in &bundle.policy_rules {
        if r.rule_id <= 0
            || !rule_ids.insert(r.rule_id)
            || !matches!(
                r.axis.as_str(),
                "hide" | "block" | "auto_delete" | "protect" | "group_exclude"
            )
            || !matches!(
                r.target_kind.as_str(),
                "logical_file" | "membership" | "real_set" | "source_observation" | "predicate"
            )
        {
            return Err(invalid_bundle(format!("policy rule {}", r.rule_id)));
        }
        match (&r.target_kind[..], r.target_id, &r.predicate_json) {
            ("predicate", None, Some(p)) => {
                crate::policies::parse_predicate_rule(p).map_err(|e| {
                    invalid_bundle(format!("invalid predicate in rule {}: {e}", r.rule_id))
                })?;
            }
            ("predicate", _, None) => {
                return Err(invalid_bundle(format!(
                    "predicate rule {} lacks predicate",
                    r.rule_id
                )));
            }
            (_, Some(id), None) if r.target_kind != "predicate" && id > 0 => {}
            _ => return Err(invalid_bundle(format!("rule {} lacks a target", r.rule_id))),
        }
    }
    for ex in &bundle.policy_rule_exceptions {
        if !rule_ids.contains(&ex.rule_id)
            || ex.target_id <= 0
            || !matches!(
                ex.target_kind.as_str(),
                "logical_file" | "membership" | "real_set" | "source_observation"
            )
        {
            return Err(invalid_bundle(format!(
                "invalid exception for rule {}",
                ex.rule_id
            )));
        }
    }
    for s in &bundle.settings {
        if s.key == "storage_downloads_identity" || s.key == crate::qol::KEY {
            continue;
        }
        require_text("setting key", &s.key)?;
        require_json("effective_value_json", &s.effective_value_json)?;
        if let Some(user) = &s.user_value_json {
            require_json("user_value_json", user)?;
        }
        if s.key == "resource_profile" {
            ResourceProfile::parse(&s.profile_name).map_err(invalid_bundle)?;
        }
    }
    for s in &bundle.automation_switches {
        if !KNOWN_SWITCHES.contains(&s.switch_key.as_str()) {
            return Err(invalid_bundle(format!("unknown switch {}", s.switch_key)));
        }
    }
    Ok(())
}

/// Existence probe for a concrete rule/bookmark target so restored intent never dangles onto
/// an unrelated row that later reuses the identifier.
fn target_exists(conn: &Connection, kind: &str, id: i64) -> rusqlite::Result<bool> {
    let sql = match kind {
        "file" | "logical_file" => "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?1)",
        "set" | "real_set" => "SELECT EXISTS(SELECT 1 FROM sets WHERE set_id=?1)",
        "membership" => "SELECT EXISTS(SELECT 1 FROM set_members WHERE membership_id=?1)",
        "source_observation" => {
            "SELECT EXISTS(SELECT 1 FROM article_locations WHERE location_id=?1)"
        }
        _ => return Ok(false),
    };
    conn.query_row(sql, [id], |r| r.get(0))
}

/// NZB files counted as archives when this backup was made.
fn cover_nzb_files(bundle: &mut TierABundle) {
    let searches = bundle.saved_searches.iter_mut();
    let scopes = bundle.virtual_scopes.iter_mut();
    for json in
        (searches.map(|s| &mut s.query_ast_json)).chain(scopes.map(|s| &mut s.query_ast_json))
    {
        if let Some(new) = crate::catalog::update_search(json) {
            *json = new;
        }
    }
    for entry in &mut bundle.watches {
        crate::catalog::update_ast(&mut entry.watch.query_ast);
    }
    for json in (bundle.policy_rules.iter_mut()).filter_map(|r| r.predicate_json.as_mut()) {
        if let Some(new) = crate::catalog::update_rule(json) {
            *json = new;
        }
    }
}

pub fn restore_tier_a_bundle(
    catalog: &SqliteCatalog,
    bundle_json: &str,
) -> Result<TierARestoreResult, ContractError> {
    if bundle_json.len() > MAX_TIER_A_BUNDLE_BYTES {
        return Err(invalid_bundle("bundle exceeds size limit"));
    }
    let mut bundle: TierABundle = serde_json::from_str(bundle_json).map_err(invalid_bundle)?;
    validate_bundle(&bundle)?;
    let mut qol = bundle
        .usenet_qol
        .take()
        .map(crate::qol::validate_and_normalize)
        .transpose()?;
    if bundle.schema_version < NZB_TYPE_SCHEMA_VERSION {
        cover_nzb_files(&mut bundle);
    }

    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persist)?;
    let current_revision: i64 = tx
        .query_row(
            "SELECT catalog_revision FROM catalog_meta WHERE id=1",
            [],
            |r| r.get(0),
        )
        .map_err(persist)?;
    let mut result = TierARestoreResult::default();

    for s in &bundle.saved_searches {
        result.restored_searches += tx
            .execute(
                "INSERT INTO saved_searches(name,query_ast_json,presentation,created_at_utc,updated_at_utc,thread_config_json,search_phrase)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(name) DO UPDATE SET query_ast_json=excluded.query_ast_json,
                     presentation=excluded.presentation,updated_at_utc=excluded.updated_at_utc,thread_config_json=excluded.thread_config_json,search_phrase=excluded.search_phrase",
                params![s.name, s.query_ast_json, s.presentation, s.created_at_utc, s.updated_at_utc, s.thread_config_json, s.search_phrase],
            )
            .map_err(persist)?;
    }
    for b in &bundle.bookmarks {
        if !target_exists(&tx, &b.target_kind, b.target_id).map_err(persist)? {
            continue;
        }
        result.restored_bookmarks += tx
            .execute(
                "INSERT INTO bookmarks(target_kind,target_id,label,note,created_at_utc)
                 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(target_kind,target_id) DO UPDATE SET label=excluded.label,note=excluded.note",
                params![b.target_kind, b.target_id, b.label, b.note, b.created_at_utc],
            )
            .map_err(persist)?;
    }
    for v in &bundle.virtual_scopes {
        result.restored_scopes += tx
            .execute(
                "INSERT INTO virtual_scopes(name,query_ast_json,last_reviewed_revision,created_at_utc,updated_at_utc,search_phrase)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(name) DO UPDATE SET query_ast_json=excluded.query_ast_json,
                     updated_at_utc=excluded.updated_at_utc,search_phrase=excluded.search_phrase",
                params![
                    v.name,
                    v.query_ast_json,
                    v.last_reviewed_revision.clamp(0, current_revision),
                    v.created_at_utc,
                    v.updated_at_utc,
                    v.search_phrase
                ],
            )
            .map_err(persist)?;
    }
    let mut rule_id_map = HashMap::new();
    for r in &bundle.policy_rules {
        let concrete_target = r.target_id.filter(|_| r.target_kind != "predicate");
        if let Some(id) = concrete_target
            && !target_exists(&tx, &r.target_kind, id).map_err(persist)?
        {
            continue;
        }
        let existing: Option<i64> = tx
            .query_row(
                "SELECT rule_id FROM policy_rules WHERE axis=?1 AND target_kind=?2
             AND target_id IS ?3 AND predicate_json IS ?4 ORDER BY rule_id LIMIT 1",
                params![r.axis, r.target_kind, r.target_id, r.predicate_json],
                |row| row.get(0),
            )
            .optional()
            .map_err(persist)?;
        let id = if let Some(id) = existing {
            tx.execute(
                "UPDATE policy_rules SET enabled=?1,rule_revision=rule_revision+1 WHERE rule_id=?2",
                params![r.enabled, id],
            )
            .map_err(persist)?;
            id
        } else {
            tx.execute("INSERT INTO policy_rules(axis,target_kind,target_id,predicate_json,enabled,rule_revision)
                VALUES(?1,?2,?3,?4,?5,?6)", params![r.axis,r.target_kind,r.target_id,r.predicate_json,r.enabled,r.rule_revision.max(1)]).map_err(persist)?;
            tx.last_insert_rowid()
        };
        rule_id_map.insert(r.rule_id, id);
        result.restored_rules += 1;
    }
    for ex in &bundle.policy_rule_exceptions {
        if let Some(id) = rule_id_map.get(&ex.rule_id)
            && target_exists(&tx, &ex.target_kind, ex.target_id).map_err(persist)?
        {
            tx.execute(
                "INSERT INTO policy_rule_exceptions(rule_id,target_kind,target_id,created_at_utc)
                VALUES(?1,?2,?3,?4) ON CONFLICT(rule_id,target_kind,target_id) DO NOTHING",
                params![id, ex.target_kind, ex.target_id, ex.created_at_utc],
            )
            .map_err(persist)?;
        }
    }
    if let Some(settings) = &mut qol {
        // Endpoint IDs belong to the source catalog. Only restore overrides for an
        // unambiguous match to an existing local endpoint, never by numeric ID alone.
        let mut rules = std::mem::take(&mut settings.provider_routing.overrides);
        for endpoint in &bundle.provider_endpoints {
            if let Some(rule) = endpoint.endpoint_id.and_then(|id| rules.remove(&id)) {
                let local: Option<i64> = tx.query_row(
                    "SELECT CASE WHEN count(*)=1 THEN min(endpoint_id) END FROM provider_endpoints
                     WHERE name=?1 AND host=?2 AND port=?3 AND tls_mode=?4",
                    params![endpoint.name, endpoint.host, endpoint.port, endpoint.tls_mode],
                    |row| row.get(0),
                ).map_err(persist)?;
                if let Some(id) = local {
                    settings.provider_routing.overrides.insert(id, rule);
                }
            }
        }
        crate::qol::write(&tx, settings)?;
    }
    for s in &bundle.settings {
        if s.key == "storage_downloads_identity" || s.key == crate::qol::KEY {
            continue;
        }
        if matches!(
            s.key.as_str(),
            "monotonic_file_id_floor"
                | "monotonic_group_id_floor"
                | "monotonic_epoch_id_floor"
                | "legacy_file_job_retry_floor"
                | super::backup_upkeep::STATUS_KEY
                | crate::catalog::RETENTION_KEY
                | crate::catalog::DELETIONS_KEY
                | crate::jobs::schedule::READ_BACK_KEY
                | crate::jobs::queue::QUEUE_KEY
                | crate::jobs::group_crawl::GROUP_CRAWL_KEY
                | crate::jobs::group_crawl::REMOVALS_KEY
                | crate::catalog::REJOIN_KEY
                | crate::catalog::NZB_NAMES_KEY
                | crate::catalog::CONTENT_SEARCH_KEY
                | crate::catalog::GROUPING_RULES_KEY
        ) {
            continue;
        }
        result.restored_settings += tx
            .execute(
                "INSERT INTO settings(key,user_value_json,profile_name,effective_value_json,updated_at_utc)
                 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(key) DO UPDATE SET user_value_json=excluded.user_value_json,
                     profile_name=excluded.profile_name,effective_value_json=excluded.effective_value_json,
                     updated_at_utc=excluded.updated_at_utc",
                params![s.key, s.user_value_json, s.profile_name, s.effective_value_json, s.updated_at_utc],
            )
            .map_err(persist)?;
    }
    for s in &bundle.automation_switches {
        result.restored_switches += tx
            .execute(
                "INSERT INTO automation_switches(switch_key,enabled,updated_at_utc) VALUES(?1,?2,?3)
                 ON CONFLICT(switch_key) DO UPDATE SET enabled=excluded.enabled,
                     updated_at_utc=excluded.updated_at_utc",
                params![s.switch_key, s.enabled, s.updated_at_utc],
            )
            .map_err(persist)?;
    }
    tx.execute(
        "UPDATE catalog_meta SET policy_generation=policy_generation+1,
             catalog_revision=catalog_revision+1 WHERE id=1",
        [],
    )
    .map_err(persist)?;
    tx.commit().map_err(persist)?;
    drop(handle);

    // Both are replaced by name. A restored watch stays off until the user
    // has looked at it and turns it on (CFW-024).
    let watches = Watches(catalog);
    let existing = watches.list()?;
    for entry in &bundle.watches {
        let current = existing.iter().find(|w| w.name == entry.watch.name.trim());
        let id = watches.save(current.map(|w| w.watch_id), &entry.watch)?;
        watches.set_enabled(id, false)?;
        result.restored_watches += 1;
    }
    let presets = Presets(catalog);
    let existing = presets.list()?;
    for preset in &bundle.destination_presets {
        let current = existing
            .iter()
            .find(|p| p.preset.name == preset.name.trim());
        presets.save(current.map(|p| p.preset_id), preset)?;
        result.restored_presets += 1;
    }
    if let Some(settings) = &qol {
        crate::qol::apply_runtime(settings);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::backup_upkeep::BackupPolicy;
    use super::*;
    use crate::accounts::{bandwidth_policy, set_bandwidth_policy};
    use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
    use crate::jobs::coordinator::Coordinator;
    use crate::jobs::schedule::ScheduleStore;
    use bindiggity_contracts::{
        CURRENT_SEMANTIC_VERSION, ContentType, FileId, Projection, QueryAst, QueryScope,
    };

    fn open_root(label: &str) -> (PrivateRootManager, SqliteCatalog) {
        let root = PrivateRootManager::open(&unique_temp_dir(label).join("UsenetData")).unwrap();
        let catalog = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        seed_epoch(&catalog);
        (root, catalog)
    }

    fn ast_json() -> String {
        serde_json::to_string(&QueryAst {
            semantic_version: CURRENT_SEMANTIC_VERSION,
            content_type: ContentType::Photos,
            projection: Projection::Files,
            scope: QueryScope::FollowedGroups,
            set_gate: None,
            member_selector: None,
            hierarchy_keys: Vec::new(),
            sort_keys: Vec::new(),
            include_singletons_in_sets: false,
            hide_known_incomplete: false,
            evaluated_at_utc_secs: 0,
            timezone_offset_secs: 0,
            page_size: 50,
        })
        .unwrap()
    }

    fn seed_files(catalog: &SqliteCatalog, n: i64) {
        let handle = catalog.lock().unwrap();
        for id in 1..=n {
            handle
                .conn
                .execute_batch(&format!(
                    "INSERT INTO articles(article_id,message_id,raw_subject) VALUES({id},'<m{id}@x>','s{id}');
                     INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc)
                     VALUES({id},1,{id},1);
                     INSERT INTO files(file_id,content_type,display_filename,completeness,availability,created_revision)
                     VALUES({id},'photos','f{id}.jpg','structurally_complete','available',1);
                     INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
                     VALUES({id},{id},1,0,9);"
                ))
                .unwrap();
        }
    }

    fn file_hash(path: &Path) -> (String, u64) {
        let bytes = std::fs::read(path).unwrap();
        (
            blake3::hash(&bytes).to_hex().to_string(),
            bytes.len() as u64,
        )
    }

    #[test]
    fn diagnostics_report_sizes_pragmas_and_counts() {
        let (root, catalog) = open_root("lifecycle_diag");
        seed_files(&catalog, 25);
        std::fs::write(root.path().join("downloads").join("a.bin"), vec![7u8; 1234]).unwrap();
        let nested = root.path().join("cache").join("thumbs");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("t.jpg"), vec![1u8; 100]).unwrap();
        std::fs::write(root.path().join("logs").join("engine.log"), b"hello").unwrap();
        #[cfg(unix)]
        {
            let outside = unique_temp_dir("lifecycle_diag_outside");
            std::fs::write(outside.join("huge.bin"), vec![0u8; 50_000]).unwrap();
            std::os::unix::fs::symlink(&outside, root.path().join("cache").join("escape")).unwrap();
            std::os::unix::fs::symlink(
                outside.join("huge.bin"),
                root.path().join("downloads").join("link.bin"),
            )
            .unwrap();
        }

        let d = collect_storage_diagnostics(&root, &catalog, 4096).unwrap();
        let c = collect_storage_contents(&root, &catalog).unwrap();
        assert_eq!(d.root_uuid, root.root_uuid());
        assert!(d.volume_total_bytes > 0);
        assert!(d.volume_free_bytes > 0 && d.volume_free_bytes <= d.volume_total_bytes);
        assert_eq!(c.downloads_bytes, 1234, "symlinks are never followed");
        assert_eq!(c.cache_dir_bytes, 100);
        assert_eq!(c.logs_bytes, 5);
        assert_eq!(c.staging_bytes, 0);
        assert_eq!(d.media_memory_cache_bytes, 4096);
        assert!(d.catalog_db_bytes + d.catalog_wal_bytes > 0);
        assert!(d.sqlite_page_size >= 512);
        assert!(d.sqlite_page_count > 0);
        let dbstat: u64 = catalog.dbstat_bytes().unwrap().iter().map(|r| r.1).sum();
        assert_eq!(d.dbstat_allocated_bytes, dbstat);
        assert!(catalog.catalog_bytes().unwrap() >= dbstat);
        assert_eq!((c.article_count, c.file_count), (25, 25));
        assert_eq!(c.estimated_bytes_per_article, d.dbstat_allocated_bytes / 25);
    }

    #[test]
    fn tier_b_backup_is_a_valid_standalone_snapshot() {
        let (root, catalog) = open_root("lifecycle_tierb");
        seed_files(&catalog, 40);
        let (receipt, rel_path) = create_tier_b_backup(&root, &catalog).unwrap();
        assert_eq!(receipt.tier, "tier_b");
        assert_eq!(receipt.rel_path, rel_path);
        assert_eq!(receipt.schema_version, 25);
        assert!(rel_path.starts_with("catalog-tier-b-") && rel_path.ends_with(".sqlite"));

        let backups = root.path().join("backups");
        let leftovers: Vec<_> = std::fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            leftovers,
            vec![rel_path.clone()],
            "no staging or journal files remain"
        );

        let path = backups.join(&rel_path);
        assert_eq!(
            file_hash(&path),
            (receipt.blake3_hex.clone(), receipt.byte_size)
        );

        let snapshot =
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let check: String = snapshot
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        let mode: String = snapshot
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
        let version: i64 = snapshot
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(version, receipt.schema_version);
        let files: i64 = snapshot
            .query_row("SELECT count(*) FROM files", [], |r| r.get(0))
            .unwrap();
        assert_eq!(files, 40);
        drop(snapshot);

        let (second, _) = create_tier_b_backup(&root, &catalog).unwrap();
        let receipts = list_backup_receipts(&catalog).unwrap();
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0].receipt_id, second.receipt_id, "newest first");
    }

    #[test]
    fn a_settings_backup_from_before_the_nzb_type_goes_on_to_cover_nzb_files() {
        let (root, catalog) = open_root("lifecycle_nzb");
        let archives =
            r#"{"node":"leaf","value":{"op":"eq","field":"content_type","value":"archives"}}"#;
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('protect','predicate',?1)",
                [archives],
            )
            .unwrap();
        let (_, bundle) = create_tier_a_backup(&root, &catalog).unwrap();
        for (version, nzb) in [(21, 1), (22, 0)] {
            let (_root, target) = open_root("lifecycle_nzb_target");
            let mut json: serde_json::Value = serde_json::from_str(&bundle).unwrap();
            json["schema_version"] = version.into();
            restore_tier_a_bundle(&target, &json.to_string()).unwrap();
            let rules = "SELECT count(*) FROM policy_rules WHERE predicate_json LIKE '%nzb%'";
            assert_eq!(count(&target, rules), nzb);
        }
    }

    #[test]
    fn tier_b_restore_round_trips_and_keeps_the_replaced_catalog() {
        let (root, catalog) = open_root("lifecycle_tierb_restore");
        seed_files(&catalog, 40);
        let files = |c: &Connection| -> i64 {
            c.query_row("SELECT count(*) FROM files", [], |r| r.get(0))
                .unwrap()
        };
        let revision = catalog.current_publication_meta().unwrap().catalog_revision;
        let (receipt, rel_path) = create_tier_b_backup(&root, &catalog).unwrap();
        let snapshot = root.path().join("backups").join(&rel_path);
        let token = |c: &Connection| -> String {
            c.query_row("SELECT token FROM message_index_owner", [], |r| r.get(0))
                .unwrap()
        };
        let owner = catalog.with_reader(|c| Ok(token(c))).unwrap();
        // Lose data after the backup, leaving the change in the WAL.
        catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM files WHERE file_id>5;")
            .unwrap();
        let remaining = catalog.with_reader(|c| Ok(files(c))).unwrap();
        assert!(remaining < 40);
        drop(catalog);

        let done = restore_tier_b_backup(&root, &snapshot, Some(&receipt.blake3_hex)).unwrap();
        assert_eq!(done.blake3_hex, receipt.blake3_hex);
        assert_eq!(done.byte_size, receipt.byte_size);
        assert_eq!(done.catalog_revision, revision);

        // The running application's own open path sees the backed-up state.
        let restored = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        assert_eq!(restored.with_reader(|c| Ok(files(c))).unwrap(), 40);
        // The Message-ID index beside the catalog belongs to the replaced one.
        assert_ne!(restored.with_reader(|c| Ok(token(c))).unwrap(), owner);
        restored
            .with_reader(|c| {
                let check: String = c
                    .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(check, "ok");
                Ok(())
            })
            .unwrap();
        let kept = root.path().join(done.previous_catalog.unwrap());
        assert_eq!(
            files(&Connection::open(kept.join("catalog.db")).unwrap()),
            remaining
        );
        drop(restored);
        let stray: Vec<_> = std::fs::read_dir(root.path().join("catalog"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("restore-"))
            .collect();
        assert!(stray.is_empty(), "no staging directory remains");
    }

    #[test]
    fn a_replaced_catalog_is_whole_without_its_log_before_the_swap() {
        let (root, catalog) = open_root("lifecycle_tierb_fold");
        seed_files(&catalog, 40);
        // As after a crash: the files are copied while the catalog is open.
        let live = root.path().join("catalog");
        let crashed = root.path().join("scratch").join("crashed");
        std::fs::create_dir_all(&crashed).unwrap();
        for name in &CATALOG_FILES[..2] {
            std::fs::copy(live.join(name), crashed.join(name)).unwrap();
        }
        assert!(crashed.join(CATALOG_FILES[1]).metadata().unwrap().len() > 0);
        fold_log(&crashed).unwrap();
        assert!(!crashed.join(CATALOG_FILES[1]).exists());
        let files: i64 = Connection::open(crashed.join(CATALOG_FILES[0]))
            .unwrap()
            .query_row("SELECT count(*) FROM files", [], |r| r.get(0))
            .unwrap();
        assert_eq!(files, 40);
        // A catalog that cannot be read is replaced all the same.
        let (_, rel_path) = create_tier_b_backup(&root, &catalog).unwrap();
        drop(catalog);
        std::fs::write(live.join(CATALOG_FILES[0]), b"damaged").unwrap();
        let snapshot = root.path().join("backups").join(rel_path);
        restore_tier_b_backup(&root, &snapshot, None).unwrap();
        SqliteCatalog::open(&live).unwrap();
    }

    #[test]
    fn rejected_tier_b_restore_leaves_the_live_catalog_untouched() {
        let (root, catalog) = open_root("lifecycle_tierb_reject");
        seed_files(&catalog, 10);
        let (_, rel_path) = create_tier_b_backup(&root, &catalog).unwrap();
        drop(catalog);
        let good = root.path().join("backups").join(rel_path);
        let scratch = root.path().join("scratch");

        let truncated = scratch.join("truncated.sqlite");
        let bytes = std::fs::read(&good).unwrap();
        std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
        let garbage = scratch.join("garbage.sqlite");
        std::fs::write(&garbage, b"not a database at all").unwrap();
        let empty = scratch.join("empty.sqlite");
        std::fs::write(&empty, b"").unwrap();
        let newer = scratch.join("newer.sqlite");
        std::fs::write(&newer, &bytes).unwrap();
        Connection::open(&newer)
            .unwrap()
            .execute_batch(
                "CREATE TEMP TABLE m AS SELECT * FROM schema_migrations ORDER BY version DESC LIMIT 1;
                 UPDATE m SET version=9999;
                 INSERT INTO schema_migrations SELECT * FROM m;",
            )
            .unwrap();

        for bad in [
            &truncated,
            &garbage,
            &empty,
            &newer,
            &scratch.join("missing"),
        ] {
            assert!(
                restore_tier_b_backup(&root, bad, None).is_err(),
                "{}",
                bad.display()
            );
        }
        let err = restore_tier_b_backup(&root, &good, Some(&"0".repeat(64))).unwrap_err();
        assert!(err.to_string().contains("digest mismatch"), "{err}");

        let live = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        let count: i64 = live
            .with_reader(|c| {
                Ok(c.query_row("SELECT count(*) FROM files", [], |r| r.get(0))
                    .unwrap())
            })
            .unwrap();
        assert_eq!(count, 10);
    }

    #[test]
    fn tier_b_publishes_consistent_snapshot_while_writer_keeps_committing() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let (root, catalog) = open_root("lifecycle_live_backup");
        let backups = root.path().join("backups");
        let (ready, started) = mpsc::channel();
        let ((receipt, leaf), commits) = std::thread::scope(|scope| {
            let catalog_ref = &catalog;
            let writer = scope.spawn(move || {
                let mut handle = catalog_ref.lock().unwrap();
                let mut commits = 0;
                let deadline = Instant::now() + Duration::from_secs(10);
                // Hold the writer mutex until the standalone snapshot is visible.
                // Recording the receipt can then acquire the writer normally.
                loop {
                    commits += 1;
                    let tx = handle.conn.transaction().unwrap();
                    for key in ["backup_test_a", "backup_test_b"] {
                        tx.execute("INSERT OR REPLACE INTO settings(key,effective_value_json,updated_at_utc) VALUES(?,?,0)",
                            params![key,commits.to_string()]).unwrap();
                    }
                    tx.commit().unwrap();
                    if commits == 1 { ready.send(()).unwrap(); }
                    if std::fs::read_dir(&backups).unwrap().flatten().any(|e| e.path().extension().is_some_and(|s| s=="sqlite")) {
                        break;
                    }
                    assert!(Instant::now()<deadline,"backup did not publish while the writer held its mutex");
                    std::thread::yield_now();
                }
                commits
            });
            started.recv().unwrap();
            let published = create_tier_b_backup(&root, &catalog).unwrap();
            (published, writer.join().unwrap())
        });
        let path = root.path().join("backups").join(leaf);
        assert_eq!(file_hash(&path), (receipt.blake3_hex, receipt.byte_size));
        let snap = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let (count,min,max): (i64,i64,i64) = snap.query_row("SELECT count(*),min(CAST(effective_value_json AS INTEGER)),
            max(CAST(effective_value_json AS INTEGER)) FROM settings WHERE key IN ('backup_test_a','backup_test_b')",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(count, 2);
        assert_eq!(min, max);
        assert!((1..=commits).contains(&min));
        assert_eq!(
            snap.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }

    #[test]
    fn qol_tier_a_round_trip_and_legacy_restore() {
        let (root, catalog) = open_root("qol_source");
        let mut s = crate::qol::UsenetQolSettings::default();
        s.propagation_delay.enabled = true;
        let id: i64 = catalog
            .lock()
            .unwrap()
            .conn
            .query_row("SELECT endpoint_id FROM provider_endpoints", [], |r| {
                r.get(0)
            })
            .unwrap();
        s.provider_routing.overrides.insert(
            id,
            crate::qol::ProviderRoutingOverride {
                priority: Some(4),
                max_retention_days: None,
            },
        );
        crate::qol::save(&catalog, s.clone()).unwrap();
        let (_, backup) = create_tier_a_backup(&root, &catalog).unwrap();
        let (_, target) = open_root("qol_target");
        restore_tier_a_bundle(&target, &backup).unwrap();
        assert_eq!(target.with_reader(crate::qol::load).unwrap(), s);
        let mut bundle: serde_json::Value = serde_json::from_str(&backup).unwrap();
        bundle["usenet_qol"]["propagation_delay"]["retry_delay_minutes"] = json!(0);
        assert!(restore_tier_a_bundle(&target, &bundle.to_string()).is_err());
        bundle.as_object_mut().unwrap().remove("usenet_qol");
        restore_tier_a_bundle(&target, &bundle.to_string()).unwrap();
        assert_eq!(target.with_reader(crate::qol::load).unwrap(), s);
        target
            .lock()
            .unwrap()
            .conn
            .execute("UPDATE provider_endpoints SET host='different.example'", [])
            .unwrap();
        restore_tier_a_bundle(&target, &backup).unwrap();
        assert!(
            target
                .with_reader(crate::qol::load)
                .unwrap()
                .provider_routing
                .overrides
                .is_empty()
        );
    }

    #[test]
    fn tier_a_export_restore_round_trip() {
        let (root, catalog) = open_root("lifecycle_tiera");
        seed_files(&catalog, 3);
        catalog
            .upsert_saved_search_with_thread_config(
                None,
                "cats",
                &ast_json(),
                "grid",
                Some(r#"{"field":"sender"}"#),
                Some("alps"),
            )
            .unwrap();
        catalog
            .upsert_bookmark("file", 2, "keep", Some("n"))
            .unwrap();
        catalog
            .upsert_bookmark("file", 3, "gone later", None)
            .unwrap();
        catalog
            .upsert_virtual_scope(None, "inbox", &ast_json(), Some("alps"))
            .unwrap();
        catalog
            .record_personal_block(FileId::new(1).unwrap())
            .unwrap();
        {
            let handle = catalog.lock().unwrap();
            handle
                .conn
                .execute_batch(
                    "INSERT INTO policy_rules(axis,target_kind,predicate_json,enabled)
                     VALUES('hide','predicate','{\"node\":\"leaf\",\"value\":{\"op\":\"eq\",\"field\":\"filename\",\"value\":\"foo\"}}',1);
                     INSERT INTO sets(set_id,title,content_type,user_confirmed,created_revision)
                     VALUES(7,'mine','photos',1,1);
                     INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(7,2,1,'user_confirmed');
                     INSERT INTO sets(set_id,content_type,created_revision) VALUES(8,'photos',1);
                     INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(8,3,1,'inferred');",
                )
                .unwrap();
        }
        let coordinator = Coordinator(&catalog);
        coordinator
            .set_profile("download", Some(6), None, None)
            .unwrap();
        coordinator.set_switch("auto_backup", true, None).unwrap();
        let mut query_ast = parse_query_ast(&ast_json()).unwrap();
        query_ast.projection = bindiggity_contracts::Projection::Files;
        let watch = WatchInput {
            name: "watched".into(),
            query_ast,
            search_phrase: Some("cats".into()),
            include_existing: false,
        };
        Watches(&catalog).save(None, &watch).unwrap();
        let preset = PresetInput {
            name: "By group".into(),
            path_template: "{group}".into(),
            collision: crate::presets::Collision::Rename,
            priority: 0,
        };
        Presets(&catalog).save(None, &preset).unwrap();
        crate::duplicates::DownloadHistory(&catalog)
            .set_enabled(true, 1)
            .unwrap();

        catalog
            .set_retention(bindiggity_contracts::GroupId(1), Some(21))
            .unwrap();
        let (receipt, bundle_json) = create_tier_a_backup(&root, &catalog).unwrap();
        assert_eq!(receipt.tier, "tier_a");
        assert!(receipt.rel_path.starts_with("tier-a-") && receipt.rel_path.ends_with(".json"));
        let path = root.path().join("backups").join(&receipt.rel_path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bundle_json);
        assert_eq!(
            file_hash(&path),
            (receipt.blake3_hex.clone(), receipt.byte_size)
        );

        let value: serde_json::Value = serde_json::from_str(&bundle_json).unwrap();
        assert_eq!(value["format_version"], 1);
        assert_eq!(value["schema_version"], 25);
        let endpoint = &value["provider_endpoints"][0];
        assert_eq!(endpoint["host"], "127.0.0.1");
        let mut keys: Vec<_> = endpoint.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "host",
                "max_connections",
                "name",
                "port",
                "role",
                "tls_mode"
            ]
        );
        let lower = bundle_json.to_ascii_lowercase();
        assert!(!lower.contains("password") && !lower.contains("credential"));
        assert_eq!(
            value["sets"].as_array().unwrap().len(),
            1,
            "only manual sets"
        );
        assert_eq!(value["set_members"].as_array().unwrap().len(), 1);
        assert_eq!(value["newsgroups"][0]["group_name"], "alt.binaries.test");

        assert!(!bundle_json.contains("download_history"));
        assert!(!bundle_json.contains(crate::catalog::RETENTION_KEY));
        assert!(!bundle_json.contains(crate::catalog::REJOIN_KEY));
        assert!(!bundle_json.contains(crate::catalog::NZB_NAMES_KEY));
        assert!(!bundle_json.contains(crate::catalog::CONTENT_SEARCH_KEY));
        assert!(!bundle_json.contains(crate::catalog::GROUPING_RULES_KEY));

        // Restore into an unrelated catalog where file 3 does not exist.
        let other =
            SqliteCatalog::open(&unique_temp_dir("lifecycle_tiera_dst").join("catalog")).unwrap();
        seed_epoch(&other);
        seed_files(&other, 2);
        let before = count(&other, "SELECT policy_generation FROM catalog_meta");
        let restored = restore_tier_a_bundle(&other, &bundle_json).unwrap();
        assert_eq!(
            restored,
            TierARestoreResult {
                restored_searches: 1,
                restored_bookmarks: 1,
                restored_scopes: 1,
                restored_rules: 2,
                // One was changed, and four are at their default.
                restored_settings: 5,
                restored_switches: KNOWN_SWITCHES.len(),
                restored_watches: 1,
                restored_presets: 1,
            }
        );
        assert_eq!(
            count(&other, "SELECT policy_generation FROM catalog_meta"),
            before + 1
        );
        assert_eq!(other.list_saved_searches().unwrap()[0].name, "cats");
        assert!(!Watches(&other).list().unwrap()[0].enabled);
        assert_eq!(Presets(&other).list().unwrap()[0].preset.name, "By group");
        assert_eq!(
            other.list_saved_searches().unwrap()[0]
                .thread_config_json
                .as_deref(),
            Some(r#"{"field":"sender"}"#)
        );
        assert_eq!(other.list_bookmarks().unwrap()[0].target_id, 2);
        let scope = other.list_virtual_scopes().unwrap().remove(0);
        assert_eq!(scope.name, "inbox");
        assert_eq!(scope.search_phrase.as_deref(), Some("alps"));
        let search = other.list_saved_searches().unwrap().remove(0);
        assert_eq!(search.search_phrase.as_deref(), Some("alps"));
        assert_eq!(
            other.list_blocked_file_ids().unwrap(),
            vec![FileId::new(1).unwrap()]
        );
        let restored_coordinator = Coordinator(&other);
        assert_eq!(
            restored_coordinator.get_profile().unwrap(),
            coordinator.get_profile().unwrap()
        );
        assert!(
            restored_coordinator
                .is_switch_enabled("auto_backup")
                .unwrap()
        );

        // Idempotent: a second restore updates in place without duplicating rows.
        restore_tier_a_bundle(&other, &bundle_json).unwrap();
        assert_eq!(count(&other, "SELECT count(*) FROM saved_searches"), 1);
        assert_eq!(count(&other, "SELECT count(*) FROM bookmarks"), 1);
        assert_eq!(count(&other, "SELECT count(*) FROM virtual_scopes"), 1);
        assert_eq!(count(&other, "SELECT count(*) FROM policy_rules"), 2);
        // Restoring into the source catalog is also safe.
        restore_tier_a_bundle(&catalog, &bundle_json).unwrap();
        assert_eq!(count(&catalog, "SELECT count(*) FROM bookmarks"), 2);
    }

    #[test]
    fn restore_remaps_source_rule_and_exception_across_id_collision() {
        let (root, catalog) = open_root("restore_remap");
        seed_files(&catalog, 2);
        let db = &catalog;
        db.lock()
            .unwrap()
            .conn
            .execute_batch("UPDATE article_locations SET location_id=1000+location_id;")
            .unwrap();
        let location = count(db, "SELECT min(location_id) FROM article_locations");
        let engine = crate::policies::PolicyEngine(db);
        let (rule, _) = engine
            .create_rule("block", "source_observation", Some(location), None)
            .unwrap();
        engine
            .add_exception(rule, "source_observation", location)
            .unwrap();
        let (_, bundle) = create_tier_a_backup(&root, db).unwrap();
        db.lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE policy_rules SET axis='protect' WHERE rule_id=?1",
                [rule],
            )
            .unwrap();
        for _ in 0..2 {
            restore_tier_a_bundle(db, &bundle).unwrap();
        }
        let rules = engine.list_rules().unwrap();
        assert_eq!(rules.len(), 2);
        assert!(
            rules
                .iter()
                .any(|r| r.rule_id == rule && r.axis == "protect")
        );
        let restored = rules.iter().find(|r| r.axis == "block").unwrap();
        assert_ne!(restored.rule_id, rule);
        assert!(
            engine
                .list_exceptions()
                .unwrap()
                .iter()
                .any(|ex| ex.rule_id == restored.rule_id && ex.target_id == location)
        );
        assert!(db.list_blocked_file_ids().unwrap().is_empty());
    }

    #[test]
    fn restoring_takes_back_changes_to_settings_that_were_at_their_default() {
        let (root, catalog) = open_root("lifecycle_tiera_defaults");
        let (_, bundle_json) = create_tier_a_backup(&root, &catalog).unwrap();
        let coordinator = Coordinator(&catalog);
        let profile = coordinator.get_profile().unwrap();
        coordinator
            .set_profile("download", Some(6), None, None)
            .unwrap();
        let policy = BackupPolicy {
            keep_settings: 3,
            keep_full: 5,
        };
        policy.save(&catalog).unwrap();
        let playback = PlaybackPolicy::default();
        PlaybackPolicy {
            transcode: !playback.transcode,
            ..playback
        }
        .save(&catalog)
        .unwrap();
        let bandwidth = BandwidthPolicy {
            bytes_per_sec: Some(1 << 20),
            ..Default::default()
        };
        set_bandwidth_policy(&catalog, bandwidth, 1).unwrap();
        let schedule = WorkSchedule {
            fixed_connections: true,
            ..Default::default()
        };
        ScheduleStore(&catalog).save(&schedule).unwrap();

        restore_tier_a_bundle(&catalog, &bundle_json).unwrap();
        assert_eq!(coordinator.get_profile().unwrap(), profile);
        assert_eq!(
            BackupPolicy::load(&catalog).unwrap(),
            BackupPolicy::default()
        );
        assert_eq!(PlaybackPolicy::load(&catalog).unwrap(), playback);
        assert_eq!(
            bandwidth_policy(&catalog).unwrap(),
            BandwidthPolicy::default()
        );
        assert_eq!(
            ScheduleStore(&catalog).load().unwrap(),
            WorkSchedule::default()
        );
    }

    #[test]
    fn tier_a_restore_rejects_invalid_bundles_without_mutation() {
        let (root, catalog) = open_root("lifecycle_tiera_invalid");
        catalog
            .upsert_saved_search(None, "cats", &ast_json(), "grid")
            .unwrap();
        let (_, bundle_json) = create_tier_a_backup(&root, &catalog).unwrap();
        let target =
            SqliteCatalog::open(&unique_temp_dir("lifecycle_tiera_invalid_dst").join("catalog"))
                .unwrap();
        let generation = count(&target, "SELECT policy_generation FROM catalog_meta");

        let mutate = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut value: serde_json::Value = serde_json::from_str(&bundle_json).unwrap();
            f(&mut value);
            value.to_string()
        };
        let bad = [
            mutate(
                &|v| v["policy_rules"] = serde_json::json!([{"rule_id":1,"axis":"block","target_kind":"predicate","target_id":null,"predicate_json":"{}","enabled":true,"rule_revision":1}]),
            ),
            mutate(
                &|v| v["policy_rule_exceptions"] = serde_json::json!([{"rule_id":222,"target_kind":"logical_file","target_id":1,"created_at_utc":1}]),
            ),
            "not json".to_owned(),
            "{}".to_owned(),
            mutate(&|v| v["format_version"] = 2.into()),
            mutate(&|v| v["schema_version"] = (MAX_RESTORABLE_SCHEMA_VERSION + 1).into()),
            mutate(&|v| v["saved_searches"][0]["query_ast_json"] = "{\"x\":1}".into()),
            mutate(&|v| {
                v["automation_switches"].as_array_mut().unwrap().push(
                    serde_json::json!({"switch_key":"rm_rf","enabled":true,"updated_at_utc":1}),
                )
            }),
        ];
        for json in bad {
            assert!(restore_tier_a_bundle(&target, &json).is_err(), "{json}");
        }
        assert_eq!(count(&target, "SELECT count(*) FROM saved_searches"), 0);
        assert_eq!(
            count(&target, "SELECT policy_generation FROM catalog_meta"),
            generation
        );
    }
}
