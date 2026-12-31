//! Whole-population results (counts, facets, branch lists) for browse pages.
//!
//! Their cost grows with the newsgroup, so they never hold up a page. Each one
//! runs once on its own thread and connection. A caller waits for a short time
//! and then continues without it, while the work goes on and fills the cache
//! for the next request.
//!
//! For a large newsgroup that takes minutes during a crawl, and the caller asks again and
//! again meanwhile. So work goes on as long as someone keeps asking for it, and what is
//! on screen goes before what stands beside it (see [`Rank`]).
//!
//! A list that a request describes with a [`Listing`] is a job of the user. It goes on when
//! nobody asks for it, large ones run one after the other, and the user decides about their
//! order (see [`super::list_jobs`]).
use super::{
    asker::{self, Asker},
    containment::{CatalogRuntimeConfig, open_contained_read_connection},
    list_jobs::{Job, JobState, KEPT, ListJob, Listing, Progress, Switch, WORTH_SHOWING},
    repository::{persistence, publication},
};
use bindiggity_contracts::{ContractError, QueryPublicationMeta};
use rusqlite::Connection;
use std::{
    any::Any,
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

type Value = Arc<dyn Any + Send + Sync>;
pub(super) type Key = [u8; 32];

const MAX_RUNNING: usize = 2;
/// One place more, so that the job which has its turn never waits for the numbers on its page.
const MAX_WITH_JOB: usize = MAX_RUNNING + 1;
/// And another one, so that a small list never waits for large ones.
pub(super) const MAX_WITH_SMALL: usize = MAX_WITH_JOB + 1;
/// Whoever wants a result that takes long asks for it again within this time.
const ASKS_AGAIN: Duration = Duration::from_secs(8);
/// A page that is read again drops its request just before it makes the same one. Work that
/// everyone left goes on for this long, so that it need not begin again from the start.
const LEFT_BEHIND: Duration = Duration::from_millis(500);
/// A paused job keeps its connection and what it has read. The log of the catalog grows as
/// long as it does, so after this it gives them up and later begins again.
const PAUSED_AT_MOST: Duration = Duration::from_secs(300);
/// What more than this many paused jobs have read would take too much memory.
const MOST_PAUSED: usize = 2;
/// Above this limit the oldest unpinned waiting job is given up.
const MOST_JOBS: usize = 30;
const MAX_ENTRIES: usize = 64;
/// A list of every file of a large newsgroup takes tens of megabytes. The least
/// recently used results go first, but the newest always stays.
const MAX_BYTES: usize = 256 << 20;
/// Results cheaper than this are recomputed instead of being served stale.
const CHEAP: Duration = Duration::from_millis(100);
const MIN_REFRESH: Duration = Duration::from_secs(2);
pub(super) const CANCEL_CHECK_OPS: i32 = 10_000;

/// About how much memory a result takes while it is cached.
pub(super) trait Held {
    fn held_bytes(&self) -> usize;
}

impl Held for Vec<i64> {
    fn held_bytes(&self) -> usize {
        self.capacity() * size_of::<i64>()
    }
}

struct Entry {
    bytes: usize,
    value: Value,
    meta: QueryPublicationMeta,
    cost: Duration,
    /// When it was asked for, by the clock of the state.
    started: u64,
    finished: Instant,
    used: u64,
    /// Has to be made anew, although the catalog is the same.
    expired: bool,
}

/// What a result is for. It decides which work begins first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// The list that the user looks at, when it has so few files that it is ready at once.
    Small,
    /// The list that the user looks at.
    List,
    /// Numbers that stand beside a list.
    Beside,
    /// Additions to a list that is already shown. What was found is kept when it is stopped.
    Extra,
}

enum Failed {
    StaleRevision,
    Message(String),
}

/// Signals shared by a job and the callers waiting for this particular run.
#[derive(Default)]
struct RunControl {
    // A retry with the same key must not erase a failure before all waiters wake.
    failure: OnceLock<Failed>,
    now: AtomicBool,
    /// When everyone who waited had left, in milliseconds since `CLOCK`, or 0.
    left: AtomicU64,
    /// Let another job go first.
    pause: AtomicBool,
    /// Give up the connection, and begin again when there is a place.
    again: AtomicBool,
}

static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

fn millis() -> u64 {
    CLOCK.elapsed().as_millis() as u64 + 1
}

impl RunControl {
    fn stop(&self) {
        self.now.store(true, Ordering::Relaxed);
    }

    fn leave(&self) {
        self.left.store(millis(), Ordering::Relaxed);
    }

    fn come_back(&self) {
        self.left.store(0, Ordering::Relaxed);
    }

    /// The present attempt has to end.
    fn is_set(&self) -> bool {
        self.again.load(Ordering::Relaxed) || self.is_final()
    }

    fn is_final(&self) -> bool {
        let left = self.left.load(Ordering::Relaxed);
        self.now.load(Ordering::Relaxed)
            || (left != 0 && millis() > left + LEFT_BEHIND.as_millis() as u64)
    }
}

struct Running {
    cancel: Arc<RunControl>,
    waiters: usize,
    started: u64,
    rank: Rank,
    /// When someone last asked for it.
    asked: Instant,
    /// Holds a connection.
    connected: bool,
    /// Has a place to work. A paused job has a connection, but no place.
    placed: bool,
    job: Option<u64>,
    progress: Arc<Progress>,
}

impl Running {
    /// Whether it is one of the jobs, which run one after the other.
    fn queues(&self) -> bool {
        self.job.is_some()
    }
}

