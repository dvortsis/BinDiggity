//! Restarts crawls and downloads that stopped moving, by themselves or when someone asks.

use crate::api::{ApiError, AppState, json_ok, json_with_status};
use crate::worker::JobRunner;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use bindiggity_contracts::{ContractError, JobId, ProviderEndpointId};
use bindiggity_engine::jobs::JobStore;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::task::AbortHandle;

/// How long a job may stand still. A slow provider sends something well within this time.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// The end of a job, such as writing the finished file, reports nothing and takes longer.
const FINISHING: u32 = 4;
/// A job that stands still again and again may only be slow, so each restart doubles the time.
const MOST_DOUBLINGS: u32 = 4;
/// How long a job that was told to stop may go on before its task is ended.
const GRACE: Duration = Duration::from_secs(30);

/// While one write to the catalog takes longer than this, no job can store anything.
const LONG_WRITE: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 5_000 });

/// Someone who starts everything afresh does not wait for a page that reads for longer.
const SLOW_READ: Duration = Duration::from_secs(10);

/// What a job has done so far, the amount first. Any change shows that it is alive.
pub(crate) type Mark = [u64; 3];

/// A job that uses a provider and runs now.
pub(crate) struct Pulse {
    task: AbortHandle,
    provider: Option<ProviderEndpointId>,
    mark: Mark,
    /// When the mark last changed.
    moved: Option<Instant>,
    /// It got further than where it began.
    advanced: bool,
    started: Instant,
    finishing: bool,
    /// What its provider had sent when it last moved.
    received: u64,
    told_to_stop: Option<Instant>,
    /// It stood still, and its next run gets more time.
    restarted: bool,
}

impl Pulse {
    fn still_for(&self) -> Duration {
        self.moved.unwrap_or(self.started).elapsed()
    }
}

/// The running network jobs, and how often each unfinished one was restarted.
pub(crate) struct Pulses {
    running: HashMap<JobId, Pulse>,
    restarts: HashMap<JobId, u32>,
    patience: Duration,
}

impl Default for Pulses {
    fn default() -> Self {
        Self {
            running: HashMap::new(),
            restarts: HashMap::new(),
            patience: PATIENCE,
        }
    }
}

impl Pulses {
    /// Jobs that stood still for too long.
    fn stuck(&self) -> Vec<JobId> {
        let is_stuck = |(id, pulse): (&JobId, &Pulse)| {
            let doublings = self.restarts.get(id).copied().unwrap_or(0);
            let limit = self.patience * 2u32.pow(doublings.min(MOST_DOUBLINGS));
            let limit = limit * if pulse.finishing { FINISHING } else { 1 };
            (pulse.told_to_stop.is_none() && pulse.still_for() > limit).then_some(*id)
        };
        self.running.iter().filter_map(is_stuck).collect()
    }
}

impl JobRunner {
    /// What the provider has sent since the application was started, or all of them.
    fn received(&self, provider: Option<ProviderEndpointId>) -> u64 {
        let pools = self.media_coordinator.pools();
        let pools = pools
            .iter()
            .filter(|pool| provider.is_none_or(|id| id == pool.endpoint_id()));
        pools.map(|pool| pool.meter().transferred()).sum()
    }

    pub(crate) fn watch_pulse(
        &self,
        id: JobId,
        provider: Option<ProviderEndpointId>,
        finishing: bool,
        task: AbortHandle,
    ) {
        let pulse = Pulse {
            task,
            provider,
            mark: Mark::default(),
            moved: None,
            advanced: false,
            started: Instant::now(),
            finishing,
            received: self.received(provider),
            told_to_stop: None,
            restarted: false,
        };
        self.pulses().running.insert(id, pulse);
    }

    /// The job is at `mark`. `finishing` means that nothing is left to fetch.
    pub(crate) fn beat(&self, id: JobId, mark: Mark, finishing: bool) {
        if let Some(pulse) = self.pulses().running.get_mut(&id)
            && (pulse.mark != mark || pulse.finishing != finishing)
        {
            // The first mark only says how much was there already.
            pulse.advanced |= pulse.moved.is_some() && mark[0] > pulse.mark[0];
            (pulse.mark, pulse.finishing) = (mark, finishing);
            pulse.moved = Some(Instant::now());
            pulse.received = self.received(pulse.provider);
        }
    }

    /// The task of the job has ended. Returns whether it got anything done.
    pub(crate) fn end_pulse(&self, id: JobId) -> bool {
        let mut pulses = self.pulses();
        let Some(pulse) = pulses.running.remove(&id) else {
            return false;
        };
        if !pulse.restarted {
            pulses.restarts.remove(&id);
        }
        pulse.advanced
    }

