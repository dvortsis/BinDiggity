//! Stops reading the catalog for an answer that nobody waits for any more.
//!
//! Someone who switches to another list leaves the request for the last one behind. Its query
//! would go on for seconds, and keep one of the few read connections and the disk from the list
//! that they want to see now.
use super::{list_jobs::Listing, repository::persistence};
use bindiggity_contracts::ContractError;
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

/// How often a thread that waits for something else looks whether its asker has left.
pub(super) const LOOK: Duration = Duration::from_millis(25);

thread_local! {
    static CURRENT: RefCell<Option<Asker>> = const { RefCell::new(None) };
}

/// Whoever waits for an answer from the catalog.
#[derive(Clone, Debug, Default)]
pub struct Asker {
    left: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    wants: Wants,
    /// The list that is asked for, if it may go on as a job.
    listing: Option<Arc<Listing>>,
    /// The number of that job, or 0.
    job: Arc<AtomicU64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wants {
    /// A list, a count or an export, which can take long.
    #[default]
    List,
    /// Anything else that only reads.
    Lookup,
    /// Something that may change the catalog. It always finishes.
    Change,
}

impl Asker {
    pub fn new(wants: Wants) -> Self {
        Self {
            wants,
            ..Self::default()
        }
    }

    pub fn wants(&self) -> Wants {
        self.wants
    }

    /// The same one, who asks for a list that goes on as a job when it takes long.
    pub fn asking_for(self, listing: Listing) -> Self {
        Self {
            listing: Some(Arc::new(listing)),
            ..self
        }
    }

    /// The same one, whose page has its list already. What is still made for it is no job, and
    /// ends when they leave.
    pub(super) fn having_the_list(self) -> Self {
        Self {
            listing: None,
            ..self
        }
    }

    pub(super) fn listing(&self) -> Option<&Listing> {
        self.listing.as_deref()
    }

    pub(super) fn note_job(&self, id: u64) {
        self.job.store(id, Ordering::Relaxed);
    }

    /// The job that makes the list, if the list was not there at once.
    pub fn job(&self) -> Option<u64> {
        Some(self.job.load(Ordering::Relaxed)).filter(|&id| id > 0)
    }

    /// Nobody waits any more. What is read for this asker stops with an error.
    pub fn leave(&self) {
        self.left.store(true, Ordering::Relaxed);
    }

    pub(crate) fn note_cancelled(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// A cancelled listing can outlive its visible job history.
    pub fn was_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn has_left(&self) -> bool {
        self.wants != Wants::Change && self.left.load(Ordering::Relaxed)
    }

    /// The asker that this thread works for. Work passed to another thread has to take it along.
    pub fn current() -> Option<Self> {
        CURRENT.with_borrow(Clone::clone)
    }

    /// Runs `work` for `asker`. It can end after any query, unless they want a change.
    pub fn during<T>(asker: Option<Self>, work: impl FnOnce() -> T) -> T {
        struct Restore(Option<Asker>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _restore = Restore(CURRENT.replace(asker));
        work()
    }

    pub(crate) fn check(asker: Option<&Self>) -> Result<(), ContractError> {
        if asker.is_some_and(Self::has_left) {
            return Err(persistence("nobody waits for this any more"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{
        CatalogRuntimeConfig, SqliteCatalog,
        aggregate::{Held, Rank},
        browse_tests::catalog,
        repository::{PooledReader, publication},
    };
    use rusqlite::Connection;
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    const LONG: Duration = Duration::from_secs(60);
    /// Would take hours.
    const ENDLESS: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n
        WHERE i<1000000000000) SELECT count(*) FROM n";

    fn count(db: &Connection, sql: &str) -> rusqlite::Result<i64> {
        db.query_row(sql, [], |r| r.get(0))
    }

    /// Runs `work` for an asker who leaves after a moment, and returns when it has ended.
    fn left_behind<T>(work: impl FnOnce() -> T) -> T {
        let asker = Asker::default();
        std::thread::scope(|scope| {
            let leaving = asker.clone();
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                leaving.leave();
            });
            let started = Instant::now();
            let result = Asker::during(Some(asker), work);
            assert!(started.elapsed() < Duration::from_secs(20));
            result
        })
    }

    #[test]
    fn a_query_stops_when_its_asker_leaves_and_the_connection_can_be_used_again() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        let stopped = left_behind(|| count(&cat.checkout_reader().unwrap(), ENDLESS));
        assert_eq!(
            stopped.unwrap_err().sqlite_error_code(),
            Some(rusqlite::ErrorCode::OperationInterrupted)
        );
        assert!(Asker::current().is_none());
        // Long enough for the check that ended the last query, on the same connection.
        let numbers = ENDLESS.replace("1000000000000", "100000");
        assert_eq!(
            count(&cat.checkout_reader().unwrap(), &numbers).unwrap(),
            100_000
        );
    }

    #[test]
    fn an_asker_who_left_does_not_wait_for_a_connection() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        let pool = 0..CatalogRuntimeConfig::default().read_pool_size;
        let held: Vec<_> = pool.map(|_| cat.checkout_reader().unwrap()).collect();
        assert!(left_behind(|| cat.checkout_reader().is_err()));
        drop(held);
        assert_eq!(
            count(&cat.checkout_reader().unwrap(), "SELECT 1").unwrap(),
            1
        );
    }

    struct Number(i64);
    impl Held for Number {
        fn held_bytes(&self) -> usize {
            8
        }
    }

    fn endless(cat: &SqliteCatalog, wait: Duration) -> Result<bool, ContractError> {
        let meta = cat.with_reader(|db| publication(db).map_err(persistence))?;
        let found = cat.aggregates.get([7; 32], Rank::List, meta, wait, |db| {
            count(db, ENDLESS).map(Number).map_err(persistence)
        })?;
        Ok(found.is_some())
    }

    #[test]
    fn a_shared_result_is_given_up_when_the_last_asker_leaves() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        assert!(left_behind(|| endless(cat, LONG).is_err()));
        // The one that was given up ends soon, and does not get into the way of the next.
        std::thread::sleep(Duration::from_secs(1));
        let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
        let next = (cat.aggregates).get([7; 32], Rank::List, meta, LONG, |_| Ok(Number(3)));
        assert_eq!(next.unwrap().unwrap().value.0, 3);
        assert_eq!(cat.aggregates.runs(), 2);
    }

