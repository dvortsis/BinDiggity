//! Matched SQLite/RocksDB backups. The active-pair descriptor is the restore commit point.
use super::{Directory, OpenMode, lifecycle::copy_pinned_snapshot, persist, validate_leaf};
use crate::catalog::hybrid_coordinator::{HybridCoordinator, Published, publication};
use bindiggity_cold_store::{
    ColdStore, ColdStoreConfig, IteratorMode,
    cf::{CATALOG_UUID, Family, LAST_APPLIED_BATCH_ID},
};
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, ContractError>;
const FORMAT_VERSION: u32 = 1;
const HOT_FILE: &str = "hot/catalog.sqlite";
const HOT_LEAF: &str = "catalog.sqlite";
// SqliteCatalog::open(dir) opens dir/catalog.db.
const CATALOG_DB: &str = "catalog.db";
const MANIFEST: &str = "backup_manifest.json";

// Field order makes the derived Ord sort by rel_path first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BackupFile {
    pub rel_path: String,
    pub byte_size: u64,
    pub blake3_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HybridBackupManifest {
    pub format_version: u32,
    pub catalog_uuid: String,
    pub last_applied_batch_id: u64,
    pub catalog_revision: i64,
    pub policy_generation: i64,
    pub rocks_seq: u64,
    pub flush_ms: u64,
    pub checkpoint_ms: u64,
    pub hot_file: BackupFile,
    pub cold_files: Vec<BackupFile>,
    pub declared_clean: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoredPairDescriptor {
    pub catalog_uuid: String,
    pub hot_root: PathBuf,
    pub cold_root: PathBuf,
    pub last_applied_batch_id: u64,
    pub catalog_revision: i64,
    pub policy_generation: i64,
    pub rocks_seq: u64,
    pub jobs_paused: bool,
    pub needs_reconciliation: bool,
}

fn checked(path: &Path) -> Result<PathBuf> {
    ColdStore::checked_path(path).map_err(persist)
}

fn parts(path: &Path) -> Result<(&Path, &str)> {
    let parent = path
        .parent()
        .ok_or_else(|| persist("expected a child path"))?;
    let leaf = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| persist("invalid name"))?;
    validate_leaf(leaf)?;
    Ok((parent, leaf))
}

// Compare canonical parents even for fresh roots (including Windows short-name aliases).
fn resolved(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(p) => Ok(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let (p, name) = parts(path)?;
            Ok(resolved(p)?.join(name))
        }
        Err(e) => Err(persist(e)),
    }
}

fn normalized(path: &Path) -> Result<PathBuf> {
    let p = resolved(path)?;
    #[cfg(windows)]
    let p = PathBuf::from(
        p.to_str()
            .ok_or_else(|| persist("invalid Windows path"))?
            .to_lowercase(),
    );
    Ok(p)
}

fn disjoint(paths: &[&Path]) -> Result<()> {
    let mut seen: Vec<PathBuf> = Vec::new();
    for path in paths {
        let p = normalized(path)?;
        if seen.iter().any(|q| q.starts_with(&p) || p.starts_with(q)) {
            return Err(persist(
                "backup, live roots and descriptor must be disjoint",
            ));
        }
        seen.push(p);
    }
    Ok(())
}

fn directory(path: &Path) -> Result<Arc<Directory>> {
    Ok(Arc::new(Directory::open(&checked(path)?)?))
}

fn ensure_directory(path: &Path) -> Result<Arc<Directory>> {
    let path = checked(path)?;
    if path.try_exists().map_err(persist)? {
        return directory(&path);
    }
    let (parent, leaf) = parts(&path)?;
    ensure_directory(parent)?.child(leaf, true)
}

fn file(dir: &Directory, name: &str, mode: OpenMode) -> Result<File> {
    dir.leaf(name, mode)?
        .ok_or_else(|| persist(format!("missing file {name}")))
}

fn fresh(path: &Path) -> Result<()> {
    checked(path)?;
    if path.try_exists().map_err(persist)? && fs::read_dir(path).map_err(persist)?.next().is_some()
    {
        return Err(persist(format!(
            "destination is not empty: {}",
            path.display()
        )));
    }
    Ok(())
}