    #[cfg(test)]
    pub(crate) fn set_patience(&self, patience: Duration) {
        self.pulses().patience = patience;
    }

    /// Puts jobs that stand still back in the queue, so that they go on from what is stored,
    /// and ends the tasks of those that did not stop. This may wait for the catalog.
    pub(crate) fn restart_stuck_jobs(&self) -> Result<(), ContractError> {
        self.end_deaf_tasks();
        // Jobs that wait for the catalog are not stuck, and a restart would only wait as well.
        let write = self.catalog.current_write();
        if write.is_some_and(|write| write.since.elapsed() > LONG_WRITE) {
            for pulse in self.pulses().running.values_mut() {
                pulse.moved = Some(Instant::now());
            }
            return Ok(());
        }
        if self.pulses().stuck().is_empty() {
            return Ok(());
        }
        let _claims = self.lock_claims();
        let _guard = self.transition();
        // Whatever held these locks may have held up the jobs as well.
        let stuck = self.pulses().stuck();
        for id in stuck {
            let (provider, still, silent, again) = {
                let mut pulses = self.pulses();
                let Some(pulse) = pulses.running.get_mut(&id) else {
                    continue;
                };
                pulse.restarted = true;
                let silent = self.received(pulse.provider) == pulse.received;
                let (provider, still) = (pulse.provider, pulse.still_for());
                let restarts = pulses.restarts.entry(id).or_default();
                *restarts += 1;
                (provider, still, silent, *restarts > 1)
            };
            tracing::warn!(job_id = %id, still_secs = still.as_secs(), silent, "a job stood still and is restarted");
            // Its connections may be the ones that hang. If the provider sent something to
            // others, the job gets a second try before theirs are given up too.
            if silent || again {
                for pool in self.media_coordinator.pools() {
                    if provider.is_none_or(|id| id == pool.endpoint_id()) {
                        pool.renew();
                    }
                }
            }
            self.requeue_running_job(id)?;
        }
        self.notify();
        Ok(())
    }

    /// A job that was stopped while it waits for something that never comes would keep its
    /// place, and could not be started again.
    fn end_deaf_tasks(&self) {
        let told: Vec<_> = {
            let cancels = self.cancels();
            let told = cancels
                .iter()
                .filter(|(_, flag)| flag.load(Ordering::Acquire));
            told.map(|(id, _)| *id).collect()
        };
        let mut pulses = self.pulses();
        for id in told {
            let Some(pulse) = pulses.running.get_mut(&id) else {
                continue;
            };
            let since = *pulse.told_to_stop.get_or_insert_with(Instant::now);
            if since.elapsed() > GRACE {
                tracing::error!(job_id = %id, "a job did not stop when it was told to, and is ended");
                pulse.task.abort();
            }
        }
    }

    /// Gives up all connections and what waits for a pause to end.
    fn renew_connections(&self) {
        for pool in self.media_coordinator.pools() {
            pool.renew();
        }
        self.waits().clear();
    }

    /// Starts all network work afresh. Returns how many jobs were restarted, and how many go
    /// on that had been given up because of their provider.
    fn start_afresh(&self) -> Result<(usize, usize), ContractError> {
        // First of all, because the rest may have to wait for a job that hangs.
        self.renew_connections();
        let _claims = self.lock_claims();
        let restarted = self.requeue_network_jobs()?;
        let again = JobStore(&self.catalog).retry_unreachable()?;
        for id in &again {
            self.events
                .publish("job_updated", json!({"job_id": id, "state": "queued"}));
        }
        Ok((restarted, again.len()))
    }
}

/// How long a request to start afresh waits for the jobs.
const ANSWER_WITHIN: Duration = Duration::from_secs(2);

/// For someone who thinks that the providers are stuck. The connections are given up at once.
/// The jobs follow when the catalog can be written, which may take a while, so the answer says
/// when that is still to come.
pub(crate) async fn refresh_providers(
    State(state): State<Arc<AppState>>,
) -> Result<Response, ApiError> {
    state.jobs_runner.renew_connections();
    // Whoever asks for this has waited long enough for what the pages read.
    state.catalog.end_long_reads(SLOW_READ);
    let runner = state.jobs_runner.clone();
    // Whoever asks again while one waits gets the same answer, and nothing piles up.
    if runner.refreshing.swap(true, Ordering::AcqRel) {
        return Ok(refresh_goes_on());
    }
    let refreshing = Refreshing(runner);
    let task = tokio::task::spawn_blocking(move || {
        let done = restart_all(&state);
        drop(refreshing);
        if let Err(err) = &done {
            tracing::warn!(error = %err, "unable to start the network jobs afresh");
        }
        done
    });
    let Ok(done) = tokio::time::timeout(ANSWER_WITHIN, task).await else {
        return Ok(refresh_goes_on());
    };
    let (restarted, resumed) =
        done.map_err(|err| ContractError::Persistence(format!("refresh task: {err}")))??;
    Ok(json_ok(
        json!({"restarted_jobs": restarted, "resumed_jobs": resumed}),
    ))
}

