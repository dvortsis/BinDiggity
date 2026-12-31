//! The lists that take long to make, as jobs that the user can see, reorder and cancel.
//!
//! Grouping or sorting all photos of a large newsgroup takes a while, and whoever goes on to
//! something else meanwhile may still want it. So such a list is a job: it goes on when its page
//! is left, and [`Switch`] says what becomes of it when the next one is asked for. The work
//! itself runs in [`super::aggregate`].
use super::{SqliteCatalog, aggregate::Key, browse::ScopeSize};
use bindiggity_contracts::{ContentType, ContractError, QueryScope};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// A list that is ready sooner than this is not worth a line among the jobs.
pub(super) const WORTH_SHOWING: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 1 });
/// So many ended jobs are kept for the user to come back to.
pub(super) const KEPT: usize = 30;
/// The time left is worked out from the speed so far, which says little before this.
const SPEED_AFTER: Duration = Duration::from_secs(2);
const SETTING: &str = "list_jobs";

/// What happens to the job that runs when the user asks for another one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    /// It is finished first, and the new one waits.
    #[default]
    Finish,
    /// It waits, and goes on from where it was after the new one.
    Queue,
    Cancel,
}

#[derive(Default, Serialize, Deserialize)]
struct Setting {
    when_another_starts: Switch,
}

/// The list that a request asks for, in a form that can be shown among the jobs.
#[derive(Clone, Debug)]
pub struct Listing {
    /// Describes the list to the user.
    pub about: Value,
    /// Two requests for the same list have the same one.
    pub identity: String,
    /// What the page needs to open the list again.
    pub request: Value,
    /// The tree that the list belongs to, or the list itself. The branches that are open in a
    /// tree are on screen at once, so they never cancel each other.
    pub tree: String,
    /// The lists of the same tree that this one is a branch of, by their identity.
    pub above: Vec<String>,
    /// Names the tree without its filters. Another filter takes the place of the last one, so
    /// typing one does not leave a job behind for each letter.
    pub lane: String,
    /// Names the page. The list of a page and the counts beside it do not take each other's place.
    pub page: String,
    /// The user has just opened the list. Otherwise their page asks again for one it shows.
    pub opens: bool,
    /// The list is made of counts, which otherwise only stand beside one.
    pub counts: bool,
    /// True when the job is explicitly owned by an open UI branch/expansion and must not be
    /// cancelled by `Switch::Cancel` or lane replacement until collapsed or cancelled on Jobs.
    pub pinned: bool,
    /// Set if nothing but newsgroups and the type of file limits the list. Then the number of
    /// its files is known before they are read.
    pub whole: Option<Whole>,
}

/// All files of newsgroups.
#[derive(Clone, Debug)]
pub struct Whole {
    pub scope: QueryScope,
    pub content_type: Option<ContentType>,
    /// Only the one with this name.
    pub newsgroup: Option<String>,
}

impl Whole {
    pub(super) fn files(&self, db: &Connection) -> Result<Option<u64>, ContractError> {
        let Some(size) = ScopeSize::read(db, &self.scope, self.content_type)? else {
            return Ok(None);
        };
        let Some(name) = &self.newsgroup else {
            return Ok(Some(size.files));
        };
        let all = size.newsgroups(db)?;
        Ok(all.into_iter().find(|(n, ..)| n == name).map(|g| g.1))
    }
}

impl Listing {
    /// Whether the user sees both at once.
    pub(super) fn stands_beside(&self, other: &Self) -> bool {
        self.page == other.page && self.counts != other.counts
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Waiting,
    Running,
    /// Another job goes first. What was read is kept.
    Paused,
    Done,
    Cancelled,
    Failed,
}

/// How far a job is. The thread that does the work finds its own with [`read`].
#[derive(Default)]
pub(super) struct Progress {
    done: AtomicU64,
    /// 0 when it is not known.
    total: AtomicU64,
    arranging: AtomicBool,
    /// Percent of the index that has to be there before the files are read, and one more. 0 when
    /// the job does not wait for it.
    preparing: AtomicU64,
    /// How long it has waited for that, in milliseconds.
    prepared: AtomicU64,
}

impl Progress {
    pub fn expect(&self, files: u64) {
        self.total.store(files, Ordering::Relaxed);
    }

