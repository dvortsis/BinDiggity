//! Work the application starts by itself: scans of followed groups, connection tuning and the
//! end of timed pauses (`AID-013` to `AID-015`, `AID-018`).
//!
//! It runs inside the server process, so it continues when the browser or window is closed and
//! ends with the process. Scans are ordinary durable jobs, at most one per group; one that was
//! missed while the application was off runs once, however many were missed.

use crate::api::AppState;
use crate::automation::now as utc_now;
use bindiggity_contracts::{ContractError, EpochId, GroupId, JobId, ProviderEndpointId};
use bindiggity_engine::jobs::adaptive::{
    ConnectionEnvelope, EnvelopeSample, SAMPLE_INTERVAL, ScanCadence, ScanOutcome,
};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::crawl::DEFAULT_INITIAL_CRAWL_WINDOW;
use bindiggity_engine::jobs::group_crawl::{EffectiveRefresh, GroupCrawls};
use bindiggity_engine::jobs::schedule::{
    FollowedGroup, GroupReadBack, HoldReason, OpenScan, ScanTarget, ScheduleStore, UNLIMITED_PART,
    WorkSchedule,
};
use bindiggity_engine::jobs::{JobKind, JobState, JobStore};
use bindiggity_engine::nntp::{Pool, PoolLoad};
use bindiggity_engine::storage::lifecycle::{disk_is_low, room_for_history};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(5);
/// Files wait to be grouped faster than they are grouped: stop adding headers.
const MAX_WAITING_GROUPING: u64 = 4;
const SCAN_ATTEMPTS: i64 = 3;

/// Why automatic scans are not starting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanHold {
    PauseAll,
    Offline,
    /// All automatic work is switched off.
    AutomationOff,
    /// Newsgroups do not refresh by default. Those with their own setting still can.
    SwitchedOff,
    OptionalPaused,
    QuietHours,
    NoProvider,
    LowDisk,
    Backlog,
}

/// Why no older posts are read although newsgroups are scanned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OlderHold {
    SwitchedOff,
    LowDisk,
}

struct Tracked {
    job_id: JobId,
    epoch_id: EpochId,
    /// The most articles it reads.
    size: u64,
    /// Started for older posts, before the group was due for new ones.
    early: bool,
    /// The first unscanned article number when the scan was queued.
    next_article: Option<u64>,
}

struct Tuned {
    envelope: ConnectionEnvelope,
    last: PoolLoad,
    /// The scheduler's clock when `last` was read.
    read_at: Duration,
}

/// Bytes per `SAMPLE_INTERVAL`, so that a late sample does not look like a faster provider.
fn normalized_bytes(bytes: u64, window: Duration) -> u64 {
    let scaled = u128::from(bytes) * SAMPLE_INTERVAL.as_millis() / window.as_millis().max(1);
    u64::try_from(scaled).unwrap_or(u64::MAX)
}

struct Inner {
    started: Instant,
    started_utc: i64,
    scans: HashMap<ScanTarget, Tracked>,
    /// The last scan failed or was cancelled: older posts wait for the next regular scan.
    unsettled: HashSet<ScanTarget>,
    tuned: HashMap<ProviderEndpointId, Tuned>,
    next_sample: Duration,
}

pub struct Scheduler {
    state: Arc<AppState>,
    inner: Mutex<Inner>,
    /// What one crawl reads when there is no limit.
    unlimited_part: u64,
}

