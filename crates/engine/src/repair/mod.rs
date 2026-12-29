//! Opt-in repair of damaged or incomplete files with PAR2 recovery data.
//!
//! A recovery set protects all files of a post together, so repairing one of them needs the
//! others on disk (or enough recovery blocks to stand in for them). Only the recovery
//! volumes that are needed are fetched. Rebuilt blocks go into the managed staging file,
//! which is published only after the whole file matches the checksum in the recovery set.
//! An existing copy is never changed, and nothing is extracted or deleted.

mod discover;
mod solve;
mod volume;

use crate::downloads::DownloadOutcome;
use crate::media::{MediaCoordinator, local_files};
use crate::policies::PolicyEngine;
use crate::retrieval::DownloadProgress;
use crate::storage::{
    DestinationRoot, FilesystemIntentManager, PrivateRootManager, StageDigest, StagedExtent,
    StagedFile,
};
use bindiggity_contracts::{ContractError, FileId};
use discover::{Protected, RecoverySet, Volume, find_recovery_set};
use serde::Serialize;
use std::fs::File;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use volume::RecoveryBlocks;

const POLL: Duration = Duration::from_millis(100);

/// A repair uses all cores and most of the disk's bandwidth, so they take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

fn resource_pressure(err: impl std::fmt::Display) -> ContractError {
    persistence(format!("ResourcePressure: cannot write the repair: {err}"))
}

fn cancelled() -> ContractError {
    persistence("cancelled by user")
}

/// State shared with the blocking half of a repair.
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    done: AtomicU64,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn check(&self) -> Result<(), ContractError> {
        if self.stopped() {
            return Err(cancelled());
        }
        Ok(())
    }
    fn advance(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Cancellation and progress for one repair.
struct Task<'a> {
    cancel: &'a AtomicBool,
    report: &'a mut (dyn FnMut(DownloadProgress) + Send + Sync),
    shared: Arc<Shared>,
    total: u64,
}

