use super::{
    JobState::{self, *},
    *,
};
use crate::catalog::{
    aggregate::{Held, Rank},
    asker::Asker,
    browse_tests::catalog,
    repository::{persistence, publication},
};
use rusqlite::Connection;
use std::sync::mpsc;

const LONG: Duration = Duration::from_secs(60);

struct Number(u8);
impl Held for Number {
    fn held_bytes(&self) -> usize {
        1
    }
}

fn listing(name: u8, opens: bool) -> Listing {
    Listing {
        about: json(name),
        request: json(name),
        identity: name.to_string(),
        tree: name.to_string(),
        above: Vec::new(),
        lane: name.to_string(),
        page: name.to_string(),
        opens,
        counts: false,
        pinned: false,
        whole: None,
    }
}

fn json(name: u8) -> Value {
    serde_json::json!({ "name": name })
}

/// Reads until it is told to end. A query makes it notice that it has to stop or to pause.
fn work_until(db: &Connection, end: &mpsc::Receiver<()>) -> Result<(), ContractError> {
    while end.recv_timeout(Duration::from_millis(1)) == Err(mpsc::RecvTimeoutError::Timeout) {
        db.query_row(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
             SELECT count(*) FROM n",
            [],
            |_| Ok(()),
        )
        .map_err(persistence)?;
        read(1);
    }
    Ok(())
}

/// Asks for a list, and returns whether it is there. It is made until `end` says so.
fn ask(
    cat: &SqliteCatalog,
    listing: Listing,
    wait: Duration,
    end: Option<mpsc::Receiver<()>>,
) -> bool {
    let key = [listing.identity.parse().unwrap(); 32];
    let asker = Asker::default().asking_for(listing);
    Asker::during(Some(asker), || {
        let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
        let found = (cat.aggregates).get(key, Rank::List, meta, wait, move |db| {
            if let Some(end) = &end {
                work_until(db, end)?;
            }
            Ok(Number(key[0]))
        });
        found.unwrap().is_some_and(|found| found.value.0 == key[0])
    })
}

/// Opens a list and leaves its page at once. The list is there when the sender is used.
fn open(cat: &SqliteCatalog, name: u8) -> mpsc::Sender<()> {
    let (end, wait) = mpsc::channel();
    assert!(!ask(cat, listing(name, true), Duration::ZERO, Some(wait)));
    end
}

fn states(cat: &SqliteCatalog) -> Vec<(u64, JobState)> {
    let name = |job: &ListJob| job.about["name"].as_u64().unwrap();
    (cat.list_jobs().iter())
        .map(|job| (name(job), job.state))
        .collect()
}

