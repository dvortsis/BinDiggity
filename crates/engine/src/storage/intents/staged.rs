//! Durable, resumable staging for files that are assembled out of order.
//!
//! Bytes go straight to a private `.inflight` file. Verified extents are recorded in the
//! catalog only after the bytes they describe were flushed, so a crash loses at most the
//! work since the last checkpoint and never records bytes that are not on disk.

use super::*;
use rusqlite::TransactionBehavior;
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Interrupted downloads nobody resumed for this long are reclaimed at startup.
pub const PARTIAL_RETENTION_SECS: i64 = 14 * 24 * 3600;
const DIGEST_CHUNK: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedExtent {
    pub end: u64,
    pub crc32: u32,
    pub message_id: String,
}

/// Keeps reconciliation from reclaiming a stage that a running job still writes to.
struct LiveStage {
    live: Arc<Mutex<HashSet<String>>>,
    id: String,
}

impl Drop for LiveStage {
    fn drop(&mut self) {
        if let Ok(mut live) = self.live.lock() {
            live.remove(&self.id);
        }
    }
}

/// A private scratch file next to the stages. It is deleted when dropped, and startup
/// removes one that a crash left behind.
pub struct Scratch {
    file: Option<Arc<File>>,
    staging: Arc<Directory>,
    live: LiveStage,
}

impl Scratch {
    pub fn file(&self) -> &Arc<File> {
        self.file.as_ref().expect("scratch file is open until drop")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Windows cannot delete a file that is still open.
        self.file = None;
        if let Err(err) = self.staging.remove(&self.live.id) {
            tracing::warn!(error = %err, "unable to remove a scratch file");
        }
    }
}

/// What an interrupted download has on disk, read without opening it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialDownload {
    pub size: u64,
    /// Verified ranges in order.
    pub ranges: Vec<std::ops::Range<u64>>,
}

/// An interrupted download as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PartialSummary {
    pub file_id: FileId,
    pub dest_rel_path: String,
    pub bytes_done: u64,
    pub byte_size: Option<u64>,
    pub updated_at_utc: i64,
    /// The user took it off the list. Its parts are still there.
    pub cleared: bool,
}

pub struct StagedFile {
    op: Intent,
    file: Arc<File>,
    size: Option<u64>,
    file_crc32: Option<u32>,
    extents: BTreeMap<u64, StagedExtent>,
    /// Starts of extents not yet recorded in the catalog.
    pending: Vec<u64>,
    dropped: bool,
    _live: LiveStage,
}

/// Content identity of a complete stage, computed from the bytes on disk.
#[derive(Clone, Debug)]
pub struct StageDigest {
    pub blake3_hex: String,
    pub crc32: u32,
    pub size: u64,
    /// Extents whose bytes no longer match what was recorded for them.
    pub damaged: Vec<u64>,
}

impl StagedFile {
    pub fn file(&self) -> Arc<File> {
        self.file.clone()
    }
    /// Path below the destination folder that this stage will be published at.
    pub fn destination(&self) -> &str {
        &self.op.dest
    }
    pub fn size(&self) -> Option<u64> {
        self.size
    }
    pub fn file_crc32(&self) -> Option<u32> {
        self.file_crc32
    }
    pub fn extents(&self) -> &BTreeMap<u64, StagedExtent> {
        &self.extents
    }
    pub fn covered(&self) -> u64 {
        self.extents.iter().map(|(s, e)| e.end - s).sum()
    }
    pub fn is_complete(&self) -> bool {
        // Extents never overlap, so coverage equal to the size leaves no gap.
        self.size.is_some_and(|size| self.covered() == size)
    }
    pub fn declare(&mut self, size: u64, file_crc32: Option<u32>) {
        self.size = Some(size);
        self.file_crc32 = self.file_crc32.or(file_crc32);
    }

