//! Background durable-job execution runner for grouping, header crawls, and downloads.

use crate::api::{AppState, sync_policy};
use crate::sse::EventBus;
use bindiggity_contracts::{
    ContentType, ContractError, EpochId, FailureClass, FileId, GroupId, JobId,
};
use bindiggity_engine::catalog::{CatalogReadRepository, SqliteCatalog};
use bindiggity_engine::downloads::{DownloadControl, download_and_publish_cancellable};
use bindiggity_engine::jobs::crawl::{
    CrawlDirection, CrawlOptions, DEFAULT_INITIAL_CRAWL_WINDOW, run_header_crawl_with_progress,
};
use bindiggity_engine::jobs::{DurableJob, JobKind, JobState, JobStore};
use bindiggity_engine::media::MediaCoordinator;
use bindiggity_engine::repair::repair_and_publish;
use bindiggity_engine::retrieval::DownloadProgress;
use bindiggity_engine::storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

#[derive(Deserialize)]
struct GroupingRefreshPayload {
    #[serde(default = "default_content_type")]
    content_type: ContentType,
    #[serde(default = "default_block_cap")]
    block_cap: usize,
}

fn default_content_type() -> ContentType {
    ContentType::Photos
}

fn default_block_cap() -> usize {
    500
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DownloadRequest {
    pub file_id: FileId,
    pub dest_rel_path: Option<String>,
    /// Rebuild the file from PAR2 recovery data instead of fetching its missing articles.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repair: bool,
}

impl DownloadRequest {
    pub(crate) fn destination(&self, catalog: &SqliteCatalog) -> Result<String, ContractError> {
        if let Some(path) = &self.dest_rel_path {
            if path.split('/').all(valid_filename) {
                return Ok(path.clone());
            }
            return Err(ContractError::InvalidQuery(
                "invalid download destination".into(),
            ));
        }
        Ok(catalog
            .get_file_display_filename(self.file_id)?
            .filter(|name| valid_filename(name))
            .unwrap_or_else(|| format!("file_{}.bin", self.file_id)))
    }
}

pub(crate) fn valid_filename(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 255
        && !name.ends_with(['.', ' '])
        && !name.eq_ignore_ascii_case(".inflight")
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"]
            .iter()
            .filter_map(|p| stem.strip_prefix(p))
            .any(|s| {
                s.chars().count() == 1 && s.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))
            })
}

// Create one validated component at a time, anchored to the open parent.
pub(crate) fn ensure_parents(root: &PrivateRootManager, path: &str) -> Result<(), ContractError> {
    let Some((parents, _)) = path.rsplit_once('/') else {
        return Ok(());
    };
    let persist = |e: std::io::Error| ContractError::Persistence(e.to_string());
    #[cfg(windows)]
    let mut pinned = Vec::new();
    let mut relative = std::path::PathBuf::from("downloads");
    for name in parents.split('/') {
        #[cfg(unix)]
        let created = {
            use std::os::{fd::AsRawFd, unix::fs::DirBuilderExt};
            let parent =
                bindiggity_engine::storage::validate_dir_no_reparse(root.path(), &relative)?;
            std::fs::DirBuilder::new().mode(0o700).create(
                std::path::PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()))
                    .join(name),
            )
        };
        #[cfg(windows)]
        let created = {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            // Pin the root and successive directories against rename and reparse changes.
            let root_to_pin = pinned.is_empty().then(|| root.path().to_owned());
            for dir in root_to_pin.into_iter().chain([root.path().join(&relative)]) {
                let handle = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(1)
                    .custom_flags(0x02000000 | 0x00200000)
                    .open(&dir)
                    .map_err(persist)?;
                let meta = handle.metadata().map_err(persist)?;
                if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
                    return Err(ContractError::UnsafePathRedirection(
                        "unsafe downloads directory".into(),
                    ));
                }
                pinned.push(handle);
            }
            std::fs::create_dir(root.path().join(&relative).join(name))
        };
        if let Err(e) = created
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(persist(e));
        }
        relative.push(name);
    }
    bindiggity_engine::storage::validate_dir_no_reparse(root.path(), &relative)?;
    Ok(())
}