struct Refreshing(Arc<JobRunner>);

impl Drop for Refreshing {
    fn drop(&mut self) {
        self.0.refreshing.store(false, Ordering::Release);
    }
}

fn refresh_goes_on() -> Response {
    json_with_status(StatusCode::ACCEPTED, json!({"waiting": true}))
}

fn restart_all(state: &AppState) -> Result<(usize, usize), ContractError> {
    if !state.media_coordinator.has_pools() {
        state.reload_provider_pools()?;
    }
    let done = state.jobs_runner.start_afresh()?;
    let (restarted, resumed) = done;
    tracing::info!(restarted, resumed, "started the network jobs afresh");
    state.scan_now.store(true, Ordering::Release);
    state.jobs_runner.notify();
    state
        .events
        .publish("connection_updated", json!({"regained": true}));
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bindiggity_contracts::FailureClass;
    use bindiggity_engine::catalog::SqliteCatalog;
    use bindiggity_engine::jobs::{JobKind, JobState};
    use bindiggity_engine::media::MediaCoordinator;
    use bindiggity_engine::nntp::{Endpoint, Pool};
    use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    const GROUP: &str = "alt.binaries.example";

    /// A provider that allows one connection, and a crawl of its only newsgroup.
    struct Fixture {
        catalog: Arc<SqliteCatalog>,
        pool: Arc<Pool>,
        runner: Arc<JobRunner>,
        payload: String,
        dir: PathBuf,
        _sim: SimHandle,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        async fn new() -> Self {
            let article = |number| SimArticle {
                article_number: number,
                message_id: format!("<{number}@test>"),
                subject: format!("photo-{number}.jpg (1/1)"),
                from: "poster@test".into(),
                date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                declared_bytes: 1000,
                raw_body_lines: vec![],
            };
            let group = SimGroup {
                name: GROUP.into(),
                articles: (1..=20).map(|number| (number, article(number))).collect(),
            };
            let sim = SimServer::start(SimConfig {
                groups: [(GROUP.into(), group)].into(),
                ..Default::default()
            })
            .await
            .unwrap();
            let dir = std::env::temp_dir().join(format!("bd-stuck-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
            let (host, port) = ("127.0.0.1", sim.addr.port());
            let (id, group_id, epoch_id) = catalog
                .ensure_provider_group_epoch("primary", host, port, GROUP)
                .unwrap();
            let mut roots = rustls::RootCertStore::empty();
            roots.add(sim.cert_der.clone().into()).unwrap();
            let endpoint = Endpoint {
                id,
                host: host.into(),
                port,
                server_name: "localhost".into(),
                credentials: None,
                compress: false,
                roots,
            };
            let pool = Arc::new(Pool::new(endpoint, std::num::NonZeroUsize::MIN).unwrap());
            let media = MediaCoordinator::new(catalog.clone(), 1024, 1024);
            media.replace_pools(vec![pool.clone()]);
            let runner = JobRunner::new(catalog.clone(), crate::sse::EventBus::new(64), media);
            let payload = json!({"group_id": group_id, "epoch_id": epoch_id, "group_name": GROUP})
                .to_string();
            Self {
                catalog,
                pool,
                runner,
                payload,
                dir,
                _sim: sim,
            }
        }

        fn enqueue(&self) -> JobId {
            JobStore(&self.catalog)
                .enqueue(JobKind::HeaderCrawl, &self.payload, None, 1)
                .unwrap()
        }

        fn state(&self, id: JobId) -> JobState {
            JobStore(&self.catalog).get(id).unwrap().unwrap().state
        }

        async fn succeeds(&self, id: JobId) {
            for _ in 0..1000 {
                if self.state(id) == JobState::Succeeded {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("{:?}", JobStore(&self.catalog).get(id).unwrap());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_crawl_that_stands_still_is_restarted_with_new_connections() {
        let f = Fixture::new().await;
        // Something took the only connection and never gives it back.
        let hanging = f.pool.for_viewer().acquire().await.unwrap();
        let crawl = f.enqueue();
        let runner = f.runner.spawn();
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(f.state(crawl), JobState::Running);
        f.runner.set_patience(Duration::from_secs(1));
        f.succeeds(crawl).await;
        drop(hanging);
        runner.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refresh_restarts_what_hangs_and_queues_what_the_provider_broke() {
        let f = Fixture::new().await;
        let store = JobStore(&f.catalog);
        let given_up = |class| {
            let id = f.enqueue();
            store.claim_next().unwrap().unwrap();
            assert_eq!(store.fail(id, class, "failed").unwrap(), JobState::Failed);
            id
        };
        let older = given_up(FailureClass::TransientRemote);
        let newest = given_up(FailureClass::TransientRemote);
        assert_eq!(f.runner.start_afresh().unwrap(), (0, 1));
        assert_eq!(
            f.state(older),
            JobState::Failed,
            "a later crawl does its work"
        );
        assert_eq!(f.state(newest), JobState::Queued);

        let hanging = f.pool.for_viewer().acquire().await.unwrap();
        let stopping = Arc::new(AtomicBool::new(false));
        let runner = f.runner.spawn_until(stopping.clone());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(f.state(newest), JobState::Running);
        assert_eq!(f.runner.start_afresh().unwrap(), (1, 0));
        f.runner.notify();
        f.succeeds(newest).await;
        drop(hanging);
        // Ending the task would leave a claim that is under way, and it could take the next job.
        stopping.store(true, Ordering::Release);
        f.runner.notify();
        runner.await.unwrap();

        let other = given_up(FailureClass::SourceAbsent);
        assert_eq!(f.runner.start_afresh().unwrap(), (0, 0));
        assert_eq!(f.state(other), JobState::Failed);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_panic_under_the_claim_lock_does_not_stop_the_queue() {
        let f = Fixture::new().await;
        let owner = f.runner.clone();
        let panicked = std::thread::spawn(move || {
            let _claims = owner.lock_claims();
            panic!("while the claim lock is held");
        });
        assert!(panicked.join().is_err());
        let crawl = f.enqueue();
        let runner = f.runner.spawn();
        f.succeeds(crawl).await;
        runner.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_job_that_waits_for_the_catalog_is_not_restarted() {
        let f = Fixture::new().await;
        let hanging = f.pool.for_viewer().acquire().await.unwrap();
        let crawl = f.enqueue();
        let runner = f.runner.spawn();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(f.state(crawl), JobState::Running);

        // Another program holds up a write, and with it all that come later.
        let mut other = rusqlite::Connection::open(f.dir.join("catalog.db")).unwrap();
        let held = other
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let (catalog, payload) = (f.catalog.clone(), f.payload.clone());
        let write = std::thread::spawn(move || {
            JobStore(&catalog).enqueue(JobKind::GroupingRefresh, &payload, None, 1)
        });
        tokio::time::sleep(LONG_WRITE * 2).await;
        f.runner.set_patience(Duration::from_millis(500));
        for _ in 0..10 {
            let asked = Instant::now();
            f.runner.restart_stuck_jobs().unwrap();
            assert!(asked.elapsed() < LONG_WRITE, "it waits for the write too");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        f.runner.set_patience(PATIENCE);
        drop(held);
        write.join().unwrap().unwrap();
        assert_eq!(f.state(crawl), JobState::Running);
        assert!(f.runner.pulses().restarts.is_empty());
        drop(hanging);
        f.succeeds(crawl).await;
        runner.abort();
    }

    #[test]
    fn the_time_limit_grows_with_each_restart_and_at_the_end_of_a_job() {
        let pulse = |finishing| Pulse {
            task: tokio::runtime::Runtime::new()
                .unwrap()
                .spawn(async {})
                .abort_handle(),
            provider: None,
            mark: Mark::default(),
            moved: None,
            advanced: false,
            started: Instant::now() - Duration::from_secs(25),
            finishing,
            received: 0,
            told_to_stop: None,
            restarted: false,
        };
        let mut pulses = Pulses {
            patience: Duration::from_secs(10),
            ..Default::default()
        };
        let id = JobId(1);
        let mut is_stuck = |restarts, finishing| {
            pulses.restarts.insert(id, restarts);
            pulses.running.insert(id, pulse(finishing));
            !pulses.stuck().is_empty()
        };
        assert!(is_stuck(0, false) && is_stuck(1, false));
        assert!(!is_stuck(2, false) && !is_stuck(0, true));
    }
}