// Only paths exclusively allocated by this operation are passed to this guard.
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        if checked(&self.0).is_ok() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

impl Scratch {
    fn beside(destination: &Path) -> Result<Self> {
        let (parent, _) = parts(destination)?;
        let dir = ensure_directory(parent)?;
        let name = format!(".restore-{}", Uuid::new_v4());
        let path = parent.join(name);
        #[cfg(windows)]
        super::windows_acl::create(&path).map_err(persist)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .map_err(persist)?;
        }
        let scratch = Self(path);
        dir.sync()?;
        Ok(scratch)
    }

    fn install(&self, destination: &Path) -> Result<()> {
        fresh(destination)?;
        if destination.try_exists().map_err(persist)? {
            fs::remove_dir(destination).map_err(persist)?;
        }
        rename_durable(&self.0, destination)
    }
}

fn rename_durable(from: &Path, to: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let (parent, leaf) = parts(to)?;
        directory(parent)?.replace(parts(from)?.1, leaf)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        if unsafe {
            MoveFileExW(
                wide(from).as_ptr(),
                wide(to).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(persist(std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    checked(path)?;
    let (parent, _) = parts(path)?;
    let dir = directory(parent)?;
    let name = format!(".publish-{}.tmp", Uuid::new_v4());
    let mut tmp = file(&dir, &name, OpenMode::New)?;
    let result = (|| {
        serde_json::to_writer_pretty(&mut tmp, value).map_err(persist)?;
        tmp.sync_all().map_err(persist)?;
        drop(tmp);
        rename_durable(&parent.join(&name), path)
    })();
    if result.is_err() {
        let _ = dir.remove(&name);
    }
    result
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    checked(path)?;
    let (parent, name) = parts(path)?;
    serde_json::from_reader(file(&*directory(parent)?, name, OpenMode::Read)?).map_err(persist)
}

fn hash(mut src: File, rel_path: String) -> Result<BackupFile> {
    let mut hasher = blake3::Hasher::new();
    let byte_size = std::io::copy(&mut src, &mut hasher).map_err(persist)?;
    Ok(BackupFile {
        rel_path,
        byte_size,
        blake3_hex: hasher.finalize().to_hex().to_string(),
    })
}

fn copy_file(mut src: File, mut dst: File, rel_path: String) -> Result<BackupFile> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = src.read(&mut buf).map_err(persist)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n]).map_err(persist)?;
    }
    dst.sync_all().map_err(persist)?;
    dst.rewind().map_err(persist)?;
    let copied = hash(dst, rel_path)?;
    if copied.blake3_hex != hasher.finalize().to_hex().as_str() {
        return Err(persist("copied file checksum mismatch"));
    }
    Ok(copied)
}

fn copy_cold(src: &Path, dst: &Path) -> Result<Vec<BackupFile>> {
    ColdStore::verify_no_reparse_tree(src).map_err(persist)?;
    ColdStore::verify_no_reparse_tree(dst).map_err(persist)?;
    let mut pending = vec![(
        src.to_owned(),
        directory(src)?,
        directory(dst)?,
        String::from("cold"),
    )];
    let mut copied = Vec::new();
    while let Some((path, from, to, prefix)) = pending.pop() {
        for entry in fs::read_dir(&path).map_err(persist)? {
            let entry = entry.map_err(persist)?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| persist("invalid checkpoint filename"))?;
            let rel = format!("{prefix}/{name}");
            if entry.file_type().map_err(persist)?.is_dir() {
                pending.push((
                    entry.path(),
                    from.child(&name, false)?,
                    to.child(&name, true)?,
                    rel,
                ));
            } else {
                copied.push(copy_file(
                    file(&from, &name, OpenMode::Read)?,
                    file(&to, &name, OpenMode::New)?,
                    rel,
                )?);
            }
        }
        to.sync()?;
    }
    ColdStore::verify_no_reparse_tree(dst).map_err(persist)?;
    copied.sort();
    Ok(copied)
}