struct State {
    entries: HashMap<Key, Entry>,
    running: HashMap<Key, Running>,
    clock: u64,
    /// When the user last changed a set.
    edited: u64,
    /// Jobs that hold a connection.
    connected: usize,
    /// No job may open a connection, because the catalog file is being replaced.
    closed: bool,
    /// First looks at lists that are still being made, the latest one last.
    looks: Vec<(Key, Value)>,
    /// The jobs that have not ended, in the order in which they run.
    jobs: Vec<Job>,
    /// The latest one first.
    ended: Vec<Job>,
    scans: HashMap<u64, Vec<Arc<Asker>>>,
    suppressed_cancelled: HashMap<String, Instant>,
    immediate_clear: Option<bool>,
    last_job: u64,
    switch: Switch,
    /// Jobs that end sooner are not listed.
    listed_after: Duration,
    #[cfg(test)]
    runs: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            running: HashMap::new(),
            clock: 0,
            edited: 0,
            connected: 0,
            closed: false,
            looks: Vec::new(),
            jobs: Vec::new(),
            ended: Vec::new(),
            scans: HashMap::new(),
            suppressed_cancelled: HashMap::new(),
            immediate_clear: None,
            last_job: 0,
            switch: Switch::default(),
            listed_after: WORTH_SHOWING,
            #[cfg(test)]
            runs: 0,
        }
    }
}

impl State {
    /// Whether the job may open a connection now. One that may not can have others make way.
    fn may_begin(&self, key: &Key) -> bool {
        let Some(mine) = self.running.get(key) else {
            return true; // It was cancelled.
        };
        let others = || self.running.iter().filter(|(k, _)| *k != key);
        let (mut all, mut beside) = (0, None);
        let (mut ordinary_job_runs, mut small_job_runs) = (false, false);
        for (_, other) in others().filter(|(_, r)| r.placed) {
            all += 1;
            ordinary_job_runs |= other.queues() && other.rank > Rank::Small;
            small_job_runs |= other.queues() && other.rank == Rank::Small;
            if other.rank > Rank::List {
                beside = Some(other);
            }
        }
        if mine.queues() && mine.rank > Rank::Small && ordinary_job_runs {
            return false;
        }
        // Reading for a list and for the numbers beside it at once is enough for a slow drive.
        let blocked = mine.rank > Rank::List && beside.is_some();
        let most = match mine.rank {
            Rank::Small => MAX_WITH_SMALL,
            // One pinned small job can use the supplemental slot even if it started first.
            _ if mine.queues() && small_job_runs => MAX_WITH_SMALL,
            _ if mine.queues() => MAX_WITH_JOB,
            _ => MAX_RUNNING,
        };
        if all >= most || blocked {
            if let Some(job) = beside.filter(|job| job.rank == Rank::Extra && mine.rank < job.rank)
            {
                job.cancel.stop();
            } else if all >= most {
                // The user has moved on from the oldest one that nobody asks for any more.
                let left = others()
                    .filter(|(_, r)| r.placed && r.waiters == 0 && r.job.is_none())
                    .filter(|(_, r)| r.asked.elapsed() > ASKS_AGAIN)
                    .min_by_key(|(_, r)| r.started);
                if let Some((_, job)) = left {
                    job.cancel.stop();
                }
            }
            return false;
        }
        !others().any(|(_, r)| {
            !r.placed
                && !(r.queues() && r.rank > Rank::Small && ordinary_job_runs)
                && match (r.queues(), mine.queues()) {
                    (true, true) => self.turn(r) < self.turn(mine),
                    (false, true) => false,
                    _ => (r.rank, r.started) < (mine.rank, mine.started),
                }
        })
    }

    /// The place of a job in the order of the jobs.
    fn turn(&self, running: &Running) -> Option<usize> {
        self.jobs.iter().position(|job| Some(job.id) == running.job)
    }

