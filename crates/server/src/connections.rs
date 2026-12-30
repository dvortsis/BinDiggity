//! Goes on by itself after a lost connection (AID-017): network jobs wait for their provider,
//! and lost providers are tried until they answer.

use crate::api::{ApiError, AppState, json_ok};
use crate::worker::JobRunner;
use axum::extract::State;
use axum::response::Response;
use bindiggity_contracts::{ContractError, JobId, ProviderEndpointId};
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::jobs::schedule::{OpenScan, ScheduleStore};
use bindiggity_engine::qol::PropagationDelaySettings;
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(500);
/// One write to the catalog that takes longer than this is worth a line in the log.
const LONG_WRITE: Duration = Duration::from_secs(60);

/// Pause after `failures` transient failures in a row: 1 s, 2 s, 4 s ... capped at 60 s.
fn transient_backoff(failures: u32) -> Duration {
    match failures {
        0 => Duration::ZERO,
        n => Duration::from_secs(1u64 << (n - 1).min(6)).min(Duration::from_secs(60)),
    }
}

/// Longest pause between attempts of a job that fails while its provider works for others.
const LONGEST_JOB_PAUSE: Duration = Duration::from_secs(5 * 60);
/// While pages have to wait for a connection to the catalog, no other page reads for longer.
const LONGEST_READ: Duration = Duration::from_secs(5 * 60);
/// An attempt to reach a lost provider takes less, unless hanging connections hold every place.
const PROBE_TIMEOUT: Duration = Duration::from_secs(90);

/// What network jobs wait for after a failure that should pass.
#[derive(Default)]
pub(crate) struct NetworkWaits {
    /// Failures in a row and the end of the pause, for the crawls of each provider. Downloads
    /// use every provider and count as `None`.
    pauses: HashMap<Option<ProviderEndpointId>, (u32, Instant)>,
    propagation: PropagationDelaySettings,
    // Expired entries retain the retry count until completion or cancellation.
    propagation_waits: HashMap<JobId, (i64, u32)>,
    /// Jobs that need one of these providers, which could not be reached.
    parked: HashMap<JobId, Vec<ProviderEndpointId>>,
    /// Failures in a row and the end of the pause, for jobs that fail for another reason.
    put_off: HashMap<JobId, (u32, Instant)>,
}

/// What may not be claimed now.
pub(crate) struct HeldNow {
    pub downloads: bool,
    pub crawls: bool,
    /// Providers whose crawls wait.
    pub providers: HashSet<ProviderEndpointId>,
    pub jobs: Vec<JobId>,
}

/// Why a crawl is still in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "for")]
pub(crate) enum CrawlWait {
    /// Its provider cannot be reached, or failed a moment ago.
    Provider,
    /// Another crawl reads the same newsgroup.
    Crawl {
        job_id: JobId,
    },
    /// So many newsgroups are being crawled as may be at once.
    Turn,
    Paused,
    Offline,
    QuietHours,
    LowDisk,
}

impl NetworkWaits {
    /// A network job ended. `provider` is the one a crawl read from.
    pub fn finished(&mut self, provider: Option<ProviderEndpointId>, transient: bool) {
        if !transient {
            self.pauses.remove(&provider);
            return;
        }
        let (failures, until) = self.pauses.entry(provider).or_insert((0, Instant::now()));
        *failures += 1;
        *until = Instant::now() + transient_backoff(*failures);
    }

    /// The job failed for a passing reason, although its provider can be reached. `moved`
    /// means that it got something done before.
    pub fn put_off(&mut self, job: JobId, moved: bool) {
        let (failures, until) = self.put_off.entry(job).or_insert((0, Instant::now()));
        *failures = if moved { 1 } else { *failures + 1 };
        let pause = Duration::from_secs(1u64 << (*failures - 1).min(9));
        *until = Instant::now() + pause.min(LONGEST_JOB_PAUSE);
    }

