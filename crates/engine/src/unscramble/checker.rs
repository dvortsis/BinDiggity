//! Looks into files to find out what they are, without getting in the way of anything else.
//!
//! One file costs one article at most, and nothing for a file that is saved already. In the
//! background this waits for whatever a person asked for: it holds during downloads, takes a
//! connection during a crawl only if several are free, and ends for the day at the daily limit.

use super::contents::{Contents, read_start};
use crate::catalog::{
    Candidate, Checked, ContentChanges, DayCounts, Find, Outcome, Search, SqliteCatalog, Stage,
    StageCounts,
};
use crate::jobs::coordinator::Coordinator;
use crate::jobs::schedule::{HoldReason, ScheduleStore};
use crate::media::{MediaCoordinator, local_files};
use crate::nntp::Pool;
use crate::policies::PolicyEngine;
use crate::retrieval::{FileStart, fetch_file_start};
use crate::storage::lifecycle::disk_is_low;
use bindiggity_contracts::{ContractError, FailureClass, FileId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::task::JoinSet;

pub(crate) const SETTINGS_KEY: &str = "content_checks";

/// Read from a saved file. An NZB is seldom larger, and nothing else needs its end.
const LOCAL_START: u64 = 8 * 1024 * 1024;
/// Files whose results are stored together.
const BATCH: usize = 24;
const BATCH_TIME: Duration = Duration::from_secs(5);
/// The search for files worth a look goes on for this long between two batches.
const SEARCH_TIME: Duration = Duration::from_millis(500);
/// At the same time while nothing else goes on, and for files that the user chose.
const LANES: usize = 3;
const CHOSEN_LANES: usize = 4;
/// Beside a crawl, this many connections stay free for what a person opens next.
const KEPT_FREE: usize = 2;
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
/// So often work under way looks whether it is stopped.
const STOP_CHECK: Duration = Duration::from_millis(250);
const RECHECK: Duration = Duration::from_secs(2);
const ERROR_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_ERROR_COOLDOWN: Duration = Duration::from_secs(30 * 60);
const RECENT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSettings {
    /// What the background may fetch in a day. `None` for no limit.
    pub daily_bytes: Option<u64>,
    /// Also the many larger files that nothing is known about, after all others.
    pub thorough: bool,
}

impl Default for CheckSettings {
    fn default() -> Self {
        Self {
            daily_bytes: Some(5_000_000_000),
            thorough: false,
        }
    }
}

/// Why nothing is fetched at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckHold {
    SwitchedOff,
    Paused,
    QuietHours,
    Offline,
    NoProvider,
    ProviderErrors,
    Downloads,
    Crawl,
    RequestedWork,
    DailyLimit,
    LowDisk,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckStatus {
    pub enabled: bool,
    pub settings: CheckSettings,
    pub hold: Option<CheckHold>,
    /// Files are looked into right now.
    pub working: bool,
    pub search: Search,
    pub stages: BTreeMap<String, StageCounts>,
    /// What is left within the settings.
    pub waiting: u64,
    pub waiting_bytes: u64,
    pub today: DayCounts,
    pub total: DayCounts,
    pub recent: Vec<Find>,
}

/// What a look into files that the user chose has brought.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CheckSummary {
    pub checked: usize,
    pub nzb: usize,
    pub archives: usize,
    pub named: usize,
    /// Recognised by their headers. A matching PAR2 name can also establish their type.
    pub photos: usize,
    pub videos: usize,
    /// Pieces of a larger upload, which only its NZB can put together.
    pub pieces: usize,
    pub unknown: usize,
    pub missing: usize,
    pub unreadable: usize,
    pub blocked: usize,
    pub kept: usize,
    /// The provider could not be asked, so another try may help.
    pub failed: usize,
}

impl CheckSummary {
    fn count(&mut self, outcome: &Outcome) {
        use super::contents::Format::*;
        self.checked += 1;
        match outcome {
            Outcome::Read { contents, .. } => match contents.format {
                Photo => self.photos += 1,
                Video => self.videos += 1,
                Piece => self.pieces += 1,
                Other => self.unknown += 1,
                _ => {}
            },
            Outcome::Missing => self.missing += 1,
            Outcome::Unreadable => self.unreadable += 1,
            Outcome::Blocked => self.blocked += 1,
        }
    }

    fn add(&mut self, changes: &ContentChanges) {
        self.nzb += changes.nzb;
        self.archives += changes.archives;
        self.named += changes.named;
        self.kept += changes.kept;
    }
}