impl Task<'_> {
    fn check(&self) -> Result<(), ContractError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(cancelled());
        }
        Ok(())
    }

    fn advance(&mut self, bytes: u64) {
        self.shared.advance(bytes);
        self.publish();
    }

    fn publish(&mut self) {
        let done = self.shared.done.load(Ordering::Relaxed);
        // The estimate grows when a volume turns out larger than declared.
        self.total = self.total.max(done);
        (self.report)(DownloadProgress {
            bytes_done: done,
            bytes_total: Some(self.total),
            ..DownloadProgress::default()
        });
    }

    async fn wait<T>(&self, work: impl Future<Output = T>) -> Result<T, ContractError> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                done = &mut work => return Ok(done),
                () = tokio::time::sleep(POLL) => self.check()?,
            }
        }
    }

    /// Runs blocking work, forwarding cancellation to it and progress from it.
    async fn blocking<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Shared) -> Result<T, ContractError> + Send + 'static,
    ) -> Result<T, ContractError> {
        /// Stops the thread when the job itself is dropped.
        struct Stop(Option<Arc<Shared>>);
        impl Drop for Stop {
            fn drop(&mut self) {
                if let Some(shared) = &self.0 {
                    shared.stop.store(true, Ordering::Release);
                }
            }
        }
        self.check()?;
        let shared = self.shared.clone();
        let mut thread = tokio::task::spawn_blocking(move || work(&shared));
        let mut stop = Stop(Some(self.shared.clone()));
        loop {
            tokio::select! {
                biased;
                done = &mut thread => {
                    stop.0 = None;
                    self.publish();
                    return done.map_err(persistence)?;
                }
                () = tokio::time::sleep(POLL) => {
                    if self.cancel.load(Ordering::Acquire) {
                        self.shared.stop.store(true, Ordering::Release);
                    }
                    self.publish();
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairVerdict {
    /// Every block appears to be there. The repair would only confirm it.
    NothingMissing,
    /// The catalogued recovery files announce enough blocks.
    Possible,
    /// Enough blocks would exist only if files of the set are downloaded first.
    NeedsDownloads,
    NotEnoughRecoveryBlocks,
    /// The names of the recovery files do not say how many blocks they hold.
    Unknown,
    NoRecoveryFiles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectedState {
    Downloaded,
    PartlyDownloaded,
    NotDownloaded,
    NotInCatalog,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProtectedFile {
    pub filename: String,
    pub file_id: Option<FileId>,
    pub byte_size: u64,
    pub blocks: usize,
    pub missing_blocks: usize,
    pub state: ProtectedState,
}

/// What a repair would involve. Block counts come from records, not from reading the files,
/// so this is an estimate until the repair verifies the data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepairPlan {
    pub file_id: FileId,
    pub verdict: RepairVerdict,
    pub block_size: u64,
    pub total_blocks: usize,
    pub missing_blocks: usize,
    /// Announced by the names of the recovery files; at least this many if some do not say.
    pub recovery_blocks: u64,
    pub recovery_files: usize,
    /// Recovery data still to be fetched.
    pub fetch_bytes: u64,
    pub files: Vec<ProtectedFile>,
}

fn whole_blocks(ranges: &[std::ops::Range<u64>], size: u64, block_size: u64) -> usize {
    let mut merged: Vec<std::ops::Range<u64>> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
            _ => merged.push(range.clone()),
        }
    }
    merged
        .into_iter()
        .map(|r| {
            let first = r.start.div_ceil(block_size);
            let end = if r.end >= size {
                size.div_ceil(block_size)
            } else {
                r.end / block_size
            };
            usize::try_from(end.saturating_sub(first)).unwrap_or(0)
        })
        .sum()
}

/// Volumes to fetch for `needed` blocks: what is on disk first, then the smallest set.
fn choose_volumes(volumes: &[Volume], needed: u64) -> Vec<Volume> {
    let mut chosen: Vec<Volume> = volumes.iter().filter(|v| v.local).cloned().collect();
    let mut have: u64 = chosen.iter().filter_map(|v| v.blocks).map(u64::from).sum();
    let mut rest: Vec<(u64, &Volume)> = volumes
        .iter()
        .filter(|v| !v.local)
        .filter_map(|v| Some((u64::from(v.blocks?), v)))
        .filter(|(blocks, _)| *blocks > 0)
        .collect();
    rest.sort_by_key(|(blocks, v)| (*blocks, v.declared_bytes, v.file_id));
    while have < needed && !rest.is_empty() {
        let enough = rest.iter().position(|(blocks, _)| *blocks >= needed - have);
        let (blocks, volume) = rest.remove(enough.unwrap_or(rest.len() - 1));
        have += blocks;
        chosen.push(volume.clone());
    }
    chosen
}

fn known_size(
    root: &PrivateRootManager,
    media: &MediaCoordinator,
    file: FileId,
) -> Result<Option<u64>, ContractError> {
    let catalog = media.catalog();
    if let Some((_, copy)) = local_files(catalog, root, file)?.first() {
        return Ok(Some(copy.byte_size));
    }
    Ok(FilesystemIntentManager::new(root, catalog)
        .partial_download(file)?
        .map(|p| p.size))
}

fn storage(media: &MediaCoordinator) -> Result<Arc<PrivateRootManager>, ContractError> {
    media
        .storage_root()
        .ok_or_else(|| persistence("UserOrConfigAction: storage is not configured"))
}

/// Estimates whether `file` can be repaired. Fetches at most a few small recovery files.
pub async fn plan_repair(
    media: &MediaCoordinator,
    file: FileId,
) -> Result<RepairPlan, ContractError> {
    let root = storage(media)?;
    let mut plan = RepairPlan {
        file_id: file,
        verdict: RepairVerdict::NoRecoveryFiles,
        block_size: 0,
        total_blocks: 0,
        missing_blocks: 0,
        recovery_blocks: 0,
        recovery_files: 0,
        fetch_bytes: 0,
        files: Vec::new(),
    };
    let size = known_size(&root, media, file)?;
    let Some(set) = find_recovery_set(media, file, size).await? else {
        return Ok(plan);
    };
    let catalog = media.catalog();
    let intents = FilesystemIntentManager::new(&root, catalog);
    let mut not_downloaded = 0;
    for protected in &set.files {
        let (state, present) = match protected.file_id {
            None => (ProtectedState::NotInCatalog, 0),
            Some(id)
                if local_files(catalog, &root, id)?
                    .iter()
                    .any(|(_, copy)| copy.byte_size == protected.info.size) =>
            {
                (ProtectedState::Downloaded, protected.blocks)
            }
            Some(id) => match intents
                .partial_download(id)?
                .filter(|p| p.size == protected.info.size)
            {
                Some(partial) => (
                    ProtectedState::PartlyDownloaded,
                    whole_blocks(&partial.ranges, partial.size, set.block_size),
                ),
                None => (ProtectedState::NotDownloaded, 0),
            },
        };
        let missing = protected.blocks.saturating_sub(present);
        plan.missing_blocks += missing;
        if state == ProtectedState::NotDownloaded && protected.file_id != Some(file) {
            not_downloaded += missing;
        }
        plan.files.push(ProtectedFile {
            filename: protected.info.filename.clone(),
            file_id: protected.file_id,
            byte_size: protected.info.size,
            blocks: protected.blocks,
            missing_blocks: missing,
            state,
        });
    }
    plan.block_size = set.block_size;
    plan.total_blocks = set.total_blocks;
    plan.recovery_files = set.volumes.len();
    plan.recovery_blocks = set
        .volumes
        .iter()
        .filter_map(|v| v.blocks)
        .map(u64::from)
        .sum();
    let missing = plan.missing_blocks as u64;
    plan.verdict = if missing == 0 {
        RepairVerdict::NothingMissing
    } else if plan.recovery_blocks >= missing {
        RepairVerdict::Possible
    } else if plan.recovery_blocks >= missing - not_downloaded as u64 && not_downloaded > 0 {
        RepairVerdict::NeedsDownloads
    } else if set.volumes.iter().any(|v| v.blocks.is_none()) {
        RepairVerdict::Unknown
    } else {
        RepairVerdict::NotEnoughRecoveryBlocks
    };
    if missing > 0 {
        plan.fetch_bytes = choose_volumes(&set.volumes, missing)
            .iter()
            .filter(|v| !v.local)
            .map(|v| v.declared_bytes)
            .sum();
    }
    Ok(plan)
}

/// `movie.mkv` becomes `movie.repaired.mkv`, next to the copy that is kept.
fn repaired_name(dest: &str) -> String {
    let (dir, name) = dest
        .rsplit_once('/')
        .map_or((None, dest), |(d, n)| (Some(d), n));
    let name = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem}.repaired.{extension}"),
        _ => format!("{name}.repaired"),
    };
    dir.map_or(name.clone(), |dir| format!("{dir}/{name}"))
}

/// Memory grows with the square of this and time with its cube. This many take a few hundred
/// megabytes, and a post seldom has recovery data for more than a tenth of its blocks.
const MAX_MISSING_BLOCKS: usize = 8_192;

struct Output {
    index: usize,
    file_id: FileId,
    stage: StagedFile,
}

/// Rebuilds `file` from its recovery set and publishes it at `dest` below the downloads
/// folder. Interrupted downloads of other files in the set are completed along the way.
pub async fn repair_and_publish(
    media: &MediaCoordinator,
    file: FileId,
    dest: &str,
    cancel: &AtomicBool,
    report: &mut (dyn FnMut(DownloadProgress) + Send + Sync),
) -> Result<DownloadOutcome, ContractError> {
    let mut task = Task {
        cancel,
        report,
        shared: Arc::default(),
        total: 0,
    };
    let root = storage(media)?;
    let catalog = media.catalog().clone();
    check_allowed(media, file)?;
    let _turn = task.wait(TURN.lock()).await?;
    let size = known_size(&root, media, file)?;
    let set = task
        .wait(find_recovery_set(media, file, size))
        .await??
        .ok_or_else(|| {
            ContractError::InvalidQuery(
                "no PAR2 recovery files for this file are catalogued".into(),
            )
        })?;
    let intents = FilesystemIntentManager::new(&root, &catalog);

    let mut sources: Vec<Option<Arc<File>>> = vec![None; set.files.len()];
    let mut outputs: Vec<Output> = Vec::new();
    for (index, protected) in set.files.iter().enumerate() {
        let Some(id) = protected.file_id else {
            continue;
        };
        let wanted = index == set.target;
        if check_allowed(media, id).is_err() {
            continue;
        }
        let copy = local_files(&catalog, &root, id)?
            .into_iter()
            .max_by_key(|(_, copy)| copy.byte_size == protected.info.size)
            .map(|(file, _)| Arc::new(file));
        let has_copy = copy.is_some();
        sources[index] = copy;
        if has_copy && !wanted {
            continue;
        }
        let mut stage = if wanted {
            let dest = if has_copy {
                repaired_name(dest)
            } else {
                dest.to_owned()
            };
            Some(intents.open_stage(id, DestinationRoot::Downloads, &dest)?)
        } else {
            intents.resume_stage(id)?
        };
        if let Some(stage) = &mut stage
            && stage.size().is_some_and(|size| size != protected.info.size)
        {
            if !wanted {
                continue;
            }
            // Not the file that is protected, or an earlier variant of it.
            stage.reset();
        }
        if let Some(stage) = stage {
            if !has_copy {
                sources[index] = Some(stage.file());
            }
            outputs.push(Output {
                index,
                file_id: id,
                stage,
            });
        }
    }

    let output_bytes: u64 = outputs.iter().map(|o| set.files[o.index].info.size).sum();
    let source_bytes: u64 = sources
        .iter()
        .zip(&set.files)
        .filter(|(s, _)| s.is_some())
        .map(|(_, f)| f.info.size)
        .sum();
    task.total = source_bytes + output_bytes;
    let files = Arc::new(set.files.clone());
    let sources = Arc::new(sources);
    let good = {
        let (files, sources) = (files.clone(), sources.clone());
        let (block_size, total) = (set.block_size, set.total_blocks);
        task.blocking(move |shared| {
            solve::verify_blocks(&files, &sources, block_size, total, shared)
        })
        .await?
    };
    let needed = good.iter().filter(|ok| !**ok).count();
    let target_intact = blocks_of(&set.files[set.target], &good).all(|ok| ok);
    if target_intact && has_finished_copy(&sources, &outputs, set.target) {
        let position = outputs.iter().position(|o| o.index == set.target);
        // Windows cannot delete a stage while `sources` still holds it open.
        drop(sources);
        if let Some(position) = position {
            intents.discard_stage(outputs.swap_remove(position).stage)?;
        }
        return Err(ContractError::InvalidQuery(
            "the downloaded copy matches its recovery data; there is nothing to repair".into(),
        ));
    }

    // Files that are already intact need no recovery blocks, even if others are damaged.
    if needed > 0 && !target_intact {
        rebuild_missing(
            media, &root, &set, &files, &sources, &good, &outputs, needed, &mut task,
        )
        .await?;
    } else {
        outputs.retain(|o| o.index == set.target);
    }

    // `sources` holds stages open, and an open file cannot be published.
    drop(sources);

    // The requested file first: a problem with another one must not hold it back.
    outputs.sort_by_key(|o| o.index != set.target);
    let mut result = None;
    for output in outputs {
        let wanted = output.index == set.target;
        let id = output.file_id;
        let expected = &set.files[output.index].info;
        match finish(&intents, media, output, expected, &mut task).await {
            Ok(outcome) if wanted => result = Some(outcome),
            Ok(_) => tracing::info!(file_id = %id, "repaired another file of the recovery set"),
            Err(err) if wanted => return Err(err),
            Err(err) => {
                task.check()?;
                tracing::warn!(file_id = %id, error = %err, "unable to finish a repaired file");
            }
        }
    }
    result.ok_or_else(|| persistence("the repaired file was not published"))
}

fn blocks_of<'a>(file: &Protected, good: &'a [bool]) -> impl Iterator<Item = bool> + 'a {
    good[file.first_block..file.first_block + file.blocks]
        .iter()
        .copied()
}