    fn propagation_deadline(
        &self,
        job: JobId,
        post: i64,
        now: i64,
        absent: bool,
    ) -> Option<(i64, u32)> {
        let p = &self.propagation;
        if !p.enabled || post > now.saturating_add(300) {
            return None;
        }
        let retries = self.propagation_waits.get(&job).map_or(0, |v| v.1);
        if absent {
            let retry_at = now.saturating_add(i64::from(p.retry_delay_minutes) * 60);
            let window_end = post.saturating_add(i64::from(p.retry_window_minutes) * 60);
            return (p.retry_delay_minutes > 0 && retry_at <= window_end)
                .then_some((retry_at, retries.saturating_add(1)));
        }
        let ready = post.saturating_add(i64::from(p.min_post_age_minutes) * 60);
        (p.min_post_age_minutes > 0 && ready > now).then_some((ready, retries))
    }

    pub fn propagation_wait_until_utc(&self, job: JobId) -> Option<i64> {
        self.propagation_waits
            .get(&job)
            .map(|v| v.0)
            .filter(|&t| t > crate::automation::now())
    }

    pub fn propagation_jobs(&self) -> impl Iterator<Item = (JobId, i64)> + '_ {
        let now = if self.propagation_waits.is_empty() {
            0
        } else {
            crate::automation::now()
        };
        self.propagation_waits
            .iter()
            .filter_map(move |(&id, &(until, _))| (until > now).then_some((id, until)))
    }

    pub fn forget(&mut self, job: JobId) {
        self.propagation_waits.remove(&job);
        self.put_off.remove(&job);
        self.parked.remove(&job);
    }

    /// Ends every pause.
    pub fn clear(&mut self) {
        self.pauses.clear();
        self.parked.clear();
        self.put_off.clear();
    }

    /// Time until the first pause ends.
    pub fn next_end(&self) -> Option<Duration> {
        let now = Instant::now();
        let put_off = self.put_off.values();
        let ends = self.pauses.values().chain(put_off).map(|p| p.1);
        let network = ends
            .filter(|until| *until > now)
            .map(|until| until - now)
            .min();
        if self.propagation_waits.is_empty() {
            return network;
        }
        let utc = crate::automation::now();
        let delays = self
            .propagation_waits
            .values()
            .filter(|v| v.0 > utc)
            .map(|v| Duration::from_secs((v.0 - utc) as u64));
        network.into_iter().chain(delays).min()
    }

    fn is_paused(&self, provider: Option<ProviderEndpointId>) -> bool {
        let pause = self.pauses.get(&provider);
        pause.is_some_and(|(_, until)| *until > Instant::now())
    }
}

impl JobRunner {
    pub(crate) fn set_propagation(&self, p: &PropagationDelaySettings) {
        let mut waits = self.waits();
        waits.propagation = p.clone();
        waits.propagation_waits.clear();
        self.propagation_enabled.store(p.enabled, Ordering::Release);
    }

    pub(crate) fn defer_propagation(
        &self,
        id: JobId,
        post: i64,
        absent: bool,
    ) -> Result<bool, ContractError> {
        let mut waits = self.waits();
        let Some(deadline) = waits.propagation_deadline(id, post, crate::automation::now(), absent)
        else {
            return Ok(false);
        };
        if !bindiggity_engine::jobs::JobStore(&self.catalog).requeue(id, None)? {
            return Ok(false);
        }
        waits.propagation_waits.insert(id, deadline);
        drop(waits);
        self.events.publish(
            "job_updated",
            json!({"job_id":id,"state":"queued","propagation_wait_until_utc":deadline.0}),
        );
        Ok(true)
    }