fn settle(cat: &SqliteCatalog, wanted: &[(u64, JobState)]) {
    let started = Instant::now();
    while states(cat) != wanted {
        assert!(
            started.elapsed() < LONG,
            "{:?} is not {wanted:?}",
            states(cat)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn id(cat: &SqliteCatalog, name: u64) -> u64 {
    let jobs = cat.list_jobs();
    let job = jobs.iter().find(|job| job.about["name"] == name).unwrap();
    job.id.parse().unwrap()
}

#[test]
fn a_job_goes_on_when_its_page_is_left_and_the_next_one_waits() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let one = open(cat, 1);
    settle(cat, &[(1, Running)]);
    let two = open(cat, 2);
    // Longer than work goes on that nobody wants.
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(states(cat), [(1, Running), (2, Waiting)]);
    one.send(()).unwrap();
    settle(cat, &[(2, Running), (1, Done)]);
    two.send(()).unwrap();
    settle(cat, &[(2, Done), (1, Done)]);
    assert!(ask(cat, listing(1, true), Duration::ZERO, None), "is kept");
    assert_eq!(cat.aggregates.runs(), 2);
}

#[test]
fn a_job_that_goes_back_into_the_queue_keeps_what_it_has_read() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    cat.set_list_job_switch(Switch::Queue).unwrap();
    let one = open(cat, 1);
    while cat.list_jobs()[0].done < 5 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let two = open(cat, 2);
    settle(cat, &[(2, Running), (1, Paused)]);
    let read = cat.list_jobs()[1].done;
    assert!(read >= 5);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(cat.list_jobs()[1].done, read, "it rests");
    two.send(()).unwrap();
    settle(cat, &[(1, Running), (2, Done)]);
    assert!(cat.list_jobs()[0].done >= read);
    one.send(()).unwrap();
    settle(cat, &[(1, Done), (2, Done)]);
    assert_eq!(cat.aggregates.runs(), 2);
}

#[test]
fn only_a_few_jobs_keep_what_they_have_read() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    cat.set_list_job_switch(Switch::Queue).unwrap();
    let mut ends = Vec::new();
    for name in 1..=4 {
        ends.push(open(cat, name));
        let running = |cat| states(cat).first() == Some(&(u64::from(name), Running));
        while !running(cat) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    settle(cat, &[(4, Running), (3, Paused), (2, Paused), (1, Waiting)]);
    for end in ends.iter().rev() {
        end.send(()).unwrap();
    }
    settle(cat, &[(1, Done), (2, Done), (3, Done), (4, Done)]);
}

#[test]
fn the_next_job_can_cancel_the_one_before() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    cat.set_list_job_switch(Switch::Cancel).unwrap();
    let _one = open(cat, 1);
    settle(cat, &[(1, Running)]);
    let two = open(cat, 2);
    settle(cat, &[(2, Running), (1, Cancelled)]);
    // A page that still shows a part of the first list asks for it again and again.
    assert!(!ask(cat, listing(1, false), Duration::ZERO, None));
    assert_eq!(states(cat), [(2, Running), (1, Cancelled)]);
    two.send(()).unwrap();
    settle(cat, &[(2, Done), (1, Cancelled)]);
    assert!(ask(cat, listing(1, true), LONG, None), "opened anew");
    assert_eq!(states(cat), [(1, Done), (2, Done)]);
}

#[test]
fn the_counts_beside_a_list_do_not_take_its_place() {
    for (switch, first) in [(Switch::Cancel, Cancelled), (Switch::Queue, Paused)] {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        cat.set_list_job_switch(switch).unwrap();
        let _one = open(cat, 1);
        settle(cat, &[(1, Running)]);
        let two = open(cat, 2);
        settle(cat, &[(2, Running), (1, first)]);
        let counts = Listing {
            counts: true,
            page: "2".into(),
            ..listing(3, true)
        };
        let (_end, wait) = mpsc::channel();
        assert!(!ask(cat, counts, Duration::ZERO, Some(wait)));
        settle(cat, &[(2, Running), (3, Waiting), (1, first)]);
        two.send(()).unwrap();
        let after = if first == Paused {
            [(3, Running), (1, Paused), (2, Done)]
        } else {
            [(3, Running), (2, Done), (1, Cancelled)]
        };
        settle(cat, &after);
    }
}

#[test]
fn a_page_that_only_asks_again_changes_no_order() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    cat.set_list_job_switch(Switch::Cancel).unwrap();
    let _one = open(cat, 1);
    settle(cat, &[(1, Running)]);
    assert!(!ask(cat, listing(2, false), Duration::ZERO, None));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(states(cat), [(1, Running), (2, Waiting)]);
}

#[test]
fn another_filter_takes_the_place_of_the_last_one() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let same_lane = |name| Listing {
        lane: "photos by sender".into(),
        ..listing(name, true)
    };
    let (_end, wait) = mpsc::channel();
    assert!(!ask(cat, same_lane(1), Duration::ZERO, Some(wait)));
    settle(cat, &[(1, Running)]);
    assert!(ask(cat, same_lane(2), LONG, None));
    assert_eq!(states(cat), [(2, Done)]);
}