/// Whether the target was read from a finished copy rather than from its own stage.
fn has_finished_copy(sources: &[Option<Arc<File>>], outputs: &[Output], target: usize) -> bool {
    let stage = outputs
        .iter()
        .find(|o| o.index == target)
        .map(|o| o.stage.file());
    match (&sources[target], stage) {
        (Some(source), Some(stage)) => !Arc::ptr_eq(source, &stage),
        (source, _) => source.is_some(),
    }
}

fn check_allowed(media: &MediaCoordinator, file: FileId) -> Result<(), ContractError> {
    if PolicyEngine(media.catalog())
        .evaluate_file_permissions(file)?
        .retrievable
    {
        return Ok(());
    }
    Err(ContractError::Unauthorized(format!(
        "file {file} is personally blocked"
    )))
}

#[allow(clippy::too_many_arguments)]
async fn rebuild_missing(
    media: &MediaCoordinator,
    root: &PrivateRootManager,
    set: &RecoverySet,
    files: &Arc<Vec<Protected>>,
    sources: &Arc<Vec<Option<Arc<File>>>>,
    good: &[bool],
    outputs: &[Output],
    needed: usize,
    task: &mut Task<'_>,
) -> Result<(), ContractError> {
    if needed > MAX_MISSING_BLOCKS {
        return Err(persistence(format!(
            "SourceAbsent: {needed} blocks are missing, and at most {MAX_MISSING_BLOCKS} can be rebuilt"
        )));
    }
    let recovery_bytes = needed as u64 * set.block_size;
    let copied: u64 = outputs
        .iter()
        .map(|o| {
            let have = o.stage.file().metadata().map_or(0, |m| m.len());
            set.files[o.index].info.size.saturating_sub(have)
        })
        .sum();
    let (_, free) = crate::storage::lifecycle::volume_space(root.downloads_path())?;
    let need_space = recovery_bytes.saturating_add(copied);
    if need_space > free.saturating_sub(crate::qol::download_free_reserve_bytes()) {
        return Err(resource_pressure(format_args!(
            "it needs {need_space} bytes of free disk space"
        )));
    }
    let intact: u64 = good
        .iter()
        .filter(|ok| **ok)
        .count()
        .try_into()
        .unwrap_or(0);
    task.total += recovery_bytes + intact.saturating_mul(set.block_size);

    let scratch = FilesystemIntentManager::new(root, media.catalog()).create_scratch()?;
    let mut recovery = RecoveryBlocks {
        file: scratch.file().clone(),
        block_size: set.block_size,
        exponents: Vec::new(),
    };
    collect_recovery(media, set, &mut recovery, needed, task).await?;
    if recovery.exponents.len() < needed {
        let absent: Vec<&str> = set
            .files
            .iter()
            .zip(sources.iter())
            .filter(|(f, source)| source.is_none() && f.blocks > 0)
            .map(|(f, _)| f.info.filename.as_str())
            .collect();
        let hint = if absent.is_empty() {
            String::new()
        } else {
            let more = absent.len().saturating_sub(3);
            let shown = absent[..absent.len().min(3)].join(", ");
            let rest = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            format!(". Download the other files of the set first: {shown}{rest}")
        };
        return Err(persistence(format!(
            "SourceAbsent: {needed} blocks are missing and only {} recovery blocks were found{hint}",
            recovery.exponents.len()
        )));
    }

    let (files, sources, good) = (files.clone(), sources.clone(), good.to_vec());
    let mut stages: Vec<Option<Arc<File>>> = vec![None; files.len()];
    for output in outputs {
        stages[output.index] = Some(output.stage.file());
    }
    task.blocking(move |shared| {
        for ((stage, source), file) in stages.iter().zip(sources.iter()).zip(files.iter()) {
            let Some(stage) = stage else { continue };
            if let Some(source) = source
                && !Arc::ptr_eq(source, stage)
            {
                solve::copy_file(source, stage, file.info.size, shared)?;
            }
            stage.set_len(file.info.size).map_err(resource_pressure)?;
        }
        solve::rebuild(
            &solve::Rebuild {
                files: &files,
                sources: &sources,
                outputs: &stages,
                good: &good,
                recovery: &recovery,
            },
            shared,
        )
    })
    .await?;
    drop(scratch);
    Ok(())
}