#[derive(Deserialize)]
struct CrawlRequest {
    group_id: Option<GroupId>,
    epoch_id: Option<EpochId>,
    group_name: String,
    chunk_size: Option<usize>,
    initial_window: Option<u64>,
    #[serde(default)]
    backfill: bool,
    #[serde(default)]
    direction: CrawlDirection,
    #[serde(default)]
    range_start: Option<u64>,
    #[serde(default)]
    range_end: Option<u64>,
    #[serde(default)]
    backfill_count: Option<u64>,
}

type CancelSignal = (AtomicBool, Notify);

/// Pause before the next claim after `failures` consecutive transient
/// failures: 1 s, 2 s, 4 s ... capped at 60 s. Zero when the last job did not
/// fail transiently.
fn transient_backoff(failures: u32) -> Duration {
    match failures {
        0 => Duration::ZERO,
        n => Duration::from_secs(1u64 << (n - 1).min(6)).min(Duration::from_secs(60)),
    }
}

pub struct JobRunner {
    state: std::sync::Weak<AppState>,
    catalog: Arc<SqliteCatalog>,
    events: Arc<EventBus>,
    media_coordinator: Arc<MediaCoordinator>,
    notify: Notify,
    claim_transition: Arc<Mutex<()>>,
    download_transition: Mutex<()>,
    cancels: Mutex<HashMap<JobId, Arc<CancelSignal>>>,
    /// Consecutive pool jobs that ended in a transient remote failure.
    transient_failures: AtomicU32,
}

impl JobRunner {
    pub fn new(
        catalog: Arc<SqliteCatalog>,
        events: Arc<EventBus>,
        media_coordinator: Arc<MediaCoordinator>,
    ) -> Arc<Self> {
        Self::with_state(catalog, events, media_coordinator, Default::default())
    }

