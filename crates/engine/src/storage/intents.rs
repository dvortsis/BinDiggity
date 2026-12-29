use super::directory::{Directory, OpenMode};
use super::private_root::verify_private;
use super::{
    FileObjectIdentity, PrivateRootManager, link, move_new, persist, pio,
    query_file_object_identity, random_uuid, validate_leaf,
};
use crate::catalog::SqliteCatalog;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{OptionalExtension, Row, params};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Write};
use std::sync::Arc;

mod staged;
pub use staged::{PARTIAL_RETENTION_SECS, StageDigest, StagedExtent, StagedFile, digest_stage};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DestinationRoot {
    Downloads,
    Cache,
    Backups,
}
impl DestinationRoot {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Downloads => "downloads",
            Self::Cache => "cache",
            Self::Backups => "backups",
        }
    }
}

pub struct FilesystemIntentManager<'a> {
    root: &'a PrivateRootManager,
    catalog: &'a SqliteCatalog,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReconcileCounts {
    pub finalized: usize,
    pub conflicts: usize,
    pub unsafe_paths: usize,
    pub abandoned: usize,
    pub residuals_removed: usize,
}

#[derive(Clone)]
struct Intent {
    id: String,
    file: i64,
    kind: String,
    dest: String,
    staging: String,
    digest: String,
    size: i64,
    identity: FileObjectIdentity,
    state: String,
}

/// Whether publication still has to prove that the destination holds the expected bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Unverified,
    JustHashed,
}

impl Intent {
    fn new(file: FileId, kind: DestinationRoot, dest: &str) -> Result<Self, ContractError> {
        let id = random_uuid()?;
        Ok(Self {
            staging: format!(".inflight/{id}"),
            id,
            file: file.get(),
            kind: kind.name().into(),
            dest: dest.into(),
            digest: String::new(),
            size: 0,
            identity: FileObjectIdentity {
                volume_or_dev: String::new(),
                file_id_or_ino: String::new(),
            },
            state: "staging".into(),
        })
    }
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            file: r.get(1)?,
            kind: r.get(2)?,
            dest: r.get(3)?,
            staging: r.get(4)?,
            digest: r.get(5)?,
            size: r.get(6)?,
            identity: FileObjectIdentity {
                volume_or_dev: r.get(7)?,
                file_id_or_ino: r.get(8)?,
            },
            state: r.get(9)?,
        })
    }
    fn check(&self) -> Result<(), ContractError> {
        validate_leaf(&self.id)?;
        if self.staging != format!(".inflight/{}", self.id)
            || !matches!(self.kind.as_str(), "downloads" | "cache" | "backups")
        {
            return Err(ContractError::UnsafePathRedirection(
                "invalid intent staging path or root".into(),
            ));
        }
        Ok(())
    }

    /// Which file object the stage is. Without hard links there is no file number to rely on,
    /// because exFAT derives it from the place of the name. The random name of the stage
    /// identifies it then, and its digest is what publication relies on.
    fn identify(
        &self,
        staging: &Directory,
        file: &File,
    ) -> Result<FileObjectIdentity, ContractError> {
        if staging.features.hard_links {
            query_file_object_identity(file)
        } else {
            Ok(self.by_name())
        }
    }

    fn by_name(&self) -> FileObjectIdentity {
        FileObjectIdentity {
            volume_or_dev: "name".into(),
            file_id_or_ino: self.id.clone(),
        }
    }

    /// Whether `file`, opened by the name of the stage, is the one that was written.
    /// An identity that was never recorded proves nothing.
    fn is_stage(&self, file: &File) -> Result<bool, ContractError> {
        Ok(self.identity == self.by_name() || query_file_object_identity(file)? == self.identity)
    }

    /// Gives the stage its destination name. With hard links it keeps the staging name too,
    /// until the catalog knows about the copy.
    fn publish_name(
        &self,
        staging: &Directory,
        parent: &Directory,
        name: &str,
    ) -> Result<(), ContractError> {
        if !staging.features.hard_links {
            return move_new(staging, &self.id, parent, name);
        }
        let linked = link(staging, &self.id, parent, name)?;
        if self.identity != self.by_name() && linked != self.identity {
            return Err(conflict(self));
        }
        Ok(())
    }
}

