//! The lists that take long to make, as jobs that the user can see, reorder and cancel.
//!
//! Grouping or sorting all photos of a large newsgroup takes a while, and whoever goes on to
//! something else meanwhile may still want it. So such a list is a job: it goes on when its page
//! is left, and [`Switch`] says what becomes of it when the next one is asked for. The work
//! itself runs in [`super::aggregate`].
use super::{SqliteCatalog, aggregate::Key};
use bindiggity_contracts::{ContentType, ContractError, QueryScope};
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
    /// Names the list without its filters. Another filter takes the place of the last one, so
    /// typing one does not leave a job behind for each letter.
    pub lane: String,
    /// Names the page. The list of a page and the counts beside it do not take each other's place.
    pub page: String,
    /// The user has just opened the list. Otherwise their page asks again for one it shows.
    pub opens: bool,
    /// The list is made of counts, which otherwise only stand beside one.
    pub counts: bool,
    /// The newsgroups and the type of file, if nothing else limits the list. Then the number
    /// of its files is known before they are read.
    pub whole: Option<(QueryScope, Option<ContentType>)>,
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
}

impl Progress {
    pub fn expect(&self, files: u64) {
        self.total.store(files, Ordering::Relaxed);
    }

    pub fn restart(&self) {
        self.done.store(0, Ordering::Relaxed);
        self.arranging.store(false, Ordering::Relaxed);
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
    ended_at_utc: Option<i64>,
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
        let secs_left = total
            .filter(|&total| {
                active && worked >= SPEED_AFTER && done < total && done >= total.div_ceil(50)
            })
            .map(|total| {
                (worked.as_secs_f64() * (total - done) as f64 / done as f64).ceil() as u64
            });
        ListJob {
            id: self.id.to_string(),
            about: self.listing.about.clone(),
            state: self.state,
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