    #[test]
    fn a_shared_result_goes_on_when_its_asker_comes_right_back() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
        let ask = |wait| {
            (cat.aggregates).get([7; 32], Rank::List, meta.clone(), wait, |db| {
                std::thread::sleep(Duration::from_secs(1));
                count(db, &ENDLESS.replace("1000000000000", "100000"))
                    .map(Number)
                    .map_err(persistence)
            })
        };
        assert!(left_behind(|| ask(LONG).is_err()));
        assert_eq!(ask(LONG).unwrap().unwrap().value.0, 100_000);
        assert_eq!(cat.aggregates.runs(), 1);
    }

    /// A job that ends when it is told to, and whether it was given up before that.
    fn job(
        cat: &SqliteCatalog,
        key: u8,
        rank: Rank,
    ) -> (mpsc::Sender<()>, impl Fn() -> bool + use<'_>) {
        let (go, wait) = mpsc::channel::<()>();
        let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
        let ask = move |wait: Duration, work: Option<mpsc::Receiver<()>>| {
            let meta = meta.clone();
            let found = (cat.aggregates).get([key; 32], rank, meta, wait, move |db| {
                while work.as_ref().is_some_and(|w| {
                    w.recv_timeout(Duration::from_millis(1)) == Err(mpsc::RecvTimeoutError::Timeout)
                }) {
                    // Fails when the job is given up.
                    count(db, &ENDLESS.replace("1000000000000", "10000")).map_err(persistence)?;
                }
                Ok(Number(i64::from(key)))
            });
            found.unwrap().is_some()
        };
        assert!(!ask(Duration::ZERO, Some(wait)));
        (go, move || ask(LONG, None))
    }