/// Reads recovery volumes until `needed` blocks are held or none are left.
async fn collect_recovery(
    media: &MediaCoordinator,
    set: &RecoverySet,
    recovery: &mut RecoveryBlocks,
    needed: usize,
    task: &mut Task<'_>,
) -> Result<(), ContractError> {
    let mut left = set.volumes.clone();
    let mut failure = None;
    while recovery.exponents.len() < needed && !left.is_empty() {
        let short = (needed - recovery.exponents.len()) as u64;
        // Volumes whose names say nothing come last, one at a time.
        let next = choose_volumes(&left, short)
            .into_iter()
            .next()
            .or_else(|| left.iter().min_by_key(|v| v.declared_bytes).cloned());
        let Some(volume) = next else { break };
        left.retain(|v| v.file_id != volume.file_id);
        if volume.blocks == Some(0) && !volume.local {
            continue;
        }
        let read = async {
            let reader = task.wait(media.open_articles(volume.file_id)).await??;
            recovery.read_volume(&reader, &set.id, needed, task).await
        }
        .await;
        if let Err(err) = read {
            task.check()?;
            if matches!(&err, ContractError::Persistence(m) if m.contains("ResourcePressure")) {
                return Err(err);
            }
            tracing::info!(file_id = %volume.file_id, error = %err, "recovery volume is incomplete");
            failure = Some(err);
        }
    }
    // An outage is worth a retry; a set that is simply too small is not.
    match failure {
        Some(ContractError::Persistence(m))
            if recovery.exponents.len() < needed && m.contains("TransientRemote") =>
        {
            Err(ContractError::Persistence(m))
        }
        _ => Ok(()),
    }
}