    fn job(&mut self, id: Option<u64>) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| Some(job.id) == id)
    }

    /// Notes that the work with this key has a place, or has lost it.
    fn place(&mut self, key: &Key, placed: bool, job_is: JobState) {
        let Some(running) = self.running.get_mut(key) else {
            return;
        };
        running.placed = placed;
        if placed {
            running.cancel.pause.store(false, Ordering::Relaxed);
        }
        let id = running.job;
        if let Some(job) = self.job(id) {
            job.become_state(job_is);
        }
    }

    /// Makes the work with this key a job of the user. Returns its number.
    fn add_job(&mut self, key: Key, listing: Listing) -> Option<u64> {
        // A page can be reading while a summary of the same list starts.
        if let Some(job) = self.jobs.iter_mut().find(|job| {
            job.listing.identity == listing.identity
                && self.scans.contains_key(&job.id)
                && job.key == key
        }) {
            let running = self.running.get_mut(&key)?;
            running.job = Some(job.id);
            running.progress = job.progress.clone();
            return Some(job.id);
        }
        let running = self.running.get_mut(&key)?;
        self.last_job += 1;
        let id = self.last_job;
        running.job = Some(id);
        let (placed, progress) = (running.placed, running.progress.clone());
        // The same list from before the rules changed, for example, is of no use any more.
        let same = |job: &Job| job.listing.identity == listing.identity;
        let outdated: Vec<u64> = (self.jobs.iter().filter(|job| same(job)))
            .map(|job| job.id)
            .collect();
        self.ended.retain(|job| !same(job));
        for old in outdated {
            self.end_job(old, None);
        }
        let mut job = Job::new(id, key, listing, progress);
        if placed {
            job.become_state(JobState::Running);
        }
        self.jobs.push(job);
        if self.jobs.len() > MOST_JOBS
            && let Some(oldest) = self
                .jobs
                .iter()
                .find(|job| job.state == JobState::Waiting && !job.listing.pinned)
        {
            self.end_job(oldest.id, None);
        }
        Some(id)
    }

    /// Takes a job out of the queue and stops its work. Without a `state` nothing is left of it.
    fn end_job(&mut self, id: u64, state: Option<JobState>) -> bool {
        let Some(at) = self.jobs.iter().position(|job| job.id == id) else {
            return false;
        };
        let mut job = self.jobs.remove(at);
        for asker in self.scans.remove(&id).into_iter().flatten() {
            if state == Some(JobState::Cancelled) {
                asker.note_cancelled();
            }
            asker.leave();
        }
        if let Some(running) = self.running.get(&job.key)
            && running.job == Some(id)
        {
            running.cancel.stop();
        }
        if let Some(state) = state {
            job.become_state(state);
            self.keep_ended(job);
        }
        true
    }

    fn suppressed(&mut self, listing: &Listing, asker: &Asker) -> bool {
        if listing.opens {
            self.suppressed_cancelled.remove(&listing.identity);
            return false;
        }
        if !self.suppressed_cancelled.contains_key(&listing.identity) {
            return false;
        }
        asker.note_cancelled();
        if let Some(job) = self
            .ended
            .iter()
            .find(|j| j.listing.identity == listing.identity)
        {
            asker.note_job(job.id);
        }
        true
    }

    fn keep_ended(&mut self, job: Job) {
        if job.state == JobState::Cancelled {
            self.suppressed_cancelled
                .insert(job.listing.identity.clone(), Instant::now());
            if self.suppressed_cancelled.len() > 512
                && let Some(oldest) = self
                    .suppressed_cancelled
                    .iter()
                    .min_by_key(|(_, at)| **at)
                    .map(|(name, _)| name.clone())
            {
                self.suppressed_cancelled.remove(&oldest);
            }
        }
        self.ended
            .retain(|old| old.listing.identity != job.listing.identity);
        if self
            .immediate_clear
            .is_some_and(|failed| failed || job.state != JobState::Failed)
        {
            return;
        }
        self.ended.insert(0, job);
        self.ended.truncate(KEPT);
    }

    /// Has this job run next, and the one that runs now go on after it.
    fn put_first(&mut self, id: u64) -> bool {
        let Some(at) = self.jobs.iter().position(|job| job.id == id) else {
            return false;
        };
        let job = self.jobs.remove(at);
        self.jobs.insert(0, job);
        for running in self.running.values() {
            if running.placed && running.queues() && running.job != Some(id) {
                running.cancel.pause.store(true, Ordering::Relaxed);
            }
        }
        true
    }

    /// The user opened the list of this job, while others may not have ended.
    fn opened(&mut self, id: u64) {
        let Some(at) = self.jobs.iter().position(|job| job.id == id) else {
            return;
        };
        let mine = &self.jobs[at].listing;
        let (lane, tree) = (mine.lane.clone(), mine.tree.clone());
        let replaced: Vec<u64> = (self.jobs.iter())
            .filter(|job| {
                !job.listing.pinned && job.listing.lane == lane && job.listing.tree != tree
            })
            .map(|job| job.id)
            .collect();
        for old in replaced {
            self.end_job(old, None);
        }
        let running = self.running.values().find(|r| r.job == Some(id));
        if !running.is_some_and(|r| r.queues() && !r.placed) {
            return;
        }
        match self.switch {
            Switch::Finish => {}
            Switch::Queue => {
                let beside = self.beside(id);
                self.put_first(beside.unwrap_or(id));
                if beside.is_some()
                    && let Some(at) = self.jobs.iter().position(|job| job.id == id)
                {
                    let job = self.jobs.remove(at);
                    self.jobs.insert(1, job);
                }
            }
            Switch::Cancel => {
                let beside = self.beside(id);
                let queues = |job: &&Job| {
                    let running = self.running.get(&job.key);
                    (!job.listing.pinned
                        && job.id != id
                        && Some(job.id) != beside
                        && job.listing.tree != tree)
                        && running.is_some_and(Running::queues)
                };
                let others: Vec<u64> = self.jobs.iter().filter(queues).map(|j| j.id).collect();
                for other in others {
                    self.end_job(other, Some(JobState::Cancelled));
                }
            }
        }
        self.go_before_the_whole(id);
    }

    /// Whoever opens a branch while its tree is still being made wants the branch first.
    fn go_before_the_whole(&mut self, id: u64) {
        let Some(at) = self.jobs.iter().position(|job| job.id == id) else {
            return;
        };
        let above = &self.jobs[at].listing.above;
        let Some(first) =
            (self.jobs[..at].iter()).position(|j| above.contains(&j.listing.identity))
        else {
            return;
        };
        let job = self.jobs.remove(at);
        self.jobs.insert(first, job);
        for passed in &self.jobs[first + 1..=at] {
            if let Some(running) = self.running.get(&passed.key)
                && running.placed
            {
                running.cancel.pause.store(true, Ordering::Relaxed);
            }
        }
    }

    /// The job for the other half of the same page, which is the list or the counts beside it.
    fn beside(&self, id: u64) -> Option<u64> {
        let mine = self.jobs.iter().find(|job| job.id == id)?;
        (self.jobs.iter())
            .find(|job| job.listing.stands_beside(&mine.listing))
            .map(|job| job.id)
    }

    /// How many jobs that run before this one are paused as well.
    fn paused_before(&self, key: &Key) -> usize {
        let paused = |job: &&Job| job.state == JobState::Paused;
        (self
            .jobs
            .iter()
            .take_while(|job| job.key != *key)
            .filter(paused))
        .count()
    }
}

/// First looks that are kept.
const MAX_LOOKS: usize = 8;

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct Scan<'a> {
    shared: &'a Shared,
    id: u64,
    asker: Arc<Asker>,
    failed: bool,
}