impl Scheduler {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            unlimited_part: UNLIMITED_PART,
            inner: Mutex::new(Inner {
                started: Instant::now(),
                started_utc: utc_now(),
                scans: HashMap::new(),
                unsettled: HashSet::new(),
                tuned: HashMap::new(),
                next_sample: Duration::ZERO,
            }),
        }
    }

    pub(crate) async fn run(self, stopping: Arc<AtomicBool>) {
        let scheduler = Arc::new(self);
        let mut last_error = String::new();
        while !stopping.load(Ordering::Acquire) {
            let tick = Arc::clone(&scheduler);
            let result = tokio::task::spawn_blocking(move || tick.tick()).await;
            let error = match result {
                Ok(Ok(())) => String::new(),
                Ok(Err(err)) => err.to_string(),
                Err(err) => err.to_string(),
            };
            if !error.is_empty() && error != last_error {
                tracing::warn!(error, "scheduler pass failed");
            }
            last_error = error;
            let wake = tokio::time::Instant::now() + TICK;
            while !stopping.load(Ordering::Acquire)
                && tokio::time::Instant::now() < wake
                && !scheduler.state.scan_now.swap(false, Ordering::AcqRel)
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }

    /// Also after a pass that panicked. What it noted is only a memory of earlier passes.
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tick(&self) -> Result<(), ContractError> {
        if self.state.catalog.is_compacting() {
            return Ok(());
        }
        let elapsed = self.inner().started.elapsed();
        self.pass(elapsed, utc_now())
    }

    /// `elapsed` is monotonic time since the start and `wall_utc` the system clock. Pauses and
    /// scan intervals follow the first, so changing the clock does not cut them short; quiet
    /// hours follow the second.
    fn pass(&self, elapsed: Duration, wall_utc: i64) -> Result<(), ContractError> {
        let mut inner = self.inner();
        let now_utc = inner.started_utc + elapsed.as_secs() as i64;
        // Read at the time that `elapsed` stands for: the catalog can keep the rest of this pass
        // waiting for seconds while a crawl writes.
        let pools = self.state.media_coordinator.pools();
        let loads: Vec<_> = pools.into_iter().map(|pool| (pool.load(), pool)).collect();
        self.end_pauses(now_utc)?;
        self.tune(&mut inner, elapsed, &loads)?;
        self.scan(&mut inner, now_utc, wall_utc)
    }

    fn end_pauses(&self, now_utc: i64) -> Result<(), ContractError> {
        let state = &self.state;
        let _changing = state.changing_schedule();
        let store = ScheduleStore(&state.catalog);
        let mut schedule = store.load()?;
        let coordinator = Coordinator(&state.catalog);
        let mut changed = false;
        if schedule.pause_all_until_utc.is_some() && !coordinator.is_paused_all()? {
            // Resumed by hand before the time was up.
            schedule.pause_all_until_utc = None;
            changed = true;
        }
        let expired = schedule.expire(now_utc);
        if !changed && !expired.any {
            return Ok(());
        }
        if expired.pause_all {
            coordinator.set_switch("pause_all", false, Some("the timed pause ended"))?;
        }
        store.save(&schedule)?;
        resume_jobs(state, &expired.resume_jobs)?;
        state.events.publish("automation_updated", json!({}));
        state.jobs_runner.notify();
        Ok(())
    }

    fn tune(
        &self,
        inner: &mut Inner,
        elapsed: Duration,
        pools: &[(PoolLoad, Arc<Pool>)],
    ) -> Result<(), ContractError> {
        let state = &self.state;
        let store = ScheduleStore(&state.catalog);
        let schedule = store.load()?;
        if schedule.fixed_connections {
            for (_, pool) in pools {
                pool.set_active_limit(pool.load().hard_cap);
            }
            inner.tuned.clear();
            return Ok(());
        }
        let known: HashSet<_> = pools.iter().map(|(_, pool)| pool.endpoint_id()).collect();
        inner.tuned.retain(|id, _| known.contains(id));
        let sample_due = elapsed >= inner.next_sample;
        if sample_due {
            inner.next_sample = elapsed + SAMPLE_INTERVAL;
        }
        let mut settled = None;
        let latency = if sample_due {
            state.media_coordinator.take_latency()
        } else {
            None
        };
        let pressure = sample_due && self.storage_hold()?.is_some();
        let mut changes = Vec::new();
        for &(load, ref pool) in pools {
            let id = pool.endpoint_id();
            let cap = load.hard_cap as u32;
            let Some(tuned) = inner.tuned.get_mut(&id) else {
                let settled = match &settled {
                    Some(settled) => settled,
                    None => settled.insert(store.load_envelopes()?),
                };
                let envelope = match settled.get(&id) {
                    Some((limit, saved_cap)) if *saved_cap == cap => {
                        ConnectionEnvelope::resume(cap, *limit)
                    }
                    _ => ConnectionEnvelope::new(cap),
                };
                pool.set_active_limit(envelope.limit() as usize);
                inner.tuned.insert(
                    id,
                    Tuned {
                        envelope,
                        last: load,
                        read_at: elapsed,
                    },
                );
                continue;
            };
            let mut change = tuned.envelope.set_hard_cap(cap);
            if sample_due && change.is_none() {
                let last = std::mem::replace(&mut tuned.last, load);
                let window = elapsed.saturating_sub(tuned.read_at);
                tuned.read_at = elapsed;
                change = tuned.envelope.observe(
                    elapsed,
                    EnvelopeSample {
                        useful_bytes: normalized_bytes(
                            load.bytes_received.saturating_sub(last.bytes_received),
                            window,
                        ),
                        completed: load
                            .completed_commands
                            .saturating_sub(last.completed_commands),
                        transient_errors: load
                            .transient_errors
                            .saturating_sub(last.transient_errors),
                        connection_limit_errors: load
                            .connect_limit_errors
                            .saturating_sub(last.connect_limit_errors),
                        // Crawls and downloads make do with the connections there are, so they
                        // report a shortage instead of waiting.
                        waiting: load.waiting as u32 + u32::from(load.shortages > last.shortages),
                        foreground_p95_ms: latency,
                        downstream_pressure: pressure,
                    },
                );
            }
            // Also restores the limit after the pool was rebuilt.
            pool.set_active_limit(tuned.envelope.limit() as usize);
            changes.extend(change.map(|change| (id, change)));
        }
        if changes.is_empty() {
            return Ok(());
        }
        store.save_envelopes(
            &inner
                .tuned
                .iter()
                .map(|(id, t)| (*id, (t.envelope.limit(), t.envelope.hard_cap())))
                .collect::<BTreeMap<_, _>>(),
        )?;
        for (id, change) in changes {
            Coordinator(&state.catalog).record_connection_change(id, change)?;
        }
        Ok(())
    }

    fn storage_hold(&self) -> Result<Option<ScanHold>, ContractError> {
        if self
            .state
            .media_coordinator
            .storage_root()
            .is_some_and(|root| disk_is_low(root.path()))
        {
            return Ok(Some(ScanHold::LowDisk));
        }
        let waiting = ScheduleStore(&self.state.catalog).waiting_grouping_jobs()?;
        Ok((waiting > MAX_WAITING_GROUPING).then_some(ScanHold::Backlog))
    }

    fn scan(&self, inner: &mut Inner, now_utc: i64, wall_utc: i64) -> Result<(), ContractError> {
        let state = &self.state;
        let store = ScheduleStore(&state.catalog);
        let groups = store.followed_groups()?;
        let storage_hold = self.storage_hold()?;
        // Someone who stops a newsgroup or changes its settings waits for this, so that no scan
        // starts from what applied before.
        let _changing = state.changing_schedule();
        let mut cadence = store.load_cadence()?;
        let cadence_before = cadence.clone();
        let mut crawls = store.load_group_crawls()?;
        let crawls_before = crawls.clone();
        let schedule = store.load()?;
        let targets: Vec<_> = groups
            .iter()
            .flat_map(targets_of)
            .filter(|t| crawls.uses(t.target.group_id, t.target.endpoint_id))
            .collect();
        let known: HashSet<_> = targets.iter().map(|t| t.target).collect();
        cadence.retain(|target, _| known.contains(target));
        for target in &known {
            cadence
                .entry(*target)
                .or_insert_with(|| ScanCadence::new(now_utc));
        }
        let plan = ScanPlan {
            auto_default: Coordinator(&state.catalog).is_switch_enabled("auto_crawl")?,
            read_back: store.load_read_back()?,
            keep_days: state.catalog.keep_days()?,
            older_fits: room_for_history(state.catalog.volume_free_bytes()?),
            schedule,
            now_utc,
        };
        self.record_finished(inner, &mut cadence, &mut crawls, &plan)?;
        crawls.keep_started(|group_id, endpoint_id| {
            known.contains(&ScanTarget {
                group_id,
                endpoint_id,
            })
        });

        let policy_hold = scan_policy_hold(state, &plan.schedule, wall_utc)?;
        let hold = policy_hold.or(storage_hold);
        // What someone starts is not held by quiet hours or by switches for automatic work.
        let started_hold = policy_hold
            .filter(|hold| {
                !matches!(
                    hold,
                    ScanHold::AutomationOff | ScanHold::OptionalPaused | ScanHold::QuietHours
                )
            })
            .or(storage_hold);
        let started = if hold.is_none() || (started_hold.is_none() && !crawls.started.is_empty()) {
            self.start_due(inner, &targets, &cadence, &crawls, &plan, hold.is_none())?
        } else {
            0
        };
        if cadence != cadence_before {
            store.save_cadence(&cadence)?;
        }
        if crawls != crawls_before {
            store.save_group_crawls(&crawls)?;
            state.events.publish("automation_updated", json!({}));
        }
        if started > 0 {
            state.jobs_runner.notify();
        }
        *state.scan_hold.lock().expect("scan hold lock") = hold;
        Ok(())
    }

    fn record_finished(
        &self,
        inner: &mut Inner,
        cadence: &mut BTreeMap<ScanTarget, ScanCadence>,
        crawls: &mut GroupCrawls,
        plan: &ScanPlan,
    ) -> Result<(), ContractError> {
        let catalog = &self.state.catalog;
        let now_utc = plan.now_utc;
        let mut finished = Vec::new();
        for (target, scan) in &inner.scans {
            let outcome = match JobStore(catalog).get(scan.job_id)?.map(|job| job.state) {
                Some(JobState::Queued | JobState::Running | JobState::Paused) => continue,
                Some(JobState::Succeeded) => {
                    let next = catalog.next_new_crawl_start(scan.epoch_id)?;
                    ScanOutcome::Completed {
                        new_articles: match (scan.next_article, next) {
                            // A scan that skipped ahead did not read what it skipped.
                            (Some(before), Some(after)) => {
                                after.saturating_sub(before).min(scan.size)
                            }
                            // The first scan of a group: something arrived if anything was read.
                            (None, Some(_)) => 1,
                            (_, None) => 0,
                        },
                    }
                }
                Some(JobState::Failed) => ScanOutcome::Failed,
                Some(JobState::Cancelled) | None => ScanOutcome::Interrupted,
            };
            finished.push((*target, scan.early, scan.epoch_id, outcome));
        }
        for (target, early, epoch, outcome) in finished {
            inner.scans.remove(&target);
            let completed = matches!(outcome, ScanOutcome::Completed { .. });
            if completed {
                inner.unsettled.remove(&target);
            } else {
                inner.unsettled.insert(target);
            }
            // A newsgroup that refreshes by itself goes on without having been started.
            let refresh = crawls.refresh(target.group_id, &plan.schedule, plan.auto_default);
            let more = completed
                && !refresh.auto_refresh
                && refresh.read_older
                && plan.read_back.get(&epoch).is_none_or(|read| {
                    let limited = refresh.headers_per_refresh.is_some();
                    read.next_due_utc(plan.kept(target.group_id), limited)
                        .is_some()
                });
            crawls.provider_read(target.group_id, target.endpoint_id, more);
            if let Some(cadence) = cadence.get_mut(&target) {
                match outcome {
                    ScanOutcome::Completed { new_articles } if early => {
                        cadence.record_early(now_utc, new_articles);
                    }
                    _ => cadence.record(now_utc, outcome),
                }
            }
        }
        Ok(())
    }

    /// Queues what is due. Without `automatic`, only crawls that someone started.
    fn start_due(
        &self,
        inner: &mut Inner,
        targets: &[Source],
        cadence: &BTreeMap<ScanTarget, ScanCadence>,
        crawls: &GroupCrawls,
        plan: &ScanPlan,
        automatic: bool,
    ) -> Result<usize, ContractError> {
        let state = &self.state;
        let store = ScheduleStore(&state.catalog);
        let now_utc = plan.now_utc;
        // Nothing new is queued for a provider that cannot be reached, or that failed just now.
        let held = state.jobs_runner.held_now();
        let pools = state.media_coordinator.background_pools();
        let pools: Vec<_> = (pools.iter().map(|pool| pool.endpoint_id()))
            .filter(|id| !held.providers.contains(id))
            .collect();
        // Due for new posts, or for the next part of the older ones.
        let mut turns: BTreeMap<GroupId, Turn> = BTreeMap::new();
        for source in targets {
            let target = source.target;
            let id = target.group_id;
            if inner.scans.contains_key(&target)
                || !pools.contains(&target.endpoint_id)
                || plan.schedule.group_paused(id, now_utc)
            {
                continue;
            }
            let Some(cadence) = cadence.get(&target) else {
                continue;
            };
            let refresh = crawls.refresh(id, &plan.schedule, plan.auto_default);
            let started = crawls.started.get(&id);
            let first = started.is_some_and(|s| s.first.contains(&target.endpoint_id));
            let more = started.is_some_and(|s| s.more.contains(&target.endpoint_id));
            let regular = automatic && refresh.auto_refresh;
            if !(regular || first || more) {
                continue;
            }
            let limited = refresh.headers_per_refresh.is_some();
            let read_older = refresh.read_older && plan.older_fits;
            let read = source.epoch.and_then(|epoch| plan.read_back.get(&epoch));
            let older = match read {
                _ if !read_older || inner.unsettled.contains(&target) => None,
                Some(read) if read.is_due(plan.kept(id), limited, now_utc) => {
                    read.next_due_utc(plan.kept(id), limited)
                }
                Some(_) => None,
                // Another group was reading older posts when this one was first scanned.
                None => cadence.last_completed_utc,
            };
            let new = if first {
                Some(0)
            } else {
                (regular && cadence.is_due(now_utc)).then_some(cadence.next_due_utc)
            };
            let Some(since) = new.into_iter().chain(older).min() else {
                continue;
            };
            let wants_older =
                read_older && read.is_none_or(|read| read.wants_older(plan.kept(id), now_utc));
            let turn = turns.entry(id).or_insert_with(|| Turn {
                group_id: id,
                rank: crawls.rank(id),
                kind: Due::Older,
                since,
                refresh,
                parts: Vec::new(),
            });
            let kind = match new {
                Some(_) if first => Due::Started,
                Some(_) => Due::New,
                None => Due::Older,
            };
            turn.kind = turn.kind.min(kind);
            turn.since = turn.since.min(since);
            turn.parts.push(Part {
                source,
                new: new.is_some(),
                wants_older,
                since,
            });
        }
        if turns.is_empty() {
            return Ok(0);
        }

        // Newsgroups that are being crawled, by whatever queued it.
        let mut open = HashSet::new();
        let mut reading_older = HashSet::new();
        // Scans from before a restart, which are followed from now on.
        let mut unfinished = HashSet::new();
        // Whoever pauses a crawl wants to go on with that one. Another would read the same posts
        // and still be at it when the first is resumed.
        let mut paused_by_hand = HashSet::new();
        for scan in store.open_scans()? {
            if scan.paused && !scan.automatic {
                paused_by_hand.extend(scan.group_id);
            }
            if let (true, Some(group_id), Some(endpoint_id)) =
                (scan.automatic, scan.group_id, scan.endpoint_id)
            {
                unfinished.insert(ScanTarget {
                    group_id,
                    endpoint_id,
                });
            }
            let Some(group_id) = scan.group_id.filter(|_| !scan.paused) else {
                continue;
            };
            // What waits for a lost provider keeps no place, and its newsgroup can be crawled
            // from another provider meanwhile.
            let waits = held.jobs.contains(&scan.job_id)
                || (scan.endpoint_id).is_some_and(|id| held.providers.contains(&id));
            if scan.running || !waits {
                open.insert(group_id);
                if scan.older || scan.history {
                    reading_older.insert(group_id);
                }
            }
        }
        let places = plan.schedule.groups_at_once;
        let mut turns: Vec<_> = turns.into_values().collect();
        // Who may go on to older posts is decided on its own. A newsgroup that comes later reads
        // its new posts in between and is done with them quickly.
        turns.sort_by_key(|turn| (turn.rank, turn.since));
        for turn in &turns {
            if reading_older.len() < places && turn.parts.iter().any(|part| part.wants_older) {
                reading_older.insert(turn.group_id);
            }
        }
        // A manual Start goes first. Otherwise explicit order wins even when the
        // earlier group is continuing history and a later one has new posts.
        turns.sort_by_key(|turn| (turn.kind != Due::Started, turn.rank, turn.kind, turn.since));
        let mut queued = 0;
        for turn in turns {
            let group_id = turn.group_id;
            let older = reading_older.contains(&group_id);
            let begun = |part: &&Part<'_>| unfinished.contains(&part.source.target);
            let next = if let Some(begun) = turn.parts.iter().find(begun) {
                Some(begun)
            } else if open.contains(&group_id)
                || open.len() >= places
                || turn.kind != Due::Started && paused_by_hand.contains(&group_id)
            {
                // One job at a time. The next provider's turn comes when it has ended.
                None
            } else {
                // New posts first, and of equals the provider that has waited longest.
                (turn.parts.iter())
                    .filter(|part| part.new || part.wants_older && older)
                    .min_by_key(|part| (!part.new, part.since))
            };
            let Some(part) = next else {
                continue;
            };
            let source = part.source;
            let endpoint = source.target.endpoint_id;
            let older = part.wants_older && older;
            // Only the first crawl at a provider has to write here, and wait for that.
            let epoch_id = match source.epoch {
                Some(epoch) => epoch,
                None => {
                    let ensure = state.catalog.ensure_followed_newsgroup(
                        endpoint,
                        source.group_name,
                        true,
                    )?;
                    ensure.1
                }
            };
            let size = turn
                .refresh
                .headers_per_refresh
                .unwrap_or(self.unlimited_part);
            let next_article = state.catalog.next_new_crawl_start(epoch_id)?;
            let request = json!({
                "group_id": group_id,
                "epoch_id": epoch_id,
                "group_name": source.group_name,
                "direction": "forward",
                // Read on its own for a new group, or when the last scan is hopelessly far behind.
                "initial_window": DEFAULT_INITIAL_CRAWL_WINDOW.min(size),
                "max_articles": size,
                "then_older": older,
            });
            let job_id = JobStore(&state.catalog).enqueue(
                JobKind::HeaderCrawl,
                &request.to_string(),
                Some(&ScheduleStore::auto_scan_key(source.target)),
                SCAN_ATTEMPTS,
            )?;
            inner.scans.insert(
                source.target,
                Tracked {
                    job_id,
                    epoch_id,
                    size,
                    early: !part.new,
                    next_article,
                },
            );
            open.insert(group_id);
            queued += 1;
            state
                .events
                .publish("job_updated", json!({"job_id":job_id,"state":"queued"}));
        }
        Ok(queued)
    }
}