/// A list inside list 1, which has the same page.
fn branch(name: u8) -> Listing {
    let tree = listing(1, true);
    Listing {
        tree: tree.tree,
        above: vec![tree.identity],
        lane: tree.lane,
        page: tree.page,
        ..listing(name, true)
    }
}

#[test]
fn a_branch_goes_before_its_tree_and_never_cancels_it() {
    for switch in [Switch::Finish, Switch::Queue, Switch::Cancel] {
        let (fx, _, _) = catalog(8);
        let cat = &fx.catalog;
        cat.set_list_job_switch(switch).unwrap();
        let one = open(cat, 1);
        settle(cat, &[(1, Running)]);
        let (two, wait) = mpsc::channel();
        assert!(!ask(cat, branch(2), Duration::ZERO, Some(wait)));
        settle(cat, &[(2, Running), (1, Paused)]);
        two.send(()).unwrap();
        settle(cat, &[(1, Running), (2, Done)]);
        one.send(()).unwrap();
        settle(cat, &[(1, Done), (2, Done)]);
        assert_eq!(cat.aggregates.runs(), 2);
    }
}

#[test]
fn branches_of_one_tree_wait_for_each_other_and_for_other_lists() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let other = open(cat, 9);
    settle(cat, &[(9, Running)]);
    let _one = open(cat, 1);
    let mut ends = Vec::new();
    for name in [2, 3] {
        let (end, wait) = mpsc::channel();
        assert!(!ask(cat, branch(name), Duration::ZERO, Some(wait)));
        ends.push(end);
    }
    settle(
        cat,
        &[(9, Running), (2, Waiting), (3, Waiting), (1, Waiting)],
    );
    // The next list cancels all others, but not the branch that stands beside it.
    cat.set_list_job_switch(Switch::Cancel).unwrap();
    assert!(!ask(cat, branch(3), Duration::ZERO, None));
    settle(
        cat,
        &[(2, Running), (3, Waiting), (1, Waiting), (9, Cancelled)],
    );
    drop(other);
}

#[test]
fn another_filter_takes_the_place_of_the_branches_too() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let (_end, wait) = mpsc::channel();
    assert!(!ask(cat, branch(2), Duration::ZERO, Some(wait)));
    settle(cat, &[(2, Running)]);
    let filtered = Listing {
        lane: branch(2).lane,
        ..listing(3, true)
    };
    assert!(ask(cat, filtered, LONG, None));
    assert_eq!(states(cat), [(3, Done)]);
}

#[test]
fn a_job_tells_how_far_the_index_is_that_it_waits_for() {
    let progress = Arc::<Progress>::default();
    let mut job = Job::new(1, [0; 32], listing(1, true), progress.clone());
    job.become_state(Running);
    progress.expect(100);
    progress.during(|| {
        let waiting = prepare();
        assert_eq!(job.view().preparing, None);
        waiting.reached(0);
        assert_eq!(job.view().preparing, Some(0));
        waiting.reached(100);
        assert_eq!(
            job.view().preparing,
            Some(99),
            "it goes on until it is over"
        );
        drop(waiting);
        assert_eq!(job.view().preparing, None);
        // A minute of waiting and four seconds of reading, in which a tenth was read.
        progress.prepared.store(60_000, Ordering::Relaxed);
        job.worked = Duration::from_secs(64);
        read(10);
    });
    assert_eq!(job.view().secs_left, Some(37), "by the speed of reading");
}

#[test]
fn the_user_can_run_a_job_now_and_cancel_one() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let one = open(cat, 1);
    settle(cat, &[(1, Running)]);
    let _two = open(cat, 2);
    let three = open(cat, 3);
    settle(cat, &[(1, Running), (2, Waiting), (3, Waiting)]);
    assert!(cat.run_list_job_now(id(cat, 3)));
    settle(cat, &[(3, Running), (1, Paused), (2, Waiting)]);
    assert!(cat.cancel_list_job(id(cat, 2)));
    assert_eq!(states(cat), [(3, Running), (1, Paused), (2, Cancelled)]);
    three.send(()).unwrap();
    one.send(()).unwrap();
    settle(cat, &[(1, Done), (3, Done), (2, Cancelled)]);
    assert!(!cat.run_list_job_now(999) && !cat.cancel_list_job(999));
    cat.clear_list_jobs(Some(id(cat, 3)));
    assert_eq!(states(cat), [(1, Done), (2, Cancelled)]);
    cat.clear_list_jobs(None);
    assert_eq!(states(cat), []);
}

