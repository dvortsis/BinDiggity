//! Assembles a file straight into its staged copy on disk, in parallel and resumable.

use super::fetch::{
    Decoded, PIPELINE_DEPTH, SegmentError, blocking, fetch_batch, fetch_mime, fetch_segment,
};
use super::uu_parts_missing;
use crate::catalog::{FileSegmentRef, SqliteCatalog};
use crate::nntp::Pool;
use crate::reconstruction::{DecodeError, Part, file_crc32_matches};
use crate::storage::{
    FilesystemIntentManager, PrivateRootManager, StageDigest, StagedExtent, StagedFile,
    digest_stage, pio,
};
use bindiggity_contracts::{ContractError, FailureClass, FileId};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

/// Bytes or time between durable checkpoints: the most work a crash can lose.
const CHECKPOINT_BYTES: u64 = 256 * 1024 * 1024;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10);
/// Free space a download never uses up.
pub(crate) const FREE_RESERVE: u64 = 256 * 1024 * 1024;
/// Articles in a row that fail on the network before the attempt stops. Finished
/// parts stay on disk, so the retry continues from there.
const MAX_CONSECUTIVE_TRANSIENT: usize = 24;
const MAX_LANES: usize = 64;
const CANCEL_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DownloadProgress {
    pub bytes_done: u64,
    /// Unknown until the first article declares the size.
    pub bytes_total: Option<u64>,
    pub parts_done: usize,
    pub parts_total: usize,
    pub parts_missing: usize,
}

/// One part of the file and the articles that may supply it, preferred first.
#[derive(Clone)]
struct PartJob {
    number: i64,
    message_ids: Vec<String>,
}

struct Stored {
    start: u64,
    extent: Option<StagedExtent>,
    file_crc32: Option<u32>,
}

enum Outcome {
    /// On the disk, and listed in `SinkState::landed`.
    Stored,
    /// Overlaps another part. Compared after everything else is on disk.
    Overlap,
}

/// A part, what became of it, and whether another posting had to supply it.
type Finished = (PartJob, Result<Outcome, SegmentError>, bool);

/// What the downloads that run now still have to write, one entry for each.
static OPEN: Mutex<Vec<Weak<AtomicU64>>> = Mutex::new(Vec::new());

/// The space on the drive that one running download still needs. Others count it as taken.
#[derive(Default)]
struct Reservation(Arc<AtomicU64>);

impl Reservation {
    /// `size` is the whole file, of which `covered` is on the disk. `usable` is the free space
    /// without what is kept free.
    fn take(&self, size: u64, covered: u64, usable: u64) -> Result<(), SegmentError> {
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|left| left.strong_count() > 0);
        let others = open
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|left| !Arc::ptr_eq(left, &self.0))
            .fold(0u64, |sum, left| {
                sum.saturating_add(left.load(Ordering::Relaxed))
            });
        let needed = size.saturating_sub(covered);
        enough_space(needed, usable.saturating_sub(others))?;
        self.0.store(needed, Ordering::Relaxed);
        if !open
            .iter()
            .any(|left| left.as_ptr() == Arc::as_ptr(&self.0))
        {
            open.push(Arc::downgrade(&self.0));
        }
        Ok(())
    }

    fn written(&self, bytes: u64) {
        let less = |left: u64| Some(left.saturating_sub(bytes));
        let _ = (self.0).try_update(Ordering::Relaxed, Ordering::Relaxed, less);
    }
}

/// Shared by all writers of one stage. Decides who may write which range.
struct Sink {
    file: Arc<File>,
    /// What this download may take from the drive if it runs alone.
    usable: u64,
    reservation: Reservation,
    state: Mutex<SinkState>,
}

struct SinkState {
    size: Option<u64>,
    claimed: BTreeMap<u64, u64>,
    /// Parts on the disk that the stage does not know yet. Parts are fetched in batches, and
    /// this makes each one count at once, also when its batch is given up.
    landed: Vec<Stored>,
}