fn destination<'a>(
    root: &Arc<Directory>,
    rel: &'a str,
) -> Result<(Arc<Directory>, &'a str), ContractError> {
    let mut parts = rel.split('/').peekable();
    if parts
        .peek()
        .is_some_and(|name| name.eq_ignore_ascii_case(".inflight"))
    {
        return Err(ContractError::UnsafePathRedirection(
            "reserved .inflight path".into(),
        ));
    }
    let mut parent = root.clone();
    while let Some(name) = parts.next() {
        validate_leaf(name)?;
        if parts.peek().is_none() {
            return Ok((parent, name));
        }
        parent = parent.child(name, false)?;
    }
    Err(ContractError::UnsafePathRedirection(
        "empty destination".into(),
    ))
}

impl<'a> FilesystemIntentManager<'a> {
    pub fn new(root: &'a PrivateRootManager, catalog: &'a SqliteCatalog) -> Self {
        Self { root, catalog }
    }

    /// Destination uses slash-separated names relative to the selected managed root.
    pub fn publish(
        &self,
        file: FileId,
        kind: DestinationRoot,
        dest: &str,
        data: impl Read,
    ) -> Result<String, ContractError> {
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        let mut op = Intent::new(file, kind, dest)?;
        self.insert(&op)?;
        let result = self.stage_and_publish(&mut op, data);
        if let Err(e) = &result {
            let _ = self.record_error(&op, e);
            let _ = self.discard_failed_stage(&op);
        }
        result.map(|_| op.id)
    }