#[derive(Default)]
struct State {
    hold: Option<CheckHold>,
    failures: u32,
    cooldown: Option<Instant>,
}

pub struct ContentChecker {
    catalog: Arc<SqliteCatalog>,
    media: Arc<MediaCoordinator>,
    state: Mutex<State>,
    /// Connections that this uses.
    active: AtomicUsize,
    working: AtomicBool,
    wake: Notify,
}

struct Active<'a>(&'a AtomicUsize);

impl<'a> Active<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The date where the user is, as one number.
fn today() -> i64 {
    let date = jiff::Zoned::now().date();
    i64::from(date.year()) * 10_000 + i64::from(date.month()) * 100 + i64::from(date.day())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ContractError> + Send + 'static,
) -> Result<T, ContractError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| ContractError::Persistence(err.to_string()))?
}

/// One file that was looked into. `None` for the outcome if nobody could be asked.
type Look = (Candidate, Option<Outcome>, u64);

fn outcome_of(start: Result<FileStart, FailureClass>) -> (Option<Outcome>, u64) {
    match start {
        Ok(start) => {
            let contents = if start.offset == 0 {
                read_start(&start.data, start.file_bytes)
            } else {
                Contents::piece()
            };
            let outcome = Outcome::Read {
                contents: Box::new(contents),
                in_post: start.name.filter(|_| start.offset == 0),
            };
            (Some(outcome), start.wire_bytes)
        }
        Err(FailureClass::SourceAbsent) => (Some(Outcome::Missing), 0),
        Err(FailureClass::IntegrityOrSecurity) => (Some(Outcome::Unreadable), 0),
        Err(_) => (None, 0),
    }
}