fn enough_space(needed: u64, usable: u64) -> Result<(), SegmentError> {
    if needed <= usable {
        return Ok(());
    }
    Err(SegmentError::new(
        FailureClass::ResourcePressure,
        format_args!(
            "not enough free disk space: the file needs {needed} bytes and {usable} can be used"
        ),
    ))
}

impl Sink {
    fn store(&self, part: &Part, data: &[u8], message_id: &str) -> Result<Outcome, SegmentError> {
        let (start, end) = (part.range.start, part.range.end);
        {
            let mut state = self.state.lock().expect("download sink lock");
            match state.size {
                Some(size) if size != part.file_size => {
                    return Err(SegmentError::new(
                        FailureClass::IntegrityOrSecurity,
                        format_args!(
                            "article declares file size {}, other parts declare {size}",
                            part.file_size
                        ),
                    ));
                }
                Some(_) => {}
                None => {
                    self.reservation.take(part.file_size, 0, self.usable)?;
                    state.size = Some(part.file_size);
                }
            }
            if start == end {
                state.landed.push(Stored {
                    start,
                    extent: None,
                    file_crc32: part.file_crc32,
                });
                return Ok(Outcome::Stored);
            }
            let overlaps = state
                .claimed
                .range(..end)
                .next_back()
                .is_some_and(|(_, &claimed_end)| claimed_end > start);
            if overlaps {
                return Ok(Outcome::Overlap);
            }
            state.claimed.insert(start, end);
        }
        if let Err(err) = pio::write_all_at(&self.file, data, start) {
            self.state
                .lock()
                .expect("download sink lock")
                .claimed
                .remove(&start);
            return Err(SegmentError::new(
                FailureClass::ResourcePressure,
                format_args!("cannot write the download: {err}"),
            ));
        }
        self.reservation.written(data.len() as u64);
        let stored = Stored {
            start,
            extent: Some(StagedExtent {
                end,
                crc32: crc32fast::hash(data),
                message_id: message_id.to_owned(),
            }),
            file_crc32: part.file_crc32,
        };
        self.state
            .lock()
            .expect("download sink lock")
            .landed
            .push(stored);
        Ok(Outcome::Stored)
    }
}