fn names(dir: &Path) -> Result<BTreeSet<String>> {
    fs::read_dir(dir)
        .map_err(persist)?
        .map(|entry| {
            entry
                .map_err(persist)?
                .file_name()
                .into_string()
                .map_err(|_| persist("invalid backup filename"))
        })
        .collect()
}

fn clean_cut(reader: &Connection, cold: &ColdStore) -> Result<Published> {
    let cut = publication(reader)?.ok_or_else(|| persist("missing SQLite hybrid metadata"))?;
    let uuid = Uuid::parse_str(&cut.catalog_uuid).map_err(persist)?;
    if cold
        .get_cf(Family::Default, CATALOG_UUID)
        .map_err(persist)?
        .as_deref()
        != Some(&uuid.as_bytes()[..])
        || cold
            .get_cf(Family::Default, LAST_APPLIED_BATCH_ID)
            .map_err(persist)?
            .as_deref()
            != Some(&cut.last_applied_batch_id.to_be_bytes()[..])
    {
        return Err(persist("SQLite and RocksDB UUID or applied batch differ"));
    }
    if cold
        .iterator_cf(Family::Stage, IteratorMode::Start)
        .next()
        .transpose()
        .map_err(persist)?
        .is_some()
    {
        return Err(persist("declared-clean pair contains a staged batch"));
    }
    Ok(cut)
}

pub fn create_matched_tier_b_backup(
    coordinator: &HybridCoordinator,
    hot_root: &Path,
    cold_root: &Path,
    dest_dir: &Path,
) -> Result<HybridBackupManifest> {
    create_with_capture_hook(coordinator, hot_root, cold_root, dest_dir, || {})
}

fn create_with_capture_hook(
    coordinator: &HybridCoordinator,
    hot_root: &Path,
    cold_root: &Path,
    dest_dir: &Path,
    captured: impl FnOnce(),
) -> Result<HybridBackupManifest> {
    let hot = checked(hot_root)?;
    let cold = checked(cold_root)?;
    let dest = checked(dest_dir)?;
    disjoint(&[&hot, &cold, &dest])?;
    fresh(&dest)?;
    let (reader, cut, seq, staging, timing) =
        coordinator.at_backup_boundary(|catalog, store| {
            let reader = catalog.open_dedicated_read_connection()?;
            if resolved(&hot.join(CATALOG_DB))?
                != resolved(Path::new(
                    reader
                        .path()
                        .ok_or_else(|| persist("missing catalog path"))?,
                ))?
                || resolved(&cold)? != resolved(store.root())?
            {
                return Err(persist("backup roots differ from the coordinator's roots"));
            }
            reader.execute_batch("BEGIN DEFERRED").map_err(persist)?;
            let cut = clean_cut(&reader, store)?;
            let seq = store.latest_sequence_number();
            let path = cold.join("checkpoints").join(Uuid::new_v4().to_string());
            let staging = Scratch(path);
            let timing = store.create_checkpoint(&staging.0).map_err(persist)?;
            Ok((reader, cut, seq, staging, timing))
        })?;
    captured();
    let output = Scratch::beside(&dest)?;
    let base = directory(&output.0)?;
    let hot_dir = base.child("hot", true)?;
    drop(file(&hot_dir, HOT_LEAF, OpenMode::New)?);
    copy_pinned_snapshot(
        &reader,
        &output.0.join("hot").join(HOT_LEAF),
        &Default::default(),
        &|_| {},
    )?;
    reader.execute_batch("COMMIT").map_err(persist)?;
    let db = file(&hot_dir, HOT_LEAF, OpenMode::Lock)?;
    db.sync_all().map_err(persist)?;
    let hot_file = hash(db, HOT_FILE.into())?;
    hot_dir.sync()?;
    drop(hot_dir);
    base.child("cold", true)?;
    let cold_files = copy_cold(&staging.0, &output.0.join("cold"))?;
    fs::remove_dir_all(checked(&staging.0)?).map_err(persist)?;
    let manifest = HybridBackupManifest {
        format_version: FORMAT_VERSION,
        catalog_uuid: cut.catalog_uuid,
        last_applied_batch_id: cut.last_applied_batch_id,
        catalog_revision: cut.catalog_revision,
        policy_generation: cut.policy_generation,
        rocks_seq: seq,
        flush_ms: timing.flush.as_millis() as u64,
        checkpoint_ms: timing.checkpoint.as_millis() as u64,
        hot_file,
        cold_files,
        declared_clean: true,
    };
    write_json(&output.0.join(MANIFEST), &manifest)?;
    drop(base);
    output.install(&dest)?;
    Ok(manifest)
}

