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
use super::{
    asker::{self, Asker},
    containment::{CatalogRuntimeConfig, open_contained_read_connection},
    repository::{persistence, publication},
};
use bindiggity_contracts::{ContractError, QueryPublicationMeta};
use rusqlite::Connection;
use std::{
    any::Any,
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Condvar, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

type Value = Arc<dyn Any + Send + Sync>;
pub(super) type Key = [u8; 32];

const MAX_RUNNING: usize = 2;
/// One place more, so that a small list never waits for large ones.
const MAX_WITH_SMALL: usize = MAX_RUNNING + 1;
/// Whoever wants a result that takes long asks for it again within this time.
const ASKS_AGAIN: Duration = Duration::from_secs(8);
/// A page that is read again drops its request just before it makes the same one. Work that
/// everyone left goes on for this long, so that it need not begin again from the start.
const LEFT_BEHIND: Duration = Duration::from_millis(500);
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

/// Tells a job to stop.
#[derive(Default)]
struct Cancel {
    now: AtomicBool,
    /// When everyone who waited had left, in milliseconds since `CLOCK`, or 0.
    left: AtomicU64,
}

static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

fn millis() -> u64 {
    CLOCK.elapsed().as_millis() as u64 + 1
}

impl Cancel {
    fn stop(&self) {
        self.now.store(true, Ordering::Relaxed);
    }

    fn leave(&self) {
        self.left.store(millis(), Ordering::Relaxed);
    }

    fn come_back(&self) {
        self.left.store(0, Ordering::Relaxed);
    }

    fn is_set(&self) -> bool {
        let left = self.left.load(Ordering::Relaxed);
        self.now.load(Ordering::Relaxed)
            || (left != 0 && millis() > left + LEFT_BEHIND.as_millis() as u64)
    }
}

struct Running {
    cancel: Arc<Cancel>,
    waiters: usize,
    started: u64,
    rank: Rank,
    /// When someone last asked for it.
    asked: Instant,
    /// Holds a connection.
    connected: bool,
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    running: HashMap<Key, Running>,
    /// Outcome of a job that failed, for the callers still waiting on it.
    failed: HashMap<Key, String>,
    clock: u64,
    /// When the user last changed a set.
    edited: u64,
    /// Jobs that hold a connection.
    connected: usize,
    /// No job may open a connection, because the catalog file is being replaced.
    closed: bool,
    /// First looks at lists that are still being made, the latest one last.
    looks: Vec<(Key, Value)>,
    #[cfg(test)]
    runs: u64,
}

impl State {
    /// Whether the job may open a connection now. One that may not can have others make way.
    fn may_begin(&self, key: &Key) -> bool {
        let Some(mine) = self.running.get(key) else {
            return true; // It was cancelled.
        };
        let others = || self.running.iter().filter(|(k, _)| *k != key);
        let connected = others().filter(|(_, r)| r.connected);
        let (mut all, mut beside) = (0, None);
        for (_, job) in connected {
            all += 1;
            if job.rank > Rank::List {
                beside = Some(job);
            }
        }
        // Reading for a list and for the numbers beside it at once is enough for a slow drive.
        let blocked = mine.rank > Rank::List && beside.is_some();
        let most = match mine.rank {
            Rank::Small => MAX_WITH_SMALL,
            _ => MAX_RUNNING,
        };
        if all >= most || blocked {
            if let Some(job) = beside.filter(|job| job.rank == Rank::Extra && mine.rank < job.rank)
            {
                job.cancel.stop();
            } else if all >= most {
                // The user has moved on from the oldest one that nobody asks for any more.
                let left = others()
                    .filter(|(_, r)| r.connected && r.waiters == 0)
                    .filter(|(_, r)| r.asked.elapsed() > ASKS_AGAIN)
                    .min_by_key(|(_, r)| r.started);
                if let Some((_, job)) = left {
                    job.cancel.stop();
                }
            }
            return false;
        }
        !others().any(|(_, r)| !r.connected && (r.rank, r.started) < (mine.rank, mine.started))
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

    /// Cancels the running jobs and returns once none of them has the catalog open. Results
    /// that are already cached stay valid.
    pub fn close(&self) -> Closed<'_> {
        let mut state = self.shared.lock();
        state.closed = true;
        let closed = Closed(&self.shared);
        while state.connected > 0 {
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

    /// `None` means the work is still running after `wait`. The key must cover
    /// everything the computation reads apart from the catalog revision,
    /// including the policy generation.
    pub fn get<T: Held + Send + Sync + 'static>(
        &self,
        key: Key,
        rank: Rank,
        meta: QueryPublicationMeta,
        wait: Duration,
        compute: impl FnOnce(&Connection) -> Result<T, ContractError> + Send + 'static,
    ) -> Result<Option<Aggregate<T>>, ContractError> {
        let shared = &self.shared;
        let mut state = shared.lock();
        state.clock += 1;
        let clock = state.clock;
        let edited = state.edited;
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
        let asker = Asker::current();
        let deadline = Instant::now() + wait;
        // A run that was given up is about to end. It brings nothing, so a new one follows it.
        while stale.is_none() && (state.running.get(&key)).is_some_and(|r| r.cancel.is_set()) {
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
        state.failed.remove(&key);
        if let Some(job) = state.running.get_mut(&key) {
            job.asked = Instant::now();
            job.cancel.come_back();
        } else {
            let cancel = Arc::new(Cancel::default());
            state.running.insert(
                key,
                Running {
                    cancel: cancel.clone(),
                    waiters: 0,
                    started: clock,
                    rank,
                    asked: Instant::now(),
                    connected: false,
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
        // Another run can take the place of this one before this caller wakes up again.
        let mut joined = None;
        loop {
            if let Some(job) = state.running.get_mut(&key)
                && !joined
                    .as_ref()
                    .is_some_and(|run| Arc::ptr_eq(run, &job.cancel))
            {
                job.waiters += 1;
                joined = Some(job.cancel.clone());
            }
            if !state.running.contains_key(&key) {
                if let Some(message) = state.failed.get(&key) {
                    return Err(persistence(message));
                }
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
                    if abandoned.is_err() && job.waiters == 0 {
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

fn run<T: Held + Send + Sync + 'static>(
    shared: &Shared,
    key: Key,
    dir: &std::path::Path,
    config: &CatalogRuntimeConfig,
    cancel: &Arc<Cancel>,
    compute: impl FnOnce(&Connection) -> Result<T, ContractError>,
) {
    struct Connected<'a>(&'a Shared);
    impl Drop for Connected<'_> {
        fn drop(&mut self) {
            self.0.lock().connected -= 1;
            self.0.changed.notify_all();
        }
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Queue behind the running jobs without holding a connection.
        let mut state = shared.lock();
        while !cancel.is_set() {
            if state.may_begin(&key) && !state.closed {
                break;
            }
            state = shared
                .changed
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if cancel.is_set() {
            return Err(persistence("superseded"));
        }
        if let Some(job) = state.running.get_mut(&key) {
            job.connected = true;
        }
        state.connected += 1;
        drop(state);
        // Declared before the connection, so it is dropped after it.
        let _connected = Connected(shared);
        let mut db = open_contained_read_connection(dir, config)?;
        let flag = cancel.clone();
        db.progress_handler(CANCEL_CHECK_OPS, Some(move || flag.is_set()))
            .map_err(persistence)?;
        let started = Instant::now();
        let tx = db.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let value = compute(&tx)?;
        Ok((value, meta, started.elapsed()))
    }));
    let mut state = shared.lock();
    let started = state.running.remove(&key).map_or(0, |r| r.started);
    state.clock += 1;
    let used = state.clock;
    match result {
        Ok(Ok((value, meta, cost))) => {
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
        _ if cancel.is_set() => {}
        Ok(Err(err)) => {
            state.failed.insert(key, err.to_string());
        }
        Err(_) => {
            state.failed.insert(key, "aggregate worker panicked".into());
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