#[test]
fn a_part_of_a_page_does_not_wait_for_the_jobs() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let _one = open(cat, 1);
    settle(cat, &[(1, Running)]);
    let _two = open(cat, 2);
    let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
    for rank in [Rank::List, Rank::Beside] {
        let part = (cat.aggregates).get([rank as u8 + 50; 32], rank, meta.clone(), LONG, |_| {
            Ok(Number(0))
        });
        assert!(part.unwrap().is_some());
    }
    assert_eq!(states(cat), [(1, Running), (2, Waiting)]);
}

#[test]
fn jobs_begin_again_after_the_catalog_was_replaced() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let one = open(cat, 1);
    while cat.list_jobs()[0].done < 5 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let closed = cat.aggregates.close();
    settle(cat, &[(1, Waiting)]);
    assert_eq!(cat.list_jobs()[0].done, 0);
    drop(closed);
    one.send(()).unwrap();
    settle(cat, &[(1, Done)]);
}

#[test]
fn a_job_that_fails_says_so() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let asker = Asker::default().asking_for(listing(1, true));
    let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
    let found = Asker::during(Some(asker), || {
        (cat.aggregates).get([1; 32], Rank::List, meta, LONG, |_| {
            Err::<Number, _>(ContractError::InvalidQuery("too many files".into()))
        })
    });
    assert!(found.is_err());
    let jobs = cat.list_jobs();
    assert_eq!(jobs[0].state, Failed);
    assert_eq!(jobs[0].error.as_deref(), Some("too many files"));
}

#[test]
fn the_choice_is_kept() {
    let (fx, _, _) = catalog(8);
    assert_eq!(fx.catalog.list_job_switch(), Switch::Finish);
    fx.catalog.set_list_job_switch(Switch::Queue).unwrap();
    assert_eq!(fx.catalog.list_job_switch(), Switch::Queue);
    let db = fx.catalog.checkout_reader().unwrap();
    assert_eq!(read_switch(&db).unwrap(), Switch::Queue);
}

#[test]
fn the_time_left_comes_from_the_speed_so_far() {
    let progress = Arc::new(Progress::default());
    let mut job = Job::new(1, [1; 32], listing(1, true), progress.clone());
    job.become_state(Running);
    progress.expect(1_000);
    progress.during(|| read(10));
    let long_ago =
        |job: &mut Job, secs| job.since = Instant::now().checked_sub(Duration::from_secs(secs));
    long_ago(&mut job, 10);
    assert_eq!(job.view().secs_left, None, "one percent says little");
    progress.during(|| read(240));
    long_ago(&mut job, 1);
    assert_eq!(job.view().secs_left, None, "one second says little");
    long_ago(&mut job, 10);
    let view = job.view();
    assert_eq!((view.done, view.total), (250, Some(1_000)));
    assert!((30..=31).contains(&view.secs_left.unwrap()));
    // Files that came since are read as well.
    progress.during(|| read(760));
    assert_eq!(job.view().secs_left, None);
}