fn verify_restored_pair(hot_db: &Path, cold_root: &Path) -> Result<(Published, u64)> {
    let conn = Connection::open_with_flags(
        hot_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(persist)?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(persist)?;
    if check != "ok" {
        return Err(persist(format!(
            "restored catalog quick_check failed: {check}"
        )));
    }
    let cold = ColdStore::open_read_only(cold_root, ColdStoreConfig::default()).map_err(persist)?;
    let cut = clean_cut(&conn, &cold)?;
    Ok((cut, cold.latest_sequence_number()))
}

// HybridCoordinator::open stays paused while this row exists.
fn install_restore_gate(hot_db: &Path, catalog_uuid: &str) -> Result<()> {
    let conn = Connection::open_with_flags(
        hot_db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(persist)?;
    conn.execute_batch(
        "PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS hybrid_restore_gate (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            catalog_uuid TEXT NOT NULL,
            restored_at_utc INTEGER NOT NULL DEFAULT (unixepoch())
        ) STRICT;",
    )
    .map_err(persist)?;
    conn.execute(
        "INSERT OR REPLACE INTO hybrid_restore_gate(id,catalog_uuid) VALUES(1,?1)",
        [catalog_uuid],
    )
    .map_err(persist)?;
    conn.close().map_err(|(_, e)| persist(e))
}

/// Restore into two fresh roots without consulting the original roots. Everything is verified in
/// scratch directories beside the new roots before they are installed and the descriptor is published.
pub fn restore_matched_tier_b_backup(
    backup_dir: &Path,
    new_hot_root: &Path,
    new_cold_root: &Path,
    descriptor_path: &Path,
) -> Result<RestoredPairDescriptor> {
    let backup = checked(backup_dir)?;
    let hot = checked(new_hot_root)?;
    let cold = checked(new_cold_root)?;
    let descriptor = checked(descriptor_path)?;
    disjoint(&[&backup, &hot, &cold, &descriptor])?;
    let (descriptor_parent, _) = parts(&descriptor)?;
    fresh(&hot)?;
    fresh(&cold)?;
    ColdStore::verify_no_reparse_tree(&backup).map_err(persist)?;
    let manifest: HybridBackupManifest = read_json(&backup.join(MANIFEST))?;
    if manifest.format_version != FORMAT_VERSION
        || !manifest.declared_clean
        || manifest.hot_file.rel_path != HOT_FILE
    {
        return Err(persist("unsupported hybrid backup manifest"));
    }
    Uuid::parse_str(&manifest.catalog_uuid).map_err(persist)?;
    if names(&backup)? != BTreeSet::from([MANIFEST, "cold", "hot"].map(String::from))
        || names(&backup.join("hot"))? != BTreeSet::from([HOT_LEAF.to_owned()])
    {
        return Err(persist("unexpected file in hybrid backup"));
    }
    let hot_scratch = Scratch::beside(&hot)?;
    let cold_scratch = Scratch::beside(&cold)?;
    // Check the bytes written into the new roots rather than a pre-pass over the source.
    let hot_file = {
        let (from, to) = (directory(&backup.join("hot"))?, directory(&hot_scratch.0)?);
        let copied = copy_file(
            file(&from, HOT_LEAF, OpenMode::Read)?,
            file(&to, CATALOG_DB, OpenMode::New)?,
            HOT_FILE.into(),
        )?;
        to.sync()?;
        copied
    };
    if hot_file != manifest.hot_file {
        return Err(persist("restored catalog differs from the manifest"));
    }
    let mut expected = manifest.cold_files.clone();
    expected.sort();
    if copy_cold(&backup.join("cold"), &cold_scratch.0)? != expected {
        return Err(persist(
            "restored cold checkpoint files differ from the manifest",
        ));
    }
    let hot_db = hot_scratch.0.join(CATALOG_DB);
    let (cut, rocks_seq) = verify_restored_pair(&hot_db, &cold_scratch.0)?;
    let pinned = Published {
        catalog_uuid: manifest.catalog_uuid.clone(),
        last_applied_batch_id: manifest.last_applied_batch_id,
        catalog_revision: manifest.catalog_revision,
        policy_generation: manifest.policy_generation,
    };
    if cut != pinned || rocks_seq != manifest.rocks_seq {
        return Err(persist("manifest, SQLite and RocksDB 5-tuple differ"));
    }
    install_restore_gate(&hot_db, &cut.catalog_uuid)?;
    {
        let dir = directory(&hot_scratch.0)?;
        file(&dir, CATALOG_DB, OpenMode::Lock)?
            .sync_all()
            .map_err(persist)?;
        dir.sync()?;
    }
    hot_scratch.install(&hot)?;
    // Each root was fresh, so a root is removed on failure only after this restore installed it.
    if let Err(error) = cold_scratch.install(&cold) {
        let _ = fs::remove_dir_all(&hot);
        return Err(error);
    }
    let pair = RestoredPairDescriptor {
        catalog_uuid: cut.catalog_uuid,
        hot_root: hot.clone(),
        cold_root: cold.clone(),
        last_applied_batch_id: cut.last_applied_batch_id,
        catalog_revision: cut.catalog_revision,
        policy_generation: cut.policy_generation,
        rocks_seq,
        jobs_paused: true,
        needs_reconciliation: true,
    };
    if let Err(error) =
        ensure_directory(descriptor_parent).and_then(|_| write_json(&descriptor, &pair))
    {
        let _ = fs::remove_dir_all(&hot);
        let _ = fs::remove_dir_all(&cold);
        return Err(error);
    }
    Ok(pair)
}

pub fn load_active_pair_descriptor(descriptor_path: &Path) -> Result<RestoredPairDescriptor> {
    let pair: RestoredPairDescriptor = read_json(&checked(descriptor_path)?)?;
    Uuid::parse_str(&pair.catalog_uuid).map_err(persist)?;
    Ok(pair)
}

/// Clear the post-restore gate once the caller has reconciled the pair, then return the descriptor.
pub fn mark_reconciled(
    coordinator: &HybridCoordinator,
    descriptor_path: &Path,
) -> Result<RestoredPairDescriptor> {
    coordinator.mark_reconciled(descriptor_path)?;
    load_active_pair_descriptor(descriptor_path)
}

/// Runs under the coordinator's writer fence and catalog lock.
pub(crate) fn finish_reconciliation(
    descriptor_path: &Path,
    conn: &Connection,
    catalog_dir: &Path,
    cold: &ColdStore,
) -> Result<()> {
    let mut pair = load_active_pair_descriptor(descriptor_path)?;
    let cut = publication(conn)?.ok_or_else(|| persist("missing SQLite hybrid metadata"))?;
    let uuid = Uuid::parse_str(&pair.catalog_uuid).map_err(persist)?;
    if normalized(&pair.hot_root)? != normalized(catalog_dir)?
        || normalized(&pair.cold_root)? != normalized(cold.root())?
        || cut.catalog_uuid != pair.catalog_uuid
        || cold
            .get_cf(Family::Default, CATALOG_UUID)
            .map_err(persist)?
            .as_deref()
            != Some(&uuid.as_bytes()[..])
    {
        return Err(persist("descriptor does not name this hybrid pair"));
    }
    // Publish first. A crash before the gate is dropped leaves the pair paused and this retryable.
    if pair.jobs_paused || pair.needs_reconciliation {
        pair.jobs_paused = false;
        pair.needs_reconciliation = false;
        write_json(&checked(descriptor_path)?, &pair)?;
    }
    conn.execute_batch("DROP TABLE IF EXISTS hybrid_restore_gate")
        .map_err(persist)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{
        SqliteCatalog,
        hybrid_coordinator::{ColdMutation, StagedBatchPayload},
        test_support::{count, unique_temp_dir},
    };
    use bindiggity_cold_store::{ColdStoreBudget, WriteBatch, codec::Codec};

    fn config() -> ColdStoreConfig {
        ColdStoreConfig {
            budget: ColdStoreBudget::Test,
        }
    }

    fn open_pair(hot: &Path, cold: &Path) -> (Arc<SqliteCatalog>, HybridCoordinator) {
        fs::create_dir_all(cold).unwrap();
        let store = ColdStore::open(cold, config()).unwrap();
        let catalog = Arc::new(SqliteCatalog::open(hot).unwrap());
        let coordinator = HybridCoordinator::open(store, catalog.clone()).unwrap();
        (catalog, coordinator)
    }

    fn payload(c: &HybridCoordinator) -> StagedBatchPayload {
        let published = c.published().unwrap();
        StagedBatchPayload {
            catalog_uuid: published.catalog_uuid,
            batch_id: published.last_applied_batch_id + 1,
            bump_catalog_revision: true,
            ..Default::default()
        }
    }

    fn commit(c: &HybridCoordinator, mid: &str, article: u64) -> Published {
        let mutation = ColdMutation {
            family: Family::Mid,
            key: mid.as_bytes().to_vec(),
            value: Some(article.encode()),
        };
        c.commit_batch(payload(c), vec![mutation]).unwrap()
    }

    fn article(c: &HybridCoordinator, mid: &str) -> Option<u64> {
        let key = mid.as_bytes().to_vec();
        let (_, found) = c.lookup(std::slice::from_ref(&key), &[]).unwrap();
        found.mid_to_article[&key]
    }

    fn listing(dir: &Path) -> Vec<String> {
        names(dir)
            .map(|set| set.into_iter().collect())
            .unwrap_or_default()
    }

    /// A one-batch pair backed up to base/backup. The live roots are closed afterwards.
    fn backed_up(label: &str) -> (PathBuf, PathBuf, HybridBackupManifest) {
        let base = unique_temp_dir(label);
        let (hot, cold, dest) = (base.join("hot"), base.join("cold"), base.join("backup"));
        let (_catalog, c) = open_pair(&hot, &cold);
        commit(&c, "<a@x>", 1);
        let manifest = create_matched_tier_b_backup(&c, &hot, &cold, &dest).unwrap();
        (base, dest, manifest)
    }

    fn write_manifest(dest: &Path, manifest: &HybridBackupManifest) {
        fs::write(
            dest.join(MANIFEST),
            serde_json::to_vec_pretty(manifest).unwrap(),
        )
        .unwrap();
    }

    fn assert_restore_rejected(base: &Path, dest: &Path, reason: &str) {
        let restored = base.join("restored");
        let pair = base.join("pair.json");
        let error = restore_matched_tier_b_backup(
            dest,
            &restored.join("hot"),
            &restored.join("cold"),
            &pair,
        )
        .unwrap_err();
        assert!(
            format!("{error:?}").contains(reason),
            "expected {reason:?}, got {error:?}"
        );
        assert!(!pair.exists());
        assert!(listing(&restored).is_empty(), "{:?}", listing(&restored));
    }

    #[test]
    fn matched_backup_pins_cut_and_restores_to_fresh_roots() {
        let base = unique_temp_dir("hybrid_backup_roundtrip");
        let (hot, cold, dest) = (base.join("hot"), base.join("cold"), base.join("backup"));
        let (catalog, c) = open_pair(&hot, &cold);
        commit(&c, "<a@x>", 1);
        let pinned = c.published().unwrap();
        let seq = c.rocks_seq();
        // The fence is released before the SQLite copy, so later writers proceed.
        let manifest = create_with_capture_hook(&c, &hot, &cold, &dest, || {
            for n in 2..5 {
                commit(&c, &format!("<late{n}@x>"), n);
            }
        })
        .unwrap();
        assert_eq!(c.published().unwrap().last_applied_batch_id, 4);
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
        assert!(c.rocks_seq() > seq);
        assert!(manifest.declared_clean && manifest.format_version == 1);
        assert!(
            manifest
                .cold_files
                .windows(2)
                .all(|w| w[0].rel_path < w[1].rel_path)
        );
        assert!(
            manifest
                .cold_files
                .iter()
                .any(|f| f.rel_path == "cold/CURRENT")
        );
        assert_eq!(listing(&cold.join("checkpoints")), Vec::<String>::new());
        let on_disk: HybridBackupManifest =
            serde_json::from_slice(&fs::read(dest.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(on_disk, manifest);
        assert_eq!(listing(&dest), [MANIFEST, "cold", "hot"]);
        let hot_copy = fs::read(dest.join("hot").join(HOT_LEAF)).unwrap();
        assert_eq!(
            blake3::hash(&hot_copy).to_hex().as_str(),
            manifest.hot_file.blake3_hex
        );

        // Lose both original roots.
        drop(c);
        drop(catalog);
        fs::remove_dir_all(&hot).unwrap();
        fs::remove_dir_all(&cold).unwrap();
        let (new_hot, new_cold) = (
            base.join("restored").join("hot"),
            base.join("restored").join("cold"),
        );
        let descriptor = base.join("pair.json");
        let pair = restore_matched_tier_b_backup(&dest, &new_hot, &new_cold, &descriptor).unwrap();
        assert!(pair.jobs_paused && pair.needs_reconciliation);
        assert_eq!(
            (
                &pair.catalog_uuid,
                pair.last_applied_batch_id,
                pair.catalog_revision,
                pair.rocks_seq
            ),
            (&pinned.catalog_uuid, 1, pinned.catalog_revision, seq)
        );
        assert_eq!(load_active_pair_descriptor(&descriptor).unwrap(), pair);
        assert_eq!(listing(&base), ["backup", "pair.json", "restored"]);
        assert_eq!(listing(&base.join("restored")), ["cold", "hot"]);
        assert_eq!(listing(&new_hot), [CATALOG_DB]);
        assert!(restore_matched_tier_b_backup(&dest, &new_hot, &new_cold, &descriptor).is_err());
        assert_eq!(load_active_pair_descriptor(&descriptor).unwrap(), pair);

        let (catalog, c) = open_pair(&new_hot, &new_cold);
        assert!(c.jobs_paused());
        assert_eq!(c.published().unwrap(), pinned);
        assert_eq!(c.rocks_seq(), seq);
        assert!(c.lookup(&[], &[]).is_err());
        assert!(c.commit_batch(payload(&c), vec![]).is_err());
        assert!(mark_reconciled(&c, &base.join("missing.json")).is_err());
        assert!(c.jobs_paused());
        let reconciled = mark_reconciled(&c, &descriptor).unwrap();
        assert!(!reconciled.jobs_paused && !reconciled.needs_reconciliation);
        assert!(!c.jobs_paused());
        assert_eq!(article(&c, "<a@x>"), Some(1));
        assert_eq!(article(&c, "<late2@x>"), None);
        assert_eq!(commit(&c, "<after@x>", 9).last_applied_batch_id, 2);
        assert_eq!(
            count(
                &catalog,
                "SELECT count(*) FROM sqlite_schema WHERE name='hybrid_restore_gate'"
            ),
            0
        );
        drop(c);
        drop(catalog);
        let (catalog, c) = open_pair(&new_hot, &new_cold);
        assert!(!c.jobs_paused());
        assert_eq!(article(&c, "<after@x>"), Some(9));
        drop(c);
        drop(catalog);
        let _ = fs::remove_dir_all(&base);
    }

    type TamperCase = (
        &'static str,
        &'static str,
        fn(&Path, &mut HybridBackupManifest),
    );

    #[test]
    fn restore_rejects_tampered_or_mismatched_backups() {
        let cases: [TamperCase; 7] = [
            ("tampered_cold", "differ from the manifest", |dest, m| {
                let entry = m.cold_files.iter().find(|f| f.byte_size > 0).unwrap();
                let path = dest.join(&entry.rel_path);
                let mut bytes = fs::read(&path).unwrap();
                *bytes.last_mut().unwrap() ^= 1;
                fs::write(path, bytes).unwrap();
            }),
            ("extra_cold", "differ from the manifest", |dest, _| {
                fs::write(dest.join("cold").join("000999.sst"), b"extra").unwrap();
            }),
            ("tampered_hot", "restored catalog differs", |dest, _| {
                let path = dest.join("hot").join(HOT_LEAF);
                let mut bytes = fs::read(&path).unwrap();
                *bytes.last_mut().unwrap() ^= 1;
                fs::write(path, bytes).unwrap();
            }),
            ("catalog_uuid", "5-tuple", |_, m| {
                m.catalog_uuid = Uuid::new_v4().to_string()
            }),
            ("rocks_seq", "5-tuple", |_, m| m.rocks_seq += 1),
            ("catalog_revision", "5-tuple", |_, m| {
                m.catalog_revision += 1
            }),
            ("staged_batch", "staged batch", |dest, m| {
                // A consistent-looking backup whose checkpoint still carries a stage entry.
                let cold = dest.join("cold");
                let store = ColdStore::open(&cold, config()).unwrap();
                let mut batch = WriteBatch::default();
                batch.put_cf(
                    &store.cf_handle(Family::Stage),
                    1u64.to_be_bytes(),
                    b"stage",
                );
                store.write_batch_sync(batch).unwrap();
                m.rocks_seq = store.latest_sequence_number();
                drop(store);
                m.cold_files = fs::read_dir(&cold)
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
                m.cold_files.sort();
            }),
        ];
        for (label, reason, tamper) in cases {
            let (base, dest, mut manifest) = backed_up(&format!("hybrid_backup_{label}"));
            tamper(&dest, &mut manifest);
            write_manifest(&dest, &manifest);
            assert_restore_rejected(&base, &dest, reason);
            let _ = fs::remove_dir_all(&base);
        }
    }

    #[test]
    fn backup_requires_a_clean_healthy_boundary_and_matching_roots() {
        let base = unique_temp_dir("hybrid_backup_boundary");
        let (hot, cold, dest) = (base.join("hot"), base.join("cold"), base.join("backup"));
        let (catalog, c) = open_pair(&hot, &cold);
        assert!(
            c.commit_batch_with_hook(payload(&c), vec![], || Err(
                std::io::ErrorKind::StorageFull.into()
            ))
            .is_err()
        );
        assert!(c.frozen_for_enospc());
        assert_eq!(c.pending_batch_id().unwrap(), Some(1));
        assert!(create_matched_tier_b_backup(&c, &hot, &cold, &dest).is_err());
        assert!(!dest.exists());
        assert_eq!(listing(&cold.join("checkpoints")), Vec::<String>::new());
        assert_eq!(listing(&base), ["cold", "hot"]);

        c.replay_pending_local().unwrap();
        let other = base.join("other");
        fs::create_dir(&other).unwrap();
        assert!(create_matched_tier_b_backup(&c, &hot, &other, &dest).is_err());
        assert!(create_matched_tier_b_backup(&c, &hot, &cold, &cold.join("nested")).is_err());
        assert!(!dest.exists());
        let manifest = create_matched_tier_b_backup(&c, &hot, &cold, &dest).unwrap();
        assert_eq!(manifest.last_applied_batch_id, 1);
        assert!(
            create_matched_tier_b_backup(&c, &hot, &cold, &dest).is_err(),
            "destination must be fresh"
        );
        drop(c);
        drop(catalog);
        let _ = fs::remove_dir_all(&base);
    }
}