    /// Ranges inside `start..end` that no extent covers yet.
    pub fn gaps(&self, start: u64, end: u64) -> Vec<std::ops::Range<u64>> {
        let mut gaps = Vec::new();
        let mut at = start;
        let first = self
            .extents
            .range(..=start)
            .next_back()
            .map_or(start, |(&s, _)| s);
        for (&s, extent) in self.extents.range(first..end.max(first)) {
            if extent.end <= at {
                continue;
            }
            if s > at {
                gaps.push(at..s);
            }
            at = extent.end;
        }
        if at < end {
            gaps.push(at..end);
        }
        gaps
    }

    /// Records bytes that were written to [`Self::file`]. The range must be a gap.
    pub fn record(&mut self, start: u64, extent: StagedExtent) -> Result<(), ContractError> {
        let free = self.gaps(start, extent.end);
        if free.len() != 1 || free[0] != (start..extent.end) {
            return Err(persist("staged extent overlaps verified bytes"));
        }
        self.pending.push(start);
        self.extents.insert(start, extent);
        Ok(())
    }

    /// Forgets damaged extents so that their articles are fetched again.
    pub fn forget(&mut self, starts: &[u64]) {
        for start in starts {
            self.extents.remove(start);
        }
        self.dropped = true;
    }

    /// Forgets everything, including the declared size.
    pub fn reset(&mut self) {
        self.extents.clear();
        self.pending.clear();
        self.size = None;
        self.file_crc32 = None;
        self.dropped = true;
    }

    pub fn has_unsaved(&self) -> bool {
        self.dropped || !self.pending.is_empty()
    }
}

fn offset_from_sql(value: i64) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, value))
}

fn offset_to_sql(value: u64) -> Result<i64, ContractError> {
    i64::try_from(value).map_err(persist)
}

/// Hashes a stage from disk and checks every extent against its recorded CRC32.
/// Blocking: run it off the async runtime.
pub fn digest_stage(
    file: &File,
    size: u64,
    extents: &BTreeMap<u64, StagedExtent>,
    cancel: &AtomicBool,
) -> Result<StageDigest, ContractError> {
    let mut blake = blake3::Hasher::new();
    let mut whole = crc32fast::Hasher::new();
    let mut damaged = Vec::new();
    let mut buf = vec![0; DIGEST_CHUNK];
    for (&start, extent) in extents {
        let mut part = crc32fast::Hasher::new();
        let mut at = start;
        while at < extent.end {
            if cancel.load(Ordering::Acquire) {
                return Err(persist("cancelled by user"));
            }
            let n = (extent.end - at).min(buf.len() as u64) as usize;
            pio::read_exact_at(file, &mut buf[..n], at).map_err(persist)?;
            blake.update(&buf[..n]);
            part.update(&buf[..n]);
            at += n as u64;
        }
        whole.combine(&part);
        if part.finalize() != extent.crc32 {
            damaged.push(start);
        }
    }
    Ok(StageDigest {
        blake3_hex: blake.finalize().to_hex().to_string(),
        crc32: whole.finalize(),
        size,
        damaged,
    })
}