    pub(crate) fn held_now(&self) -> HeldNow {
        let pools = self.media_coordinator.pools();
        let storage = self.media_coordinator.storage_root();
        let low_download_disk = storage.as_ref().is_some_and(|root| {
            bindiggity_engine::storage::lifecycle::downloads_disk_is_low(root.downloads_path())
        });
        let crawls = storage
            .as_ref()
            .is_some_and(|root| bindiggity_engine::storage::lifecycle::disk_is_low(root.path()));
        let mut waits = self.waits();
        let lost: HashSet<_> = pools
            .iter()
            .filter(|pool| pool.is_unreachable())
            .map(|pool| pool.endpoint_id())
            .collect();
        waits
            .parked
            .retain(|_, needed| needed.iter().any(|id| lost.contains(id)));
        let now = Instant::now();
        // Of jobs that were cancelled meanwhile.
        waits
            .put_off
            .retain(|_, (_, until)| *until + LONGEST_JOB_PAUSE > now);
        let put_off = waits.put_off.iter().filter(|(_, p)| p.1 > now);
        let paused = pools.iter().map(|pool| pool.endpoint_id());
        HeldNow {
            downloads: waits.is_paused(None) || low_download_disk,
            crawls,
            providers: paused
                .filter(|&id| lost.contains(&id) || waits.is_paused(Some(id)))
                .collect(),
            jobs: put_off
                .map(|(id, _)| *id)
                .chain(waits.parked.keys().copied())
                .chain(waits.propagation_jobs().map(|(id, _)| id))
                .collect(),
        }
    }

    /// What each crawl waits for that is in the queue.
    pub(crate) fn crawl_waits(&self) -> Result<HashMap<JobId, CrawlWait>, ContractError> {
        let store = ScheduleStore(&self.catalog);
        let scans = store.open_scans()?;
        let queued: Vec<_> = (scans.iter())
            .filter(|scan| !scan.running && !scan.paused)
            .collect();
        if queued.is_empty() {
            return Ok(HashMap::new());
        }
        let coordinator = Coordinator(&self.catalog);
        let schedule = store.load()?;
        let held = self.held_now();
        let everything = if coordinator.is_paused_all()? {
            Some(CrawlWait::Paused)
        } else if coordinator.is_offline()? {
            Some(CrawlWait::Offline)
        } else if schedule.holds_queue(crate::automation::now()) {
            Some(CrawlWait::QuietHours)
        } else if held.crawls {
            Some(CrawlWait::LowDisk)
        } else {
            None
        };
        let reason = |scan: &OpenScan| {
            let of_group = |other: &&OpenScan| other.running && other.group_id == scan.group_id;
            if let Some(reason) = everything {
                return reason;
            }
            if held.jobs.contains(&scan.job_id)
                || (scan.endpoint_id).is_some_and(|id| held.providers.contains(&id))
            {
                return CrawlWait::Provider;
            }
            match scans.iter().find(of_group) {
                Some(other) => CrawlWait::Crawl {
                    job_id: other.job_id,
                },
                None => CrawlWait::Turn,
            }
        };
        Ok((queued.into_iter())
            .map(|scan| (scan.job_id, reason(scan)))
            .collect())
    }

    /// Whether an outage explains why a job failed that began at `start`. If it goes on, the job
    /// waits for its end, and other jobs that can do without that provider get their turn.
    pub(crate) fn was_disrupted(
        &self,
        job: JobId,
        provider: Option<ProviderEndpointId>,
        start: Instant,
    ) -> bool {
        let mut pools = self.media_coordinator.pools();
        pools.retain(|pool| {
            provider.is_none_or(|id| id == pool.endpoint_id()) && pool.disrupted_since(start)
        });
        let disrupted = !pools.is_empty();
        pools.retain(|pool| pool.is_unreachable());
        if !pools.is_empty() {
            let needed = pools.iter().map(|pool| pool.endpoint_id()).collect();
            self.waits().parked.insert(job, needed);
        }
        disrupted
    }