    pub fn restart(&self) {
        self.done.store(0, Ordering::Relaxed);
        self.arranging.store(false, Ordering::Relaxed);
        self.preparing.store(0, Ordering::Relaxed);
        self.prepared.store(0, Ordering::Relaxed);
    }

    /// Runs `work`, whose calls of [`read`] and [`arrange`] count here.
    pub fn during<T>(self: &Arc<Self>, work: impl FnOnce() -> T) -> T {
        struct Restore(Option<Arc<Progress>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _restore = Restore(CURRENT.replace(Some(self.clone())));
        work()
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Progress>>> = const { RefCell::new(None) };
}

/// How many files are read between two calls of [`read`].
pub(super) const STEP: u64 = 1024;

/// Says that so many more files were read for the job of this thread, if it has one.
pub(super) fn read(files: u64) {
    CURRENT.with_borrow(|now| {
        if let Some(now) = now {
            now.done.fetch_add(files, Ordering::Relaxed);
        }
    });
}

/// Says how many files there are to read, for a step that knows better than the counts did.
#[allow(dead_code)]
pub(super) fn expect(files: u64) {
    CURRENT.with_borrow(|now| {
        if let Some(now) = now {
            now.expect(files);
        }
    });
}

/// The wait for the index of files, which a list is read from. The job shows how far that is.
pub(super) struct Preparing(Option<(Arc<Progress>, Instant)>);

pub(super) fn prepare() -> Preparing {
    Preparing(CURRENT.with_borrow(|now| now.clone().map(|now| (now, Instant::now()))))
}

impl Preparing {
    pub fn reached(&self, percent: u64) {
        if let Some((progress, _)) = &self.0 {
            let percent = percent.min(99) + 1;
            progress.preparing.store(percent, Ordering::Relaxed);
        }
    }
}

impl Drop for Preparing {
    fn drop(&mut self) {
        if let Some((progress, since)) = &self.0 {
            progress.preparing.store(0, Ordering::Relaxed);
            let waited = since.elapsed().as_millis() as u64;
            progress.prepared.fetch_add(waited, Ordering::Relaxed);
        }
    }
}

/// Says that all files are read, and are now put in order.
pub(super) fn arrange() {
    CURRENT.with_borrow(|now| {
        if let Some(now) = now {
            now.arranging.store(true, Ordering::Relaxed);
        }
    });
}

pub(super) struct Job {
    pub id: u64,
    pub key: Key,
    pub listing: Listing,
    pub state: JobState,
    pub error: Option<String>,
    pub progress: Arc<Progress>,
    created: Instant,
    created_at_utc: i64,
    pub(super) ended_at_utc: Option<i64>,
    /// The time that it has worked, up to `since`.
    worked: Duration,
    since: Option<Instant>,
}

fn now_utc() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Job {
    pub fn new(id: u64, key: Key, listing: Listing, progress: Arc<Progress>) -> Self {
        Self {
            id,
            key,
            listing,
            state: JobState::Waiting,
            error: None,
            progress,
            created: Instant::now(),
            created_at_utc: now_utc(),
            ended_at_utc: None,
            worked: Duration::ZERO,
            since: None,
        }
    }

    pub fn become_state(&mut self, state: JobState) {
        if let Some(since) = self.since.take() {
            self.worked += since.elapsed();
        }
        match state {
            JobState::Running => self.since = Some(Instant::now()),
            // It begins again from the start.
            JobState::Waiting => {
                self.worked = Duration::ZERO;
                self.progress.restart();
            }
            JobState::Paused => {}
            JobState::Done | JobState::Cancelled | JobState::Failed => {
                self.ended_at_utc = Some(now_utc());
            }
        }
        self.state = state;
    }

    /// Whether it has been there for so long.
    pub fn is_older_than(&self, age: Duration) -> bool {
        self.created.elapsed() >= age
    }

    pub fn view(&self) -> ListJob {
        let worked = self.worked + self.since.map_or(Duration::ZERO, |s| s.elapsed());
        let done = self.progress.done.load(Ordering::Relaxed);
        let total = Some(self.progress.total.load(Ordering::Relaxed)).filter(|&t| t > 0);
        let active = matches!(self.state, JobState::Running | JobState::Paused);
        let preparing = self.progress.preparing.load(Ordering::Relaxed);
        // The wait for the index says nothing about the speed.
        let prepared = Duration::from_millis(self.progress.prepared.load(Ordering::Relaxed));
        let reading = worked.saturating_sub(prepared);
        let secs_left = total
            .filter(|&total| {
                active
                    && preparing == 0
                    && reading >= SPEED_AFTER
                    && done < total
                    && done >= total.div_ceil(50)
            })
            .map(|total| {
                (reading.as_secs_f64() * (total - done) as f64 / done as f64).ceil() as u64
            });
        ListJob {
            id: self.id.to_string(),
            about: self.listing.about.clone(),
            state: self.state,
            preparing: preparing.checked_sub(1).filter(|_| active),
            arranging: active && self.progress.arranging.load(Ordering::Relaxed),
            done,
            total,
            secs_left,
            worked_secs: worked.as_secs(),
            created_at_utc: self.created_at_utc,
            ended_at_utc: self.ended_at_utc,
            error: self.error.clone(),
        }
    }
}

/// A job as the page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ListJob {
    pub id: String,
    pub about: Value,
    pub state: JobState,
    /// Percent of the index of files that is made. The list is read as soon as it is there.
    /// Absent when the list does not wait for it.
    pub preparing: Option<u64>,
    /// All files are read, and are now put in order.
    pub arranging: bool,
    /// Files read so far.
    pub done: u64,
    /// The files to read. Block and hide rules can leave some of them out. Absent when only
    /// reading them tells how many there are.
    pub total: Option<u64>,
    /// By the speed so far.
    pub secs_left: Option<u64>,
    pub worked_secs: u64,
    pub created_at_utc: i64,
    pub ended_at_utc: Option<i64>,
    pub error: Option<String>,
}

impl SqliteCatalog {
    /// The jobs in the order in which they run, followed by the ended ones, the latest first.
    pub fn list_jobs(&self) -> Vec<ListJob> {
        self.aggregates.jobs()
    }