#[test]
fn a_job_does_not_wait_for_the_numbers_on_its_page() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
    let part = |key: u8, rank, end: Option<mpsc::Receiver<()>>, wait| {
        let made = move |db: &Connection| {
            if let Some(end) = &end {
                work_until(db, end)?;
            }
            Ok(Number(0))
        };
        let part = (cat.aggregates).get([key; 32], rank, meta.clone(), wait, made);
        part.unwrap().is_some()
    };
    // The sizes and the counts take both places, and more sizes wait for one.
    let mut ends = Vec::new();
    for (key, rank) in [(50, Rank::List), (51, Rank::Beside), (52, Rank::List)] {
        let (end, wait) = mpsc::channel();
        assert!(!part(key, rank, Some(wait), Duration::from_millis(50)));
        ends.push(end);
    }
    let _one = open(cat, 1);
    settle(cat, &[(1, Running)]);
    assert!(part(53, Rank::Small, None, LONG), "waits for nothing");
    assert_eq!(states(cat), [(1, Running)]);
}

#[test]
fn pinned_small_polls_keep_the_job_until_explicit_reopen() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    cat.show_quick_list_jobs();
    let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
    let read = |opens, wait, end: Option<mpsc::Receiver<()>>| {
        let asker = Asker::default().asking_for(Listing {
            pinned: true,
            ..listing(2, opens)
        });
        let found = Asker::during(Some(asker.clone()), || {
            cat.aggregates
                .get([2; 32], Rank::Small, meta.clone(), wait, move |db| {
                    if let Some(end) = &end {
                        work_until(db, end)?;
                    }
                    Ok(Number(2))
                })
        });
        (found.unwrap().map(|page| page.value.0), asker.job())
    };
    let (_end, until) = mpsc::channel();
    let (page, job) = read(true, Duration::ZERO, Some(until));
    assert!(page.is_none());
    settle(cat, &[(2, Running)]);
    let job = job.unwrap();
    assert_eq!(read(false, Duration::ZERO, None), (None, Some(job)));
    assert!(cat.cancel_list_job(job));
    let runs = cat.aggregates.runs();
    assert_eq!(read(false, LONG, None), (None, Some(job)));
    assert_eq!(cat.aggregates.runs(), runs);
    let (page, reopened) = read(true, LONG, None);
    assert_eq!(page, Some(2));
    assert_ne!(reopened.unwrap(), job);
    assert_eq!(cat.aggregates.runs(), runs + 1);
}

#[test]
fn pinned_small_cancelled_just_before_success_stays_cancelled_until_reopened() {
    use std::sync::{Arc, Barrier};

    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    let meta = publication(&cat.checkout_reader().unwrap()).unwrap();
    let read = |opens, gate: Option<Arc<Barrier>>| {
        let asker = Asker::default().asking_for(Listing {
            pinned: true,
            ..listing(2, opens)
        });
        let found = Asker::during(Some(asker.clone()), || {
            cat.aggregates
                .get([2; 32], Rank::Small, meta.clone(), LONG, move |_| {
                    if let Some(gate) = &gate {
                        gate.wait();
                        gate.wait();
                    }
                    Ok(Number(2))
                })
        });
        (found.unwrap().map(|page| page.value.0), asker.job())
    };
    let job = std::thread::scope(|scope| {
        let gate = Arc::new(Barrier::new(2));
        let worker = gate.clone();
        let first = scope.spawn(|| read(true, Some(worker)));
        gate.wait();
        let job = id(cat, 2);
        let cancelled = cat.cancel_list_job(job);
        gate.wait();
        assert!(cancelled);
        assert_eq!(first.join().unwrap(), (None, Some(job)));
        job
    });
    let runs = cat.aggregates.runs();
    for _ in 0..2 {
        assert_eq!(read(false, None), (None, Some(job)));
        assert_eq!(cat.aggregates.runs(), runs);
        assert_eq!(states(cat), [(2, Cancelled)]);
    }
    let (page, reopened) = read(true, None);
    assert_eq!(page, Some(2));
    assert_ne!(reopened.unwrap(), job);
    assert_eq!(cat.aggregates.runs(), runs + 1);
}

