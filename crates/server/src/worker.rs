//! Background durable-job execution runner for grouping, header crawls, and downloads.

use crate::api::{AppState, files_changed, sync_policy};
use crate::connections::NetworkWaits;
use crate::download_queue::TransferMeter;
use crate::failure_text;
use crate::sse::EventBus;
use crate::stuck_jobs::Pulses;
use bindiggity_contracts::{
    ContentType, ContractError, EpochId, FailureClass, FileId, GroupId, JobId, ProviderEndpointId,
};
use bindiggity_engine::blocking;
use bindiggity_engine::catalog::{CatalogReadRepository, CrawlOutcome, SqliteCatalog};
use bindiggity_engine::downloads::{
    DownloadControl, DownloadOutcome, already_downloaded, download_and_publish_cancellable,
    subject_folders,
};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::crawl::{
    CrawlDirection, CrawlOptions, CrawlProgress, CrawlSizing, DEFAULT_INITIAL_CRAWL_WINDOW,
    UNCONFIRMED_CRAWL_LIMIT, estimate_header_crawl, run_header_crawl_with_progress,
};
use bindiggity_engine::jobs::numbering::settle_numbering;
use bindiggity_engine::jobs::schedule::{GroupReadBack, ScheduleStore};
use bindiggity_engine::jobs::{DurableJob, JobKind, JobState, JobStore};
use bindiggity_engine::media::MediaCoordinator;
use bindiggity_engine::nntp::Pool;
use bindiggity_engine::repair::repair_and_publish;
use bindiggity_engine::retrieval::DownloadProgress;
use bindiggity_engine::storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager};
use bindiggity_engine::{policies::CheckedCopies, presets::safe_name};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, TryLockError};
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
    bindiggity_engine::catalog::MAX_SET_FILES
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
    /// The path below the downloads folder.
    pub(crate) fn destination(
        &self,
        catalog: &SqliteCatalog,
        root: Option<&PrivateRootManager>,
    ) -> Result<String, ContractError> {
        if let Some(path) = &self.dest_rel_path {
            if path.split('/').all(valid_filename) {
                return Ok(path.clone());
            }
            return Err(ContractError::InvalidQuery(
                "invalid download destination".into(),
            ));
        }
        Ok(automatic_destinations(catalog, root, &[self.file_id])?.remove(0))
    }
}

/// Where files go when the user chose no place: files with a common subject into a folder with
/// that name, any other file directly into the downloads folder.
pub(crate) fn automatic_destinations(
    catalog: &SqliteCatalog,
    root: Option<&PrivateRootManager>,
    files: &[FileId],
) -> Result<Vec<String>, ContractError> {
    let downloads = root.map(|root| root.downloads_path().to_owned());
    let folders = subject_folders(catalog, downloads.as_deref(), files)?;
    files
        .iter()
        .zip(folders)
        .map(|(&file, folder)| {
            let name = catalog
                .get_file_display_filename(file)?
                .and_then(|name| match valid_filename(&name) {
                    true => Some(name),
                    false => safe_name(&name),
                })
                .filter(|name| valid_filename(name))
                .unwrap_or_else(|| format!("file_{file}.bin"));
            let Some(folder) = folder.filter(|folder| valid_filename(folder)) else {
                return Ok(name);
            };
            // A copy from before there were folders is not fetched again.
            if let Some(root) = root
                && already_downloaded(root, catalog, file, &format!("downloads/{name}"))?
            {
                return Ok(name);
            }
            Ok(format!("{folder}/{name}"))
        })
        .collect()
}

/// Limit in UTF-16 units. Budgets depend only on depth, so missing descendants
/// never change the spelling of a shared parent. Leave room for the private root.
pub(crate) fn thread_destination(id: FileId, filename: Option<&str>, labels: &[String]) -> String {
    fn short(text: &str, mut left: usize) -> String {
        text.chars()
            .take_while(|c| {
                if c.len_utf16() > left {
                    return false;
                }
                left -= c.len_utf16();
                true
            })
            .collect()
    }
    let mut parts = Vec::new();
    for label in labels {
        if matches!(
            label.trim().to_ascii_lowercase().as_str(),
            "" | "no set" | "unknown" | "none"
        ) {
            continue;
        }
        let budget = [32, 24, 18, 14, 12, 10][parts.len()];
        if let Some(name) =
            safe_name(&short(label.trim(), budget)).filter(|name| valid_filename(name))
        {
            parts.push(name);
        }
    }
    let left = 210
        - parts
            .iter()
            .map(|part| part.encode_utf16().count() + 1)
            .sum::<usize>();
    let name = filename
        .and_then(safe_name)
        .and_then(|name| {
            if name.encode_utf16().count() <= left {
                return Some(name);
            }
            let extension = name
                .rfind('.')
                .map(|at| &name[at..])
                .filter(|ext| ext.len() <= 16)
                .unwrap_or("");
            let suffix = format!("_{id}{extension}");
            safe_name(&(short(&name, left - suffix.encode_utf16().count() - 1) + &suffix))
        })
        .filter(|name| valid_filename(name))
        .unwrap_or_else(|| format!("file_{id}.bin"));
    parts.push(name);
    parts.join("/")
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
    if !path.split('/').all(valid_filename) {
        return Err(ContractError::InvalidQuery(
            "invalid download destination".into(),
        ));
    }
    let Some((parents, _)) = path.rsplit_once('/') else {
        return Ok(());
    };
    root.ensure_download_parents(parents)
}

#[derive(Deserialize)]
struct CrawlRequest {
    /// The provider to ask about a group that has no epoch there yet. Only estimates use it.
    #[serde(default)]
    endpoint_id: Option<ProviderEndpointId>,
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
    /// Read headers posted in this window, in Unix seconds.
    #[serde(default)]
    since_utc: Option<i64>,
    #[serde(default)]
    until_utc: Option<i64>,
    /// Stop once the catalog holds this many bytes.
    #[serde(default)]
    stop_at_catalog_bytes: Option<u64>,
    /// Catch up by at most this many articles. Automatic scans send it.
    #[serde(default)]
    max_articles: Option<u64>,
    /// Then go on to older posts with what is left of `max_articles`.
    #[serde(default)]
    then_older: bool,
    /// Read what an automatic refresh reads: new posts, then older ones, up to the saved limit.
    #[serde(default)]
    refresh: bool,
    /// Read what is on record again, to find what is missing.
    #[serde(default)]
    recrawl: bool,
    /// Written while the crawl runs. A recrawl goes on from there after a pause or a restart.
    #[serde(default)]
    outcome: CrawlOutcome,
    /// The size the user saw and accepted for a crawl over the limit.
    #[serde(default)]
    confirmed_headers: Option<u64>,
}