    /// Tries lost providers until they answer, and tells everyone when one is lost or back.
    pub(crate) async fn watch_connections(self: Arc<Self>, stopping: Arc<AtomicBool>) {
        let mut told = BTreeMap::new();
        let mut was_lost = HashSet::new();
        let mut attempts = tokio::task::JoinSet::new();
        let mut trying = HashSet::new();
        let mut check: Option<tokio::task::JoinHandle<()>> = None;
        let mut long_write = None;
        self.trust_known_accounts().await;
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(TICK).await;
            while let Some(ended) = attempts.try_join_next() {
                trying.remove(&ended.unwrap_or(ProviderEndpointId(0)));
            }
            if check.as_ref().is_none_or(|check| check.is_finished()) {
                let runner = Arc::clone(&self);
                check = Some(tokio::task::spawn_blocking(move || {
                    if let Err(err) = runner.restart_stuck_jobs() {
                        tracing::warn!(error = %err, "unable to restart a job that stands still");
                    }
                }));
            }
            self.catalog.end_long_reads(LONGEST_READ);
            // Said while it lasts, because the application may be closed before it ends.
            let write = (self.catalog.current_write()).filter(|w| w.since.elapsed() > LONG_WRITE);
            if let Some(write) = write.filter(|_| write != long_write) {
                tracing::warn!(place = %write.place, "one write keeps all others waiting");
                long_write = Some(write);
            }
            let pools = self.media_coordinator.pools();
            let lost: HashSet<_> = pools
                .iter()
                .filter(|pool| pool.is_unreachable())
                .map(|pool| pool.endpoint_id())
                .collect();
            let back: Vec<_> = was_lost.difference(&lost).copied().collect();
            let regained = !back.is_empty();
            if regained {
                {
                    let mut waits = self.waits();
                    waits.pauses.remove(&None);
                    waits.put_off.clear();
                    for id in back {
                        waits.pauses.remove(&Some(id));
                    }
                }
                if let Some(state) = self.state.upgrade() {
                    state.scan_now.store(true, Ordering::Release);
                }
                self.notify();
            }
            was_lost = lost;
            let since: BTreeMap<_, _> = pools
                .iter()
                .filter_map(|pool| Some((pool.endpoint_id(), pool.unreachable_since()?)))
                .collect();
            if since != told || regained {
                self.events
                    .publish("connection_updated", json!({"regained": regained}));
                told = since;
            }
            if !pools.iter().any(|pool| pool.is_probe_due()) || !self.may_connect().await {
                continue;
            }
            for pool in pools.into_iter().filter(|pool| pool.is_probe_due()) {
                let id = pool.endpoint_id();
                if !trying.insert(id) {
                    continue;
                }
                attempts.spawn(async move {
                    if tokio::time::timeout(PROBE_TIMEOUT, pool.probe())
                        .await
                        .is_err()
                    {
                        tracing::warn!(endpoint = %id, "no connection became free; starting afresh");
                        pool.renew();
                    }
                    id
                });
            }
        }
    }

    /// Accounts that crawled before worked, whatever a provider that still counts the
    /// connections from before the restart says first.
    async fn trust_known_accounts(&self) {
        let (pools, catalog) = (self.media_coordinator.pools(), self.catalog.clone());
        let known = tokio::task::spawn_blocking(move || {
            for pool in pools {
                if matches!(catalog.crawl_speed(pool.endpoint_id()), Ok(Some(_))) {
                    pool.trust();
                }
            }
        });
        let _ = known.await;
    }

    /// Offline mode and "pause all" allow no new connections.
    async fn may_connect(&self) -> bool {
        let catalog = self.catalog.clone();
        let allowed = tokio::task::spawn_blocking(move || {
            let switches = Coordinator(&catalog);
            Ok::<_, bindiggity_contracts::ContractError>(
                !switches.is_offline()? && !switches.is_paused_all()?,
            )
        });
        matches!(allowed.await, Ok(Ok(true)))
    }
}