/// Groups articles by part. Lower variants are preferred, and other variants of the
/// same part are only used when those cannot be fetched.
fn plan(segments: Vec<FileSegmentRef>) -> Vec<PartJob> {
    let mut parts: BTreeMap<i64, Vec<(i64, String)>> = BTreeMap::new();
    for segment in segments {
        parts
            .entry(segment.part_number)
            .or_default()
            .push((segment.variant_id, segment.message_id));
    }
    parts
        .into_iter()
        .map(|(number, mut candidates)| {
            candidates.sort();
            PartJob {
                number,
                message_ids: candidates.into_iter().map(|(_, id)| id).collect(),
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Encoding {
    Yenc,
    /// Uuencode or MIME: no offsets, so parts cannot be fetched on their own.
    Legacy,
}

pub(super) struct Assembly<'a> {
    pub root: &'a PrivateRootManager,
    pub catalog: &'a SqliteCatalog,
    pub pools: Vec<Pool>,
    pub cancel: &'a AtomicBool,
}

struct Run<'p> {
    progress: DownloadProgress,
    report: &'p mut (dyn FnMut(DownloadProgress) + Send),
    failures: Vec<SegmentError>,
    used_alternate: bool,
    unsaved_bytes: u64,
    last_checkpoint: Instant,
}

impl Assembly<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// Gives up on a network wait as soon as the download is cancelled. Dropping the
    /// request closes its connection.
    async fn unless_cancelled<T>(&self, work: impl Future<Output = T>) -> Result<T, ContractError> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                done = &mut work => return Ok(done),
                () = tokio::time::sleep(CANCEL_POLL) => {
                    if self.cancelled() {
                        return Err(ContractError::Persistence("cancelled by user".into()));
                    }
                }
            }
        }
    }

    /// Flushes written bytes, then records them. Never the other way round.
    async fn checkpoint(
        &self,
        stage: &mut StagedFile,
        run: &mut Run<'_>,
    ) -> Result<(), ContractError> {
        if stage.has_unsaved() {
            let file = stage.file();
            blocking(move || file.sync_data())
                .await
                .map_err(|e| e.error)?
                .map_err(|e| {
                    ContractError::Persistence(format!("cannot flush the download: {e}"))
                })?;
            FilesystemIntentManager::new(self.root, self.catalog).checkpoint_stage(stage)?;
        }
        run.unsaved_bytes = 0;
        run.last_checkpoint = Instant::now();
        Ok(())
    }

    fn accept(
        &self,
        stage: &mut StagedFile,
        run: &mut Run<'_>,
        size: u64,
        stored: Stored,
    ) -> Result<(), ContractError> {
        stage.declare(size, stored.file_crc32);
        if let Some(extent) = stored.extent {
            let len = extent.end - stored.start;
            stage.record(stored.start, extent)?;
            run.progress.bytes_done += len;
            run.unsaved_bytes += len;
        }
        run.progress.bytes_total = Some(size);
        Ok(())
    }

    /// Hands the parts that reached the disk to the stage.
    fn accept_landed(
        &self,
        stage: &mut StagedFile,
        run: &mut Run<'_>,
        sink: &Sink,
    ) -> Result<(), ContractError> {
        let (size, landed) = {
            let mut state = sink.state.lock().expect("download sink lock");
            (state.size.unwrap_or(0), std::mem::take(&mut state.landed))
        };
        for stored in landed {
            self.accept(stage, run, size, stored)?;
            run.progress.parts_done += 1;
        }
        Ok(())
    }

    /// Brings `stage` to completion and returns the digest of the bytes on disk.
    pub async fn run(
        mut self,
        file_id: FileId,
        stage: &mut StagedFile,
        report: &mut (dyn FnMut(DownloadProgress) + Send),
    ) -> Result<StageDigest, ContractError> {
        super::fetch::route_file(self.catalog, file_id, &mut self.pools)?;
        let jobs = plan(self.catalog.get_file_segments(file_id)?);
        if jobs.is_empty() {
            return Err(ContractError::InvalidQuery(format!(
                "no segments found for file_id {file_id}"
            )));
        }
        // A second round only happens when bytes on disk were damaged.
        for _ in 0..2 {
            let encoding = self.fetch_missing(file_id, &jobs, stage, report).await?;
            let (file, size, extents) = (
                stage.file(),
                stage.size().unwrap_or(0),
                stage.extents().clone(),
            );
            let cancel = Arc::new(AtomicBool::new(false));
            let digest = {
                let flag = cancel.clone();
                let hashing = blocking(move || digest_stage(&file, size, &extents, &flag));
                tokio::pin!(hashing);
                loop {
                    tokio::select! {
                        result = &mut hashing => break result.map_err(|e| e.error)??,
                        () = tokio::time::sleep(CANCEL_POLL) => {
                            if self.cancelled() {
                                cancel.store(true, Ordering::Release);
                            }
                        }
                    }
                }
            };
            if !digest.damaged.is_empty() {
                tracing::warn!(file_id = %file_id, extents = digest.damaged.len(), "staged bytes changed on disk; fetching them again");
                match encoding {
                    Encoding::Yenc => stage.forget(&digest.damaged),
                    Encoding::Legacy => stage.reset(),
                }
                continue;
            }
            if stage
                .file_crc32()
                .is_some_and(|crc| !file_crc32_matches(crc, digest.crc32))
            {
                // Every part matched its own checksum, so there is no telling
                // which of them does not belong.
                stage.reset();
                return Err(SegmentError::new(
                    FailureClass::IntegrityOrSecurity,
                    "the assembled file does not match the checksum the poster declared",
                )
                .error);
            }
            return Ok(digest);
        }
        Err(SegmentError::new(
            FailureClass::ResourcePressure,
            "the disk returned different bytes than were written, twice",
        )
        .error)
    }

    async fn fetch_missing(
        &self,
        file_id: FileId,
        jobs: &[PartJob],
        stage: &mut StagedFile,
        report: &mut (dyn FnMut(DownloadProgress) + Send),
    ) -> Result<Encoding, ContractError> {
        let have: HashSet<&str> = stage
            .extents()
            .values()
            .map(|e| e.message_id.as_str())
            .collect();
        let mut queue: VecDeque<PartJob> = jobs
            .iter()
            .filter(|job| !job.message_ids.iter().any(|id| have.contains(id.as_str())))
            .cloned()
            .collect();
        drop(have);
        let covered = stage.covered();
        let mut run = Run {
            progress: DownloadProgress {
                bytes_done: covered,
                bytes_total: stage.size(),
                parts_done: jobs.len() - queue.len(),
                parts_total: jobs.len(),
                parts_missing: 0,
            },
            report,
            failures: Vec::new(),
            used_alternate: false,
            unsaved_bytes: 0,
            last_checkpoint: Instant::now(),
        };
        (run.report)(run.progress);
        if stage.is_complete() {
            return Ok(Encoding::Yenc);
        }
        let usable = self.free_space()?;
        let reservation = Reservation::default();
        // Other downloads may have filled the drive since this one began.
        if let Some(size) = stage.size() {
            (reservation.take(size, covered, usable)).map_err(|e| e.error)?;
        }
        let sink = Arc::new(Sink {
            file: stage.file(),
            usable,
            reservation,
            state: Mutex::new(SinkState {
                size: stage.size(),
                claimed: stage.extents().iter().map(|(&s, e)| (s, e.end)).collect(),
                landed: Vec::new(),
            }),
        });

        // The first article alone settles the encoding and the size.
        if stage.size().is_none()
            && let Some(first) = queue.front()
        {
            match self
                .unless_cancelled(fetch_segment(&self.pools, &first.message_ids[0]))
                .await?
            {
                Ok(Decoded::Uu(_)) => {
                    let result = self.fetch_legacy(jobs, stage, &mut run).await;
                    if result.is_err() {
                        // Without offsets a prefix cannot be told from a whole file.
                        stage.reset();
                    }
                    return result.map(|()| Encoding::Legacy);
                }
                Err(err) if err.class == FailureClass::IntegrityOrSecurity && jobs.len() == 1 => {
                    let id = first.message_ids[0].clone();
                    let name = self.catalog.get_file_display_filename(file_id)?;
                    let data = self
                        .unless_cancelled(fetch_mime(&self.pools, &id, name.as_deref(), err))
                        .await?
                        .map_err(|e| e.error)?;
                    self.append(stage, &mut run, 0, data, &id).await?;
                    return Ok(Encoding::Legacy);
                }
                Ok(Decoded::Yenc(part, data)) => {
                    let id = first.message_ids[0].clone();
                    let writer = sink.clone();
                    match blocking(move || writer.store(&part, &data, &id))
                        .await
                        .and_then(|r| r)
                    {
                        Ok(Outcome::Stored) => {
                            self.accept_landed(stage, &mut run, &sink)?;
                            queue.pop_front();
                            (run.report)(run.progress);
                        }
                        Ok(Outcome::Overlap) => {}
                        Err(err) => return Err(err.error),
                    }
                }
                // The general path below records the failure and tries alternates.
                Err(err) if err.is_local() => {}
                Err(err) => return Err(err.error),
            }
        }

        let mut reported = run.progress.bytes_done;
        let mut overlaps = Vec::new();
        let mut transient_run = 0;
        let mut stop = None;
        let mut lanes_running: JoinSet<Vec<Finished>> = JoinSet::new();
        let mut tick = tokio::time::interval(CANCEL_POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let lanes = Pool::lanes(&self.pools, MAX_LANES);
            while stop.is_none() && lanes_running.len() < lanes && !queue.is_empty() {
                // Short queues are spread over the connections instead of piling
                // the last parts onto one of them.
                let depth = (queue.len() / lanes).clamp(1, PIPELINE_DEPTH);
                let batch: Vec<_> = queue.drain(..depth.min(queue.len())).collect();
                lanes_running.spawn(fetch_parts(self.pools.clone(), sink.clone(), batch));
            }
            if stop.is_none() && !queue.is_empty() {
                self.pools[0].note_shortage();
            }
            let finished = tokio::select! {
                finished = lanes_running.join_next() => finished,
                _ = tick.tick() => {
                    self.accept_landed(stage, &mut run, &sink)?;
                    if self.cancelled() {
                        lanes_running.abort_all();
                        // What came last counts too, or the next run finds more than was told.
                        (run.report)(run.progress);
                        self.checkpoint(stage, &mut run).await?;
                        return Err(ContractError::Persistence("cancelled by user".into()));
                    }
                    if run.progress.bytes_done > reported {
                        reported = run.progress.bytes_done;
                        (run.report)(run.progress);
                    }
                    if run.last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
                        self.checkpoint(stage, &mut run).await?;
                    }
                    continue;
                }
            };
            let Some(finished) = finished else { break };
            let finished = finished
                .map_err(|e| ContractError::Persistence(format!("download worker failed: {e}")))?;
            for (job, result, alternate) in finished {
                match result {
                    Ok(Outcome::Stored) => {
                        transient_run = 0;
                        run.used_alternate |= alternate;
                    }
                    Ok(Outcome::Overlap) => overlaps.push(job),
                    Err(err) if err.is_local() => {
                        if err.class == FailureClass::TransientRemote {
                            transient_run += 1;
                        } else {
                            transient_run = 0;
                            run.progress.parts_missing += 1;
                        }
                        run.failures.push(err);
                        if transient_run >= MAX_CONSECUTIVE_TRANSIENT {
                            stop.get_or_insert(None);
                        }
                    }
                    Err(err) => {
                        stop = Some(Some(err.error));
                    }
                }
            }
            self.accept_landed(stage, &mut run, &sink)?;
            reported = run.progress.bytes_done;
            (run.report)(run.progress);
            if run.unsaved_bytes >= CHECKPOINT_BYTES {
                self.checkpoint(stage, &mut run).await?;
            }
        }
        self.checkpoint(stage, &mut run).await?;
        if let Some(Some(error)) = stop {
            return Err(error);
        }
        for job in overlaps {
            self.reconcile_overlap(&job, stage, &mut run).await?;
        }
        self.checkpoint(stage, &mut run).await?;
        (run.report)(run.progress);
        self.finish_check(stage, &run)?;
        Ok(Encoding::Yenc)
    }

    fn finish_check(&self, stage: &StagedFile, run: &Run<'_>) -> Result<(), ContractError> {
        if stage.is_complete() {
            if run.used_alternate && stage.file_crc32().is_none() {
                return Err(SegmentError::new(
                    FailureClass::IntegrityOrSecurity,
                    "parts of different postings were combined and the poster declared no checksum to confirm the result",
                )
                .error);
            }
            return Ok(());
        }
        let transient = run
            .failures
            .iter()
            .filter(|f| f.class == FailureClass::TransientRemote)
            .count();
        let corrupt = run
            .failures
            .iter()
            .filter(|f| f.class == FailureClass::IntegrityOrSecurity)
            .count();
        let absent = run.failures.len() - transient - corrupt;
        let class = if transient > 0 {
            FailureClass::TransientRemote
        } else if absent > 0 || corrupt == 0 {
            FailureClass::SourceAbsent
        } else {
            FailureClass::IntegrityOrSecurity
        };
        let total = stage
            .size()
            .map_or_else(|| "an unknown number of".to_owned(), |n| n.to_string());
        let mut reasons = Vec::new();
        for (count, what) in [
            (absent, "missing"),
            (corrupt, "damaged"),
            (transient, "not reachable"),
        ] {
            if count > 0 {
                reasons.push(format!("{count} {what}"));
            }
        }
        if reasons.is_empty() {
            reasons.push("the listed parts do not cover the whole file".into());
        }
        Err(SegmentError::new(
            class,
            format_args!(
                "incomplete after {} of {} parts: {}. {} of {total} bytes are kept for a retry or repair",
                run.progress.parts_done,
                run.progress.parts_total,
                reasons.join(", "),
                stage.covered(),
            ),
        )
        .error)
    }

    /// Fetches a part whose range overlaps others. Agreeing bytes only fill gaps;
    /// disagreeing ones mean the parts are not from the same file.
    async fn reconcile_overlap(
        &self,
        job: &PartJob,
        stage: &mut StagedFile,
        run: &mut Run<'_>,
    ) -> Result<(), ContractError> {
        let id = &job.message_ids[0];
        let (part, data) = match self
            .unless_cancelled(fetch_segment(&self.pools, id))
            .await?
            .and_then(Decoded::yenc)
        {
            Ok(decoded) => decoded,
            Err(err) if err.is_local() => {
                run.failures.push(err);
                return Ok(());
            }
            Err(err) => return Err(err.error),
        };
        let (start, end) = (part.range.start, part.range.end);
        let gaps = stage.gaps(start, end);
        let slice = |r: &std::ops::Range<u64>| (r.start - start) as usize..(r.end - start) as usize;
        let mut at = start;
        for gap in gaps.iter().cloned().chain(std::iter::once(end..end)) {
            let shared = at..gap.start;
            let mut existing = vec![0; (shared.end - shared.start) as usize];
            pio::read_exact_at(&stage.file(), &mut existing, shared.start)
                .map_err(|e| ContractError::Persistence(e.to_string()))?;
            if existing != data[slice(&shared)] {
                return Err(SegmentError::new(
                    FailureClass::IntegrityOrSecurity,
                    "parts of this file overlap and contradict each other",
                )
                .error);
            }
            at = gap.end;
        }
        for gap in gaps {
            let bytes = &data[slice(&gap)];
            pio::write_all_at(&stage.file(), bytes, gap.start)
                .map_err(|e| ContractError::Persistence(e.to_string()))?;
            let stored = Stored {
                start: gap.start,
                extent: Some(StagedExtent {
                    end: gap.end,
                    crc32: crc32fast::hash(bytes),
                    message_id: id.clone(),
                }),
                file_crc32: part.file_crc32,
            };
            self.accept(stage, run, part.file_size, stored)?;
        }
        run.progress.parts_done += 1;
        Ok(())
    }

    /// What downloads may still take from the drive.
    fn free_space(&self) -> Result<u64, ContractError> {
        let (_, free) = crate::storage::lifecycle::volume_space(self.root.downloads_path())?;
        Ok(free.saturating_sub(crate::qol::download_free_reserve_bytes()))
    }

    async fn append(
        &self,
        stage: &mut StagedFile,
        run: &mut Run<'_>,
        start: u64,
        data: Vec<u8>,
        message_id: &str,
    ) -> Result<u64, ContractError> {
        let end = start + data.len() as u64;
        if !data.is_empty() {
            // These posts do not say how large the file becomes.
            enough_space(data.len() as u64, self.free_space()?).map_err(|e| e.error)?;
            let file = stage.file();
            let crc32 = crc32fast::hash(&data);
            blocking(move || pio::write_all_at(&file, &data, start))
                .await
                .map_err(|e| e.error)?
                .map_err(|e| ContractError::Persistence(e.to_string()))?;
            stage.record(
                start,
                StagedExtent {
                    end,
                    crc32,
                    message_id: message_id.to_owned(),
                },
            )?;
        }
        stage.declare(end, None);
        run.progress.bytes_done = end;
        run.progress.parts_done += 1;
        (run.report)(run.progress);
        Ok(end)
    }

    /// Uuencoded posts carry no offsets, so parts are appended strictly in order.
    /// Completeness is proven by `begin` in the first part and `end` in the last.
    async fn fetch_legacy(
        &self,
        jobs: &[PartJob],
        stage: &mut StagedFile,
        run: &mut Run<'_>,
    ) -> Result<(), ContractError> {
        stage.reset();
        run.progress.parts_done = 0;
        if jobs
            .windows(2)
            .any(|pair| pair[1].number - pair[0].number > 1)
        {
            return Err(uu_parts_missing());
        }
        let mut offset = 0;
        let mut ended = false;
        let mut rest = jobs;
        while !rest.is_empty() {
            let at_start = rest.len() == jobs.len();
            let lanes = Pool::lanes(&self.pools, 16);
            let (chunk, tail) = rest.split_at(lanes.min(rest.len()));
            rest = tail;
            if !rest.is_empty() {
                self.pools[0].note_shortage();
            }
            let mut fetches = JoinSet::new();
            for (i, job) in chunk.iter().enumerate() {
                let (pools, id) = (self.pools.clone(), job.message_ids[0].clone());
                fetches.spawn(async move { (i, fetch_segment(&pools, &id).await) });
            }
            let mut parts: Vec<_> = self.unless_cancelled(fetches.join_all()).await?;
            parts.sort_by_key(|(i, _)| *i);
            for (i, part) in parts {
                let fragment = match part.map_err(|e| e.error)? {
                    Decoded::Uu(fragment) => fragment,
                    Decoded::Yenc(..) => {
                        return Err(SegmentError::from(DecodeError::Format).error);
                    }
                };
                let first = at_start && i == 0;
                if first && fragment.name.is_none() {
                    return Err(uu_parts_missing());
                }
                if ended || first != fragment.name.is_some() {
                    return Err(SegmentError::new(
                        FailureClass::IntegrityOrSecurity,
                        "uuencoded parts are out of order or incomplete",
                    )
                    .error);
                }
                ended = fragment.ended;
                offset = self
                    .append(stage, run, offset, fragment.data, &chunk[i].message_ids[0])
                    .await?;
            }
        }
        if !ended {
            return Err(uu_parts_missing());
        }
        Ok(())
    }
}