/// A newsgroup at one provider, with the active numbering when there is one.
struct Source<'a> {
    target: ScanTarget,
    epoch: Option<EpochId>,
    group_name: &'a str,
}

fn targets_of(group: &FollowedGroup) -> impl Iterator<Item = Source<'_>> {
    group.sources.iter().map(|&(endpoint_id, epoch)| Source {
        target: ScanTarget {
            group_id: group.group_id,
            endpoint_id,
        },
        epoch,
        group_name: &group.group_name,
    })
}

/// What a newsgroup is due for, in the order in which that is crawled.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Due {
    /// Someone started it.
    Started,
    New,
    Older,
}

/// One provider's part of a turn.
struct Part<'a> {
    source: &'a Source<'a>,
    /// Due for new posts.
    new: bool,
    wants_older: bool,
    /// When it became due.
    since: i64,
}

/// A newsgroup that is due, with all of its providers that are.
struct Turn<'a> {
    group_id: GroupId,
    rank: usize,
    kind: Due,
    since: i64,
    refresh: EffectiveRefresh,
    parts: Vec<Part<'a>>,
}

/// What one pass goes by.
struct ScanPlan {
    schedule: WorkSchedule,
    /// Whether newsgroups without their own setting refresh by themselves.
    auto_default: bool,
    read_back: BTreeMap<EpochId, GroupReadBack>,
    keep_days: BTreeMap<GroupId, u32>,
    /// The drive has room for older posts.
    older_fits: bool,
    now_utc: i64,
}

impl ScanPlan {
    fn kept(&self, group: GroupId) -> Option<u32> {
        self.keep_days.get(&group).copied()
    }
}

/// The settings that stop all automatic scans, without looking at the disk or the backlog.
fn scan_policy_hold(
    state: &AppState,
    schedule: &WorkSchedule,
    wall_utc: i64,
) -> Result<Option<ScanHold>, ContractError> {
    let coordinator = Coordinator(&state.catalog);
    Ok(if coordinator.is_paused_all()? {
        Some(ScanHold::PauseAll)
    } else if coordinator.is_offline()? {
        Some(ScanHold::Offline)
    } else if !coordinator.is_switch_enabled("optional_automation")? {
        Some(ScanHold::AutomationOff)
    } else if let Some(hold) = schedule.optional_hold(wall_utc) {
        Some(match hold {
            HoldReason::OptionalPaused => ScanHold::OptionalPaused,
            HoldReason::QuietHours => ScanHold::QuietHours,
        })
    } else if state.media_coordinator.background_pools().is_empty() {
        Some(ScanHold::NoProvider)
    } else {
        None
    })
}

/// What stops scans from going on to older posts by default, beyond what stops the scans.
pub(crate) fn older_hold(
    state: &AppState,
    schedule: &WorkSchedule,
) -> Result<Option<OlderHold>, ContractError> {
    Ok(if !schedule.read_older {
        Some(OlderHold::SwitchedOff)
    } else if !room_for_history(state.catalog.volume_free_bytes()?) {
        Some(OlderHold::LowDisk)
    } else {
        None
    })
}