impl ContentChecker {
    pub fn new(catalog: Arc<SqliteCatalog>, media: Arc<MediaCoordinator>) -> Self {
        Self {
            catalog,
            media,
            state: Mutex::default(),
            active: AtomicUsize::new(0),
            working: AtomicBool::new(false),
            wake: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn settings(&self) -> Result<CheckSettings, ContractError> {
        let read = |db: &rusqlite::Connection| crate::settings::read(db, SETTINGS_KEY);
        Ok(self.catalog.with_reader(read)?.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &CheckSettings) -> Result<(), ContractError> {
        let json = serde_json::to_string(settings)
            .map_err(|err| ContractError::Persistence(err.to_string()))?;
        crate::settings::write(&self.catalog.lock()?.conn, SETTINGS_KEY, &json)?;
        self.wake();
        Ok(())
    }

    /// Something changed that it may have waited for.
    pub fn wake(&self) {
        self.state().cooldown = None;
        self.wake.notify_waiters();
    }

    fn is_enabled(&self) -> Result<bool, ContractError> {
        let switches = Coordinator(&self.catalog);
        Ok(switches.is_switch_enabled("optional_automation")?
            && switches.is_switch_enabled("auto_identify")?)
    }

    pub fn status(&self) -> Result<CheckStatus, ContractError> {
        let settings = self.settings()?;
        let enabled = self.is_enabled()?;
        let stages = self.catalog.content_stages()?;
        let wanted = (stages.iter()).filter(|(stage, _)| wants(&settings, *stage));
        let (waiting, waiting_bytes) = wanted.fold((0, 0), |(files, bytes), (_, counts)| {
            (files + counts.waiting, bytes + counts.waiting_bytes)
        });
        let name = |stage: Stage| {
            serde_json::to_value(stage)
                .ok()
                .and_then(|name| name.as_str().map(str::to_owned))
                .unwrap_or_default()
        };
        Ok(CheckStatus {
            enabled,
            settings,
            hold: if enabled {
                self.state().hold
            } else {
                Some(CheckHold::SwitchedOff)
            },
            working: self.working.load(Ordering::Acquire),
            search: self.catalog.content_search()?,
            stages: stages
                .into_iter()
                .map(|(s, counts)| (name(s), counts))
                .collect(),
            waiting,
            waiting_bytes,
            today: self.catalog.content_day(today())?,
            total: self.catalog.content_total()?,
            recent: self.catalog.recent_content_finds(RECENT)?,
        })
    }

    /// What stops all of it, also what needs no provider.
    fn full_hold(&self) -> Result<Option<CheckHold>, ContractError> {
        if !self.is_enabled()? {
            return Ok(Some(CheckHold::SwitchedOff));
        }
        if self.catalog.is_compacting() || Coordinator(&self.catalog).is_paused_all()? {
            return Ok(Some(CheckHold::Paused));
        }
        Ok(
            match ScheduleStore(&self.catalog)
                .load()?
                .optional_hold(jiff::Timestamp::now().as_second())
            {
                Some(HoldReason::QuietHours) => Some(CheckHold::QuietHours),
                Some(_) => Some(CheckHold::Paused),
                None => None,
            },
        )
    }

    /// How many articles may be fetched at the same time, or why none may be.
    fn lanes(&self, settings: &CheckSettings) -> Result<Result<usize, CheckHold>, ContractError> {
        let cooling = |state: &State| state.cooldown.is_some_and(|until| Instant::now() < until);
        if cooling(&self.state()) {
            return Ok(Err(CheckHold::ProviderErrors));
        }
        if Coordinator(&self.catalog).is_offline()? {
            return Ok(Err(CheckHold::Offline));
        }
        let pools = self.media.background_pools();
        if pools.is_empty() {
            return Ok(Err(CheckHold::NoProvider));
        }
        if pools.iter().all(|pool| pool.is_unreachable()) {
            return Ok(Err(CheckHold::ProviderErrors));
        }
        if let Some(limit) = settings.daily_bytes
            && self.catalog.content_day(today())?.bytes >= limit
        {
            return Ok(Err(CheckHold::DailyLimit));
        }
        if self
            .media
            .storage_root()
            .is_some_and(|root| disk_is_low(root.path()))
        {
            return Ok(Err(CheckHold::LowDisk));
        }
        let (crawls, downloads) = self.catalog.running_transfers()?;
        if downloads {
            return Ok(Err(CheckHold::Downloads));
        }
        Ok(match self.free_lanes(&pools, crawls) {
            0 if crawls => Err(CheckHold::Crawl),
            0 => Err(CheckHold::RequestedWork),
            lanes => Ok(lanes),
        })
    }

    /// Looks only at what is in memory, so it can be asked before every article.
    fn free_lanes(&self, pools: &[Arc<Pool>], crawls: bool) -> usize {
        if self.media.foreground_active() > 0 {
            return 0;
        }
        // The first one is asked first, and the others only for what it lacks.
        let Some(pool) = pools.iter().find(|pool| !pool.is_unreachable()) else {
            return 0;
        };
        let load = pool.load();
        if load.waiting > 0 {
            return 0;
        }
        let own = self.active.load(Ordering::Acquire);
        let others = load.active.saturating_sub(own);
        if crawls {
            return usize::from(load.hard_cap >= others + 1 + KEPT_FREE);
        }
        // An account with one or two connections has none to keep.
        (load.hard_cap.saturating_sub(others))
            .saturating_sub(KEPT_FREE.min(load.hard_cap.saturating_sub(1)))
            .min(LANES)
    }

    /// Reads a saved copy of the file, if there is one.
    async fn look_at_copy(&self, file: FileId) -> Result<Option<Outcome>, ContractError> {
        let Some(root) = self.media.storage_root() else {
            return Ok(None);
        };
        let catalog = self.catalog.clone();
        blocking(move || {
            for (copy, row) in local_files(&catalog, &root, file)? {
                let mut start = Vec::new();
                if copy.take(LOCAL_START).read_to_end(&mut start).is_ok() {
                    return Ok(Some(Outcome::Read {
                        contents: Box::new(read_start(&start, row.byte_size)),
                        in_post: None,
                    }));
                }
            }
            Ok(None)
        })
        .await
    }

    async fn look_into(&self, candidate: Candidate, pools: &[Pool]) -> Result<Look, ContractError> {
        let file = candidate.file;
        if !PolicyEngine(&self.catalog)
            .evaluate_file_permissions(file)?
            .retrievable
        {
            return Ok((candidate, Some(Outcome::Blocked), 0));
        }
        if let Some(outcome) = self.look_at_copy(file).await? {
            return Ok((candidate, Some(outcome), 0));
        }
        let Some(id) = candidate.message_id.clone() else {
            return Ok((candidate, Some(Outcome::Missing), 0));
        };
        if pools.is_empty() {
            // The copy that it waited for is gone.
            let outcome = (candidate.stage == Some(Stage::Saved)).then_some(Outcome::Missing);
            return Ok((candidate, outcome, 0));
        }
        let _active = Active::new(&self.active);
        let mut routed;
        let fetch_pools =
            if pools.len() > 1 && pools.iter().any(|p| p.max_retention_days().is_some()) {
                routed = pools.to_vec();
                crate::nntp::filter_post_age(
                    &mut routed,
                    candidate.post_date_utc,
                    jiff::Timestamp::now().as_second(),
                );
                &routed[..]
            } else {
                pools
            };
        let fetched = tokio::time::timeout(FETCH_TIMEOUT, fetch_file_start(fetch_pools, &id)).await;
        let (outcome, bytes) = outcome_of(fetched.unwrap_or(Err(FailureClass::TransientRemote)));
        Ok((candidate, outcome, bytes))
    }

    /// Looks into files until all are done or `go_on` says no to one more beside those that are
    /// under way. What is under way when it is `stopped` is given up.
    async fn look_into_all(
        self: &Arc<Self>,
        candidates: Vec<Candidate>,
        pools: &[Pool],
        go_on: impl Fn(usize) -> bool,
        stopped: impl Fn() -> bool,
    ) -> Result<Vec<Look>, ContractError> {
        let mut waiting = candidates.into_iter();
        let mut looks = Vec::new();
        let mut running = JoinSet::new();
        loop {
            while go_on(running.len())
                && let Some(candidate) = waiting.next()
            {
                let (own, pools) = (self.clone(), pools.to_vec());
                running.spawn(async move { own.look_into(candidate, &pools).await });
            }
            let next = tokio::time::timeout(STOP_CHECK, running.join_next()).await;
            if stopped() {
                running.abort_all();
            }
            match next {
                // Still under way.
                Err(_) => {}
                Ok(None) => return Ok(looks),
                Ok(Some(Err(err))) if err.is_cancelled() => {}
                Ok(Some(look)) => {
                    let look = look.map_err(|err| ContractError::Persistence(err.to_string()))?;
                    looks.push(look?);
                }
            }
        }
    }

    async fn record(&self, looks: Vec<Look>) -> Result<ContentChanges, ContractError> {
        let bytes = looks.iter().map(|(_, _, bytes)| bytes).sum();
        let checks: Vec<Checked> = looks
            .into_iter()
            .filter_map(|(candidate, outcome, _)| {
                let file = candidate.file;
                outcome.map(|outcome| Checked { file, outcome })
            })
            .collect();
        if checks.is_empty() {
            return Ok(ContentChanges::default());
        }
        let catalog = self.catalog.clone();
        blocking(move || catalog.record_content_checks(&checks, today(), bytes)).await
    }

    /// The other files of a post get their names too.
    async fn name_the_others(
        &self,
        stopped: impl Fn() -> bool,
    ) -> Result<ContentChanges, ContractError> {
        let mut all = ContentChanges::default();
        while !stopped() {
            let catalog = self.catalog.clone();
            let began = Instant::now();
            let Some(step) = blocking(move || catalog.content_titles_step(today())).await? else {
                break;
            };
            all.changed += step.changed;
            all.named += step.named;
            // Crawls and downloads get at least as much time to write as this takes.
            tokio::time::sleep(began.elapsed()).await;
        }
        Ok(all)
    }

    /// Looks into files that the user chose, now. The daily limit is not for these, but what
    /// they need counts towards it.
    pub async fn check_files(
        self: &Arc<Self>,
        files: &[FileId],
        stopped: impl Fn() -> bool,
        report: impl Fn(&CheckSummary),
    ) -> Result<(CheckSummary, ContentChanges), ContractError> {
        let mut summary = CheckSummary::default();
        let mut all = ContentChanges::default();
        let offline = Coordinator(&self.catalog).is_offline()?;
        for part in files.chunks(BATCH) {
            if stopped() {
                break;
            }
            let (catalog, part) = (self.catalog.clone(), part.to_vec());
            let candidates = blocking(move || catalog.content_candidates(&part)).await?;
            let pools: Vec<Pool> = if offline {
                Vec::new()
            } else {
                let pools = self.media.queue_pools();
                pools.iter().map(|pool| pool.for_viewer()).collect()
            };
            let go_on = |running| running < CHOSEN_LANES && !stopped();
            let looks = self
                .look_into_all(candidates, &pools, go_on, &stopped)
                .await?;
            for (_, outcome, _) in &looks {
                match outcome {
                    Some(outcome) => summary.count(outcome),
                    None => {
                        summary.checked += 1;
                        summary.failed += 1;
                    }
                }
            }
            let changes = self.record(looks).await?;
            summary.add(&changes);
            all.changed += changes.changed;
            report(&summary);
        }
        // Once the title of a post is known, a stop would leave it half named.
        let others = self.name_the_others(|| false).await?;
        summary.named += others.named;
        all.changed += others.changed;
        Ok((summary, all))
    }

    /// One round of the background work. Says how long to wait for the next one.
    async fn round(
        self: &Arc<Self>,
        stopping: &AtomicBool,
        changed: &(impl Fn(&ContentChanges) + Sync),
    ) -> Result<Duration, ContractError> {
        if let Some(hold) = self.full_hold()? {
            self.state().hold = Some(hold);
            return Ok(RECHECK);
        }
        let stopped = || stopping.load(Ordering::Acquire);
        let crawls = self.catalog.running_transfers()?.0;
        let began = Instant::now();
        let catalog = self.catalog.clone();
        let search = blocking(move || {
            loop {
                let search = catalog.content_search_step(crawls)?;
                if search.finished || began.elapsed() > SEARCH_TIME {
                    return Ok(search);
                }
            }
        })
        .await?;
        let search_time = began.elapsed();
        // Left over from before a restart, or later volumes of a post that is known.
        let named = self.name_the_others(stopped).await?;
        if named.changed > 0 {
            changed(&named);
        }
        let settings = self.settings()?;
        let lanes = self.lanes(&settings)?;
        self.state().hold = lanes.err();
        let stages: Vec<Stage> = Stage::ALL
            .into_iter()
            .filter(|&stage| stage == Stage::Saved || lanes.is_ok() && wants(&settings, stage))
            .collect();
        let catalog = self.catalog.clone();
        let candidates = blocking(move || catalog.next_content_checks(&stages, BATCH, &[])).await?;
        if candidates.is_empty() {
            return Ok(if search.finished {
                RECHECK
            } else {
                search_time.max(Duration::from_millis(20))
            });
        }
        let pools = match lanes {
            Ok(_) => self.media.background_pools(),
            Err(_) => Vec::new(),
        };
        let own_pools: Vec<Pool> = pools.iter().map(|pool| pool.for_viewer()).collect();
        let began = Instant::now();
        let go_on = |running: usize| {
            let lanes = match pools.is_empty() {
                true => 1,
                false => self.free_lanes(&pools, crawls),
            };
            !stopped() && began.elapsed() < BATCH_TIME && running < lanes
        };
        self.working.store(true, Ordering::Release);
        let looks = self
            .look_into_all(candidates, &own_pools, go_on, stopped)
            .await;
        self.working.store(false, Ordering::Release);
        let looks = looks?;
        let failed = looks
            .iter()
            .filter(|(_, outcome, _)| outcome.is_none())
            .count();
        let waited_for = looks.is_empty();
        let all_failed = failed > 0 && failed == looks.len();
        {
            let mut state = self.state();
            if all_failed {
                let wait = ERROR_COOLDOWN
                    .saturating_mul(1 << state.failures.min(6))
                    .min(MAX_ERROR_COOLDOWN);
                state.failures += 1;
                state.cooldown = Some(Instant::now() + wait);
                state.hold = Some(CheckHold::ProviderErrors);
            } else if !waited_for {
                state.failures = 0;
            }
        }
        let changes = self.record(looks).await?;
        if changes.changed > 0 {
            changed(&changes);
        }
        Ok(if waited_for || all_failed {
            RECHECK
        } else {
            Duration::ZERO
        })
    }

    /// Runs until `stopping` is set. Start it once. `changed` hears of files with a new type or
    /// name.
    pub async fn run(
        self: Arc<Self>,
        stopping: &AtomicBool,
        changed: impl Fn(&ContentChanges) + Sync,
    ) {
        while !stopping.load(Ordering::Acquire) {
            let woken = self.wake.notified();
            let wait = match self.round(stopping, &changed).await {
                Ok(wait) => wait,
                Err(err) => {
                    tracing::warn!(error = %err, "unable to look into unidentified files");
                    ERROR_COOLDOWN
                }
            };
            // A stop is not kept waiting for long.
            let until = Instant::now() + wait;
            tokio::pin!(woken);
            while Instant::now() < until && !stopping.load(Ordering::Acquire) {
                let rest = until.saturating_duration_since(Instant::now());
                let pause = rest.min(Duration::from_millis(250));
                if tokio::time::timeout(pause, &mut woken).await.is_ok() {
                    break;
                }
            }
        }
    }
}

fn wants(settings: &CheckSettings, stage: Stage) -> bool {
    stage != Stage::Large || settings.thorough
}

#[cfg(test)]
#[path = "checker_tests.rs"]
mod tests;