async fn fetch_parts(pools: Vec<Pool>, sink: Arc<Sink>, batch: Vec<PartJob>) -> Vec<Finished> {
    let ids: Arc<Vec<String>> = Arc::new(batch.iter().map(|j| j.message_ids[0].clone()).collect());
    let handler = {
        let (ids, sink) = (ids.clone(), sink.clone());
        move |i: usize, decoded: Decoded| {
            let (part, data) = decoded.yenc()?;
            sink.store(&part, &data, &ids[i])
        }
    };
    let results = fetch_batch(&pools, &ids, handler).await;
    let mut out = Vec::with_capacity(batch.len());
    for (job, mut result) in batch.into_iter().zip(results) {
        let mut alternate = false;
        for id in &job.message_ids[1..] {
            if !matches!(&result, Err(err) if err.is_local()) {
                break;
            }
            let (id, sink) = (id.clone(), sink.clone());
            let retry = match fetch_segment(&pools, &id).await.and_then(Decoded::yenc) {
                Ok((part, data)) => blocking(move || sink.store(&part, &data, &id))
                    .await
                    .and_then(|r| r),
                Err(err) => Err(err),
            };
            if retry.is_ok() {
                alternate = true;
                result = retry;
            }
        }
        out.push((job, result, alternate));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Other tests of this program may download at the same time, so the sizes are far apart.
    #[test]
    fn downloads_that_run_at_once_share_the_free_space() {
        const TB: u64 = 1 << 40;
        let (first, second) = (Reservation::default(), Reservation::default());
        first.take(60 * TB, 0, 100 * TB).unwrap();
        assert!(second.take(60 * TB, 0, 100 * TB).is_err());
        // What the first one has written is gone from the free space, and counts only once.
        first.written(50 * TB);
        assert!(second.take(60 * TB, 0, 50 * TB).is_err());
        second.take(60 * TB, 25 * TB, 50 * TB).unwrap();
        drop(first);
        second.take(45 * TB, 0, 50 * TB).unwrap();
    }
}