impl FilesystemIntentManager<'_> {
    /// Resumes the newest interrupted stage of `file`, or creates an empty one.
    pub fn open_stage(
        &self,
        file: FileId,
        kind: DestinationRoot,
        dest: &str,
    ) -> Result<StagedFile, ContractError> {
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        match self.resume(file, kind, Some(dest))? {
            Some(stage) => Ok(stage),
            None => self.create(file, kind, dest),
        }
    }

    /// Resumes the newest interrupted download of `file`, keeping its destination.
    pub fn resume_stage(&self, file: FileId) -> Result<Option<StagedFile>, ContractError> {
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        self.resume(file, DestinationRoot::Downloads, None)
    }

    /// The newest interrupted download of `file` whose size is known.
    pub fn partial_download(&self, file: FileId) -> Result<Option<PartialDownload>, ContractError> {
        let handle = self.catalog.lock()?;
        let found: Option<(String, i64)> = handle
            .conn
            .query_row(
                "SELECT p.op_id,p.file_size FROM download_partials p
                 JOIN filesystem_operations o ON o.op_id=p.op_id
                 WHERE o.file_id=? AND o.state='staging' AND p.file_size IS NOT NULL
                 ORDER BY p.updated_at_utc DESC LIMIT 1",
                [file.get()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(persist)?;
        let Some((op, size)) = found else {
            return Ok(None);
        };
        let ranges = handle
            .conn
            .prepare("SELECT range_start,range_end FROM download_partial_extents WHERE op_id=? ORDER BY range_start")
            .map_err(persist)?
            .query_map([op], |r| Ok(offset_from_sql(r.get(0)?)?..offset_from_sql(r.get(1)?)?))
            .map_err(persist)?
            .collect::<rusqlite::Result<_>>()
            .map_err(persist)?;
        Ok(Some(PartialDownload {
            size: offset_from_sql(size).map_err(persist)?,
            ranges,
        }))
    }

    /// Every interrupted download, newest first, including those a job is working on.
    pub fn list_partials(&self) -> Result<Vec<PartialSummary>, ContractError> {
        self.partial_summaries(true)
    }

    pub fn visible_partials(&self) -> Result<Vec<PartialSummary>, ContractError> {
        self.partial_summaries(false)
    }

    fn partial_summaries(
        &self,
        include_cleared: bool,
    ) -> Result<Vec<PartialSummary>, ContractError> {
        let reader = self.catalog.checkout_reader()?;
        let mut stmt = reader
            .prepare(
                "SELECT o.file_id,o.dest_rel_path,p.file_size,p.updated_at_utc,p.cleared,
                        (SELECT COALESCE(SUM(e.range_end-e.range_start),0)
                         FROM download_partial_extents e WHERE e.op_id=p.op_id)
                 FROM download_partials p JOIN filesystem_operations o ON o.op_id=p.op_id
                 WHERE o.state='staging' AND (?1 OR p.cleared=0) ORDER BY p.updated_at_utc DESC,o.op_id",
            )
            .map_err(persist)?;
        stmt.query_map([include_cleared], |r| {
            Ok(PartialSummary {
                file_id: FileId(r.get(0)?),
                dest_rel_path: r.get(1)?,
                byte_size: r
                    .get::<_, Option<i64>>(2)?
                    .map(offset_from_sql)
                    .transpose()?,
                updated_at_utc: r.get(3)?,
                cleared: r.get(4)?,
                bytes_done: offset_from_sql(r.get(5)?)?,
            })
        })
        .map_err(persist)?
        .collect::<rusqlite::Result<_>>()
        .map_err(persist)
    }

    /// Takes the interrupted downloads of these files off the list, and returns how many. Their
    /// parts stay, so that downloading a file again goes on from them.
    pub fn clear_partials(&self, files: &[FileId]) -> Result<usize, ContractError> {
        let mut handle = self.catalog.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist)?;
        let mut cleared = 0;
        {
            let mut clear = tx
                .prepare(
                    "UPDATE download_partials AS p SET cleared=1 WHERE cleared=0 AND EXISTS
                       (SELECT 1 FROM filesystem_operations o WHERE o.op_id=p.op_id AND o.file_id=? AND o.state='staging')",
                )
                .map_err(persist)?;
            for file in files {
                cleared += clear.execute([file.get()]).map_err(persist)?;
            }
        }
        tx.commit().map_err(persist)?;
        Ok(cleared)
    }

    pub fn create_scratch(&self) -> Result<Scratch, ContractError> {
        let root = self.root.directory.child("downloads", false)?;
        verify_private(&root)?;
        let staging = root.child(".inflight", true)?;
        verify_private(&staging)?;
        let live = self.mark_live(&uuid::Uuid::new_v4().to_string())?;
        let file = staging
            .leaf(&live.id, OpenMode::New)?
            .ok_or_else(|| persist("missing newly created scratch file"))?;
        Ok(Scratch {
            file: Some(Arc::new(file)),
            staging,
            live,
        })
    }

    fn resume(
        &self,
        file: FileId,
        kind: DestinationRoot,
        dest: Option<&str>,
    ) -> Result<Option<StagedFile>, ContractError> {
        for op in self.resumable(file, kind)? {
            if self.is_live(&op.id)? {
                continue;
            }
            match self.reopen(&op, dest.unwrap_or(&op.dest)) {
                Ok(Some(stage)) => {
                    self.list_again(&op.id)?;
                    return Ok(Some(stage));
                }
                // Lost or replaced on disk: retire the record and start again.
                Ok(None) | Err(ContractError::UnsafePathRedirection(_)) => {
                    self.state(&op, "abandoned")?;
                }
                Err(err) => return Err(err),
            }
        }
        Ok(None)
    }

    fn resumable(&self, file: FileId, kind: DestinationRoot) -> Result<Vec<Intent>, ContractError> {
        let handle = self.catalog.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT o.op_id,o.file_id,o.dest_root_kind,o.dest_rel_path,o.staging_rel_path,o.expected_blake3_hex,o.expected_size,
                 o.staged_dev_or_vol,o.staged_ino_or_file_id,o.state
                 FROM filesystem_operations o JOIN download_partials p ON p.op_id=o.op_id
                 WHERE o.file_id=? AND o.dest_root_kind=? AND o.state='staging' ORDER BY p.updated_at_utc DESC",
            )
            .map_err(persist)?;
        stmt.query_map(params![file.get(), kind.name()], Intent::read)
            .map_err(persist)?
            .collect::<rusqlite::Result<_>>()
            .map_err(persist)
    }

    fn reopen(&self, op: &Intent, dest: &str) -> Result<Option<StagedFile>, ContractError> {
        let (root, staging) = self.root_dirs(op)?;
        destination(&root, dest)?;
        let Some(file) = staging.leaf(&op.id, OpenMode::Update)? else {
            return Ok(None);
        };
        if !op.is_stage(&file)? {
            return Ok(None);
        }
        let length = file.metadata().map_err(persist)?.len();
        let handle = self.catalog.lock()?;
        let (size, file_crc32): (Option<i64>, Option<u32>) = handle
            .conn
            .query_row(
                "SELECT file_size,file_crc32 FROM download_partials WHERE op_id=?",
                [&op.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persist)?;
        let size = size.map(offset_from_sql).transpose().map_err(persist)?;
        let mut stmt = handle
            .conn
            .prepare("SELECT range_start,range_end,crc32,message_id FROM download_partial_extents WHERE op_id=? ORDER BY range_start")
            .map_err(persist)?;
        let extents: BTreeMap<u64, StagedExtent> = stmt
            .query_map([&op.id], |r| {
                Ok((
                    offset_from_sql(r.get(0)?)?,
                    StagedExtent {
                        end: offset_from_sql(r.get(1)?)?,
                        crc32: r.get(2)?,
                        message_id: r.get(3)?,
                    },
                ))
            })
            .map_err(persist)?
            .collect::<rusqlite::Result<_>>()
            .map_err(persist)?;
        drop(stmt);
        // The file was flushed before its extents were recorded, so a shorter file
        // is not the one we wrote.
        if extents
            .last_key_value()
            .is_some_and(|(_, e)| e.end > length)
        {
            return Ok(None);
        }
        handle
            .conn
            .execute(
                "UPDATE filesystem_operations SET dest_rel_path=?,updated_at_utc=unixepoch() WHERE op_id=?",
                params![dest, op.id],
            )
            .map_err(persist)?;
        drop(handle);
        Ok(Some(StagedFile {
            op: Intent {
                dest: dest.into(),
                ..op.clone()
            },
            file: Arc::new(file),
            size,
            file_crc32,
            extents,
            pending: Vec::new(),
            dropped: false,
            _live: self.mark_live(&op.id)?,
        }))
    }

    fn create(
        &self,
        file: FileId,
        kind: DestinationRoot,
        dest: &str,
    ) -> Result<StagedFile, ContractError> {
        let mut op = Intent::new(file, kind, dest)?;
        let (root, staging) = self.root_dirs(&op)?;
        destination(&root, dest)?;
        self.insert(&op)?;
        let created = (|| {
            let handle = staging
                .leaf(&op.id, OpenMode::New)?
                .ok_or_else(|| persist("missing newly created stage"))?;
            op.identity = op.identify(&staging, &handle)?;
            self.record_identity(&op)?;
            self.catalog
                .lock()?
                .conn
                .execute(
                    "INSERT INTO download_partials(op_id,updated_at_utc) VALUES(?,unixepoch())",
                    [&op.id],
                )
                .map_err(persist)?;
            Ok(handle)
        })();
        match created {
            Ok(handle) => Ok(StagedFile {
                file: Arc::new(handle),
                size: None,
                file_crc32: None,
                extents: BTreeMap::new(),
                pending: Vec::new(),
                dropped: false,
                _live: self.mark_live(&op.id)?,
                op,
            }),
            Err(err) => {
                let _ = self.discard_failed_stage(&op);
                Err(err)
            }
        }
    }

    pub(super) fn is_live(&self, id: &str) -> Result<bool, ContractError> {
        Ok(self
            .root
            .live_stages
            .lock()
            .map_err(|_| persist("live stage lock poisoned"))?
            .contains(id))
    }

    fn mark_live(&self, id: &str) -> Result<LiveStage, ContractError> {
        self.root
            .live_stages
            .lock()
            .map_err(|_| persist("live stage lock poisoned"))?
            .insert(id.to_owned());
        Ok(LiveStage {
            live: self.root.live_stages.clone(),
            id: id.to_owned(),
        })
    }

    /// Records extents whose bytes the caller has already flushed with `sync_data`.
    pub fn checkpoint_stage(&self, stage: &mut StagedFile) -> Result<(), ContractError> {
        let mut handle = self.catalog.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist)?;
        let known = tx
            .execute(
                "UPDATE download_partials SET file_size=?,file_crc32=?,updated_at_utc=unixepoch() WHERE op_id=?",
                params![stage.size.map(offset_to_sql).transpose()?, stage.file_crc32, stage.op.id],
            )
            .map_err(persist)?;
        if known != 1 {
            return Err(persist("download staging record was removed"));
        }
        if stage.dropped {
            tx.execute(
                "DELETE FROM download_partial_extents WHERE op_id=?",
                [&stage.op.id],
            )
            .map_err(persist)?;
            stage.pending = stage.extents.keys().copied().collect();
        }
        {
            let mut insert = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO download_partial_extents(op_id,range_start,range_end,crc32,message_id) VALUES(?,?,?,?,?)",
                )
                .map_err(persist)?;
            for start in &stage.pending {
                if let Some(e) = stage.extents.get(start) {
                    insert
                        .execute(params![
                            stage.op.id,
                            offset_to_sql(*start)?,
                            offset_to_sql(e.end)?,
                            e.crc32,
                            e.message_id
                        ])
                        .map_err(persist)?;
                }
            }
        }
        tx.commit().map_err(persist)?;
        stage.pending.clear();
        stage.dropped = false;
        Ok(())
    }

    /// Publishes a complete stage under its destination without copying it.
    /// `digest` must come from [`digest_stage`] on this stage after its last write.
    pub fn publish_stage(
        &self,
        stage: StagedFile,
        digest: &StageDigest,
    ) -> Result<String, ContractError> {
        if !stage.is_complete() || stage.size != Some(digest.size) || !digest.damaged.is_empty() {
            return Err(persist("staged file is not complete"));
        }
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        let StagedFile {
            mut op,
            file,
            _live,
            ..
        } = stage;
        op.size = i64::try_from(digest.size).map_err(persist)?;
        op.digest = digest.blake3_hex.clone();
        let mut publishing = false;
        let result = (|| {
            let (root, staging) = self.root_dirs(&op)?;
            let (parent, name) = destination(&root, &op.dest)?;
            // Windows cannot remove the staging name while any handle to it is open, so
            // the caller must have let go of every clone of this one.
            let file =
                Arc::into_inner(file).ok_or_else(|| persist("staged file is still in use"))?;
            file.sync_all().map_err(persist)?;
            drop(file);
            staging.sync()?;
            self.mark_publishing(&op)?;
            publishing = true;
            op.publish_name(&staging, &parent, name)?;
            // The digest was just computed from this same file object.
            self.finish(&op, &root, &staging, &parent, Content::JustHashed)?;
            // The copy is published and recorded. A leftover staging name, for example one
            // that a virus scanner holds open, is removed at the next start.
            if let Err(err) = self.cleanup(&op, &staging) {
                tracing::warn!(error = %err, "unable to remove a published staging file");
            }
            Ok(())
        })();
        if let Err(err) = result {
            // Before that, for example when the folder is gone, the parts are kept for a retry.
            if publishing {
                let _ = self.record_error(&op, &err);
                let _ = self.forget_partial(&op.id);
            }
            return Err(err);
        }
        self.forget_partial(&op.id)?;
        Ok(op.id)
    }

    /// An interrupted download that goes on is on the list, also after the user cleared it.
    fn list_again(&self, id: &str) -> Result<(), ContractError> {
        self.catalog
            .lock()?
            .conn
            .execute(
                "UPDATE download_partials SET cleared=0 WHERE op_id=? AND cleared=1",
                [id],
            )
            .map(drop)
            .map_err(persist)
    }

    fn forget_partial(&self, id: &str) -> Result<(), ContractError> {
        self.catalog
            .lock()?
            .conn
            .execute("DELETE FROM download_partials WHERE op_id=?", [id])
            .map(drop)
            .map_err(persist)
    }

    /// Deletes a stage and its record.
    pub fn discard_stage(&self, stage: StagedFile) -> Result<(), ContractError> {
        let op = stage.op.clone();
        drop(stage);
        self.discard_failed_stage(&op)?;
        self.forget_partial(&op.id)
    }

    /// Deletes every interrupted stage of `file` that no running job holds.
    pub fn discard_partials(&self, file: FileId) -> Result<usize, ContractError> {
        let removed = self.discard_parts(file)?;
        self.sweep_orphaned_stages()?;
        Ok(removed)
    }

    /// Like `discard_partials`, for one of many files. The caller sweeps once after the last one.
    pub fn discard_parts(&self, file: FileId) -> Result<usize, ContractError> {
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        let mut removed = 0;
        for op in self.resumable(file, DestinationRoot::Downloads)? {
            if !self.is_live(&op.id)? {
                self.discard_failed_stage(&op)?;
                self.forget_partial(&op.id)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Reclaims staged files whose record is gone, because their catalog entry was
    /// deleted while parts of the download were being kept.
    pub fn sweep_orphaned_stages(&self) -> Result<usize, ContractError> {
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        self.sweep_orphans()
    }

    pub(super) fn sweep_orphans(&self) -> Result<usize, ContractError> {
        let root = self.root.directory.child("downloads", false)?;
        let staging = root.child(".inflight", true)?;
        verify_private(&staging)?;
        let mut removed = 0;
        for entry in
            std::fs::read_dir(self.root.path().join("downloads/.inflight")).map_err(persist)?
        {
            let Ok(name) = entry.map_err(persist)?.file_name().into_string() else {
                continue;
            };
            // Only names this module generates, and never one still being written.
            if uuid::Uuid::try_parse(&name).is_err() || self.is_live(&name)? {
                continue;
            }
            let known: bool = self
                .catalog
                .lock()?
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM filesystem_operations WHERE op_id=?)",
                    [&name],
                    |r| r.get(0),
                )
                .map_err(persist)?;
            if !known && staging.leaf(&name, OpenMode::Read)?.is_some() {
                staging.remove(&name)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Whether startup reconciliation must leave this `staging` intent alone.
    pub(super) fn keep_for_resume(&self, op: &Intent) -> Result<bool, ContractError> {
        if self.is_live(&op.id)? {
            return Ok(true);
        }
        self.catalog
            .lock()?
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM download_partials p WHERE p.op_id=?1 AND p.updated_at_utc>unixepoch()-?2
                   AND EXISTS(SELECT 1 FROM download_partial_extents e WHERE e.op_id=p.op_id))",
                params![op.id, PARTIAL_RETENTION_SECS],
                |r| r.get(0),
            )
            .map_err(persist)
    }
}