/// What stops automatic scans now, for display. A full disk or a backlog comes from the last pass.
pub(crate) fn current_scan_hold(state: &AppState) -> Result<Option<ScanHold>, ContractError> {
    let schedule = ScheduleStore(&state.catalog).load()?;
    if let Some(hold) = scan_policy_hold(state, &schedule, utc_now())? {
        return Ok(Some(hold));
    }
    let last = *state.scan_hold.lock().expect("scan hold lock");
    if let Some(hold @ (ScanHold::LowDisk | ScanHold::Backlog)) = last {
        return Ok(Some(hold));
    }
    let on = Coordinator(&state.catalog).is_switch_enabled("auto_crawl")?;
    Ok((!on).then_some(ScanHold::SwitchedOff))
}

/// Pauses every unfinished scan that `matches` and returns those that were not paused already.
pub(crate) fn pause_scans(
    state: &AppState,
    matches: impl Fn(&OpenScan) -> bool,
) -> Result<Vec<JobId>, ContractError> {
    let mut paused = Vec::new();
    for scan in ScheduleStore(&state.catalog).open_scans()? {
        if !scan.paused && matches(&scan) && state.jobs_runner.pause_job(scan.job_id)? {
            paused.push(scan.job_id);
            state.events.publish(
                "job_updated",
                json!({"job_id":scan.job_id,"state":"paused"}),
            );
        }
    }
    Ok(paused)
}

/// Ends the automatic scans that `matches`. What they have read is kept.
pub(crate) fn cancel_automatic_scans(
    state: &AppState,
    matches: impl Fn(&OpenScan) -> bool,
) -> Result<(), ContractError> {
    for scan in ScheduleStore(&state.catalog).open_scans()? {
        if scan.automatic && matches(&scan) && state.jobs_runner.cancel_job(scan.job_id)? {
            state.events.publish(
                "job_updated",
                json!({"job_id":scan.job_id,"state":"cancelled"}),
            );
        }
    }
    Ok(())
}

/// Puts running crawls back in the queue when more newsgroups are crawled than there are places
/// for. The first in the crawl order stay, and of equals those that were started first.
pub(crate) fn give_back_places(
    state: &AppState,
    crawls: &GroupCrawls,
    places: usize,
) -> Result<(), ContractError> {
    let running: Vec<_> = ScheduleStore(&state.catalog)
        .open_scans()?
        .into_iter()
        .filter(|scan| scan.running)
        .collect();
    let mut groups: Vec<_> = running.iter().map(|scan| scan.group_id).collect();
    groups.sort_by_key(|group| group.map_or(usize::MAX, |id| crawls.rank(id)));
    let mut seen = HashSet::new();
    groups.retain(|group| seen.insert(*group));
    let over: HashSet<_> = groups.into_iter().skip(places).collect();
    for scan in running {
        if over.contains(&scan.group_id) && state.jobs_runner.pause_job(scan.job_id)? {
            resume_jobs(state, &[scan.job_id])?;
        }
    }
    Ok(())
}

