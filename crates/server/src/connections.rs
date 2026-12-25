//! Goes on by itself after a lost connection (AID-017): network jobs wait for their provider,
//! and lost providers are tried until they answer.

use crate::api::{ApiError, AppState, json_ok};
use crate::worker::JobRunner;
use axum::extract::State;
use axum::response::Response;
use bindiggity_contracts::{JobId, ProviderEndpointId};
use bindiggity_engine::jobs::coordinator::Coordinator;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(500);

/// Pause after `failures` transient failures in a row: 1 s, 2 s, 4 s ... capped at 60 s.
fn transient_backoff(failures: u32) -> Duration {
    match failures {
        0 => Duration::ZERO,
        n => Duration::from_secs(1u64 << (n - 1).min(6)).min(Duration::from_secs(60)),
    }
}

/// What network jobs wait for after a failure that should pass.
#[derive(Default)]
pub(crate) struct NetworkWaits {
    /// Failures in a row and the end of the pause, for the crawls of each provider. Downloads
    /// use every provider and count as `None`.
    pauses: HashMap<Option<ProviderEndpointId>, (u32, Instant)>,
    /// Jobs that need one of these providers, which could not be reached.
    parked: HashMap<JobId, Vec<ProviderEndpointId>>,
}

/// What may not be claimed now.
pub(crate) struct HeldNow {
    pub downloads: bool,
    /// Providers whose crawls wait.
    pub providers: HashSet<ProviderEndpointId>,
    pub jobs: Vec<JobId>,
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

    /// Time until the first pause ends.
    pub fn next_end(&self) -> Option<Duration> {
        let now = Instant::now();
        let ends = self.pauses.values().map(|(_, until)| *until);
        Some(ends.filter(|until| *until > now).min()? - now)
    }

    fn is_paused(&self, provider: Option<ProviderEndpointId>) -> bool {
        let pause = self.pauses.get(&provider);
        pause.is_some_and(|(_, until)| *until > Instant::now())
    }
}

impl JobRunner {
    pub(crate) fn held_now(&self) -> HeldNow {
        let pools = self.media_coordinator.pools();
        let mut waits = self.waits();
        let lost: HashSet<_> = pools
            .iter()
            .filter(|pool| pool.is_unreachable())
            .map(|pool| pool.endpoint_id())
            .collect();
        waits
            .parked
            .retain(|_, needed| needed.iter().any(|id| lost.contains(id)));
        let paused = pools.iter().map(|pool| pool.endpoint_id());
        HeldNow {
            downloads: waits.is_paused(None),
            providers: paused
                .filter(|&id| lost.contains(&id) || waits.is_paused(Some(id)))
                .collect(),
            jobs: waits.parked.keys().copied().collect(),
        }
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
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(TICK).await;
            while attempts.try_join_next().is_some() {}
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
                attempts.spawn(async move { pool.probe().await.is_ok() });
            }
        }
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