impl CrawlRequest {
    fn target(&self) -> Result<(GroupId, EpochId), ContractError> {
        let (Some(group_id), Some(epoch_id)) = (self.group_id, self.epoch_id) else {
            return Err(ContractError::InvalidQuery(
                "group_id and epoch_id required for crawl".into(),
            ));
        };
        if self.group_name.is_empty()
            || self
                .group_name
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(ContractError::InvalidQuery("invalid newsgroup name".into()));
        }
        Ok((group_id, epoch_id))
    }

    /// The options, and for how many days posts of the group are kept.
    fn resolve(
        mut self,
        catalog: &SqliteCatalog,
    ) -> Result<(CrawlOptions, Option<u32>), ContractError> {
        if self.refresh {
            let store = ScheduleStore(catalog);
            let crawls = store.load_group_crawls()?;
            // A newsgroup that is only sized before it is followed has no settings of its own.
            let group = self.group_id.unwrap_or(GroupId(i64::MAX));
            let refresh = crawls.refresh(group, &store.load()?, true);
            self.max_articles = Some(refresh.size());
            self.initial_window = Some(DEFAULT_INITIAL_CRAWL_WINDOW.min(refresh.size()));
            self.then_older = refresh.read_older;
        }
        let keep_days = match self.group_id {
            Some(group) if self.then_older => catalog.keep_days()?.get(&group).copied(),
            _ => None,
        };
        let options = CrawlOptions {
            oldest_utc: keep_days.map(|days| crate::automation::now() - i64::from(days) * 86_400),
            ..self.options()
        };
        Ok((options, keep_days))
    }

    fn options(&self) -> CrawlOptions {
        let full = self.backfill
            || self.initial_window == Some(0)
            || self.recrawl && self.initial_window.is_none();
        CrawlOptions {
            initial_window: (!full)
                .then(|| self.initial_window.unwrap_or(DEFAULT_INITIAL_CRAWL_WINDOW)),
            catch_up: !full
                && !self.recrawl
                && (self.initial_window.is_none() || self.max_articles.is_some()),
            max_articles: self.max_articles.filter(|_| !full && !self.recrawl),
            then_older: self.then_older && !full && !self.recrawl && self.max_articles.is_some(),
            oldest_utc: None,
            // New posts keep arriving after the user confirmed a size.
            refuse_above: Some(
                self.confirmed_headers
                    .unwrap_or(0)
                    .saturating_add(UNCONFIRMED_CRAWL_LIMIT),
            ),
            direction: self.direction,
            range_start: self.outcome.next_article.max(self.range_start),
            range_end: self.range_end,
            since_utc: self.since_utc,
            until_utc: self.until_utc,
            stop_at_catalog_bytes: self.stop_at_catalog_bytes,
            backfill_count: self.backfill_count,
            max_fetch_workers: None,
            grow_requests: self.chunk_size.is_none(),
            recrawl: self.recrawl,
        }
    }
}

type CancelSignal = AtomicBool;

async fn cancelled(signal: &CancelSignal) {
    while !signal.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub struct JobRunner {
    pub(crate) state: std::sync::Weak<AppState>,
    pub(crate) catalog: Arc<SqliteCatalog>,
    pub(crate) events: Arc<EventBus>,
    pub(crate) media_coordinator: Arc<MediaCoordinator>,
    notify: Notify,
    claim_transition: Arc<Mutex<()>>,
    download_transition: RwLock<()>,
    cancels: Mutex<HashMap<JobId, Arc<CancelSignal>>>,
    /// What network jobs wait for after a failure that should pass.
    waits: Mutex<NetworkWaits>,
    pub(crate) propagation_enabled: AtomicBool,
    /// Which running network jobs move on.
    pulses: Mutex<Pulses>,
    /// What downloads bring in.
    meter: Mutex<TransferMeter>,
    /// Jobs whose task has not ended yet, whatever their durable state says.
    active: Mutex<HashMap<JobId, JobKind>>,
    /// No job is claimed while the catalog cannot be written.
    held: AtomicBool,
    /// Newsgroups that are being removed.
    removals: Mutex<BTreeSet<GroupId>>,
    /// Why a removal that nobody waited for did not end well.
    removal_errors: Mutex<BTreeMap<GroupId, String>>,
    /// The application is about to end.
    closing: AtomicBool,
    /// Someone asked to start the network jobs afresh, and that is not done yet.
    pub(crate) refreshing: AtomicBool,
}

/// Keeps every job in the queue for as long as it lives.
pub(crate) struct Held<'a>(&'a JobRunner);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.held.store(false, Ordering::Release);
        self.0.notify();
    }
}

/// Marks a newsgroup as being removed for as long as it lives.
pub(crate) struct Removal(Arc<JobRunner>, GroupId);

impl Removal {
    pub(crate) fn group_id(&self) -> GroupId {
        self.1
    }
}

impl Drop for Removal {
    fn drop(&mut self) {
        self.0.removing().remove(&self.1);
    }
}

/// Removes a job from `active` even when its task panics or is dropped.
struct ActiveJob<'a>(&'a JobRunner, JobId);

impl Drop for ActiveJob<'_> {
    fn drop(&mut self) {
        self.0.active().remove(&self.1);
    }
}

fn download_mark(progress: DownloadProgress) -> crate::stuck_jobs::Mark {
    let (done, missing) = (progress.parts_done as u64, progress.parts_missing as u64);
    [progress.bytes_done, done, missing]
}

/// Longer than it takes until finished parts are recorded.
const LASTING_RUN_SECS: f64 = 15.0;