/// Someone does not want to wait for the next attempt.
pub(crate) async fn try_now(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    for pool in state.media_coordinator.pools() {
        pool.try_now();
    }
    Ok(json_ok(json!({"trying": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn propagation_deadlines_and_source_absent_budget() {
        let mut waits = NetworkWaits::default();
        let id = JobId(5);
        let now = crate::automation::now();
        assert_eq!(waits.propagation_deadline(id, now, now, false), None);
        assert_eq!(waits.propagation_deadline(id, now, now, true), None);
        waits.propagation.enabled = true;
        assert_eq!(
            waits.propagation_deadline(id, now - 1, now, false),
            Some((now + 899, 0))
        );
        assert_eq!(waits.propagation_deadline(id, now - 900, now, false), None);
        assert_eq!(waits.propagation_deadline(id, now + 301, now, false), None);
        assert_eq!(waits.propagation_deadline(id, now + 301, now, true), None);
        assert_eq!(waits.propagation_deadline(id, now - 3601, now, true), None);
        waits.propagation.retry_window_minutes = 60;
        let mut attempt = now;
        for retry in 1..=6 {
            let wait = waits.propagation_deadline(id, now, attempt, true).unwrap();
            assert_eq!(wait, (attempt + 600, retry));
            waits.propagation_waits.insert(id, wait);
            if retry == 1 {
                assert!(waits.next_end().unwrap() <= Duration::from_secs(600));
                assert_eq!(waits.propagation_wait_until_utc(id), Some(now + 600));
            }
            attempt = wait.0;
        }
        assert!(waits.next_end().unwrap() <= Duration::from_secs(3600));
        assert_eq!(waits.propagation_wait_until_utc(id), Some(now + 3600));
        assert_eq!(waits.propagation_deadline(id, now, now + 3001, true), None);
        assert_eq!(waits.propagation_deadline(id, now, attempt, true), None);
        waits.propagation.retry_delay_minutes = 0;
        assert_eq!(waits.propagation_deadline(id, now, now, true), None);
        waits.forget(id);
        assert_eq!(waits.next_end(), None);
    }

    #[test]
    fn propagation_requeues_without_spending_attempts_and_cancellation_forgets_it() {
        use bindiggity_engine::{
            catalog::SqliteCatalog,
            jobs::{JobKind, JobState, JobStore},
            media::MediaCoordinator,
        };
        let dir = std::env::temp_dir().join(format!("bd-propagation-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
        catalog
            .ensure_provider_group_epoch("primary", "news.example", 563, "alt.binaries.test")
            .unwrap();
        catalog
            .ingest_batch(&bindiggity_engine::catalog::generate_synthetic_corpus(1, 1))
            .unwrap();
        let media = MediaCoordinator::new(catalog.clone(), 1024, 1024);
        let runner = JobRunner::new(catalog.clone(), crate::EventBus::new(16), media);
        let store = JobStore(&catalog);
        let id = store
            .enqueue(JobKind::FileDownload, r#"{"file_id":"1"}"#, None, 1)
            .unwrap();
        let now = crate::automation::now();
        assert_eq!(store.claim_next().unwrap().unwrap().job_id, id);
        assert!(!runner.defer_propagation(id, now, false).unwrap());
        runner.set_propagation(&PropagationDelaySettings {
            enabled: true,
            ..Default::default()
        });
        assert!(runner.defer_propagation(id, now, false).unwrap());
        let queued = store.get(id).unwrap().unwrap();
        assert_eq!((queued.state, queued.attempts), (JobState::Queued, 0));
        assert!(runner.held_now().jobs.contains(&id));
        runner.set_propagation(&PropagationDelaySettings {
            enabled: true,
            min_post_age_minutes: 0,
            ..Default::default()
        });
        assert!(!runner.held_now().jobs.contains(&id));
        assert_eq!(store.claim_next().unwrap().unwrap().job_id, id);
        assert!(runner.defer_propagation(id, now, true).unwrap());
        assert_eq!(store.get(id).unwrap().unwrap().state, JobState::Queued);
        assert!(runner.cancel_job(id).unwrap());
        assert!(!runner.held_now().jobs.contains(&id));
    }

    #[test]
    fn backoff_doubles_from_one_second_and_caps_at_a_minute() {
        assert_eq!(transient_backoff(0), Duration::ZERO);
        let secs: Vec<u64> = (1..=6).map(|n| transient_backoff(n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 32]);
        assert_eq!(transient_backoff(7), Duration::from_secs(60));
        assert_eq!(transient_backoff(u32::MAX), Duration::from_secs(60));
    }

    #[test]
    fn a_failure_at_one_provider_holds_neither_the_other_nor_downloads() {
        let (one, other) = (ProviderEndpointId(1), ProviderEndpointId(2));
        let mut waits = NetworkWaits::default();
        waits.finished(Some(one), true);
        assert!(waits.is_paused(Some(one)));
        assert!(!waits.is_paused(Some(other)) && !waits.is_paused(None));
        assert!(waits.next_end().unwrap() <= Duration::from_secs(1));
        waits.finished(Some(one), false);
        assert!(!waits.is_paused(Some(one)) && waits.next_end().is_none());
    }
}