    fn insert(&self, op: &Intent) -> Result<(), ContractError> {
        self.catalog.lock()?.conn.execute(
            "INSERT INTO filesystem_operations(op_id,file_id,staging_rel_path,dest_root_kind,dest_rel_path,expected_blake3_hex,expected_size,
              staged_dev_or_vol,staged_ino_or_file_id,state,updated_at_utc) VALUES(?,?,?,?,?,'',0,'','','staging',unixepoch())",
            params![op.id,op.file,op.staging,op.kind,op.dest]).map(drop).map_err(persist)
    }

    fn record_identity(&self, op: &Intent) -> Result<(), ContractError> {
        self.catalog.lock()?.conn.execute(
            "UPDATE filesystem_operations SET staged_dev_or_vol=?,staged_ino_or_file_id=? WHERE op_id=?",
            params![op.identity.volume_or_dev,op.identity.file_id_or_ino,op.id]).map(drop).map_err(persist)
    }

    fn mark_publishing(&self, op: &Intent) -> Result<(), ContractError> {
        self.catalog.lock()?.conn.execute(
            "UPDATE filesystem_operations SET expected_blake3_hex=?,expected_size=?,state='publishing',updated_at_utc=unixepoch() WHERE op_id=?",
            params![op.digest,op.size,op.id]).map_err(persist)
            .and_then(|changed| if changed == 1 { Ok(()) } else { Err(persist("publication record was removed")) })
    }

    /// A failure before the intent reached `publishing` (read error, full disk)
    /// has published nothing, so its staged bytes are reclaimed at once instead
    /// of waiting for the next startup reconciliation. A `publishing` intent is
    /// left for [`Self::reconcile_intents`], which can still finalize it.
    fn discard_failed_stage(&self, op: &Intent) -> Result<(), ContractError> {
        let abandoned = self.catalog.lock()?.conn.execute(
            "UPDATE filesystem_operations SET state='abandoned',updated_at_utc=unixepoch() WHERE op_id=? AND state='staging'",
            [&op.id]).map_err(persist)?;
        if abandoned == 0 {
            return Ok(());
        }
        let (_, staging) = self.root_dirs(op)?;
        match staging.leaf(&op.id, OpenMode::Read)? {
            // The identity is only recorded once the stage file exists; an
            // unrecorded one cannot be proven ours and is left in place.
            Some(file) if op.is_stage(&file)? => {
                drop(file);
                staging.remove(&op.id)
            }
            _ => Ok(()),
        }
    }

    fn root_dirs(&self, op: &Intent) -> Result<(Arc<Directory>, Arc<Directory>), ContractError> {
        op.check()?;
        let root = self.root.destination_dir(&op.kind)?;
        verify_private(&root)?;
        let staging = root.child(".inflight", true)?;
        verify_private(&staging)?;
        Ok((root, staging))
    }

    fn stage_and_publish(&self, op: &mut Intent, mut data: impl Read) -> Result<(), ContractError> {
        let (root, staging) = self.root_dirs(op)?;
        let (parent, name) = destination(&root, &op.dest)?;
        let mut file = staging
            .leaf(&op.id, OpenMode::New)?
            .ok_or_else(|| persist("missing newly created stage"))?;
        op.identity = op.identify(&staging, &file)?;
        self.record_identity(op)?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = [0; 64 * 1024];
        loop {
            let n = data.read(&mut buf).map_err(persist)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(persist)?;
            hasher.update(&buf[..n]);
        }
        file.sync_all().map_err(persist)?;
        staging.sync()?;
        op.size = i64::try_from(file.metadata().map_err(persist)?.len()).map_err(persist)?;
        op.digest = hasher.finalize().to_hex().to_string();
        self.mark_publishing(op)?;
        drop(file);
        // Keep the validated parent through publication. Recheck the named
        // destination before enrolling its logical path in the catalog.
        op.publish_name(&staging, &parent, name)?;
        self.finish(op, &root, &staging, &parent, Content::Unverified)?;
        self.cleanup(op, &staging)?;
        Ok(())
    }

    fn finish(
        &self,
        op: &Intent,
        root: &Arc<Directory>,
        staging: &Directory,
        published_parent: &Directory,
        content: Content,
    ) -> Result<(), ContractError> {
        let (parent, name) = destination(root, &op.dest)?;
        if query_file_object_identity(&parent.file)?
            != query_file_object_identity(&published_parent.file)?
        {
            return Err(ContractError::UnsafePathRedirection(
                "destination parent changed".into(),
            ));
        }
        let dest = parent
            .leaf(name, OpenMode::Read)?
            .ok_or_else(|| conflict(op))?;
        if staging.features.hard_links {
            let stage = staging
                .leaf(&op.id, OpenMode::Read)?
                .ok_or_else(|| conflict(op))?;
            if !op.is_stage(&stage)?
                || query_file_object_identity(&dest)? != query_file_object_identity(&stage)?
            {
                return Err(conflict(op));
            }
        }
        if content == Content::Unverified && !matches_digest(op, &dest)? {
            return Err(conflict(op));
        }
        parent.sync()?;
        let mut handle = self.catalog.lock()?;
        let tx = handle.conn.transaction().map_err(persist)?;
        tx.execute(
            "INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
             VALUES(?,?,?,?,'finalized',unixepoch())
             ON CONFLICT(managed_rel_path) DO UPDATE SET
               file_id=excluded.file_id,
               blake3_hex=excluded.blake3_hex,
               byte_size=excluded.byte_size,
               state='finalized',
               verified_at_utc=excluded.verified_at_utc",
            params![op.file,format!("{}/{}",op.kind,op.dest),op.digest,op.size],
        )
        .map_err(persist)?;
        tx.execute("UPDATE filesystem_operations SET state='finalized',updated_at_utc=unixepoch() WHERE op_id=?", [&op.id]).map_err(persist)?;
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision=catalog_revision+1 WHERE id=1",
            [],
        )
        .map_err(persist)?;
        tx.commit().map_err(persist)
    }

    fn cleanup(&self, op: &Intent, staging: &Directory) -> Result<bool, ContractError> {
        if let Some(file) = staging.leaf(&op.id, OpenMode::Read)?
            && op.is_stage(&file)?
        {
            drop(file);
            staging.remove(&op.id)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn state(&self, op: &Intent, state: &str) -> Result<(), ContractError> {
        self.catalog.lock()?.conn.execute(
            "UPDATE filesystem_operations SET state=?,updated_at_utc=unixepoch() WHERE op_id=? AND state IN ('publishing','staging')",
            params![state,op.id]).map_err(persist)?;
        Ok(())
    }

    fn record_error(&self, op: &Intent, err: &ContractError) -> Result<(), ContractError> {
        match err {
            ContractError::UnsafePathRedirection(_) => self.state(op, "unsafe_path_redirection"),
            ContractError::ExternalFileConflict(_) => {
                self.state(op, "conflict_external_file_exists")?;
                // This intent never continues, so its staged bytes only take up space.
                let (_, staging) = self.root_dirs(op)?;
                self.cleanup(op, &staging).map(drop)
            }
            _ => Ok(()), // Transient I/O or SQL failure: leave the durable intent retryable.
        }
    }

    /// The intents that still need something: those not in a final state, and those whose stage
    /// is still there. Every other one is a file published long ago. There is one for each
    /// download ever made, so looking for each stage by itself would make every start slower.
    pub(super) fn unsettled(&self) -> Result<Vec<String>, ContractError> {
        let mut found = BTreeSet::new();
        for kind in ["downloads", "cache", "backups"] {
            let folder = self
                .root
                .resolve_managed_path(&format!("{kind}/.inflight"))?;
            match std::fs::read_dir(folder) {
                Ok(entries) => {
                    for entry in entries {
                        found.extend(entry.map_err(persist)?.file_name().into_string().ok());
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(persist(err)),
            }
        }
        let handle = self.catalog.lock()?;
        // These two states have an index. The names above are checked one by one.
        let mut open = handle
            .conn
            .prepare(
                "SELECT op_id FROM filesystem_operations WHERE state IN ('staging','publishing')",
            )
            .map_err(persist)?;
        for id in open.query_map([], |r| r.get(0)).map_err(persist)? {
            found.insert(id.map_err(persist)?);
        }
        Ok(found.into_iter().collect())
    }

    pub fn reconcile_intents(&self) -> Result<ReconcileCounts, ContractError> {
        self.root.check_downloads_identity(self.catalog)?;
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        let mut counts = ReconcileCounts::default();
        for id in self.unsettled()? {
            let op = self.catalog.lock()?.conn.query_row(
                "SELECT op_id,file_id,dest_root_kind,dest_rel_path,staging_rel_path,expected_blake3_hex,expected_size,
                 staged_dev_or_vol,staged_ino_or_file_id,state FROM filesystem_operations WHERE op_id=?1",
                [&id], Intent::read).optional().map_err(persist)?;
            let Some(op) = op else {
                continue;
            };
            match self.recover(&op, &mut counts) {
                Ok(()) => {}
                Err(err @ ContractError::UnsafePathRedirection(_)) => {
                    self.record_error(&op, &err)?;
                    counts.unsafe_paths += 1;
                }
                Err(err @ ContractError::ExternalFileConflict(_)) => {
                    self.record_error(&op, &err)?;
                    counts.conflicts += 1;
                }
                // It is tried again at the next start, and the others don't wait for it.
                Err(err) => {
                    tracing::warn!(op_id = %op.id, error = %err, "unable to recover a publication");
                }
            }
        }
        counts.residuals_removed += self.sweep_orphans()?;
        Ok(counts)
    }

    /// Finishes a publication of `file` at `dest` that failed after the file was complete, for
    /// example because the catalog could not be written. Returns whether the file is there now.
    pub fn finish_interrupted(
        &self,
        file: FileId,
        kind: DestinationRoot,
        dest: &str,
    ) -> Result<bool, ContractError> {
        // Every publication holds this until its end, so what is found below has stopped.
        let _serial = self
            .root
            .intents
            .lock()
            .map_err(|_| persist("intent lock poisoned"))?;
        let ops: Vec<Intent> = self
            .catalog
            .lock()?
            .conn
            .prepare(
                "SELECT op_id,file_id,dest_root_kind,dest_rel_path,staging_rel_path,expected_blake3_hex,expected_size,
                 staged_dev_or_vol,staged_ino_or_file_id,state FROM filesystem_operations
                 WHERE state='publishing' AND file_id=?1 AND dest_root_kind=?2 AND dest_rel_path=?3",
            )
            .and_then(|mut stmt| {
                stmt.query_map(params![file.get(), kind.name(), dest], Intent::read)?
                    .collect()
            })
            .map_err(persist)?;
        let mut counts = ReconcileCounts::default();
        for op in ops {
            if let Err(err) = self.recover(&op, &mut counts) {
                self.record_error(&op, &err)?;
                return Err(err);
            }
        }
        Ok(counts.finalized > 0)
    }

    fn recover(&self, op: &Intent, counts: &mut ReconcileCounts) -> Result<(), ContractError> {
        let (root, staging) = self.root_dirs(op)?;
        match op.state.as_str() {
            "publishing" => {
                let (parent, name) = destination(&root, &op.dest)?;
                let dest = parent.leaf(name, OpenMode::Read)?;
                let Some(stage) = staging.leaf(&op.id, OpenMode::Read)? else {
                    if dest.is_some() {
                        // A move ends like this if the catalog could not record it. The digest
                        // shows whether the file is that one.
                        if staging.features.hard_links || op.identity != op.by_name() {
                            return Err(conflict(op));
                        }
                        self.finish(op, &root, &staging, &parent, Content::Unverified)?;
                        counts.finalized += 1;
                        return Ok(());
                    }
                    self.state(op, "abandoned")?;
                    counts.abandoned += 1;
                    return Ok(());
                };
                // Without hard links the stage still being there means that it was never moved,
                // so a file at the destination is another one.
                if !op.is_stage(&stage)? || (dest.is_some() && !staging.features.hard_links) {
                    return Err(conflict(op));
                }
                if dest.is_none() {
                    if !matches_digest(op, &stage)? {
                        self.state(op, "abandoned")?;
                        counts.abandoned += 1;
                        return Ok(());
                    }
                    drop(stage);
                    op.publish_name(&staging, &parent, name)?;
                }
                self.finish(op, &root, &staging, &parent, Content::Unverified)?;
                counts.finalized += 1;
            }
            "staging" if self.keep_for_resume(op)? => return Ok(()),
            "staging" => {
                self.state(op, "abandoned")?;
                counts.abandoned += 1;
            }
            "finalized"
            | "abandoned"
            | "unsafe_path_redirection"
            | "conflict_external_file_exists" => {}
            state => return Err(persist(format!("unknown intent state {state}"))),
        }
        if self.cleanup(op, &staging)? {
            counts.residuals_removed += 1;
        }
        Ok(())
    }
}

fn conflict(op: &Intent) -> ContractError {
    ContractError::ExternalFileConflict(op.dest.clone())
}

fn matches_digest(op: &Intent, file: &File) -> Result<bool, ContractError> {
    if i64::try_from(file.metadata().map_err(persist)?.len()).map_err(persist)? != op.size {
        return Ok(false);
    }
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file).map_err(persist)?;
    Ok(hash.finalize().to_hex().as_str() == op.digest)
}