    pub(crate) fn with_state(
        catalog: Arc<SqliteCatalog>,
        events: Arc<EventBus>,
        media_coordinator: Arc<MediaCoordinator>,
        state: std::sync::Weak<AppState>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state,
            catalog,
            events,
            media_coordinator,
            notify: Notify::new(),
            claim_transition: Arc::default(),
            download_transition: Mutex::new(()),
            cancels: Mutex::new(HashMap::new()),
            transient_failures: AtomicU32::new(0),
        })
    }

    pub fn notify(&self) {
        self.notify.notify_one();
    }

    pub(crate) fn cancel_job(&self, job_id: JobId) -> Result<bool, ContractError> {
        let _guard = self
            .download_transition
            .lock()
            .expect("download transition lock");
        let store = JobStore(&self.catalog);
        let changed = store.cancel(job_id)?;
        if changed {
            self.signal_cancel(job_id);
            // A running download discards its own parts once it has stopped writing.
            if let Some(job) = store.get(job_id)?
                && job.kind == JobKind::FileDownload
            {
                self.discard_partial(&job);
            }
        }
        Ok(changed)
    }

    fn group_jobs(
        &self,
        group_id: GroupId,
        group_name: &str,
        epoch_ids: &[EpochId],
        file_ids: &[FileId],
    ) -> Result<Vec<JobId>, ContractError> {
        let files: std::collections::HashSet<_> = file_ids.iter().map(|id| id.get()).collect();
        let epochs: std::collections::HashSet<_> = epoch_ids.iter().map(|id| id.get()).collect();
        let mut jobs = Vec::new();
        for job in JobStore(&self.catalog).list()? {
            if !matches!(
                job.state,
                JobState::Queued | JobState::Running | JobState::Paused
            ) {
                continue;
            }
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(&job.payload_json) else {
                continue;
            };
            let id = |key: &str| {
                payload[key]
                    .as_i64()
                    .or_else(|| payload[key].as_str()?.parse().ok())
            };
            let matches = match job.kind {
                JobKind::HeaderCrawl => {
                    id("group_id") == Some(group_id.get())
                        || payload["group_name"].as_str() == Some(group_name)
                        || id("epoch_id").is_some_and(|id| epochs.contains(&id))
                }
                JobKind::FileDownload | JobKind::FileRetrieve => {
                    id("file_id").is_some_and(|id| files.contains(&id))
                }
                _ => false,
            };
            if matches {
                jobs.push(job.job_id);
            }
        }
        Ok(jobs)
    }

    pub(crate) fn count_active_jobs_for_group(
        &self,
        group_id: GroupId,
        group_name: &str,
        epoch_ids: &[EpochId],
        file_ids: &[FileId],
    ) -> Result<usize, ContractError> {
        Ok(self
            .group_jobs(group_id, group_name, epoch_ids, file_ids)?
            .len())
    }
    pub(crate) fn remove_group(
        &self,
        id: GroupId,
        override_protections: bool,
        release_copies: bool,
        storage: Option<&bindiggity_engine::storage::PrivateRootManager>,
    ) -> Result<bindiggity_engine::catalog::GroupRemovalDbOutcome, ContractError> {
        let _guard = self
            .download_transition
            .lock()
            .expect("download transition lock");
        let outcome = if let Some(root) = storage {
            self.catalog.execute_group_removal_checked(
                id,
                override_protections,
                release_copies,
                |copies| {
                    Ok(bindiggity_engine::policies::unlink_verified_copies(
                        root, copies,
                    ))
                },
            )?
        } else {
            self.catalog
                .execute_group_removal(id, override_protections, release_copies)?
        };
        self.signal_committed_cancellations(&outcome.cancelled_jobs);
        self.sweep_orphaned_stages();
        Ok(outcome)
    }

    /// Order the transactional cancellation/deletion against download publication.
    pub(crate) fn cancel_jobs_for_files(
        &self,
        req: &bindiggity_engine::catalog::CategoryDeleteRequest,
        remove_paths: impl FnOnce(
            &[bindiggity_engine::catalog::LocalCopyRow],
        ) -> Result<Vec<i64>, ContractError>,
    ) -> Result<bindiggity_engine::catalog::CategoryDeleteOutcome, ContractError> {
        let _guard = self
            .download_transition
            .lock()
            .expect("download transition lock");
        let outcome = self.catalog.execute_category_delete(req, remove_paths)?;
        self.signal_committed_cancellations(&outcome.cancelled_jobs);
        self.sweep_orphaned_stages();
        Ok(outcome)
    }

    /// Deleted files may have left staged parts behind. A running download still holds
    /// its own, and discards them when it notices the cancellation.
    fn sweep_orphaned_stages(&self) {
        if let Some(root) = self.media_coordinator.storage_root()
            && let Err(err) =
                FilesystemIntentManager::new(&root, &self.catalog).sweep_orphaned_stages()
        {
            tracing::warn!(error = %err, "unable to reclaim staged downloads of deleted files");
        }
    }

    fn signal_committed_cancellations(&self, jobs: &[JobId]) {
        for &id in jobs {
            self.signal_cancel(id);
            self.events
                .publish("job_updated", json!({"job_id":id,"state":"cancelled"}));
        }
    }

    pub(crate) fn lock_claims(&self) -> std::sync::MutexGuard<'_, ()> {
        self.claim_transition.lock().expect("claim transition lock")
    }

    // The caller holds the claim lock, so requeued work cannot be claimed before
    // the switch is durable. Ordering with each poll also covers a just-claimed job.
    pub(crate) fn requeue_network_jobs(&self) -> Result<(), ContractError> {
        let _guard = self
            .download_transition
            .lock()
            .expect("download transition lock");
        let store = JobStore(&self.catalog);
        for job in store.list()? {
            if job.state == JobState::Running
                && matches!(job.kind, JobKind::FileDownload | JobKind::HeaderCrawl)
                && store.pause(job.job_id)?
            {
                self.signal_cancel(job.job_id);
                if store.resume(job.job_id)? {
                    self.events
                        .publish("job_updated", json!({"job_id":job.job_id,"state":"queued"}));
                }
            }
        }
        Ok(())
    }

    pub fn signal_cancel(&self, job_id: JobId) {
        if let Ok(guard) = self.cancels.lock()
            && let Some(flag) = guard.get(&job_id)
        {
            flag.0.store(true, Ordering::Release);
            flag.1.notify_waiters();
        }
    }

    pub fn spawn(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        self.spawn_until(Arc::default())
    }

    pub(crate) fn spawn_until(
        self: &Arc<Self>,
        stopping: Arc<AtomicBool>,
    ) -> tokio::task::JoinHandle<()> {
        let runner = Arc::clone(self);
        tokio::spawn(async move {
            while !stopping.load(Ordering::Acquire) {
                match runner.step_once().await {
                    Ok(true) => {
                        // A transiently failed job is re-queued at once. Without a
                        // pause it would be re-claimed immediately and spend every
                        // attempt inside the same provider outage.
                        let delay =
                            transient_backoff(runner.transient_failures.load(Ordering::Acquire));
                        let wake = tokio::time::Instant::now() + delay;
                        while !stopping.load(Ordering::Acquire)
                            && tokio::time::Instant::now() < wake
                        {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                    Ok(false) => {
                        tokio::select! {
                            _ = runner.notify.notified() => {}
                            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                        }
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        })
    }

    async fn step_once(&self) -> Result<bool, ()> {
        let catalog = Arc::clone(&self.catalog);
        let transition = self.claim_transition.clone();
        let has_pools = self.media_coordinator.has_pools();
        let can_download = self.media_coordinator.has_storage_and_pools();
        let claimed = tokio::task::spawn_blocking(move || {
            let _guard = transition.lock().expect("claim transition lock");
            let coordinator = bindiggity_engine::jobs::coordinator::Coordinator(&catalog);
            if coordinator.is_paused_all()? {
                return Ok(None);
            }
            let mut runnable_kinds = vec![JobKind::GroupingRefresh];
            if !coordinator.is_offline()? {
                if has_pools {
                    runnable_kinds.push(JobKind::HeaderCrawl);
                }
                if can_download {
                    runnable_kinds.push(JobKind::FileDownload);
                }
            }
            JobStore(&catalog).claim_next_in_kinds(&runnable_kinds)
        })
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;

        let Some(job) = claimed else {
            return Ok(false);
        };
        let id = job.job_id;
        let result = match job.kind {
            JobKind::GroupingRefresh => self.execute_grouping_refresh(job).await,
            JobKind::FileDownload | JobKind::HeaderCrawl => {
                // A durable cancellation and the final synchronous publish + completion
                // must be ordered. Release the lock whenever retrieval yields to NNTP.
                let mut work = std::pin::pin!(self.execute_pool_job(job));
                std::future::poll_fn(|cx| {
                    let _guard = self
                        .download_transition
                        .lock()
                        .expect("download transition lock");
                    work.as_mut().poll(cx)
                })
                .await
            }
            _ => self.execute_pool_job(job).await,
        };
        if let Err(err) = result {
            tracing::error!(job_id = %id, error = %err, "unable to persist job outcome");
            match JobStore(&self.catalog).fail(
                id,
                FailureClass::InternalPersistence,
                &err.to_string(),
            ) {
                Ok(state) => self
                    .events
                    .publish("job_updated", json!({"job_id":id, "state":state})),
                Err(fallback) => {
                    tracing::error!(job_id = %id, error = %fallback, "unable to record persistence failure");
                    if let Ok(Some(current)) = JobStore(&self.catalog).get(id) {
                        self.events
                            .publish("job_updated", json!({"job_id":id,"state":current.state}));
                    }
                    return Err(());
                }
            };
        }
        Ok(true)
    }

    async fn execute_file_download(
        &self,
        job: &DurableJob,
        signal: &CancelSignal,
    ) -> Result<serde_json::Value, ContractError> {
        let req: DownloadRequest = serde_json::from_str(&job.payload_json)
            .map_err(|e| ContractError::InvalidQuery(format!("invalid download payload: {e}")))?;
        let dest = req.destination(&self.catalog)?;
        let pools = self.media_coordinator.pools();
        let root = self
            .media_coordinator
            .storage_root()
            .filter(|_| !pools.is_empty())
            .ok_or_else(|| ContractError::Persistence("download sources unavailable".into()))?;
        ensure_parents(&root, &dest)?;
        if req.repair {
            return self.execute_repair(job.job_id, &req, &dest, signal).await;
        }
        let refs = pools.iter().map(Arc::as_ref).collect::<Vec<_>>();
        let job_id = job.job_id;
        let started_with = std::sync::OnceLock::new();
        let mut last_emit: Option<Instant> = None;
        let mut latest = DownloadProgress::default();
        // The download watches the flag itself, so that a pause or shutdown still
        // records the parts that are already on disk.
        let result = download_and_publish_cancellable(
            &root,
            &self.catalog,
            &refs,
            req.file_id,
            DestinationRoot::Downloads,
            &dest,
            DownloadControl {
                cancel: &signal.0,
                report: &mut |progress| {
                    started_with.get_or_init(|| progress.bytes_done);
                    latest = progress;
                    if last_emit.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
                        return;
                    }
                    last_emit = Some(Instant::now());
                    self.report_download(job_id, progress);
                },
            },
        )
        .await;
        if result.is_err() {
            self.report_download(job_id, latest);
            // An attempt that moved the file forward is not a failed attempt, so a
            // long download survives any number of short outages.
            if latest.bytes_done > started_with.get().copied().unwrap_or(0) {
                JobStore(&self.catalog).refund_attempt(job_id)?;
            }
        }
        let outcome = result?;
        Ok(json!({
            "file_id": req.file_id,
            "op_id": outcome.op_id,
            "managed_rel_path": outcome.managed_rel_path,
            "blake3_hex": outcome.blake3_hex,
            "byte_size": outcome.byte_size,
        }))
    }

    async fn execute_repair(
        &self,
        job_id: JobId,
        req: &DownloadRequest,
        dest: &str,
        signal: &CancelSignal,
    ) -> Result<serde_json::Value, ContractError> {
        let mut last_emit: Option<Instant> = None;
        let outcome = repair_and_publish(
            &self.media_coordinator,
            req.file_id,
            dest,
            &signal.0,
            &mut |progress| {
                if last_emit.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                    last_emit = Some(Instant::now());
                    self.report_download(job_id, progress);
                }
            },
        )
        .await?;
        Ok(json!({
            "file_id": req.file_id,
            "op_id": outcome.op_id,
            "managed_rel_path": outcome.managed_rel_path,
            "blake3_hex": outcome.blake3_hex,
            "byte_size": outcome.byte_size,
        }))
    }

    /// Reclaims the staged parts of a download that is not going to continue.
    fn discard_partial(&self, job: &DurableJob) {
        let Ok(req) = serde_json::from_str::<DownloadRequest>(&job.payload_json) else {
            return;
        };
        // Cancelling a repair leaves the download it was meant to complete as it was.
        if req.repair {
            return;
        }
        if let Some(root) = self.media_coordinator.storage_root()
            && let Err(err) =
                FilesystemIntentManager::new(&root, &self.catalog).discard_partials(req.file_id)
        {
            tracing::warn!(job_id = %job.job_id, error = %err, "unable to discard partial download");
        }
    }

    fn report_download(&self, job_id: JobId, progress: DownloadProgress) {
        let done = i64::try_from(progress.bytes_done).unwrap_or(i64::MAX);
        let total = progress.bytes_total.and_then(|n| i64::try_from(n).ok());
        if let Err(err) = JobStore(&self.catalog).update_progress(job_id, done, total) {
            tracing::warn!(job_id = %job_id, error = %err, "unable to persist download progress");
        }
        self.events.publish(
            "job_updated",
            json!({
                "job_id": job_id,
                "state": "running",
                "progress_done": done,
                "progress_total": total,
                "parts_done": progress.parts_done,
                "parts_total": progress.parts_total,
                "parts_missing": progress.parts_missing,
            }),
        );
    }

    async fn execute_header_crawl(
        &self,
        job_id: JobId,
        job: &DurableJob,
        signal: &CancelSignal,
    ) -> Result<serde_json::Value, ContractError> {
        let req: CrawlRequest = serde_json::from_str(&job.payload_json)
            .map_err(|e| ContractError::InvalidQuery(format!("invalid crawl payload: {e}")))?;
        let (Some(group_id), Some(epoch_id)) = (req.group_id, req.epoch_id) else {
            return Err(ContractError::InvalidQuery(
                "group_id and epoch_id required for crawl".into(),
            ));
        };
        if req.group_name.is_empty()
            || req
                .group_name
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(ContractError::InvalidQuery("invalid newsgroup name".into()));
        }
        let pools = self.media_coordinator.pools();
        let pool = pools
            .first()
            .ok_or_else(|| ContractError::Persistence("no crawl pools configured".into()))?;
        let initial_window = if req.backfill || req.initial_window == Some(0) {
            None
        } else {
            Some(req.initial_window.unwrap_or(DEFAULT_INITIAL_CRAWL_WINDOW))
        };
        let mut reported_initial = false;
        let mut last_progress_emit = Instant::now();
        let mut last_catalog_emit = last_progress_emit;
        let mut last_inserted = 0;
        let summary = run_header_crawl_with_progress(
            &self.catalog,
            pool,
            &req.group_name,
            group_id,
            epoch_id,
            req.chunk_size.unwrap_or(5_000) as u64,
            Some(&signal.0),
            CrawlOptions {
                initial_window,
                direction: req.direction,
                range_start: req.range_start,
                range_end: req.range_end,
                backfill_count: req.backfill_count,
                ..Default::default()
            },
            |progress| {
                let now = Instant::now();
                if !reported_initial
                    || progress.done >= progress.total
                    || now.duration_since(last_progress_emit) >= Duration::from_secs(1)
                {
                    let done = i64::try_from(progress.done).unwrap_or(i64::MAX);
                    let total = i64::try_from(progress.total).unwrap_or(i64::MAX);
                    if let Err(err) =
                        JobStore(&self.catalog).update_progress(job_id, done, Some(total))
                    {
                        tracing::warn!(job_id = %job_id, error = %err, "unable to persist crawl progress");
                    }
                    self.events.publish(
                        "job_updated",
                        json!({
                            "job_id": job_id,
                            "state": "running",
                            "progress_done": done,
                            "progress_total": total,
                        }),
                    );
                    reported_initial = true;
                    last_progress_emit = now;
                }
                if progress.inserted > last_inserted
                    && now.duration_since(last_catalog_emit) >= Duration::from_secs(5)
                    && let Ok(meta) = self.catalog.current_publication_meta()
                {
                    self.events.publish("catalog_updated", json!(meta));
                    last_inserted = progress.inserted;
                    last_catalog_emit = now;
                }
            },
        )
        .await?;
        let mut meta = json!(self.catalog.current_publication_meta()?);
        if summary.unresolved_stats.total != 0 {
            meta["unresolved_stats"] = json!(summary.unresolved_stats);
        }
        Ok(meta)
    }

    async fn execute_pool_job(&self, job: DurableJob) -> Result<(), ContractError> {
        let id = job.job_id;
        let flag = Arc::new(CancelSignal::default());
        {
            let mut cancels = self.cancels.lock().expect("job cancellation lock");
            if !JobStore(&self.catalog)
                .get(id)?
                .is_some_and(|job| job.state == JobState::Running)
            {
                return Ok(());
            }
            cancels.insert(id, flag.clone());
        }
        self.events
            .publish("job_updated", json!({"job_id":id,"state":"running"}));
        let (event, result) = match job.kind {
            JobKind::FileDownload => (
                "download_completed",
                self.execute_file_download(&job, &flag).await,
            ),
            JobKind::HeaderCrawl => (
                "catalog_updated",
                self.execute_header_crawl(id, &job, &flag).await,
            ),
            _ => unreachable!("only pool jobs dispatched here"),
        };
        self.cancels
            .lock()
            .expect("job cancellation lock")
            .remove(&id);
        let store = JobStore(&self.catalog);
        let mut transient = false;
        match result {
            Ok(payload) => {
                if job.kind == JobKind::HeaderCrawl
                    && let Some(state) = self.state.upgrade()
                {
                    sync_policy(&state)?;
                }
                let completed = !flag.0.load(Ordering::Acquire) && store.complete(id)?;
                if completed {
                    if let Some(current) = store.get(id)?
                        && let Some(total) = current.progress_total.filter(|&t| t > 0)
                    {
                        if current.progress_done < total {
                            store.update_progress(id, total, Some(total))?;
                        }
                    } else {
                        store.update_progress(id, 1, Some(1))?;
                    }
                }
                if completed || job.kind == JobKind::HeaderCrawl {
                    self.events.publish(event, payload);
                }
            }
            Err(_) if flag.0.load(Ordering::Acquire) => {
                // A pause keeps the finished parts; a cancellation gives the space back.
                if job.kind == JobKind::FileDownload
                    && store
                        .get(id)?
                        .is_none_or(|j| j.state == JobState::Cancelled)
                {
                    self.discard_partial(&job);
                }
            }
            Err(err) => {
                let class = match &err {
                    ContractError::InvalidQuery(m) | ContractError::Persistence(m)
                        if m.contains("no segments") || m.contains("SourceAbsent") =>
                    {
                        FailureClass::SourceAbsent
                    }
                    ContractError::InvalidQuery(_)
                    | ContractError::Unauthorized(_)
                    | ContractError::UnsafePathRedirection(_)
                    | ContractError::ExternalFileConflict(_) => FailureClass::UserOrConfigAction,
                    ContractError::Persistence(m) if m.contains("ResourcePressure") => {
                        FailureClass::ResourcePressure
                    }
                    ContractError::Persistence(m) if m.contains("IntegrityOrSecurity") => {
                        FailureClass::IntegrityOrSecurity
                    }
                    ContractError::Persistence(m) if m.contains("UserOrConfigAction") => {
                        FailureClass::UserOrConfigAction
                    }
                    ContractError::Persistence(m)
                        if m.contains("NNTP")
                            || m.contains("TransientRemote")
                            || m.contains("unavailable")
                            || m.contains("no crawl pools") =>
                    {
                        FailureClass::TransientRemote
                    }
                    _ => FailureClass::InternalPersistence,
                };
                tracing::warn!(job_id = %id, kind = ?job.kind, class = ?class, error = %err, "job failed");
                transient = class == FailureClass::TransientRemote;
                store.fail(id, class, &err.to_string())?;
            }
        }
        if transient {
            self.transient_failures.fetch_add(1, Ordering::AcqRel);
        } else {
            self.transient_failures.store(0, Ordering::Release);
        }
        if let Some(current) = store.get(id)? {
            self.events
                .publish("job_updated", json!({"job_id":id,"state":current.state}));
        }
        Ok(())
    }

    async fn execute_grouping_refresh(&self, job: DurableJob) -> Result<(), ContractError> {
        let cancel_flag = Arc::new(CancelSignal::default());
        if let Ok(mut guard) = self.cancels.lock() {
            guard.insert(job.job_id, Arc::clone(&cancel_flag));
        }

        self.events.publish(
            "job_updated",
            json!({ "job_id": job.job_id, "state": "running" }),
        );

        let parsed: Result<GroupingRefreshPayload, _> = if job.payload_json.trim().is_empty() {
            Ok(GroupingRefreshPayload {
                content_type: default_content_type(),
                block_cap: default_block_cap(),
            })
        } else {
            serde_json::from_str(&job.payload_json)
        };

        match parsed {
            Ok(req) => {
                let catalog = Arc::clone(&self.catalog);
                let job_id = job.job_id;
                let flag = Arc::clone(&cancel_flag);
                let result = tokio::task::spawn_blocking(move || {
                    if flag.0.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    catalog
                        .refresh_grouping(req.content_type, req.block_cap)
                        .map(Some)
                })
                .await;

                if let Ok(mut guard) = self.cancels.lock() {
                    guard.remove(&job_id);
                }

                match result {
                    Ok(Ok(Some(summary))) => {
                        if let Some(state) = self.state.upgrade() {
                            sync_policy(&state)?;
                        }
                        // DB changes already committed inside `refresh_grouping`: always publish
                        // catalog_updated even if pause/cancel raced with completion.
                        self.events.publish(
                            "catalog_updated",
                            json!({
                                "catalog_revision": summary.meta.catalog_revision,
                                "policy_generation": summary.meta.policy_generation,
                            }),
                        );
                        JobStore(&self.catalog).complete(job_id)?;
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(err)) => {
                        JobStore(&self.catalog).fail(
                            job_id,
                            FailureClass::InternalPersistence,
                            &err.to_string(),
                        )?;
                    }
                    Err(join_err) => {
                        JobStore(&self.catalog).fail(
                            job_id,
                            FailureClass::InternalPersistence,
                            &join_err.to_string(),
                        )?;
                    }
                }
            }
            Err(err) => {
                if let Ok(mut guard) = self.cancels.lock() {
                    guard.remove(&job.job_id);
                }
                JobStore(&self.catalog).fail(
                    job.job_id,
                    FailureClass::UserOrConfigAction,
                    &format!("invalid grouping_refresh payload: {err}"),
                )?;
            }
        }
        if let Some(current) = JobStore(&self.catalog).get(job.job_id)? {
            self.events.publish(
                "job_updated",
                json!({"job_id": job.job_id, "state": current.state}),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod backoff_tests {
    use super::transient_backoff;
    use std::time::Duration;

    #[test]
    fn backoff_doubles_from_one_second_and_caps_at_a_minute() {
        assert_eq!(transient_backoff(0), Duration::ZERO);
        let secs: Vec<u64> = (1..=6).map(|n| transient_backoff(n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 32]);
        assert_eq!(transient_backoff(7), Duration::from_secs(60));
        assert_eq!(transient_backoff(u32::MAX), Duration::from_secs(60));
    }
}