impl Drop for Scan<'_> {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        let Some(scans) = state.scans.get_mut(&self.id) else {
            return;
        };
        scans.retain(|a| !Arc::ptr_eq(a, &self.asker));
        if !scans.is_empty() {
            return;
        }
        state.scans.remove(&self.id);
        if state.running.values().any(|r| r.job == Some(self.id)) {
            return;
        }
        if let Some(at) = state.jobs.iter().position(|j| j.id == self.id) {
            let mut job = state.jobs.remove(at);
            if !self.asker.has_left() && job.is_older_than(state.listed_after) {
                job.become_state(if self.failed || job.state == JobState::Failed {
                    JobState::Failed
                } else {
                    JobState::Done
                });
                state.keep_ended(job);
            }
        }
    }
}

pub(super) struct Aggregates {
    shared: Arc<Shared>,
    dir: PathBuf,
    config: CatalogRuntimeConfig,
}

/// Keeps jobs from opening the catalog for as long as it lives.
pub(super) struct Closed<'a>(&'a Shared);

impl Drop for Closed<'_> {
    fn drop(&mut self) {
        self.0.lock().closed = false;
        self.0.changed.notify_all();
    }
}

pub(super) struct Aggregate<T> {
    pub value: Arc<T>,
    /// The publication the value was computed from. It can be older than the page's.
    pub meta: QueryPublicationMeta,
}