    #[test]
    fn a_list_goes_on_while_other_work_waits_for_a_place() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        // Nobody waits for any of them at the moment, as between two requests of a page.
        let (one, first) = job(cat, 1, Rank::List);
        std::thread::sleep(Duration::from_millis(100));
        let (two, second) = job(cat, 2, Rank::Beside);
        let (three, third) = job(cat, 3, Rank::Beside);
        let (four, fourth) = job(cat, 4, Rank::List);
        std::thread::sleep(Duration::from_millis(700));
        for go in [one, two, three, four] {
            go.send(()).unwrap();
        }
        assert!(first() && second() && third() && fourth());
        assert_eq!(cat.aggregates.runs(), 4, "none was begun twice");
    }

    #[test]
    fn a_small_list_does_not_wait_for_large_ones() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        let (_one, _) = job(cat, 1, Rank::List);
        let (_two, _) = job(cat, 2, Rank::List);
        std::thread::sleep(Duration::from_millis(100));
        let (go, small) = job(cat, 3, Rank::Small);
        go.send(()).unwrap();
        assert!(small());
    }

    #[test]
    fn additions_make_way_for_what_is_asked_for() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        let (_extra, _) = job(cat, 1, Rank::Extra);
        std::thread::sleep(Duration::from_millis(100));
        let (go, counts) = job(cat, 2, Rank::Beside);
        go.send(()).unwrap();
        assert!(counts());
    }

    #[test]
    fn a_shared_result_goes_on_for_those_who_stay() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
        let (go, wait) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let stays = scope.spawn(|| {
                (cat.aggregates).get([7; 32], Rank::List, meta.clone(), LONG, move |_| {
                    let _ = wait.recv();
                    Ok(Number(5))
                })
            });
            while cat.aggregates.runs() == 0 {
                std::thread::yield_now();
            }
            assert!(left_behind(|| endless(cat, LONG).is_err()));
            go.send(()).unwrap();
            let found = stays.join().unwrap().unwrap().unwrap();
            assert_eq!(found.value.0, 5);
        });
        assert_eq!(cat.aggregates.runs(), 1);
    }

    /// Every connection that a request can get, in use by requests of this kind.
    fn all_taken(cat: &SqliteCatalog, wants: Wants, kept_free: usize) -> Vec<PooledReader<'_>> {
        let pool = CatalogRuntimeConfig::default().read_pool_size;
        let take = |_| Asker::during(Some(Asker::new(wants)), || cat.checkout_reader().unwrap());
        (0..pool - kept_free).map(take).collect()
    }

    #[test]
    fn requests_always_leave_a_connection_for_work_in_the_background() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        for (wants, kept_free) in [(Wants::List, 2), (Wants::Lookup, 1), (Wants::Change, 1)] {
            let slow = all_taken(cat, wants, kept_free);
            std::thread::scope(|scope| {
                let next = scope.spawn(move || {
                    Asker::during(Some(Asker::new(wants)), || drop(cat.checkout_reader()));
                });
                std::thread::sleep(Duration::from_millis(100));
                assert!(!next.is_finished(), "{wants:?}");
                // A crawl, for example, has no asker.
                count(&cat.checkout_reader().unwrap(), "SELECT 1").unwrap();
                drop(slow);
            });
        }
    }

    #[test]
    fn long_reads_for_requests_are_ended_when_pages_have_to_wait() {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        let minutes = ENDLESS.replace("1000000000000", "1000000000");
        let (ended, end) = mpsc::channel();
        let read = |asker: Option<Asker>| {
            let (ended, minutes) = (ended.clone(), minutes.clone());
            move || {
                let result = Asker::during(asker, || {
                    count(&cat.checkout_reader().unwrap(), &minutes).unwrap_err()
                });
                ended.send(result.sqlite_error_code()).unwrap();
            }
        };
        let moment = Duration::from_millis(200);
        std::thread::scope(|scope| {
            // One for work in the background, which nobody ends.
            let background = cat.checkout_reader().unwrap();
            for _ in 0..2 {
                scope.spawn(read(Some(Asker::new(Wants::Change))));
            }
            std::thread::sleep(moment);
            cat.end_long_reads(Duration::ZERO);
            end.recv_timeout(moment).expect_err("nobody has to wait");
            scope.spawn(read(Some(Asker::new(Wants::Lookup))));
            std::thread::sleep(moment);
            cat.end_long_reads(LONG);
            end.recv_timeout(moment).expect_err("none took long");
            cat.end_long_reads(Duration::ZERO);
            for _ in 0..3 {
                let code = end.recv_timeout(LONG).unwrap();
                assert_eq!(code, Some(rusqlite::ErrorCode::OperationInterrupted));
            }
            assert_eq!(count(&background, "SELECT 1").unwrap(), 1);
        });
        let pool = 0..CatalogRuntimeConfig::default().read_pool_size;
        let all: Vec<_> = pool.map(|_| cat.checkout_reader().unwrap()).collect();
        assert!(all.iter().all(|db| count(db, "SELECT 1").is_ok()));
    }
}