    /// What the page needs to open the list of a job again.
    pub fn list_job_request(&self, id: u64) -> Option<Value> {
        self.aggregates.job_request(id)
    }

    /// Has a job run now. The one that ran until then goes on after it. False when there is no
    /// such job any more.
    pub fn run_list_job_now(&self, id: u64) -> bool {
        self.aggregates.run_now(id)
    }

    /// Ends a job for good. Pages that show its list get the newest files only, until it is
    /// opened again.
    pub fn cancel_list_job(&self, id: u64) -> bool {
        self.aggregates.cancel_job(id)
    }

    /// Cancels an expanded branch job and any open descendant branch jobs whose `above`
    /// contains `identity`. Returns the IDs that were cancelled.
    pub fn cancel_list_jobs_for_branch(&self, identity: &str) -> Vec<u64> {
        self.aggregates.cancel_branch(identity)
    }

    pub fn auto_clear_list_jobs(&self, include_failed: bool, older_than_utc: Option<i64>) -> usize {
        self.aggregates
            .auto_clear_ended(include_failed, older_than_utc)
    }

    /// None disables immediate removal. Some indicates whether failures are included.
    pub fn set_list_jobs_immediate_clear(&self, include_failed: Option<bool>) {
        self.aggregates.set_immediate_clear(include_failed);
    }

    /// Takes an ended job off the list, or all of them. The lists stay in memory.
    pub fn clear_list_jobs(&self, id: Option<u64>) {
        self.aggregates.clear_jobs(id);
    }

    /// Lists also those jobs that end sooner than a second. For tests.
    pub fn show_quick_list_jobs(&self) {
        self.aggregates.show_jobs_after(Duration::ZERO);
    }

    pub fn list_job_switch(&self) -> Switch {
        self.aggregates.switch()
    }

    pub fn set_list_job_switch(&self, switch: Switch) -> Result<(), ContractError> {
        let json = serde_json::to_string(&Setting {
            when_another_starts: switch,
        })
        .map_err(super::repository::persistence)?;
        crate::settings::write(&self.lock()?.conn, SETTING, &json)?;
        self.aggregates.set_switch(switch);
        Ok(())
    }
}

/// The choice as it is stored.
pub(super) fn read_switch(db: &rusqlite::Connection) -> Result<Switch, ContractError> {
    let setting: Setting = crate::settings::read(db, SETTING)?.unwrap_or_default();
    Ok(setting.when_another_starts)
}

#[cfg(test)]
#[path = "list_jobs_tests.rs"]
mod tests;