fn is_repair(job: &DurableJob) -> bool {
    serde_json::from_str::<DownloadRequest>(&job.payload_json).is_ok_and(|req| req.repair)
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
            download_transition: RwLock::new(()),
            cancels: Mutex::new(HashMap::new()),
            waits: Mutex::default(),
            propagation_enabled: AtomicBool::new(false),
            pulses: Mutex::default(),
            meter: Mutex::default(),
            active: Mutex::default(),
            held: AtomicBool::new(false),
            removals: Mutex::default(),
            removal_errors: Mutex::default(),
            closing: AtomicBool::new(false),
            refreshing: AtomicBool::new(false),
        })
    }

    pub(crate) fn active(&self) -> std::sync::MutexGuard<'_, HashMap<JobId, JobKind>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Orders cancellation against publication. A panicking job must not take
    /// every later cancellation down with it, so poisoning is ignored.
    pub(crate) fn transition(&self) -> std::sync::RwLockWriteGuard<'_, ()> {
        blocking::waiting(|| self.download_transition.write()).unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn pulses(&self) -> std::sync::MutexGuard<'_, Pulses> {
        self.pulses.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn meter(&self) -> std::sync::MutexGuard<'_, TransferMeter> {
        self.meter.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether no job may start, because the catalog cannot be written.
    pub(crate) fn is_held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    pub(crate) fn cancels(&self) -> std::sync::MutexGuard<'_, HashMap<JobId, Arc<CancelSignal>>> {
        self.cancels.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn notify(&self) {
        self.notify.notify_one();
    }

    /// Only what a download publishes has to be ordered against its end. For any other job the
    /// durable state decides, so that ending one never waits for a long step of other work.
    fn transition_of(
        &self,
        job_id: JobId,
    ) -> Result<Option<std::sync::RwLockWriteGuard<'_, ()>>, ContractError> {
        let job = JobStore(&self.catalog).get(job_id)?;
        let ordered = job.is_some_and(|job| job.kind == JobKind::FileDownload);
        Ok(ordered.then(|| self.transition()))
    }

    fn clear_terminal_transfer(&self, outcome: JobState) {
        if let Some(s) = self.state.upgrade() {
            crate::automation::clear_immediate_downloads(&s, outcome);
        }
    }

    pub(crate) fn cancel_job(&self, job_id: JobId) -> Result<bool, ContractError> {
        let _guard = self.transition_of(job_id)?;
        let store = JobStore(&self.catalog);
        let changed = store.cancel(job_id)?;
        if changed {
            self.waits().forget(job_id);
            self.signal_cancel(job_id);
            // A running download discards its own parts once it has stopped writing.
            if let Some(job) = store.get(job_id)?
                && job.kind == JobKind::FileDownload
            {
                self.discard_partial(&job);
            }
            self.clear_terminal_transfer(JobState::Cancelled);
        }
        Ok(changed)
    }

    /// Pausing a running job also stops its work; it starts again from its last durable step.
    pub(crate) fn pause_job(&self, job_id: JobId) -> Result<bool, ContractError> {
        let _guard = self.transition_of(job_id)?;
        let changed = JobStore(&self.catalog).pause(job_id)?;
        if changed {
            self.signal_cancel(job_id);
        }
        Ok(changed)
    }

    fn group_jobs(
        &self,
        group_id: GroupId,
        group_name: &str,
        epoch_ids: &[EpochId],
    ) -> Result<Vec<JobId>, ContractError> {
        let epochs: std::collections::HashSet<_> = epoch_ids.iter().map(|id| id.get()).collect();
        let mut jobs = Vec::new();
        for job in JobStore(&self.catalog).list_unfinished()? {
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
                JobKind::FileDownload | JobKind::FileRetrieve => match id("file_id") {
                    Some(id) => self.catalog.file_is_in_group(FileId(id), group_id)?,
                    None => false,
                },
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
    ) -> Result<usize, ContractError> {
        Ok(self.group_jobs(group_id, group_name, epoch_ids)?.len())
    }
    /// Stop collecting a group and take the ordinary files out of it, in short steps if it is
    /// large, so downloads and other writes go on in between. `remove_group` then decides on what is left. Returns the
    /// number of files, articles and sets removed.
    pub(crate) fn remove_group_in_steps(
        &self,
        id: GroupId,
        mut removed: impl FnMut(&[FileId]),
        is_stopped: impl Fn() -> bool,
    ) -> Result<(usize, usize, usize), ContractError> {
        const MOST: u32 = 20_000;
        // A step holds up everything that is written, so it is kept to a fraction of a second.
        let mut size = 2_000;
        let crawls = {
            let _claims = self.lock_claims();
            let _guard = self.transition();
            self.catalog.begin_group_removal(id)?
        };
        self.signal_committed_cancellations(&crawls);
        if !self.catalog.group_removal_needs_steps(id)? {
            return Ok((0, 0, 0));
        }
        let mut totals = (0, 0, 0);
        let mut cursor = Default::default();
        loop {
            if self.is_closing() {
                return Err(ContractError::Persistence(
                    "the application is closing".into(),
                ));
            }
            if is_stopped() {
                return Err(ContractError::Persistence("the removal was stopped".into()));
            }
            let started = Instant::now();
            let step = {
                let _claims = self.lock_claims();
                let _guard = self.transition();
                self.catalog.remove_group_step(id, cursor, size)?
            };
            size = match started.elapsed().as_millis() {
                ..250 => MOST.min(size * 2),
                1_000.. => 200.max(size / 2),
                _ => size,
            };
            let Some(step) = step else {
                return Ok(totals);
            };
            self.signal_committed_cancellations(&step.cancelled_jobs);
            removed(&step.deleted_file_ids);
            totals.0 += step.deleted_file_ids.len();
            totals.1 += step.deleted_articles;
            totals.2 += step.deleted_sets;
            cursor = step.next;
            // The locks are not fair; give a waiting job or request its turn.
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn remove_group(
        &self,
        id: GroupId,
        override_protections: bool,
        release_copies: bool,
        storage: Option<(&PrivateRootManager, CheckedCopies)>,
    ) -> Result<bindiggity_engine::catalog::GroupRemovalDbOutcome, ContractError> {
        let _guard = self.transition();
        let outcome = if let Some((root, checked)) = storage {
            self.catalog.execute_group_removal_checked(
                id,
                override_protections,
                release_copies,
                |copies| Ok(checked.unlink(root, copies)),
            )?
        } else {
            self.catalog
                .execute_group_removal(id, override_protections, release_copies)?
        };
        self.signal_committed_cancellations(&outcome.cancelled_jobs);
        self.sweep_orphaned_stages();
        Ok(outcome)
    }

    /// One step of a deletion. Ordered against the start and the publication of downloads.
    pub(crate) fn delete_category_files(
        &self,
        req: &bindiggity_engine::catalog::CategoryDeleteRequest,
        files: &[FileId],
        remove_paths: impl FnOnce(
            &[bindiggity_engine::catalog::LocalCopyRow],
        ) -> Result<Vec<i64>, ContractError>,
    ) -> Result<bindiggity_engine::catalog::CategoryDeleteOutcome, ContractError> {
        let outcome = {
            let _claims = self.lock_claims();
            let _guard = self.transition();
            self.catalog
                .delete_category_files(req, files, remove_paths)?
        };
        self.signal_committed_cancellations(&outcome.cancelled_jobs);
        Ok(outcome)
    }

    /// Deleted files may have left staged parts behind. A running download still holds
    /// its own, and discards them when it notices the cancellation.
    pub(crate) fn sweep_orphaned_stages(&self) {
        if let Some(root) = self.media_coordinator.storage_root()
            && let Err(err) =
                FilesystemIntentManager::new(&root, &self.catalog).sweep_orphaned_stages()
        {
            tracing::warn!(error = %err, "unable to reclaim staged downloads of deleted files");
        }
    }

    fn signal_committed_cancellations(&self, jobs: &[JobId]) {
        let mut waits = self.waits();
        for &id in jobs {
            waits.forget(id);
        }
        drop(waits);
        if !jobs.is_empty() {
            self.clear_terminal_transfer(JobState::Cancelled);
        }
        for &id in jobs {
            self.signal_cancel(id);
            self.events
                .publish("job_updated", json!({"job_id":id,"state":"cancelled"}));
        }
    }

    pub(crate) fn lock_claims(&self) -> std::sync::MutexGuard<'_, ()> {
        blocking::lock(&self.claim_transition)
    }

    // The caller holds the claim lock, so requeued work cannot be claimed before
    // the switch is durable. Ordering with each poll also covers a just-claimed job.
    pub(crate) fn requeue_network_jobs(&self) -> Result<usize, ContractError> {
        self.requeue_running(&[JobKind::FileDownload, JobKind::HeaderCrawl])
    }

    /// Call after the runner was told to stop. Taking the claim lock means a claim
    /// in progress is either requeued here or never happens.
    pub(crate) fn requeue_for_shutdown(&self) -> Result<(), ContractError> {
        let _claims = self.lock_claims();
        self.requeue_running(&[
            JobKind::FileDownload,
            JobKind::HeaderCrawl,
            JobKind::GroupingRefresh,
        ])
        .map(drop)
    }

    pub(crate) fn removing(&self) -> std::sync::MutexGuard<'_, BTreeSet<GroupId>> {
        self.removals.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn removal_errors(&self) -> std::sync::MutexGuard<'_, BTreeMap<GroupId, String>> {
        self.removal_errors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// `None` while the newsgroup is already being removed.
    pub(crate) fn begin_removal(self: &Arc<Self>, id: GroupId) -> Option<Removal> {
        self.removal_errors().remove(&id);
        let begun = self.removing().insert(id);
        begun.then(|| Removal(self.clone(), id))
    }

    /// Long work that goes on by itself after the next start ends early from now on.
    pub(crate) fn close(&self) {
        self.closing.store(true, Ordering::Release);
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    /// Puts running jobs back in the queue, where they stay until the result is dropped, and
    /// waits until none of them works any more.
    pub(crate) fn hold(
        &self,
        go_on: impl Fn() -> Result<(), ContractError>,
    ) -> Result<Held<'_>, ContractError> {
        const GIVE_UP: Duration = Duration::from_secs(120);
        self.held.store(true, Ordering::Release);
        let held = Held(self);
        self.requeue_for_shutdown()?;
        let started = Instant::now();
        while !self.active().is_empty() {
            go_on()?;
            if started.elapsed() > GIVE_UP {
                return Err(ContractError::Persistence(
                    "a running job did not stop in time".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(held)
    }

    pub(crate) fn requeue_running(&self, kinds: &[JobKind]) -> Result<usize, ContractError> {
        let _guard = self.transition();
        let mut requeued = 0;
        for job in JobStore(&self.catalog).list_unfinished()? {
            if job.state == JobState::Running && kinds.contains(&job.kind) {
                requeued += usize::from(self.requeue_running_job(job.job_id)?);
            }
        }
        Ok(requeued)
    }

    /// The caller holds the claim and transition locks.
    pub(crate) fn requeue_running_job(&self, id: JobId) -> Result<bool, ContractError> {
        let requeued = JobStore(&self.catalog).requeue(id, None)?;
        if requeued {
            self.signal_cancel(id);
            self.events
                .publish("job_updated", json!({"job_id":id,"state":"queued"}));
        }
        Ok(requeued)
    }

    pub fn signal_cancel(&self, job_id: JobId) {
        if let Some(flag) = self.cancels().get(&job_id) {
            flag.store(true, Ordering::Release);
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
            let mut watch = tokio::task::JoinSet::new();
            watch.spawn({
                let (runner, stopping) = (Arc::clone(&runner), stopping.clone());
                async move {
                    crate::keep_running("connection watch", &stopping, || {
                        Arc::clone(&runner).watch_connections(stopping.clone())
                    })
                    .await;
                }
            });
            let mut tasks = tokio::task::JoinSet::new();
            let mut claim_error = None;
            while !stopping.load(Ordering::Acquire) {
                let idle = match runner.claim(&stopping).await {
                    Ok(Some(job)) => {
                        tasks.spawn(Arc::clone(&runner).run_job(job));
                        continue;
                    }
                    Ok(None) => {
                        claim_error = None;
                        runner.idle_wait()
                    }
                    Err(err) => {
                        // Nothing starts until this is over. Say so once, not at every attempt.
                        let text = err.to_string();
                        if claim_error.as_ref() != Some(&text) {
                            tracing::error!(error = %text, "unable to look for the next job; trying again");
                            claim_error = Some(text);
                        }
                        Duration::from_millis(250)
                    }
                };
                tokio::select! {
                    // A finished job frees a slot.
                    Some(_) = tasks.join_next() => {}
                    _ = runner.notify.notified() => {}
                    _ = tokio::time::sleep(idle) => {}
                }
            }
            while tasks.join_next().await.is_some() {}
        })
    }

    /// Up to 5 s, or less when a pause after a failure ends sooner.
    fn idle_wait(&self) -> Duration {
        let poll = Duration::from_secs(5);
        self.waits().next_end().map_or(poll, |left| left.min(poll))
    }

    pub(crate) fn waits(&self) -> std::sync::MutexGuard<'_, NetworkWaits> {
        self.waits.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The provider that a crawl reads from.
    fn crawl_provider(&self, job: &DurableJob) -> Option<ProviderEndpointId> {
        let req: CrawlRequest = serde_json::from_str(&job.payload_json).ok()?;
        let (_, epoch) = req.target().ok()?;
        Some(self.catalog.epoch_provider(epoch).ok()??.0)
    }

    /// Claim the oldest queued job that has a free slot for its kind. Only the
    /// runner loop calls this, one call at a time.
    async fn claim(
        self: &Arc<Self>,
        stopping: &Arc<AtomicBool>,
    ) -> Result<Option<DurableJob>, ContractError> {
        let runner = Arc::clone(self);
        let catalog = Arc::clone(&self.catalog);
        let transition = self.claim_transition.clone();
        let stopping = Arc::clone(stopping);
        if self.held.load(Ordering::Acquire) {
            return Ok(None);
        }
        let providers = self.media_coordinator.pools().len();
        let queue_pools = self.media_coordinator.queue_pools();
        // A transiently failed job is re-queued at once. Without a pause it would
        // be re-claimed immediately. An outage holds only what needs that provider.
        let held = self.held_now();
        let can_download = self.media_coordinator.has_storage_and_pools()
            && !held.downloads
            && queue_pools.iter().any(|pool| !pool.is_unreachable());
        let (mut busy, kinds): (Vec<_>, Vec<_>) =
            self.active().iter().map(|(&id, &k)| (id, k)).unzip();
        tokio::task::spawn_blocking(move || {
            let _guard = blocking::lock(&transition);
            // `hold` takes the same lock after it has said so.
            if stopping.load(Ordering::Acquire) || runner.is_held() {
                return Ok(None);
            }
            let coordinator = Coordinator(&catalog);
            if coordinator.is_paused_all()? {
                return Ok(None);
            }
            let running = |kind| kinds.iter().filter(|&&k| k == kind).count();
            let mut runnable_kinds = Vec::new();
            if running(JobKind::GroupingRefresh) == 0 {
                runnable_kinds.push(JobKind::GroupingRefresh);
            }
            let store = ScheduleStore(&catalog);
            let schedule = store.load()?;
            let quiet = schedule.holds_queue(crate::automation::now());
            busy.extend(held.jobs);
            if !held.providers.is_empty() {
                busy.extend(store.open_scans()?.iter().filter_map(|scan| {
                    let provider = scan.endpoint_id?;
                    held.providers.contains(&provider).then_some(scan.job_id)
                }));
            }
            if !quiet && !coordinator.is_offline()? {
                if providers > 0 && !held.crawls {
                    runnable_kinds.push(JobKind::HeaderCrawl);
                }
                let queue = JobStore(&catalog).queue_settings()?;
                let profile = coordinator.get_profile()?.1;
                let slots = queue.at_once.unwrap_or(profile.max_concurrent_downloads) as usize;
                if can_download
                    && !queue.is_paused(crate::automation::now())
                    && running(JobKind::FileDownload) < slots
                {
                    runnable_kinds.push(JobKind::FileDownload);
                }
            }
            let claimed = JobStore(&catalog).claim_with_crawl_limit(
                &runnable_kinds,
                &busy,
                schedule.groups_at_once,
            )?;
            // Before the lock is free, or `hold` would find nothing to wait for.
            if let Some(job) = &claimed {
                runner.active().insert(job.job_id, job.kind);
            }
            Ok(claimed)
        })
        .await
        .map_err(|err| ContractError::Persistence(format!("claim task: {err}")))?
    }

    async fn run_job(self: Arc<Self>, job: DurableJob) {
        let id = job.job_id;
        let _active = ActiveJob(&self, id);
        let transfer = matches!(job.kind, JobKind::FileDownload | JobKind::FileRetrieve);
        let runner = Arc::clone(&self);
        let is_network_job = job.kind != JobKind::GroupingRefresh;
        let (provider, repair) = (self.crawl_provider(&job), is_repair(&job));
        let task = tokio::spawn(async move { runner.execute(job).await });
        if is_network_job {
            self.watch_pulse(id, provider, repair, task.abort_handle());
        }
        let ended = task.await;
        self.end_pulse(id);
        self.meter().ended(id);
        let result = match ended {
            Ok(result) => result,
            Err(err) => {
                self.cancels().remove(&id);
                if err.is_cancelled() {
                    // It was told to stop before, so its state in the catalog is right.
                    self.notify();
                    return;
                }
                Err(ContractError::Persistence(format!("job task: {err}")))
            }
        };
        let Err(err) = result else { return };
        tracing::error!(job_id = %id, error = %err, "unable to persist job outcome");
        let store = JobStore(&self.catalog);
        let mut pause = Duration::from_millis(500);
        // Until this is written, the job would seem to run, and the daily upkeep waits for it.
        let state = loop {
            match store.fail(id, FailureClass::InternalPersistence, &err.to_string()) {
                Ok(state) => break Some(state),
                Err(fallback) => {
                    tracing::error!(job_id = %id, error = %fallback, "unable to record persistence failure");
                }
            }
            match store.get(id) {
                Ok(job)
                    if job
                        .as_ref()
                        .is_none_or(|job| job.state != JobState::Running) =>
                {
                    break job.map(|job| job.state);
                }
                _ if self.is_closing() || self.is_held() => break None,
                _ => {}
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(Duration::from_secs(30));
        };
        if let Some(state) = state {
            if transfer {
                self.clear_terminal_transfer(state);
            }
            if state != JobState::Running {
                self.waits().forget(id);
            }
            self.events
                .publish("job_updated", json!({"job_id":id, "state":state}));
        }
    }

    async fn execute(&self, job: DurableJob) -> Result<(), ContractError> {
        match job.kind {
            JobKind::GroupingRefresh => self.execute_grouping_refresh(job).await,
            JobKind::FileDownload => {
                // A durable cancellation and the final synchronous publish + completion
                // must be ordered. Release the lock whenever retrieval yields to NNTP.
                // Downloads share it, so they never wait for each other.
                let mut work = std::pin::pin!(self.execute_pool_job(job));
                std::future::poll_fn(|cx| {
                    let _guard = match self.download_transition.try_read() {
                        Err(TryLockError::WouldBlock) => {
                            blocking::waiting(|| self.download_transition.read())
                        }
                        Err(TryLockError::Poisoned(err)) => Err(err),
                        Ok(guard) => Ok(guard),
                    };
                    let _guard = _guard.unwrap_or_else(|e| e.into_inner());
                    work.as_mut().poll(cx)
                })
                .await
            }
            // Crawls publish each batch in its own transaction, and both `complete`
            // and `cancel` check the durable state, so they need no such ordering.
            _ => self.execute_pool_job(job).await,
        }
    }

    async fn execute_file_download(
        &self,
        job: &DurableJob,
        signal: &CancelSignal,
        stopped_at: &mut DownloadProgress,
    ) -> Result<serde_json::Value, ContractError> {
        let req: DownloadRequest = serde_json::from_str(&job.payload_json)
            .map_err(|e| ContractError::InvalidQuery(format!("invalid download payload: {e}")))?;
        let pools = self.media_coordinator.queue_pools();
        let root = self
            .media_coordinator
            .storage_root()
            .filter(|_| !pools.is_empty())
            .ok_or_else(|| ContractError::Persistence("download sources unavailable".into()))?;
        let dest = req.destination(&self.catalog, Some(&root))?;
        ensure_parents(&root, &dest)?;
        if req.repair {
            return self.execute_repair(job.job_id, &req, &dest, signal).await;
        }
        let refs = pools.iter().map(Arc::as_ref).collect::<Vec<_>>();
        let job_id = job.job_id;
        let mut last_emit: Option<Instant> = None;
        let mut latest = DownloadProgress::default();
        let mut lasting = false;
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
                cancel: signal,
                report: &mut |progress| {
                    latest = progress;
                    let ran = self.download_moved(job_id, progress);
                    // It got further than any run that ended with the application itself, so
                    // only ends that follow each other quickly count against the job.
                    if !lasting && ran.is_some_and(|secs| secs > LASTING_RUN_SECS) {
                        lasting = true;
                        if let Err(err) = JobStore(&self.catalog).restart_attempts(job_id) {
                            tracing::warn!(job_id = %job_id, error = %err, "unable to restart the attempts");
                        }
                    }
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
            *stopped_at = latest;
            self.report_download(job_id, latest);
        }
        let outcome = result?;
        Ok(self.finished_download(req.file_id, outcome))
    }

    /// Starts the follow-up work of a download or repair and describes its result.
    fn finished_download(&self, file_id: FileId, outcome: DownloadOutcome) -> serde_json::Value {
        // A file that was there already had its follow-up work when it was downloaded.
        if outcome.op_id.is_some()
            && let Some(state) = self.state.upgrade()
        {
            let (hash, size) = (outcome.blake3_hex.clone(), outcome.byte_size);
            // This future is polled under the download lock, so the disk work runs elsewhere.
            tokio::task::spawn_blocking(move || {
                crate::automation::after_download(&state, file_id, &hash, size);
            });
        }
        json!({
            "file_id": file_id,
            "op_id": outcome.op_id,
            "managed_rel_path": outcome.managed_rel_path,
            "blake3_hex": outcome.blake3_hex,
            "byte_size": outcome.byte_size,
        })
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
            signal,
            &mut |progress| {
                self.beat(job_id, download_mark(progress), true);
                self.meter().moved(job_id, progress);
                if last_emit.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                    last_emit = Some(Instant::now());
                    self.report_download(job_id, progress);
                }
            },
        )
        .await?;
        Ok(self.finished_download(req.file_id, outcome))
    }

    /// Reclaims the staged parts of a download that is not going to continue.
    pub(crate) fn discard_partial(&self, job: &DurableJob) {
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

    /// Returns for how many seconds the download has run, once this run got something new.
    fn download_moved(&self, job_id: JobId, progress: DownloadProgress) -> Option<f64> {
        let ended = progress.parts_done + progress.parts_missing;
        let finishing = progress.parts_total > 0 && ended >= progress.parts_total;
        self.beat(job_id, download_mark(progress), finishing);
        self.meter().moved(job_id, progress)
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

    fn first_pool(&self) -> Result<Arc<Pool>, ContractError> {
        let mut pools = self.media_coordinator.pools().into_iter();
        pools
            .next()
            .ok_or_else(|| ContractError::Persistence("no crawl pools configured".into()))
    }

    fn pool_of(&self, endpoint: ProviderEndpointId) -> Result<Arc<Pool>, ContractError> {
        // Without any provider the job waits, as it does while they are being reloaded.
        self.first_pool()?;
        self.media_coordinator
            .pool_for_endpoint(endpoint)
            .ok_or_else(|| {
                ContractError::InvalidQuery(
                    "the provider of this crawl is switched off; turn it on in Settings, or crawl the group from another provider".into(),
                )
            })
    }

    /// The provider whose article numbers an epoch holds, and the epoch in use there now.
    /// Every provider numbers a newsgroup its own way, so a crawl may not ask any other.
    fn crawl_pool(&self, epoch: EpochId) -> Result<(Arc<Pool>, EpochId), ContractError> {
        let (endpoint, epoch) = self
            .catalog
            .epoch_provider(epoch)?
            .ok_or_else(|| ContractError::InvalidQuery("unknown numbering epoch".into()))?;
        Ok((self.pool_of(endpoint)?, epoch))
    }

    /// Size of the crawl that this job payload would start now.
    pub(crate) async fn estimate_crawl(
        &self,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, ContractError> {
        let mut req: CrawlRequest = serde_json::from_value(payload)
            .map_err(|e| ContractError::InvalidQuery(format!("invalid crawl payload: {e}")))?;
        // A group can be sized before it is followed, when it has no IDs yet.
        // Nothing is on record under these placeholders.
        let unknown = EpochId(i64::MAX);
        let pool = match (req.epoch_id, req.endpoint_id) {
            (None, Some(endpoint)) => self.pool_of(endpoint)?,
            (None, None) => self.first_pool()?,
            (Some(epoch), _) => self.crawl_pool(epoch)?.0,
        };
        if req.epoch_id.is_none() {
            let known = self
                .catalog
                .active_epoch(pool.endpoint_id(), &req.group_name)?;
            req.epoch_id = Some(known.unwrap_or(unknown));
        }
        req.group_id = req.group_id.or(GroupId::new(i64::MAX));
        let (group_id, mut epoch_id) = req.target()?;
        let group_name = req.group_name.clone();
        if epoch_id != unknown {
            epoch_id = self.crawl_pool(epoch_id)?.1;
            epoch_id =
                settle_numbering(&self.catalog, &pool, &group_name, group_id, epoch_id).await?;
        }
        let (options, _) = req.resolve(&self.catalog)?;
        let sizing = estimate_header_crawl(
            &self.catalog,
            &pool,
            &group_name,
            group_id,
            epoch_id,
            options,
            Duration::from_secs(4),
        )
        .await?;
        let estimate = match sizing {
            CrawlSizing::Done(estimate) => estimate,
            CrawlSizing::Searching(progress) => return Ok(json!({"searching": progress})),
        };
        let mut reply = json!(estimate);
        reply["catalog_total_bytes"] = json!(self.catalog.catalog_bytes()?);
        reply["volume_free_bytes"] = json!(self.catalog.volume_free_bytes()?);
        Ok(reply)
    }

    async fn execute_header_crawl(
        &self,
        job_id: JobId,
        job: &DurableJob,
        signal: &CancelSignal,
    ) -> Result<serde_json::Value, ContractError> {
        let req: CrawlRequest = serde_json::from_str(&job.payload_json)
            .map_err(|e| ContractError::InvalidQuery(format!("invalid crawl payload: {e}")))?;
        let (group_id, epoch_id) = req.target()?;
        let (pool, epoch_id) = self.crawl_pool(epoch_id)?;
        let settled = settle_numbering(&self.catalog, &pool, &req.group_name, group_id, epoch_id);
        // A silent provider must not hold up a cancelled job.
        let epoch_id = tokio::select! {
            settled = settled => settled?,
            _ = cancelled(signal) => {
                return Err(ContractError::Persistence("cancelled by user".into()));
            }
        };
        let (profile, limits) = Coordinator(&self.catalog).get_profile()?;
        let (before, recrawl) = (req.outcome, req.recrawl);
        // An attempt plans only what is left, but the job is about all of it.
        let done_before = job.progress_done.max(0);
        let outcome = move |progress: &CrawlProgress| {
            let mut found = before.found;
            found += progress.found;
            CrawlOutcome {
                headers: before.headers + progress.scanned_articles as u64,
                found,
                // Chunks are stored in order, so everything up to here was read.
                next_article: progress
                    .high_water
                    .filter(|_| recrawl)
                    .map(|n| n + 1)
                    .or(before.next_article),
            }
        };
        let (group_name, chunk_size) = (req.group_name.clone(), req.chunk_size);
        let (options, keep_days) = req.resolve(&self.catalog)?;
        // Progress writes wait for the catalog writer, which a crawl keeps busy.
        // Do them off the async runtime and only ever write the latest value.
        let (report, mut latest) = tokio::sync::watch::channel(CrawlProgress::default());
        let (catalog, events) = (self.catalog.clone(), self.events.clone());
        let (finished, mut finish) = tokio::sync::oneshot::channel::<()>();
        let reporter = tokio::spawn(async move {
            let (mut open, mut paced) = (true, true);
            let mut last_written = None;
            let mut restarted = false;
            let mut last_inserted = 0;
            let mut last_catalog_emit = Instant::now();
            while open {
                open = latest.changed().await.is_ok();
                let progress = *latest.borrow_and_update();
                if last_written.replace(progress) == Some(progress) {
                    continue;
                }
                let all = |n| {
                    i64::try_from(n)
                        .unwrap_or(i64::MAX)
                        .saturating_add(done_before)
                };
                let (done, total) = (all(progress.done), all(progress.total));
                let outcome = outcome(&progress);
                let moved = progress.done > 0;
                let restart = moved && !std::mem::replace(&mut restarted, moved);
                let publish = progress.inserted > last_inserted
                    && last_catalog_emit.elapsed() >= Duration::from_secs(5);
                let db = catalog.clone();
                let written = tokio::task::spawn_blocking(move || {
                    let store = JobStore(&db);
                    store.update_progress(job_id, done, Some(total))?;
                    db.record_crawl_outcome(job_id, &outcome)?;
                    if restart {
                        store.restart_attempts(job_id)?;
                    }
                    publish.then(|| db.current_publication_meta()).transpose()
                })
                .await;
                match written {
                    Ok(Ok(meta)) => {
                        if let Some(meta) = meta {
                            events.publish("catalog_updated", json!(meta));
                            last_inserted = progress.inserted;
                            last_catalog_emit = Instant::now();
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(job_id = %job_id, error = %err, "unable to persist crawl progress");
                    }
                    Err(_) => return,
                }
                events.publish(
                    "job_updated",
                    json!({
                        "job_id": job_id,
                        "state": "running",
                        "progress_done": done,
                        "progress_total": total,
                        "outcome": outcome,
                    }),
                );
                // At most one update a second, but never delay the last one.
                if paced {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        _ = &mut finish => paced = false,
                    }
                }
            }
        });
        let summary = run_header_crawl_with_progress(
            &self.catalog,
            &pool,
            &group_name,
            group_id,
            epoch_id,
            chunk_size.map_or(u64::from(limits.batch_size), |n| n as u64),
            Some(signal),
            CrawlOptions {
                max_fetch_workers: Some(limits.max_connections_per_provider as usize),
                // A batch size that the user chose is a limit, not a starting point.
                grow_requests: options.grow_requests && profile != "custom",
                ..options
            },
            |progress| {
                let mark = [
                    progress.done,
                    progress.scanned_articles as u64,
                    progress.total,
                ];
                self.beat(job_id, mark, false);
                report.send_replace(progress);
            },
        )
        .await;
        drop(report);
        drop(finished);
        let _ = reporter.await;
        let summary = summary?;
        if let Some(progress) = summary.read_back {
            ScheduleStore(&self.catalog).record_read_back(GroupReadBack {
                epoch_id,
                progress,
                keep_days,
                updated_utc: crate::automation::now(),
            })?;
            self.events.publish("automation_updated", json!({}));
        }
        let mut meta = json!(self.catalog.current_publication_meta()?);
        if summary.unresolved_stats.total != 0 {
            meta["unresolved_stats"] = json!(summary.unresolved_stats);
        }
        Ok(meta)
    }

    async fn execute_pool_job(&self, job: DurableJob) -> Result<(), ContractError> {
        let id = job.job_id;
        let post = if job.kind == JobKind::FileDownload
            && self.propagation_enabled.load(Ordering::Acquire)
        {
            match serde_json::from_str::<DownloadRequest>(&job.payload_json) {
                Ok(req) => bindiggity_engine::retrieval::post_date_utc(&self.catalog, req.file_id)?,
                Err(_) => None,
            }
        } else {
            None
        };
        if let Some(post) = post
            && self.defer_propagation(id, post, false)?
        {
            return Ok(());
        }
        let flag = Arc::new(CancelSignal::default());
        {
            let mut cancels = self.cancels();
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
        let started = Instant::now();
        let provider = (job.kind == JobKind::HeaderCrawl)
            .then(|| self.crawl_provider(&job))
            .flatten();
        let mut stopped_at = DownloadProgress::default();
        let (event, result) = match job.kind {
            JobKind::FileDownload => (
                "download_completed",
                self.execute_file_download(&job, &flag, &mut stopped_at)
                    .await,
            ),
            JobKind::HeaderCrawl => (
                "catalog_updated",
                self.execute_header_crawl(id, &job, &flag).await,
            ),
            _ => unreachable!("only pool jobs dispatched here"),
        };
        self.cancels().remove(&id);
        // A job that got somewhere begins again with a short pause.
        let moved = self.end_pulse(id);
        let store = JobStore(&self.catalog);
        let mut transient = false;
        match result {
            Ok(payload) => {
                if job.kind == JobKind::HeaderCrawl
                    && let Some(state) = self.state.upgrade()
                {
                    files_changed(&state);
                }
                // Known for sure only now, also for a file that was there already.
                let size = payload["byte_size"].as_i64();
                let completed =
                    !flag.load(Ordering::Acquire) && store.complete_in_full(id, size)?;
                if completed || job.kind == JobKind::HeaderCrawl {
                    self.events.publish(event, payload);
                }
            }
            Err(_) if flag.load(Ordering::Acquire) => {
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
                let class = failure_text::classify(&err);
                if class == FailureClass::SourceAbsent
                    && let Some(post) = post
                    && self.defer_propagation(id, post, true)?
                {
                    return Ok(());
                }
                tracing::warn!(job_id = %id, kind = ?job.kind, class = ?class, error = %failure_text::for_log(&err), "job failed");
                transient = class == FailureClass::TransientRemote
                    || (job.kind == JobKind::FileDownload
                        && class == FailureClass::ResourcePressure
                        && bindiggity_engine::qol::custom_free_space_enabled());
                if transient {
                    // Not the job's fault, and it passes. During an outage the job waits for
                    // the provider. Otherwise only this job may be affected.
                    if !self.was_disrupted(id, provider, started) {
                        self.waits().put_off(id, moved);
                    }
                    store.requeue(id, Some(failure_text::GOES_ON))?;
                }
                let text = match job.kind {
                    JobKind::FileDownload if is_repair(&job) => failure_text::repair(&err),
                    JobKind::FileDownload => failure_text::download(&err, &stopped_at),
                    _ => failure_text::common(&err),
                };
                // A job that waits is not running any more, and stays as it is.
                store.fail(id, class, &text)?;
            }
        }
        self.waits().finished(provider, transient);
        if !transient {
            self.waits().forget(id);
        }
        if let Some(current) = store.get(id)? {
            if matches!(current.kind, JobKind::FileDownload | JobKind::FileRetrieve) {
                self.clear_terminal_transfer(current.state);
            }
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
        // Someone may have taken it back before there was a flag to set.
        let current = JobStore(&self.catalog).get(job.job_id)?;
        if current.is_none_or(|job| job.state != JobState::Running) {
            self.cancels().remove(&job.job_id);
            return Ok(());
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
                    if flag.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    match catalog.refresh_grouping_cancellable(
                        req.content_type,
                        req.block_cap,
                        &flag,
                    ) {
                        Err(_) if flag.load(Ordering::Acquire) => Ok(None),
                        result => result.map(Some),
                    }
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
mod runner_tests {
    #[test]
    fn thread_paths_are_safe_and_bounded() {
        let path = |labels: &[&str], file: &str| {
            super::thread_destination(
                super::FileId(7),
                Some(file),
                &labels.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            path(&["Ann", "Trip", "Set 4"], "a.jpg"),
            "Ann/Trip/Set 4/a.jpg"
        );
        assert_eq!(
            path(&["Trip", "No set", "Unknown", ""], "a.jpg"),
            "Trip/a.jpg"
        );
        assert_eq!(path(&["No set"], "a.jpg"), "a.jpg");
        for name in [
            "CON",
            "PRN.txt",
            "AUX",
            "NUL",
            "COM1",
            "LPT1",
            "a. ",
            "..",
            "../x",
            "a/b\\c",
            "bad\nname",
            ".inflight",
        ] {
            let result = path(&[name], name);
            assert!(
                result.split('/').all(super::valid_filename) && result.split('/').count() <= 2,
                "{result}"
            );
        }
        let long = "😀".repeat(200);
        let result = path(&[long.as_str(); 6], &("a".repeat(255) + ".jpg"));
        assert!(result.encode_utf16().count() <= 210 && result.ends_with(".jpg"));
        assert_eq!(result.split('/').count(), 7);
    }

    use super::*;
    use bindiggity_engine::nntp::{Endpoint, Pool};

    /// Poll until the job reaches `state`; panics after five seconds.
    async fn reaches(db: &SqliteCatalog, id: JobId, state: JobState) {
        for _ in 0..500 {
            if JobStore(db).get(id).unwrap().unwrap().state == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "job {id} is {:?}, expected {state:?}",
            JobStore(db).get(id).unwrap()
        );
    }

    #[test]
    fn crawl_payloads_choose_the_window_and_always_carry_a_size_limit() {
        let options = |fields: serde_json::Value| {
            let mut payload = json!({"group_id": "1", "epoch_id": "1", "group_name": "a.b"});
            payload
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            serde_json::from_value::<CrawlRequest>(payload)
                .unwrap()
                .options()
        };
        let shape = |o: &CrawlOptions| (o.initial_window, o.catch_up, o.max_articles);
        let limit = Some(UNCONFIRMED_CRAWL_LIMIT);

        let plain = options(json!({}));
        assert_eq!(shape(&plain), (Some(50_000), true, None));
        assert_eq!(plain.refuse_above, limit);
        let newest = options(json!({"initial_window": 250_000}));
        assert_eq!(shape(&newest), (Some(250_000), false, None));
        let scan = options(json!({"initial_window": 50_000, "max_articles": 500_000}));
        assert_eq!(shape(&scan), (Some(50_000), true, Some(500_000)));
        let full = options(json!({"backfill": true, "initial_window": 0}));
        assert_eq!(shape(&full), (None, false, None));
        assert_eq!(full.refuse_above, limit);
        let confirmed = options(json!({"backfill": true, "confirmed_headers": 174_200_000_000u64}));
        assert_eq!(confirmed.refuse_above, Some(174_210_000_000));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_run_side_by_side_and_shutdown_requeues_them_promptly() {
        let dir = std::env::temp_dir().join(format!("bd-runner-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(SqliteCatalog::open(&dir).unwrap());
        // A provider that accepts connections and never answers.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let provider = tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((tcp, _)) = listener.accept().await {
                open.push(tcp);
            }
        });
        let media = MediaCoordinator::new(db.clone(), 1024, 1024);
        let pool = Pool::new(
            Endpoint {
                id: bindiggity_contracts::ProviderEndpointId(1),
                host: "127.0.0.1".into(),
                port,
                server_name: "localhost".into(),
                credentials: None,
                compress: false,
                roots: rustls::RootCertStore::empty(),
            },
            std::num::NonZeroUsize::new(4).unwrap(),
        )
        .unwrap();
        media.replace_pools(vec![Arc::new(pool)]);
        let store = JobStore(&db);
        let crawls: Vec<JobId> = (1..=3)
            .map(|n| {
                let name = format!("alt.binaries.test{n}");
                let (_, group, epoch) = db
                    .ensure_provider_group_epoch("primary", "news.example", 563, &name)
                    .unwrap();
                let payload = json!({"group_id": group, "epoch_id": epoch, "group_name": name});
                store
                    .enqueue(JobKind::HeaderCrawl, &payload.to_string(), None, 3)
                    .unwrap()
            })
            .collect();
        let grouping = store
            .enqueue(JobKind::GroupingRefresh, "", None, 3)
            .unwrap();

        let settings = ScheduleStore(&db);
        let mut schedule = settings.load().unwrap();
        schedule.groups_at_once = 2;
        settings.save(&schedule).unwrap();

        let runner = JobRunner::new(db.clone(), EventBus::new(64), media);
        let stopping = Arc::new(AtomicBool::new(false));
        let handle = runner.spawn_until(stopping.clone());

        // Two stalled crawls neither block grouping nor let a third one start.
        reaches(&db, crawls[0], JobState::Running).await;
        reaches(&db, crawls[1], JobState::Running).await;
        reaches(&db, grouping, JobState::Succeeded).await;
        reaches(&db, crawls[2], JobState::Queued).await;

        // Cancelling one frees its slot at once, also while other work keeps downloads waiting.
        let long_step = runner.download_transition.read().unwrap();
        let (cancelling, id) = (runner.clone(), crawls[0]);
        let (done, is_done) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(cancelling.cancel_job(id)));
        let cancelled = is_done.recv_timeout(Duration::from_secs(5));
        drop(long_step);
        assert!(cancelled.expect("waits for nothing").unwrap());
        reaches(&db, crawls[2], JobState::Running).await;

        stopping.store(true, Ordering::Release);
        runner.requeue_for_shutdown().unwrap();
        runner.notify();
        tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("runner stops while the provider is silent")
            .unwrap();
        let states: Vec<_> = crawls
            .iter()
            .map(|&id| store.get(id).unwrap().unwrap().state)
            .collect();
        assert_eq!(
            states,
            [JobState::Cancelled, JobState::Queued, JobState::Queued]
        );
        provider.abort();
        drop((runner, db));
        let _ = std::fs::remove_dir_all(dir);
    }
}