pub(crate) fn resume_jobs(state: &AppState, jobs: &[JobId]) -> Result<(), ContractError> {
    for &id in jobs {
        if JobStore(&state.catalog).resume(id)? {
            state
                .events
                .publish("job_updated", json!({"job_id":id,"state":"queued"}));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::CrawlWait;
    use crate::{AuthManager, DeploymentMode, EventBus, MediaRegistry};
    use bindiggity_engine::catalog::SqliteCatalog;
    use bindiggity_engine::jobs::adaptive::CADENCE_START_SECS;
    use bindiggity_engine::jobs::crawl::{Reached, ReadBack};
    use bindiggity_engine::jobs::group_crawl::GroupRefresh;
    use bindiggity_engine::jobs::schedule::{
        DEFAULT_HEADERS_PER_REFRESH, HeaderLimit, Pause, QuietHours,
    };
    use bindiggity_engine::nntp::{Endpoint, Pool};
    use std::num::NonZeroUsize;

    struct Fixture {
        scheduler: Scheduler,
        group: GroupId,
        endpoint: ProviderEndpointId,
        dir: std::path::PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn pool(id: ProviderEndpointId, connections: usize) -> Arc<Pool> {
        let endpoint = Endpoint {
            id,
            host: "127.0.0.1".into(),
            port: 9,
            server_name: "localhost".into(),
            roots: rustls::RootCertStore::empty(),
            credentials: None,
            compress: false,
        };
        Arc::new(Pool::new(endpoint, NonZeroUsize::new(connections).unwrap()).unwrap())
    }

    fn fixture() -> Fixture {
        let dir = std::env::temp_dir().join(format!("bindiggity_sched_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = Arc::new(SqliteCatalog::open(&dir.join("catalog.sqlite")).unwrap());
        let (endpoint, group, _) = catalog
            .ensure_provider_group_epoch("Example", "news.example.com", 563, "alt.binaries.test")
            .unwrap();
        catalog
            .ensure_followed_newsgroup(endpoint, "alt.binaries.test", true)
            .unwrap();
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1".into(),
            expected_origin: "http://127.0.0.1:1".into(),
            bootstrap_nonce: crate::random_256bit_hex(),
        });
        let state = AppState::new(catalog, auth, EventBus::new(16), MediaRegistry::new()).unwrap();
        state
            .media_coordinator
            .replace_pools(vec![pool(endpoint, 4)]);
        Fixture {
            scheduler: Scheduler::new(state),
            group,
            endpoint,
            dir,
        }
    }

    impl Fixture {
        fn state(&self) -> &AppState {
            &self.scheduler.state
        }
        fn store(&self) -> ScheduleStore<'_> {
            ScheduleStore(&self.state().catalog)
        }
        fn pass(&self, seconds: u64) {
            self.pass_at(seconds, self.base() + seconds as i64);
        }
        fn pass_at(&self, seconds: u64, wall: i64) {
            self.scheduler
                .pass(Duration::from_secs(seconds), wall)
                .unwrap();
        }
        fn target(&self) -> ScanTarget {
            ScanTarget {
                group_id: self.group,
                endpoint_id: self.endpoint,
            }
        }
        fn epoch(&self) -> EpochId {
            let catalog = &self.state().catalog;
            catalog
                .active_epoch(self.endpoint, "alt.binaries.test")
                .unwrap()
                .unwrap()
        }
        fn base(&self) -> i64 {
            self.scheduler.inner.lock().unwrap().started_utc
        }
        fn scans(&self) -> Vec<bindiggity_engine::jobs::DurableJob> {
            JobStore(&self.state().catalog).list().unwrap()
        }
        fn finish(&self, end: u64) {
            self.finish_as(end, Reached::Start, 0);
        }
        /// Ends the next scan as the worker does, with older posts read up to `reached`.
        fn finish_as(&self, end: u64, reached: Reached, seconds: u64) {
            let job = JobStore(&self.state().catalog)
                .claim_next()
                .unwrap()
                .unwrap();
            let epoch = serde_json::from_str::<serde_json::Value>(&job.payload_json).unwrap();
            let older = epoch["then_older"] == json!(true);
            let epoch: EpochId = serde_json::from_value(epoch["epoch_id"].clone()).unwrap();
            if older {
                let read = GroupReadBack {
                    epoch_id: epoch,
                    progress: ReadBack {
                        reached,
                        ..Default::default()
                    },
                    keep_days: None,
                    updated_utc: self.base() + seconds as i64,
                };
                self.store().record_read_back(read).unwrap();
            }
            if end > 0 {
                self.state()
                    .catalog
                    .ingest_crawl_batch(epoch, 1, end, "processed", &[])
                    .unwrap();
            }
            assert!(
                JobStore(&self.state().catalog)
                    .complete(job.job_id)
                    .unwrap()
            );
        }
    }

    #[test]
    fn a_followed_group_is_scanned_once_per_interval() {
        let f = fixture();
        f.pass(0);
        f.pass(5);
        assert_eq!(f.scans().len(), 1, "one scan while the first is unfinished");
        f.finish(100);
        f.pass(10);
        assert_eq!(f.scans().len(), 1);
        let cadence = f.store().load_cadence().unwrap()[&f.target()].clone();
        assert_eq!(cadence.last_new_articles, Some(1));
        f.pass(10 + CADENCE_START_SECS as u64 - 1);
        assert_eq!(f.scans().len(), 1);
        f.pass(10 + CADENCE_START_SECS as u64);
        assert_eq!(f.scans().len(), 2);
        f.finish(140);
        f.pass(20 + CADENCE_START_SECS as u64);
        let cadence = f.store().load_cadence().unwrap()[&f.target()].clone();
        assert_eq!(cadence.last_new_articles, Some(40));
    }

    #[test]
    fn every_automatic_scan_is_bounded() {
        let f = fixture();
        let request = |job: &bindiggity_engine::jobs::DurableJob| {
            serde_json::from_str::<serde_json::Value>(&job.payload_json).unwrap()
        };
        f.pass(0);
        f.finish(100);
        f.pass(10);
        f.pass(10 + CADENCE_START_SECS as u64);
        let scans = f.scans();
        assert_eq!(scans.len(), 2);
        for scan in scans.iter().map(request) {
            assert_eq!(scan["max_articles"], json!(DEFAULT_HEADERS_PER_REFRESH));
            assert_eq!(scan["initial_window"], json!(50_000));
            // Only a person can ask for a whole group or confirm a very large crawl.
            for key in ["backfill", "confirmed_headers", "range_start", "range_end"] {
                assert!(scan.get(key).is_none(), "{key}");
            }
        }
    }

    impl Fixture {
        fn finish_reading(&self, reached: Reached, seconds: u64) {
            self.finish_as(100, reached, seconds);
        }
        fn last_request(&self) -> serde_json::Value {
            let scans = self.scans();
            let last = scans.iter().max_by_key(|job| job.job_id).unwrap();
            serde_json::from_str(&last.payload_json).unwrap()
        }
        fn set_limit(&self, headers_per_refresh: Option<u64>) {
            let schedule = WorkSchedule {
                headers_per_refresh,
                ..Default::default()
            };
            self.store().save(&schedule).unwrap();
        }
    }

    #[test]
    fn without_a_limit_one_part_follows_another_until_the_group_is_covered() {
        let f = fixture();
        f.set_limit(None);
        f.pass(0);
        assert_eq!(f.last_request()["max_articles"], json!(UNLIMITED_PART));
        assert_eq!(f.last_request()["then_older"], json!(true));
        for part in 2..5 {
            f.finish_reading(Reached::More, part);
            f.pass(part);
            assert_eq!(f.scans().len() as u64, part);
        }
        // Then only the regular scans go on.
        f.finish_reading(Reached::Start, 10);
        f.pass(10);
        f.pass(100);
        assert_eq!(f.scans().len(), 4);
        f.pass(10 + CADENCE_START_SECS as u64);
        assert_eq!(f.scans().len(), 5);
    }

    #[test]
    fn a_limit_applies_to_each_refresh_and_a_cancelled_one_does_not_restart_at_once() {
        let f = fixture();
        f.set_limit(Some(20_000));
        f.pass(0);
        assert_eq!(f.last_request()["max_articles"], json!(20_000));
        assert_eq!(f.last_request()["initial_window"], json!(20_000));
        f.finish_reading(Reached::More, 1);
        f.pass(1);
        f.pass(300);
        assert_eq!(f.scans().len(), 1, "refreshes keep their distance");
        f.pass(301);
        assert_eq!(f.scans().len(), 2);
        let open = f.store().open_scans().unwrap();
        assert!(open[0].older && open[0].automatic && !open[0].history);
        assert!(JobStore(&f.state().catalog).cancel(open[0].job_id).unwrap());
        f.pass(305);
        f.pass(320);
        assert_eq!(f.scans().len(), 2);
        // The next regular scan carries on, also after a restart.
        f.pass(305 + CADENCE_START_SECS as u64);
        assert_eq!(f.scans().len(), 3);
        assert_eq!(f.last_request()["then_older"], json!(true));
    }

    impl Fixture {
        fn set_places(&self, groups_at_once: usize) {
            let mut schedule = self.store().load().unwrap();
            schedule.groups_at_once = groups_at_once;
            self.store().save(&schedule).unwrap();
        }
        /// The groups of the unfinished scans, and whether each reads older posts.
        fn open(&self) -> Vec<(GroupId, bool)> {
            let open = self.store().open_scans().unwrap();
            open.iter()
                .filter(|scan| !scan.paused)
                .map(|scan| (scan.group_id.unwrap(), scan.older))
                .collect()
        }
    }

    #[test]
    fn starting_or_stopping_one_group_leaves_the_others_as_they_are() {
        let f = fixture();
        f.set_limit(None);
        let two = f.follow("alt.binaries.two");
        f.pass(0);
        // Side by side, each on to its older posts.
        assert_eq!(f.open(), [(f.group, true), (two, true)]);
        let three = f.follow("alt.binaries.three");
        f.change_groups(|crawls| crawls.start(three, [f.endpoint].into()));
        f.pass(1);
        assert_eq!(f.open(), [(f.group, true), (two, true), (three, true)]);
        assert_eq!(
            pause_scans(f.state(), |scan| scan.group_id == Some(two))
                .unwrap()
                .len(),
            1
        );
        f.pass(2);
        assert_eq!(f.open(), [(f.group, true), (three, true)]);
    }

    #[test]
    fn groups_beyond_the_chosen_number_take_turns() {
        let f = fixture();
        f.set_limit(None);
        f.set_places(1);
        let two = f.follow("alt.binaries.two");
        f.pass(0);
        assert_eq!(f.open(), [(f.group, true)]);
        for (turn, group) in [two, f.group, two, f.group].into_iter().enumerate() {
            let seconds = turn as u64 + 1;
            f.finish_reading(Reached::More, seconds);
            f.pass(seconds);
            assert_eq!(f.open(), [(group, true)], "turn {turn}");
        }
        // With an order the first one goes on while it has work due.
        f.change_groups(|crawls| crawls.order = vec![f.group, two]);
        f.finish_reading(Reached::More, 10);
        f.pass(10);
        assert_eq!(f.open(), [(f.group, true)]);
        let later = 20 + CADENCE_START_SECS as u64;
        f.finish_reading(Reached::Start, 11);
        f.pass(11);
        assert_eq!(f.open(), [(two, true)]);
        f.finish_reading(Reached::More, later);
        f.pass(later);
        assert_eq!(f.open(), [(f.group, true)]);
    }

    #[test]
    fn a_group_with_two_providers_gives_up_its_place_when_another_waits() {
        let f = fixture();
        let catalog = &f.state().catalog;
        let second = catalog
            .ensure_provider_group_epoch("Second", "news.example.net", 563, "alt.binaries.test")
            .unwrap()
            .0;
        f.state()
            .media_coordinator
            .replace_pools(vec![pool(f.endpoint, 4), pool(second, 4)]);
        f.set_limit(None);
        f.set_places(1);
        f.pass(0);
        assert_eq!(f.open(), [(f.group, true)]);
        let two = f.follow("alt.binaries.two");
        f.pass(1);
        f.finish_reading(Reached::More, 2);
        f.pass(2);
        assert_eq!(
            f.open(),
            [(f.group, true)],
            "its other provider has waited longest"
        );
        f.finish_reading(Reached::More, 3);
        f.pass(3);
        assert_eq!(f.open(), [(two, true)], "older posts come after that");
    }

    #[test]
    fn a_lost_provider_keeps_no_place_and_gets_no_new_crawls() {
        let f = fixture();
        f.set_places(1);
        f.pass(0);
        f.follow("alt.binaries.two");
        let (second, three, _) = f
            .state()
            .catalog
            .ensure_provider_group_epoch("Second", "news.example.net", 563, "alt.binaries.three")
            .unwrap();
        f.state()
            .catalog
            .ensure_followed_newsgroup(second, "alt.binaries.three", true)
            .unwrap();
        let lost = pool(f.endpoint, 4);
        f.state()
            .media_coordinator
            .replace_pools(vec![lost.clone(), pool(second, 4)]);
        f.pass(1);
        assert_eq!(f.open(), [(f.group, true)], "the only place is taken");
        // Nothing listens there.
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(lost.probe()).unwrap_err();
        f.pass(2);
        assert_eq!(f.open(), [(f.group, true), (three, true)]);
    }

    #[test]
    fn a_crawl_that_waits_for_a_lost_provider_leaves_its_group_to_the_other() {
        let f = fixture();
        let second = (f.state().catalog)
            .ensure_provider_group_epoch("Second", "news.example.net", 563, "alt.binaries.test")
            .unwrap()
            .0;
        let lost = pool(f.endpoint, 4);
        f.state()
            .media_coordinator
            .replace_pools(vec![lost.clone(), pool(second, 4)]);
        f.pass(0);
        let endpoints = || {
            let open = f.store().open_scans().unwrap();
            Vec::from_iter(open.iter().map(|scan| scan.endpoint_id.unwrap()))
        };
        assert_eq!(endpoints(), [f.endpoint]);
        // Nothing listens there.
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(lost.probe()).unwrap_err();
        f.pass(1);
        assert_eq!(endpoints(), [f.endpoint, second]);
    }

    #[test]
    fn a_group_is_crawled_only_from_the_accounts_chosen_for_it() {
        let f = fixture();
        let catalog = &f.state().catalog;
        let second = catalog
            .ensure_provider_group_epoch("Second", "news.example.net", 563, "alt.binaries.test")
            .unwrap()
            .0;
        f.state()
            .media_coordinator
            .replace_pools(vec![pool(f.endpoint, 4), pool(second, 4)]);
        f.change_groups(|crawls| {
            let own = GroupRefresh {
                providers: Some([second].into()),
                ..Default::default()
            };
            crawls.settings.insert(f.group, own);
        });
        f.pass(0);
        let open = f.store().open_scans().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].endpoint_id, Some(second));
    }

    #[test]
    fn with_fewer_places_the_last_groups_go_back_to_the_queue() {
        let f = fixture();
        let two = f.follow("alt.binaries.two");
        f.pass(0);
        let jobs = JobStore(&f.state().catalog);
        assert!(jobs.claim_next().unwrap().is_some() && jobs.claim_next().unwrap().is_some());
        let crawls = GroupCrawls {
            order: vec![two, f.group],
            ..Default::default()
        };
        give_back_places(f.state(), &crawls, 1).unwrap();
        let scans = f.store().open_scans().unwrap();
        let running: Vec<_> = scans.iter().filter(|s| s.running).collect();
        assert_eq!((scans.len(), running.len()), (2, 1));
        assert_eq!(running[0].group_id, Some(two));
        assert!(scans.iter().all(|scan| !scan.paused));
        // It waits there until there is a place for it.
        let waiting = jobs.crawls_without_a_place(1, &[]).unwrap();
        assert_eq!(waiting.len(), 1);
        assert!(jobs.crawls_without_a_place(2, &[]).unwrap().is_empty());
    }

    #[test]
    fn switching_older_posts_off_ends_the_scans_that_read_them() {
        let f = fixture();
        f.pass(0);
        assert_eq!(f.open(), [(f.group, true)]);
        cancel_automatic_scans(f.state(), |scan| scan.older).unwrap();
        assert!(f.open().is_empty());
        f.pass(2);
        assert!(f.open().is_empty());
        let g = fixture();
        g.store()
            .save(&WorkSchedule {
                read_older: false,
                ..Default::default()
            })
            .unwrap();
        g.pass(0);
        assert_eq!(g.last_request()["then_older"], json!(false));
        g.finish_reading(Reached::More, 1);
        g.pass(1);
        g.pass(301);
        assert_eq!(g.scans().len(), 1);
    }

    impl Fixture {
        fn follow(&self, name: &str) -> GroupId {
            self.state()
                .catalog
                .ensure_followed_newsgroup(self.endpoint, name, true)
                .unwrap()
                .0
        }
        fn change_groups(&self, edit: impl FnOnce(&mut GroupCrawls)) {
            let mut crawls = self.store().load_group_crawls().unwrap();
            edit(&mut crawls);
            self.store().save_group_crawls(&crawls).unwrap();
        }
        fn started(&self) -> bool {
            !self.store().load_group_crawls().unwrap().started.is_empty()
        }
        fn scanned_groups(&self) -> Vec<String> {
            let mut scans = self.scans();
            scans.sort_by_key(|job| job.job_id);
            let name = |job: &bindiggity_engine::jobs::DurableJob| {
                serde_json::from_str::<serde_json::Value>(&job.payload_json).unwrap()["group_name"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            };
            scans.iter().map(name).collect()
        }
    }

    #[test]
    fn a_group_is_scanned_at_one_provider_after_the_other() {
        let f = fixture();
        let (second, group, epoch) = f
            .state()
            .catalog
            .ensure_provider_group_epoch("Second", "news.example.net", 563, "alt.binaries.test")
            .unwrap();
        assert_eq!(group, f.group);
        f.state()
            .media_coordinator
            .replace_pools(vec![pool(f.endpoint, 4), pool(second, 4)]);
        f.pass(0);
        f.set_limit(None);
        // Never two at once. Each reads older posts at its own provider, and one that is done does
        // not end the other.
        let the_open_one = || {
            let open = f.store().open_scans().unwrap();
            assert_eq!(open.len(), 1);
            assert!(open[0].older);
            open[0].endpoint_id.unwrap()
        };
        assert_eq!(the_open_one(), f.endpoint);
        f.pass(1);
        assert_eq!(the_open_one(), f.endpoint);
        f.finish_reading(Reached::Start, 1);
        f.pass(2);
        assert_eq!(the_open_one(), second);
        f.finish_reading(Reached::More, 2);
        f.pass(3);
        assert_eq!(the_open_one(), second);
        let read = f.store().load_read_back().unwrap();
        assert_eq!(read[&f.epoch()].progress.reached, Reached::Start);
        assert_eq!(read[&epoch].progress.reached, Reached::More);
    }

    #[test]
    fn the_settings_of_a_group_win_over_the_defaults() {
        let f = fixture();
        let quiet = f.follow("alt.binaries.quiet");
        let coordinator = Coordinator(&f.state().catalog);
        f.change_groups(|crawls| {
            let own = GroupRefresh {
                auto_refresh: Some(true),
                headers_per_refresh: Some(HeaderLimit { most: Some(7_000) }),
                read_older: Some(false),
                ..Default::default()
            };
            crawls.settings.insert(f.group, own);
        });
        coordinator.set_switch("auto_crawl", false, None).unwrap();
        f.pass(0);
        assert_eq!(f.scanned_groups(), ["alt.binaries.test"]);
        assert_eq!(f.last_request()["max_articles"], json!(7_000));
        assert_eq!(f.last_request()["then_older"], json!(false));
        // The other way round: on by default, off for one.
        coordinator.set_switch("auto_crawl", true, None).unwrap();
        f.change_groups(|crawls| {
            let own = GroupRefresh {
                auto_refresh: Some(false),
                ..Default::default()
            };
            crawls.settings.insert(quiet, own);
        });
        f.finish(100);
        f.pass(5);
        f.pass(10 + CADENCE_START_SECS as u64);
        assert_eq!(f.scanned_groups(), ["alt.binaries.test"; 2]);
    }

    #[test]
    fn a_started_group_is_crawled_until_it_is_covered_whatever_is_automatic() {
        let f = fixture();
        f.set_limit(None);
        Coordinator(&f.state().catalog)
            .set_switch("optional_automation", false, None)
            .unwrap();
        f.change_groups(|crawls| {
            let own = GroupRefresh {
                auto_refresh: Some(false),
                ..Default::default()
            };
            crawls.settings.insert(f.group, own);
        });
        f.follow("alt.binaries.two");
        f.pass(0);
        assert!(f.scans().is_empty());
        f.change_groups(|crawls| crawls.start(f.group, [f.endpoint].into()));
        f.pass(1);
        f.finish_reading(Reached::More, 2);
        f.pass(2);
        assert_eq!(f.scanned_groups(), ["alt.binaries.test"; 2]);
        assert!(f.started());
        f.finish_reading(Reached::Start, 3);
        f.pass(3);
        assert!(!f.started());
        f.pass(100_000);
        assert_eq!(f.scans().len(), 2);
        // All work being paused still holds it, and it goes on afterwards.
        let coordinator = Coordinator(&f.state().catalog);
        coordinator.set_switch("pause_all", true, None).unwrap();
        f.change_groups(|crawls| crawls.start(f.group, [f.endpoint].into()));
        f.pass(100_005);
        assert_eq!(f.scans().len(), 2);
        coordinator.set_switch("pause_all", false, None).unwrap();
        f.pass(100_010);
        assert_eq!(f.scans().len(), 3);
        // Someone who cancels it does not get it back.
        let open = f.store().open_scans().unwrap()[0].job_id;
        assert!(JobStore(&f.state().catalog).cancel(open).unwrap());
        f.pass(100_015);
        assert!(!f.started());
        assert_eq!(f.scans().len(), 3);
    }

    #[test]
    fn ranked_history_keeps_the_free_place_unless_someone_starts_another_group() {
        let f = fixture();
        f.set_limit(None);
        f.set_places(1);
        let two = f.follow("alt.binaries.two");
        f.change_groups(|crawls| crawls.order = vec![f.group, two]);
        f.pass(0);
        assert_eq!(f.open(), [(f.group, true)]);
        f.finish_reading(Reached::More, 1);
        f.pass(1);
        assert_eq!(f.open(), [(f.group, true)]);
        f.finish_reading(Reached::More, 2);
        f.change_groups(|crawls| crawls.start(two, [f.endpoint].into()));
        f.pass(2);
        assert_eq!(f.open(), [(two, false)]);
    }

    #[test]
    fn groups_are_crawled_in_the_chosen_order() {
        let f = fixture();
        let [two, three] = ["alt.binaries.two", "alt.binaries.three"].map(|name| f.follow(name));
        f.change_groups(|crawls| crawls.order = vec![three, two, f.group]);
        f.set_places(2);
        f.pass(0);
        assert_eq!(
            f.scanned_groups(),
            ["alt.binaries.three", "alt.binaries.two"]
        );
        // Scans that wait are claimed in the order that applies when a place is free.
        f.change_groups(|crawls| crawls.order = vec![two, three, f.group]);
        let next = || {
            let job = JobStore(&f.state().catalog).claim_next().unwrap().unwrap();
            serde_json::from_str::<serde_json::Value>(&job.payload_json).unwrap()["group_name"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(next(), "alt.binaries.two");
        assert_eq!(next(), "alt.binaries.three");
    }

    #[test]
    fn downtime_leads_to_one_scan_and_a_restart_adopts_the_open_one() {
        let f = fixture();
        f.pass(0);
        let restarted = Scheduler::new(f.scheduler.state.clone());
        restarted
            .pass(Duration::from_secs(1), utc_now() + 86_400)
            .unwrap();
        assert_eq!(f.scans().len(), 1);
        f.finish(10);
        restarted
            .pass(Duration::from_secs(90_000), utc_now())
            .unwrap();
        let cadence = f.store().load_cadence().unwrap()[&f.target()].clone();
        assert!(cadence.last_completed_utc.is_some());
    }

    #[test]
    fn every_pause_level_holds_automatic_scans() {
        let f = fixture();
        let coordinator = Coordinator(&f.state().catalog);
        for (key, blocked) in [
            ("pause_all", true),
            ("offline_mode", true),
            ("optional_automation", false),
            ("auto_crawl", false),
        ] {
            coordinator.set_switch(key, blocked, None).unwrap();
            f.pass(0);
            assert!(f.scans().is_empty(), "{key}");
            assert!(current_scan_hold(f.state()).unwrap().is_some(), "{key}");
            coordinator.set_switch(key, !blocked, None).unwrap();
        }
        let pause = Pause {
            until_utc: None,
            job_ids: Vec::new(),
        };
        let mut levels = vec![WorkSchedule {
            optional: Some(pause.clone()),
            ..Default::default()
        }];
        levels.push(WorkSchedule {
            groups: [(f.group, pause.clone())].into(),
            ..Default::default()
        });
        levels.push(WorkSchedule {
            providers: [(f.endpoint, pause)].into(),
            ..Default::default()
        });
        for level in levels {
            f.store().save(&level).unwrap();
            f.pass(0);
            assert!(f.scans().is_empty(), "{level:?}");
        }
        f.store().save(&WorkSchedule::default()).unwrap();
        f.pass(0);
        assert_eq!(f.scans().len(), 1);
    }

    #[test]
    fn quiet_hours_follow_the_wall_clock() {
        let f = fixture();
        f.store()
            .save(&WorkSchedule {
                quiet_hours: QuietHours {
                    enabled: true,
                    start_minute: 60,
                    end_minute: 120,
                    timezone: "UTC".into(),
                    hold_queue: false,
                },
                ..Default::default()
            })
            .unwrap();
        let midnight = f.base() / 86_400 * 86_400;
        f.pass_at(0, midnight + 90 * 60);
        assert!(f.scans().is_empty());
        f.pass_at(1, midnight + 120 * 60);
        assert_eq!(f.scans().len(), 1);
    }

    #[test]
    fn a_timed_pause_ends_by_itself_and_resumes_what_it_paused() {
        let f = fixture();
        f.pass(0);
        let paused = pause_scans(f.state(), |scan| scan.group_id == Some(f.group)).unwrap();
        assert_eq!(paused.len(), 1);
        Coordinator(&f.state().catalog)
            .set_switch("pause_all", true, None)
            .unwrap();
        let until = Some(f.base() + 600);
        f.store()
            .save(&WorkSchedule {
                pause_all_until_utc: until,
                groups: [(
                    f.group,
                    Pause {
                        until_utc: until,
                        job_ids: paused,
                    },
                )]
                .into(),
                ..Default::default()
            })
            .unwrap();
        // The system clock jumping ahead does not shorten the pause.
        f.pass_at(599, f.base() + 90_000);
        assert!(Coordinator(&f.state().catalog).is_paused_all().unwrap());
        assert_eq!(f.scans()[0].state, JobState::Paused);
        f.pass(600);
        assert!(!Coordinator(&f.state().catalog).is_paused_all().unwrap());
        assert_eq!(f.scans()[0].state, JobState::Queued);
        assert_eq!(f.store().load().unwrap(), WorkSchedule::default());
    }

    #[test]
    fn a_crawl_that_someone_queued_takes_one_place() {
        let f = fixture();
        f.set_places(2);
        let [two, _] = ["alt.binaries.two", "alt.binaries.three"].map(|name| f.follow(name));
        let request = json!({"group_id":f.group,"epoch_id":f.epoch(),"group_name":"alt.binaries.test","direction":"backward"});
        JobStore(&f.state().catalog)
            .enqueue(JobKind::HeaderCrawl, &request.to_string(), None, 1)
            .unwrap();
        f.pass(0);
        // Its own newsgroup gets no second crawl next to it, and one other fits.
        let automatic: Vec<_> = f.store().open_scans().unwrap();
        let automatic = automatic.iter().filter(|scan| scan.automatic);
        let groups: Vec<_> = automatic.map(|scan| scan.group_id.unwrap()).collect();
        assert_eq!(groups, [two]);
    }

    #[test]
    fn a_crawl_that_someone_paused_is_not_overtaken_by_an_automatic_one() {
        let f = fixture();
        let request = json!({"group_id":f.group,"epoch_id":f.epoch(),"group_name":"alt.binaries.test","direction":"forward"});
        let store = JobStore(&f.state().catalog);
        let mine = store
            .enqueue(JobKind::HeaderCrawl, &request.to_string(), None, 1)
            .unwrap();
        assert!(f.state().jobs_runner.pause_job(mine).unwrap());
        for seconds in [0, 5, 2 * CADENCE_START_SECS as u64] {
            f.pass(seconds);
            assert_eq!(f.scans().len(), 1);
        }
        // Another newsgroup is not held up by it.
        let two = f.follow("alt.binaries.two");
        f.pass(3 * CADENCE_START_SECS as u64);
        let open = f.store().open_scans().unwrap();
        assert_eq!(open.last().unwrap().group_id, Some(two));
        assert_eq!(open.len(), 2);
        // Once it is over, the automatic ones go on.
        assert!(store.cancel(mine).unwrap());
        f.pass(5 * CADENCE_START_SECS as u64);
        let open = f.store().open_scans().unwrap();
        assert!(open.iter().any(|scan| scan.group_id == Some(f.group)));
    }

    #[test]
    fn a_queued_crawl_says_what_it_waits_for() {
        let f = fixture();
        let store = JobStore(&f.state().catalog);
        let add = |group: GroupId| {
            let request =
                json!({"group_id":group,"epoch_id":f.epoch(),"group_name":"alt.binaries.test"});
            store
                .enqueue(JobKind::HeaderCrawl, &request.to_string(), None, 1)
                .unwrap()
        };
        let first = add(f.group);
        assert_eq!(store.claim_next().unwrap().unwrap().job_id, first);
        let (same, other) = (add(f.group), add(f.follow("alt.binaries.two")));
        let waits = f.state().jobs_runner.crawl_waits().unwrap();
        let expected = [
            (same, CrawlWait::Crawl { job_id: first }),
            (other, CrawlWait::Turn),
        ];
        assert_eq!(waits, expected.into());
        Coordinator(&f.state().catalog)
            .set_switch("pause_all", true, None)
            .unwrap();
        let waits = f.state().jobs_runner.crawl_waits().unwrap();
        assert_eq!(waits[&other], CrawlWait::Paused);
    }

    #[test]
    fn connections_start_low_and_the_learned_limit_survives_a_restart() {
        let f = fixture();
        let pool = f.state().media_coordinator.pools()[0].clone();
        assert_eq!(pool.load().active_limit, 4);
        f.pass(0);
        assert_eq!(pool.load().active_limit, 2);
        f.store()
            .save_envelopes(&[(f.endpoint, (3, 4))].into())
            .unwrap();
        Scheduler::new(f.scheduler.state.clone())
            .pass(Duration::ZERO, utc_now())
            .unwrap();
        assert_eq!(pool.load().active_limit, 3);
        // The user's own limit always wins, and is remembered as a new environment.
        pool.set_connection_limit(1);
        f.pass(5);
        assert_eq!(pool.load().active_limit, 1);
        f.store()
            .save(&WorkSchedule {
                fixed_connections: true,
                ..Default::default()
            })
            .unwrap();
        pool.set_connection_limit(4);
        f.pass(10);
        assert_eq!(pool.load().active_limit, 4);
    }

    #[test]
    fn a_late_sample_does_not_look_faster() {
        assert_eq!(normalized_bytes(3_000, SAMPLE_INTERVAL), 3_000);
        assert_eq!(normalized_bytes(3_300, SAMPLE_INTERVAL * 11 / 10), 3_000);
        assert_eq!(normalized_bytes(u64::MAX, Duration::ZERO), u64::MAX);
    }

    /// What holds up the requests to a provider.
    #[derive(Clone)]
    enum Link {
        /// Every request waits this long, whatever the other connections do.
        Distant(Duration),
        /// All connections together get as many requests through as there are permits.
        Shared(Arc<tokio::sync::Semaphore>),
    }

    /// Passes traffic on to `target` over `link`.
    async fn slow_proxy(target: std::net::SocketAddr, link: Link) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let link = link.clone();
                tokio::spawn(async move {
                    let server = tokio::net::TcpStream::connect(target).await.unwrap();
                    let (mut from_client, mut to_client) = client.into_split();
                    let (mut from_server, mut to_server) = server.into_split();
                    let up = async {
                        let mut buf = vec![0; 16 * 1024];
                        while let Ok(n @ 1..) = from_client.read(&mut buf).await {
                            match &link {
                                Link::Distant(delay) => tokio::time::sleep(*delay).await,
                                Link::Shared(permits) => {
                                    permits.acquire().await.unwrap().forget();
                                }
                            }
                            if to_server.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    };
                    let down = tokio::io::copy(&mut from_server, &mut to_client);
                    tokio::select! { _ = up => {}, _ = down => {} }
                });
            }
        });
        port
    }

    /// Scheduler, job runner and crawl together, with the application restarted halfway.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn refreshes_cover_a_whole_group_by_themselves_and_go_on_after_a_restart() {
        use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimServer};
        const POSTS: u64 = 5_000;
        let f = fixture();
        let name = "alt.binaries.test";
        let articles = (1..=POSTS)
            .map(|n| {
                let article = SimArticle {
                    article_number: n,
                    message_id: format!("<{n}@example.org>"),
                    subject: format!("photo-{n}.jpg"),
                    from: "poster".into(),
                    date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                    declared_bytes: 100,
                    raw_body_lines: Vec::new(),
                };
                (n, article)
            })
            .collect();
        let group = SimGroup {
            name: name.into(),
            articles,
        };
        let sim = SimServer::start(SimConfig {
            groups: [(name.to_owned(), group)].into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(sim.cert_der.clone().into()).unwrap();
        let pool = Pool::new(
            Endpoint {
                id: f.endpoint,
                host: "127.0.0.1".into(),
                port: sim.addr.port(),
                server_name: "localhost".into(),
                roots,
                credentials: None,
                compress: false,
            },
            NonZeroUsize::new(2).unwrap(),
        )
        .unwrap();
        f.state()
            .media_coordinator
            .replace_pools(vec![Arc::new(pool)]);
        // Without a limit, so nothing but the end of one part starts the next.
        f.set_limit(None);
        let mut covered = Vec::new();
        for start in 0..2 {
            let mut scheduler = Scheduler::new(f.scheduler.state.clone());
            scheduler.unlimited_part = 1_000;
            let stopping = Arc::new(AtomicBool::new(false));
            let runner = f.state().jobs_runner.spawn_until(stopping.clone());
            for refresh in 0..3_u32 {
                scheduler
                    .pass(
                        Duration::from_secs(60) + TICK * (start * 3 + refresh),
                        utc_now(),
                    )
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(60);
                while !f.store().open_scans().unwrap().is_empty() {
                    assert!(Instant::now() < deadline, "the crawl did not finish");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                covered.push(
                    f.store().load_read_back().unwrap()[&f.epoch()]
                        .progress
                        .covered,
                );
            }
            stopping.store(true, Ordering::Release);
            f.state().jobs_runner.notify();
            let _ = runner.await;
        }
        assert_eq!(covered, [1_000, 2_000, 3_000, 4_000, 5_000, 5_000]);
        let read = f.store().load_read_back().unwrap()[&f.epoch()];
        assert_eq!(read.progress.reached, Reached::Start);
    }

    /// Runs a real header crawl under the tuner and returns every limit it chose.
    ///
    /// A distant provider is slow enough that neither the disk nor the processor of a busy test
    /// machine becomes the limit. A shared link is measured without a clock: the same number of
    /// requests gets through between two samples, however long that takes. It is large enough that
    /// the few requests still under way at a sample stay below the gain the tuner looks for.
    async fn limits_during_a_crawl(shared: bool, samples: u64) -> Vec<usize> {
        use bindiggity_engine::jobs::crawl::{CrawlOptions, run_header_crawl_with_progress};
        use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimServer};
        let f = fixture();
        let name = "alt.binaries.test";
        // All numbers have the same length, so every reply has the same size.
        let articles = (100_001..=140_000)
            .map(|n| {
                let article = SimArticle {
                    article_number: n,
                    message_id: format!("<{n}@example.org>"),
                    subject: format!("photo-{n}.jpg"),
                    from: "poster".into(),
                    date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                    declared_bytes: 100,
                    raw_body_lines: Vec::new(),
                };
                (n, article)
            })
            .collect();
        let group = SimGroup {
            name: name.into(),
            articles,
        };
        let sim = SimServer::start(SimConfig {
            groups: [(name.to_owned(), group)].into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(sim.cert_der.clone().into()).unwrap();
        let permits = Arc::new(tokio::sync::Semaphore::new(0));
        let link = if shared {
            Link::Shared(permits.clone())
        } else {
            Link::Distant(Duration::from_millis(400))
        };
        let pool = Pool::new(
            Endpoint {
                id: f.endpoint,
                host: "127.0.0.1".into(),
                port: slow_proxy(sim.addr, link).await,
                server_name: "localhost".into(),
                roots,
                credentials: None,
                compress: false,
            },
            NonZeroUsize::new(5).unwrap(),
        )
        .unwrap();
        f.state()
            .media_coordinator
            .replace_pools(vec![Arc::new(pool.clone())]);
        let catalog = f.state().catalog.clone();
        let epoch = catalog
            .ensure_followed_newsgroup(f.endpoint, name, true)
            .unwrap()
            .1;
        let stop = Arc::new(AtomicBool::new(false));
        let crawl = tokio::spawn({
            let (stop, group) = (stop.clone(), f.group);
            async move {
                run_header_crawl_with_progress(
                    &catalog,
                    &pool,
                    name,
                    group,
                    epoch,
                    10,
                    Some(&stop),
                    CrawlOptions {
                        max_fetch_workers: Some(16),
                        ..Default::default()
                    },
                    |_| {},
                )
                .await
            }
        });
        let mut limits = Vec::new();
        // The tuner's clock runs ahead of the real one, so three samples take 4.5 seconds.
        const SPEEDUP: u32 = 20;
        let start = Instant::now();
        for sample in 0..=samples {
            let elapsed = if shared {
                SAMPLE_INTERVAL * sample as u32
            } else {
                start.elapsed() * SPEEDUP
            };
            f.scheduler.pass(elapsed, utc_now()).unwrap();
            limits.push(f.state().media_coordinator.pools()[0].load().active_limit);
            if shared {
                permits.add_permits(30);
                while permits.available_permits() > 0 && !crawl.is_finished() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } else {
                // From one pass to the next, so that every pass takes a sample.
                tokio::time::sleep(SAMPLE_INTERVAL / SPEEDUP).await;
            }
        }
        assert!(!crawl.is_finished(), "the crawl ended before the tuner did");
        stop.store(true, Ordering::Release);
        permits.add_permits(10_000);
        let _ = crawl.await;
        limits
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_crawl_on_a_slow_provider_raises_the_limit_to_the_cap() {
        let limits = limits_during_a_crawl(false, 16).await;
        assert_eq!(limits[0], 2);
        assert!(limits.is_sorted(), "{limits:?}");
        assert_eq!(limits.last(), Some(&5), "{limits:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn more_connections_that_do_not_help_a_crawl_are_given_back() {
        let limits = limits_during_a_crawl(true, 13).await;
        // A second busy connection may fill the pauses of the first. After that nothing is won.
        assert!(!limits.is_sorted(), "nothing was given back: {limits:?}");
    }
}