impl Aggregates {
    pub fn new(dir: PathBuf, config: CatalogRuntimeConfig) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::default(),
                changed: Condvar::new(),
            }),
            dir,
            config,
        }
    }

    pub fn set_immediate_clear(&self, include_failed: Option<bool>) {
        self.shared.lock().immediate_clear = include_failed;
    }

    pub fn auto_clear_ended(&self, include_failed: bool, older_than_utc: Option<i64>) -> usize {
        let mut state = self.shared.lock();
        let before = state.ended.len();
        state.ended.retain(|job| {
            (!include_failed && job.state == JobState::Failed)
                || older_than_utc
                    .is_some_and(|cutoff| job.ended_at_utc.is_none_or(|end| end > cutoff))
        });
        before - state.ended.len()
    }

    /// Track synchronous readers without occupying a background scheduler slot.
    pub fn track_scan<T>(
        &self,
        key: Key,
        read: impl FnOnce() -> Result<T, ContractError>,
    ) -> Result<T, ContractError> {
        let Some(asker) =
            Asker::current().filter(|a| a.listing().is_some_and(|l| l.about["view"] == "files"))
        else {
            return read();
        };
        let asker = Arc::new(asker);
        let listing = asker.listing().unwrap();
        let mut state = self.shared.lock();
        if state.suppressed(listing, &asker) {
            return Err(persistence("list cancelled"));
        }
        let (id, progress) = if let Some(job) = state
            .jobs
            .iter()
            .find(|j| j.listing.identity == listing.identity)
        {
            (job.id, job.progress.clone())
        } else {
            state.last_job += 1;
            let id = state.last_job;
            let mut job = Job::new(id, key, listing.clone(), Arc::default());
            job.become_state(JobState::Running);
            let progress = job.progress.clone();
            state.jobs.push(job);
            (id, progress)
        };
        state.scans.entry(id).or_default().push(asker.clone());
        drop(state);
        let mut guard = Scan {
            shared: &self.shared,
            id,
            asker,
            failed: true,
        };
        let result = progress.during(read);
        Asker::check(Some(&guard.asker))?;
        guard.failed = result.is_err();
        result
    }

    /// The jobs that have not ended in their order, and then the ended ones.
    pub fn jobs(&self) -> Vec<ListJob> {
        let state = self.shared.lock();
        (state
            .jobs
            .iter()
            .filter(|job| job.is_older_than(state.listed_after)))
        .chain(state.ended.iter().filter(|old| {
            !state.jobs.iter().any(|active| {
                active.listing.identity == old.listing.identity
                    && active.is_older_than(state.listed_after)
            })
        }))
        .map(Job::view)
        .collect()
    }

    pub fn show_jobs_after(&self, age: Duration) {
        self.shared.lock().listed_after = age;
    }

    pub fn job_request(&self, id: u64) -> Option<serde_json::Value> {
        let state = self.shared.lock();
        let job = (state.jobs.iter().chain(&state.ended)).find(|job| job.id == id)?;
        Some(job.listing.request.clone())
    }

    pub fn run_now(&self, id: u64) -> bool {
        let found = self.shared.lock().put_first(id);
        self.shared.changed.notify_all();
        found
    }

    pub fn cancel_job(&self, id: u64) -> bool {
        let found = self.shared.lock().end_job(id, Some(JobState::Cancelled));
        self.shared.changed.notify_all();
        found
    }

    pub fn cancel_branch(&self, identity: &str) -> Vec<u64> {
        let mut state = self.shared.lock();
        let ids: Vec<u64> = state
            .jobs
            .iter()
            .filter(|job| {
                job.listing.identity == identity
                    || job.listing.above.iter().any(|above| above == identity)
            })
            .map(|job| job.id)
            .collect();
        for &id in &ids {
            state.end_job(id, Some(JobState::Cancelled));
        }
        drop(state);
        if !ids.is_empty() {
            self.shared.changed.notify_all();
        }
        ids
    }

    pub fn clear_jobs(&self, id: Option<u64>) {
        let mut state = self.shared.lock();
        state.ended.retain(|job| id.is_some_and(|id| job.id != id));
    }

    pub fn switch(&self) -> Switch {
        self.shared.lock().switch
    }

    pub fn set_switch(&self, switch: Switch) {
        self.shared.lock().switch = switch;
    }

    /// Cancels the running work and returns once none of it has the catalog open. Jobs of the
    /// user begin again afterwards. Results that are already cached stay valid.
    pub fn close(&self) -> Closed<'_> {
        let mut state = self.shared.lock();
        state.closed = true;
        let closed = Closed(&self.shared);
        while state.connected > 0 {
            for work in state.running.values() {
                if work.job.is_none() {
                    work.cancel.stop();
                } else if work.connected {
                    work.cancel.again.store(true, Ordering::Relaxed);
                }
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        closed
    }

    /// The user changed something and wants to see it, so results from before are made anew
    /// as soon as they are asked for. Call it after the change is committed.
    pub fn edited(&self) {
        let mut state = self.shared.lock();
        state.clock += 1;
        state.edited = state.clock;
        state.looks.clear();
    }

    /// The first look at a list, see [`Self::keep_look`].
    pub fn look<T: Send + Sync + 'static>(&self, key: &Key) -> Option<Arc<T>> {
        let state = self.shared.lock();
        let (_, value) = state.looks.iter().find(|(k, _)| k == key)?;
        value.clone().downcast().ok()
    }

    /// Keeps a part of a list that can be shown until the whole one is there.
    pub fn keep_look<T: Send + Sync + 'static>(&self, key: Key, value: Arc<T>) {
        let mut state = self.shared.lock();
        state.looks.retain(|(k, _)| *k != key);
        if state.looks.len() >= MAX_LOOKS {
            state.looks.remove(0);
        }
        state.looks.push((key, value));
    }

    /// Has this result made anew when it is asked for again. It is served until then.
    pub fn expire(&self, key: &Key) {
        if let Some(entry) = self.shared.lock().entries.get_mut(key) {
            entry.expired = true;
        }
    }

    /// Number of computations started.
    #[cfg(test)]
    pub fn runs(&self) -> u64 {
        self.shared.lock().runs
    }

    /// The cached value at exactly this catalog revision, if it is still held.
    pub fn snapshot<T: Send + Sync + 'static>(
        &self,
        key: &Key,
        revision: i64,
    ) -> Option<Aggregate<T>> {
        let mut state = self.shared.lock();
        state.clock += 1;
        let clock = state.clock;
        let entry = state.entries.get_mut(key)?;
        if entry.meta.catalog_revision != revision {
            return None;
        }
        entry.used = clock;
        Some(Aggregate {
            value: entry.value.clone().downcast().ok()?,
            meta: entry.meta.clone(),
        })
    }

    /// How long to wait for a list. Whoever has a first look at it to show meanwhile only
    /// checks whether the whole one is ready.
    pub fn patience(&self, key: &Key, wait: Duration) -> Duration {
        if self.shared.lock().looks.iter().any(|(k, _)| k == key) {
            return wait.min(Duration::from_millis(50));
        }
        wait
    }

    /// Check the generations in the cache key before scanning and again before
    /// publishing. The scan's snapshot cannot see edits committed while it ran.
    pub fn get_checked<T: Held + Send + Sync + 'static>(
        &self,
        key: Key,
        rank: Rank,
        meta: QueryPublicationMeta,
        alias_generation: i64,
        wait: Duration,
        compute: impl Fn(&Connection, QueryPublicationMeta) -> Result<T, ContractError> + Send + 'static,
    ) -> Result<Option<Aggregate<T>>, ContractError> {
        let (dir, config) = (self.dir.clone(), self.config.clone());
        let policy_generation = meta.policy_generation;
        self.get(key, rank, meta, wait, move |db| {
            let check = |db: &Connection| {
                let current = publication(db).map_err(persistence)?;
                if current.policy_generation != policy_generation
                    || super::aliases::read_alias_generation(db)? != alias_generation
                {
                    return Err(ContractError::StaleRevision);
                }
                Ok(current)
            };
            let value = compute(db, check(db)?)?;
            // Stay independent of the reader pool, whose callers may be waiting on us.
            let fresh = open_contained_read_connection(&dir, &config)?;
            let tx = fresh.unchecked_transaction().map_err(persistence)?;
            check(&tx)?;
            Ok(value)
        })
    }

    /// `None` means the work is still running after `wait`. The key must cover
    /// everything the computation reads apart from the catalog revision,
    /// including the policy generation.
    pub fn get<T: Held + Send + Sync + 'static>(
        &self,
        key: Key,
        rank: Rank,
        meta: QueryPublicationMeta,
        wait: Duration,
        compute: impl Fn(&Connection) -> Result<T, ContractError> + Send + 'static,
    ) -> Result<Option<Aggregate<T>>, ContractError> {
        let shared = &self.shared;
        let mut state = shared.lock();
        state.clock += 1;
        let clock = state.clock;
        let edited = state.edited;
        let asker = Asker::current();
        Asker::check(asker.as_ref())?;
        // Check before cache hits and stale refreshes so only a reopen can resume a list.
        let listing = asker.as_ref().and_then(Asker::listing).filter(|listing| {
            rank == Rank::List
                || (matches!(rank, Rank::Beside | Rank::Small) && listing.about["view"] == "files")
                || (rank == Rank::Beside && listing.counts)
                || (rank == Rank::Small && listing.pinned)
        });
        if let (Some(listing), Some(asker)) = (listing, asker.as_ref())
            && state.suppressed(listing, asker)
        {
            return Ok(None);
        }
        let mut stale = None;
        if let Some(entry) = state.entries.get_mut(&key) {
            entry.used = clock;
            let found = Aggregate {
                value: entry
                    .value
                    .clone()
                    .downcast()
                    .map_err(|_| persistence("aggregate cache key collision"))?,
                meta: entry.meta.clone(),
            };
            if entry.expired {
                stale = Some(found);
            } else if entry.meta.catalog_revision == meta.catalog_revision {
                return Ok(Some(found));
            } else if entry.cost > CHEAP {
                // A crawl publishes many revisions a minute. Refresh at most a
                // tenth of the time rather than once per revision.
                if entry.started > edited
                    && entry.finished.elapsed() < MIN_REFRESH.max(entry.cost * 10)
                {
                    return Ok(Some(found));
                }
                stale = Some(found);
            }
        }
        // Refreshes have no job.
        let listing = listing.filter(|_| stale.is_none());
        let rank = match rank {
            // These fill a page of their own, like any other list.
            Rank::Beside if listing.is_some() => Rank::List,
            rank => rank,
        };
        let deadline = Instant::now() + wait;
        // A run that was given up is about to end. It brings nothing, so a new one follows it.
        while stale.is_none() && (state.running.get(&key)).is_some_and(|r| r.cancel.is_final()) {
            Asker::check(asker.as_ref())?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            state = shared
                .changed
                .wait_timeout(state, left.min(asker::LOOK))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if let Some(job) = state.running.get_mut(&key) {
            job.asked = Instant::now();
            job.cancel.come_back();
        } else {
            let cancel = Arc::new(RunControl::default());
            state.running.insert(
                key,
                Running {
                    cancel: cancel.clone(),
                    waiters: 0,
                    started: clock,
                    rank,
                    asked: Instant::now(),
                    connected: false,
                    placed: false,
                    job: None,
                    progress: Arc::default(),
                },
            );
            #[cfg(test)]
            {
                state.runs += 1;
            }
            let (shared, dir, config) = (shared.clone(), self.dir.clone(), self.config.clone());
            let spawned = std::thread::Builder::new()
                .name("catalog-aggregate".into())
                .spawn(move || run(&shared, key, &dir, &config, &cancel, compute));
            if let Err(err) = spawned {
                state.running.remove(&key);
                return Err(persistence(err));
            }
        }
        if stale.is_some() {
            return Ok(stale);
        }
        if let Some(listing) = listing {
            let known = state.running.get(&key).and_then(|r| r.job);
            if let Some(id) = known.or_else(|| state.add_job(key, listing.clone())) {
                if listing.opens {
                    state.opened(id);
                }
                note(asker.as_ref(), id);
                shared.changed.notify_all();
            }
        }
        // Another run can take the place of this one before this caller wakes up again.
        let mut joined: Option<Arc<RunControl>> = None;
        loop {
            if let Some(failure) = joined.as_ref().and_then(|run| run.failure.get()) {
                return Err(match failure {
                    Failed::StaleRevision => ContractError::StaleRevision,
                    Failed::Message(message) => persistence(message),
                });
            }
            if let Some(job) = state.running.get_mut(&key)
                && !joined
                    .as_ref()
                    .is_some_and(|run| Arc::ptr_eq(run, &job.cancel))
            {
                job.waiters += 1;
                joined = Some(job.cancel.clone());
            }
            if !state.running.contains_key(&key) {
                let Some(entry) = state.entries.get(&key) else {
                    return Ok(None);
                };
                return Ok(entry.value.clone().downcast().ok().map(|value| Aggregate {
                    value,
                    meta: entry.meta.clone(),
                }));
            }
            let abandoned = Asker::check(asker.as_ref());
            let mut left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || abandoned.is_err() {
                if let Some(job) = state.running.get_mut(&key) {
                    job.waiters -= 1;
                    job.asked = Instant::now();
                    if abandoned.is_err() && job.waiters == 0 && job.job.is_none() {
                        job.cancel.leave();
                    }
                }
                return abandoned.map(|()| None);
            }
            if asker.is_some() {
                left = left.min(asker::LOOK);
            }
            state = shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

/// Tells the request which job it is about.
fn note(asker: Option<&Asker>, job: u64) {
    if let Some(asker) = asker {
        asker.note_job(job);
    }
}

/// Whether the work has to end now. A job that lets another one go first waits here.
fn goes_on(_shared: &Shared, _key: &Key, cancel: &RunControl) -> bool {
    if cancel.is_set() {
        return false;
    }
    if !cancel.pause.load(Ordering::Relaxed) {
        return true;
    }
    // Interrupt the active SQLite query so `run()` drops its read transaction and
    // releases any WAL pin immediately before waiting in `JobState::Paused`.
    cancel.again.store(true, Ordering::Relaxed);
    false
}

fn run<T: Held + Send + Sync + 'static>(
    shared: &Arc<Shared>,
    key: Key,
    dir: &std::path::Path,
    config: &CatalogRuntimeConfig,
    cancel: &Arc<RunControl>,
    compute: impl Fn(&Connection) -> Result<T, ContractError>,
) {
    struct Connected<'a>(&'a Shared);
    impl Drop for Connected<'_> {
        fn drop(&mut self) {
            self.0.lock().connected -= 1;
            self.0.changed.notify_all();
        }
    }
    let attempt = || {
        // Queue behind the running jobs without holding a connection.
        let mut state = shared.lock();
        while !cancel.is_final() {
            if state.may_begin(&key) && !state.closed {
                break;
            }
            state = shared
                .changed
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if cancel.is_final() {
            return Err(persistence("superseded"));
        }
        cancel.again.store(false, Ordering::Relaxed);
        state.place(&key, true, JobState::Running);
        let mut progress = Arc::default();
        if let Some(work) = state.running.get_mut(&key) {
            work.connected = true;
            progress = work.progress.clone();
        }
        let whole = (state.jobs.iter().find(|job| job.key == key))
            .and_then(|job| job.listing.whole.clone());
        state.connected += 1;
        drop(state);
        // Declared before the connection, so it is dropped after it.
        let _connected = Connected(shared);
        let mut db = open_contained_read_connection(dir, config)?;
        let (own, flag) = (shared.clone(), cancel.clone());
        db.progress_handler(CANCEL_CHECK_OPS, Some(move || !goes_on(&own, &key, &flag)))
            .map_err(persistence)?;
        let started = Instant::now();
        let tx = db.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        if let Some(whole) = whole
            && let Some(files) = whole.files(&tx)?
        {
            progress.expect(files);
        }
        let value = progress.during(|| compute(&tx))?;
        // L9: if compute restarted its transaction (e.g. while waiting for the file
        // index to catch up), capture the actual final publication metadata so the
        // returned result never wears a stale snapshot stamp.
        let final_meta = publication(&tx).unwrap_or(meta);
        Ok((value, final_meta, started.elapsed()))
    };
    let result = loop {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&attempt));
        if !matches!(result, Ok(Err(_))) || cancel.is_final() {
            break result;
        }
        if !cancel.again.load(Ordering::Relaxed) {
            break result;
        }
        let paused = cancel.pause.load(Ordering::Relaxed);
        let mut state = shared.lock();
        state.place(
            &key,
            false,
            if paused {
                JobState::Paused
            } else {
                JobState::Waiting
            },
        );
        if let Some(work) = state.running.get_mut(&key) {
            work.connected = false;
        }
        shared.changed.notify_all();
        if paused {
            // Wait with NO open SQLite connection or transaction so WAL checkpoints
            // are never pinned while this job is paused.
            let since = Instant::now();
            while !cancel.is_final() && cancel.pause.load(Ordering::Relaxed) {
                if !state.closed && state.may_begin(&key) {
                    cancel.pause.store(false, Ordering::Relaxed);
                    break;
                }
                if since.elapsed() > PAUSED_AT_MOST || state.paused_before(&key) >= MOST_PAUSED {
                    cancel.pause.store(false, Ordering::Relaxed);
                    state.place(&key, false, JobState::Waiting);
                    shared.changed.notify_all();
                    break;
                }
                state = shared
                    .changed
                    .wait_timeout(state, Duration::from_millis(50))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
        drop(state);
        shared.changed.notify_all();
    };
    let mut state = shared.lock();
    let running = state.running.remove(&key);
    let started = running.as_ref().map_or(0, |r| r.started);
    // One that was cancelled is no longer among them.
    let job = running.and_then(|r| state.jobs.iter().position(|job| Some(job.id) == r.job));
    if let Some(at) = job {
        let mut job = state.jobs.remove(at);
        let scanning = state.scans.contains_key(&job.id);
        match &result {
            Ok(Ok(_)) if scanning => job.become_state(JobState::Running),
            Ok(Ok(_)) => job.become_state(JobState::Done),
            failed => {
                job.become_state(JobState::Failed);
                job.error = match failed {
                    Ok(Err(ContractError::InvalidQuery(why))) => Some(why.clone()),
                    _ => None,
                };
            }
        }
        // Most lists are there in a moment, and nobody has to hear of those.
        // Pinned user-initiated branch jobs always remain visible in Jobs (bounded by KEPT).
        if scanning {
            state.jobs.insert(at, job);
        } else if (job.is_older_than(state.listed_after) || job.listing.pinned)
            && !cancel.is_final()
        {
            state.keep_ended(job);
        }
    }
    state.clock += 1;
    let used = state.clock;
    match result {
        Ok(Ok((value, meta, cost))) if !cancel.is_final() => {
            let bytes = value.held_bytes();
            state.entries.remove(&key);
            state.looks.retain(|(k, _)| *k != key);
            while state.entries.len() >= MAX_ENTRIES
                || state.entries.values().map(|e| e.bytes).sum::<usize>() + bytes > MAX_BYTES
            {
                let oldest = state.entries.iter().min_by_key(|(_, e)| e.used);
                let Some(oldest) = oldest.map(|(k, _)| *k) else {
                    break;
                };
                state.entries.remove(&oldest);
            }
            state.entries.insert(
                key,
                Entry {
                    bytes,
                    value: Arc::new(value),
                    meta,
                    cost,
                    started,
                    finished: Instant::now(),
                    used,
                    expired: false,
                },
            );
        }
        Ok(Ok(_)) => {}
        _ if cancel.is_set() => {}
        Ok(Err(err)) => {
            let _ = cancel.failure.set(match err {
                ContractError::StaleRevision => Failed::StaleRevision,
                other => Failed::Message(other.to_string()),
            });
        }
        Err(_) => {
            let _ = cancel
                .failure
                .set(Failed::Message("aggregate worker panicked".into()));
        }
    }
    drop(state);
    shared.changed.notify_all();
}

impl Drop for Aggregates {
    /// The catalog files must be closed before the owner removes or restores them.
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        while !state.running.is_empty() {
            for job in state.running.values() {
                job.cancel.stop();
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enqueue(state: &mut State, n: usize, rank: Rank, pinned: bool) -> Key {
        let key = [n as u8; 32];
        state.running.insert(
            key,
            Running {
                cancel: Arc::default(),
                waiters: 0,
                started: n as u64,
                rank,
                asked: Instant::now(),
                connected: false,
                placed: false,
                job: None,
                progress: Arc::default(),
            },
        );
        let listing = Listing {
            identity: n.to_string(),
            about: serde_json::Value::Null,
            request: serde_json::Value::Null,
            tree: String::new(),
            above: vec![],
            lane: String::new(),
            page: String::new(),
            opens: true,
            counts: false,
            pinned,
            whole: None,
        };
        state.add_job(key, listing).unwrap();
        key
    }

    #[test]
    fn flat_scans_share_summaries_and_cancel_even_after_history_clears() {
        let (fx, _, _) = crate::catalog::browse_tests::catalog(8);
        let cat = &fx.catalog;
        let agg = &cat.aggregates;
        let mut state = State::default();
        enqueue(&mut state, 1, Rank::List, false);
        let mut listing = state.jobs.remove(0).listing;
        listing.about = serde_json::json!({"view":"files"});
        let ask = |opens| {
            Asker::default().asking_for(Listing {
                opens,
                ..listing.clone()
            })
        };
        agg.show_jobs_after(Duration::from_secs(60));
        Asker::during(Some(ask(true)), || {
            agg.track_scan([0; 32], || {
                assert!(agg.jobs().is_empty());
                Ok(())
            })
        })
        .unwrap();
        assert!(agg.jobs().is_empty());
        agg.show_jobs_after(Duration::ZERO);
        let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
        for (n, rank) in [(1, Rank::Beside), (2, Rank::Small)] {
            let key = [n; 32];
            let asker = ask(true);
            Asker::during(Some(asker.clone()), || {
                agg.track_scan(key, || {
                    super::super::list_jobs::read(7);
                    let jobs = agg.jobs();
                    assert_eq!(jobs.len(), 1);
                    assert_eq!(jobs[0].done, 7);
                    let result =
                        agg.get(key, rank, meta.clone(), Duration::from_secs(10), |_| {
                            Ok(vec![1_i64])
                        })?;
                    assert!(result.is_some());
                    assert_eq!(asker.job().unwrap().to_string(), jobs[0].id);
                    assert_eq!(agg.jobs().len(), 1);
                    Ok(())
                })
            })
            .unwrap();
            assert_eq!(agg.auto_clear_ended(false, Some(0)), 0);
            assert_eq!(agg.auto_clear_ended(false, None), 1);
        }
        for immediate in [None, Some(false)] {
            agg.set_immediate_clear(immediate);
            let asker = ask(true);
            let result = Asker::during(Some(asker.clone()), || {
                agg.track_scan([3; 32], || {
                    let db = cat.checkout_reader()?;
                    assert!(agg.cancel_job(agg.jobs()[0].id.parse().unwrap()));
                    let sql = "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL
                               SELECT x+1 FROM n WHERE x<1000000) SELECT max(x) FROM n";
                    let err = db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_err();
                    assert_eq!(
                        err.sqlite_error_code(),
                        Some(rusqlite::ErrorCode::OperationInterrupted)
                    );
                    Ok(())
                })
            });
            assert!(result.is_err() && asker.has_left());
            assert_eq!(
                agg.auto_clear_ended(false, None),
                usize::from(immediate.is_none())
            );
            assert!(asker.was_cancelled());
            *agg.shared
                .lock()
                .suppressed_cancelled
                .get_mut(&listing.identity)
                .unwrap() -= Duration::from_secs(3600);
            let poll = ask(false);
            assert!(
                Asker::during(Some(poll.clone()), || agg.track_scan([3; 32], || Ok(()))).is_err()
            );
            assert!(poll.was_cancelled());
            let summary = ask(false);
            assert!(
                Asker::during(Some(summary.clone()), || agg.get(
                    [3; 32],
                    Rank::Small,
                    meta.clone(),
                    Duration::ZERO,
                    |_| Ok(Vec::<i64>::new())
                ))
                .unwrap()
                .is_none()
            );
            assert!(summary.was_cancelled());
            assert_eq!(agg.runs(), 2);
            Asker::during(Some(ask(true)), || agg.track_scan([3; 32], || Ok(()))).unwrap();
        }
    }

    #[test]
    fn overlapping_pinned_small_jobs_leave_a_turn_for_an_ordinary_list() {
        let mut state = State::default();
        let first = enqueue(&mut state, 0, Rank::Small, true);
        state.place(&first, true, JobState::Running);
        let list = enqueue(&mut state, 1, Rank::List, false);
        assert!(state.may_begin(&list));

        // Other small jobs already have places when the ordinary slot becomes free.
        for n in 2..=MAX_WITH_SMALL {
            let small = enqueue(&mut state, n, Rank::Small, true);
            state.place(&small, true, JobState::Running);
        }
        let newer = enqueue(&mut state, 5, Rank::Small, true);
        assert!(!state.may_begin(&list));
        assert!(!state.may_begin(&newer));
        state.running.remove(&first);
        assert!(!state.may_begin(&newer));
        assert!(state.may_begin(&list));
        state.place(&list, true, JobState::Running);
        state.running.remove(&[2; 32]);
        assert!(state.may_begin(&newer));
        let next = enqueue(&mut state, 6, Rank::List, false);
        assert!(!state.may_begin(&next));
    }

    #[test]
    fn queue_overflow_spares_pinned_waiters_even_when_all_are_pinned() {
        let mut state = State::default();
        // The oldest job is pinned. The next two are the only eviction candidates.
        for n in 0..MOST_JOBS + 3 {
            enqueue(&mut state, n, Rank::List, !matches!(n, 1 | 2));
            if n == MOST_JOBS {
                assert!(state.running[&[1; 32]].cancel.is_final());
                assert!(!state.running[&[2; 32]].cancel.is_final());
            }
        }
        assert_eq!(state.jobs.len(), MOST_JOBS + 1);
        assert!(state.running[&[2; 32]].cancel.is_final());
        assert!(state.jobs.iter().all(|job| job.listing.pinned
            && job.state == JobState::Waiting
            && !state.running[&job.key].cancel.is_final()));
    }
}