async fn finish(
    intents: &FilesystemIntentManager<'_>,
    media: &MediaCoordinator,
    output: Output,
    expected: &rust_par2::Par2File,
    task: &mut Task<'_>,
) -> Result<DownloadOutcome, ContractError> {
    let Output {
        file_id, mut stage, ..
    } = output;
    let (handle, size) = (stage.file(), expected.size);
    let digest = task
        .blocking(move |shared| {
            handle.sync_data().map_err(resource_pressure)?;
            solve::digest_file(&handle, size, shared)
        })
        .await?;
    if digest.md5 != expected.hash {
        return Err(persistence(
            "IntegrityOrSecurity: the repaired file does not match the checksum in its recovery set",
        ));
    }
    stage.reset();
    stage.declare(size, Some(digest.crc32));
    if size > 0 {
        stage.record(
            0,
            StagedExtent {
                end: size,
                crc32: digest.crc32,
                message_id: "par2-repair".into(),
            },
        )?;
    }
    intents.checkpoint_stage(&mut stage)?;
    task.check()?;
    if let Err(err) = check_allowed(media, file_id) {
        intents.discard_stage(stage)?;
        return Err(err);
    }
    let catalog = media.catalog();
    // A file with a copy already has a recorded hash, which stays that copy's.
    if catalog.local_copies_of(file_id)?.is_empty() {
        catalog.mark_file_reconstructed(
            file_id,
            &digest.blake3_hex,
            size,
            "structurally_complete",
            "available",
        )?;
    }
    let dest = stage.destination().to_owned();
    let op_id = intents.publish_stage(
        stage,
        &StageDigest {
            blake3_hex: digest.blake3_hex.clone(),
            crc32: digest.crc32,
            size,
            damaged: Vec::new(),
        },
    )?;
    let path = format!("{}/{dest}", DestinationRoot::Downloads.name());
    let managed_rel_path = catalog
        .get_local_copy_for_path(file_id, &path)?
        .ok_or_else(|| persistence(format!("missing finalized local copy at {path}")))?;
    Ok(DownloadOutcome {
        op_id: Some(op_id),
        managed_rel_path,
        blake3_hex: digest.blake3_hex,
        byte_size: size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_blocks_that_are_wholly_there() {
        assert_eq!(whole_blocks(&[0..10, 10..25, 30..35], 35, 10), 3);
        assert_eq!(whole_blocks(std::slice::from_ref(&(1..29)), 35, 10), 1);
        assert_eq!(whole_blocks(&[], 35, 10), 0);
    }

    #[test]
    fn names_the_repaired_copy() {
        assert_eq!(repaired_name("a/b.tar.gz"), "a/b.tar.repaired.gz");
        assert_eq!(repaired_name("b"), "b.repaired");
    }
}