#[test]
fn a_single_nzb_leaf_can_be_cancelled_and_reopened() {
    use crate::catalog::{AggregateWait, browse_tests::sql, threaded::ThreadNodesRequest};
    let (fx, _, _) = catalog(1200);
    let cat = &fx.catalog;
    cat.show_quick_list_jobs();
    sql(
        cat,
        "UPDATE files SET extension='nzb',content_type='nzb',display_filename='single.nzb' WHERE file_id=1;",
    );
    let req:ThreadNodesRequest=serde_json::from_value(serde_json::json!({
        "scope":{"scope":"followed_groups"},"content_type":"nzb","hide_known_incomplete":false,
        "evaluated_at_utc_secs":0,"timezone_offset_secs":0,"levels":[{"key":"extension","sort_by":"count","direction":"desc"}],
        "path":[{"key":"extension","value":"nzb"}],"leaf_sort_keys":[]
    })).unwrap();
    let read = |opens, wait| {
        let asker = Asker::default().asking_for(listing(2, opens));
        let page =
            Asker::during(Some(asker.clone()), || cat.browse_thread_nodes(&req, wait)).unwrap();
        (page, asker.job())
    };
    let end = open(cat, 1);
    let (pending, job) = read(true, AggregateWait::NONE);
    assert!(pending.pending && pending.files.is_empty());
    let job = job.unwrap();
    assert_eq!(job, id(cat, 2));
    assert!(cat.cancel_list_job(job));
    assert_eq!(read(false, AggregateWait::NONE).1, Some(job));
    drop(end);
    let wait = AggregateWait {
        small: LONG,
        large: LONG,
    };
    let mut page = read(true, wait).0;
    let start = Instant::now();
    while page.pending {
        assert!(start.elapsed() < LONG);
        page = read(false, wait).0;
    }
    assert_eq!(page.total_distinct, 1);
    assert_eq!(
        page.files[0].display_filename.as_deref(),
        Some("single.nzb")
    );
    assert!(page.next_cursor.is_none() && page.total_is_exact);
    assert!(!read(false, AggregateWait::NONE).0.pending);
    fx.cleanup();
}

#[test]
fn pinned_branch_jobs_survive_switch_cancel_and_lane_replacement_until_collapsed() {
    let (fx, _, _) = catalog(8);
    let cat = &fx.catalog;
    cat.set_list_job_switch(Switch::Cancel).unwrap();
    let parent = Listing {
        pinned: true,
        identity: "1".into(),
        tree: "tree".into(),
        above: vec![],
        lane: "lane".into(),
        page: "page".into(),
        ..listing(1, true)
    };
    let child = Listing {
        pinned: true,
        identity: "2".into(),
        tree: "tree".into(),
        above: vec!["1".into()],
        lane: "lane".into(),
        page: "page".into(),
        ..listing(2, true)
    };
    let other_lane = Listing {
        pinned: false,
        identity: "3".into(),
        tree: "other".into(),
        above: vec![],
        lane: "lane".into(),
        page: "page2".into(),
        ..listing(3, true)
    };
    let (_p_end, p_wait) = mpsc::channel();
    let (_c_end, c_wait) = mpsc::channel();
    let (_o_end, o_wait) = mpsc::channel();
    assert!(!ask(cat, parent, Duration::ZERO, Some(p_wait)));
    settle(cat, &[(1, Running)]);
    assert!(!ask(cat, child, Duration::ZERO, Some(c_wait)));
    // Opening a branch inside a running parent prioritizes the child and pauses the parent.
    settle(cat, &[(2, Running), (1, Paused)]);
    // Opening a job in the same lane under Switch::Cancel must NOT cancel pinned branch jobs.
    assert!(!ask(cat, other_lane, Duration::ZERO, Some(o_wait)));
    settle(cat, &[(2, Running), (1, Paused), (3, Waiting)]);
    // Collapsing the parent cancels both parent and open descendant.
    let cancelled = cat.cancel_list_jobs_for_branch("1");
    assert_eq!(cancelled.len(), 2);
    settle(cat, &[(3, Running), (1, Cancelled), (2, Cancelled)]);
    fx.cleanup();
}
