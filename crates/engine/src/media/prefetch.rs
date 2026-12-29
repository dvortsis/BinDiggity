//! Fetching the media next to the open one ahead of time (`MRC-003`).
//!
//! The viewer declares a scope: the open file and its nearest neighbours. One file at a time is
//! fetched into the ordinary payload cache, inside a fixed byte budget and only while nothing a
//! person asked for is waiting. A new scope replaces the previous one.

use super::{MediaCoordinator, Purpose, Reply};
use crate::catalog::SqliteCatalog;
use crate::jobs::coordinator::Coordinator;
use crate::jobs::schedule::{HoldReason, ScheduleStore};
use crate::storage::lifecycle::disk_is_low;
use bindiggity_contracts::{ContractError, FileId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Two items ahead and one behind.
pub const MAX_CANDIDATES: usize = 3;
/// Bytes fetched ahead and not yet looked at, including the reservation of the running fetch.
const BYTE_BUDGET: u64 = 32 * 1024 * 1024;
/// Reserved for an article whose size the catalog does not know.
const UNKNOWN_ARTICLE_BYTES: u64 = 4 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
/// A scope must stay unchanged this long, so stepping quickly through files fetches nothing.
const SETTLE: Duration = Duration::from_millis(300);
const RECHECK: Duration = Duration::from_secs(1);
const ERROR_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_ERROR_COOLDOWN: Duration = Duration::from_secs(15 * 60);
const WASTE_COOLDOWN: Duration = Duration::from_secs(10 * 60);
const OUTCOMES: usize = 12;
const MIN_OUTCOMES: usize = 8;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefetchScope {
    /// Increases with every change in one viewer.
    pub generation: u64,
    pub current: FileId,
    /// Nearest first.
    pub candidates: Vec<FileId>,
}

/// Why nothing is being fetched ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrefetchHold {
    SwitchedOff,
    Profile,
    Paused,
    QuietHours,
    Offline,
    NoProvider,
    RequestedWork,
    LowDisk,
    ProviderErrors,
    RarelyUsed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PrefetchStatus {
    pub hold: Option<PrefetchHold>,
    pub ready_files: usize,
    pub ready_bytes: u64,
    pub used: u64,
    pub unused: u64,
}

#[derive(Default)]
struct State {
    scope: Option<(PrefetchScope, Instant)>,
    /// Files already tried for the current scope.
    tried: HashSet<FileId>,
    /// Fetched ahead and not opened yet.
    ready: BTreeMap<FileId, u64>,
    outcomes: VecDeque<bool>,
    failures: u32,
    cooldown: Option<(Instant, PrefetchHold)>,
    status: PrefetchStatus,
}

impl State {
    fn wants(&self, file_id: FileId) -> bool {
        self.scope.as_ref().is_some_and(|(scope, _)| {
            scope.current == file_id || scope.candidates.contains(&file_id)
        })
    }

    fn outcome(&mut self, used: bool) {
        if used {
            self.status.used += 1;
        } else {
            self.status.unused += 1;
        }
        self.outcomes.push_back(used);
        if self.outcomes.len() > OUTCOMES {
            self.outcomes.pop_front();
        }
        let useful = self.outcomes.iter().filter(|used| **used).count();
        if self.outcomes.len() >= MIN_OUTCOMES && useful * 4 < self.outcomes.len() {
            self.outcomes.clear();
            self.cooldown = Some((Instant::now() + WASTE_COOLDOWN, PrefetchHold::RarelyUsed));
        }
    }

    fn drop_unwanted(&mut self) {
        let gone: Vec<_> = self
            .ready
            .keys()
            .copied()
            .filter(|id| !self.wants(*id))
            .collect();
        for id in gone {
            self.ready.remove(&id);
            self.outcome(false);
        }
    }
}

#[derive(Default)]
pub(super) struct Prefetcher {
    state: Mutex<State>,
    wake: Notify,
}

impl Prefetcher {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("prefetch lock")
    }

    /// A person opened this file.
    pub(super) fn note_use(&self, file_id: FileId) {
        let mut state = self.lock();
        if state.ready.remove(&file_id).is_some() {
            state.outcome(true);
        }
    }

    pub(super) fn files(&self) -> Vec<FileId> {
        self.lock().ready.keys().copied().collect()
    }

    pub(super) fn forget(&self, matches: impl Fn(FileId) -> bool) {
        self.lock().ready.retain(|id, _| !matches(*id));
    }

    async fn unwanted(&self, media: &MediaCoordinator, file_id: FileId) {
        loop {
            let changed = self.wake.notified();
            // A fetch that somebody is now waiting for is no longer speculative.
            if !self.lock().wants(file_id) && !media.is_awaited(file_id) {
                return;
            }
            let _ = tokio::time::timeout(RECHECK, changed).await;
        }
    }
}

fn size_estimate(catalog: &SqliteCatalog, file_id: FileId) -> Result<u64, ContractError> {
    Ok(catalog
        .get_file_segments(file_id)?
        .iter()
        .map(|segment| {
            segment
                .range_end
                .saturating_sub(segment.range_start)
                .max(segment.declared_bytes.unwrap_or(UNKNOWN_ARTICLE_BYTES))
        })
        .fold(0, u64::saturating_add))
}

impl MediaCoordinator {
    /// Replaces the viewer's scope. Returns how many neighbours may be fetched ahead.
    pub fn set_prefetch_scope(&self, mut scope: PrefetchScope) -> Result<usize, ContractError> {
        let window = Coordinator(&self.catalog).get_profile()?.1.prefetch_window as usize;
        scope.candidates.truncate(MAX_CANDIDATES.min(window));
        scope.candidates.retain(|id| *id != scope.current);
        let accepted = scope.candidates.len();
        let mut state = self.prefetch.lock();
        state.tried.clear();
        state.scope = Some((scope, Instant::now()));
        state.drop_unwanted();
        drop(state);
        self.prefetch.wake.notify_waiters();
        Ok(accepted)
    }

    /// Ends all speculative work, for example when the session is locked.
    pub fn clear_prefetch(&self) {
        let mut state = self.prefetch.lock();
        state.scope = None;
        state.ready.clear();
        drop(state);
        self.prefetch.wake.notify_waiters();
    }

    pub fn prefetch_status(&self) -> PrefetchStatus {
        let state = self.prefetch.lock();
        PrefetchStatus {
            ready_files: state.ready.len(),
            ready_bytes: state.ready.values().sum(),
            ..state.status
        }
    }

    fn prefetch_hold(&self) -> Result<Option<PrefetchHold>, ContractError> {
        {
            let mut state = self.prefetch.lock();
            match state.cooldown {
                Some((until, hold)) if Instant::now() < until => return Ok(Some(hold)),
                _ => state.cooldown = None,
            }
        }
        let coordinator = Coordinator(&self.catalog);
        if coordinator.is_offline()? {
            return Ok(Some(PrefetchHold::Offline));
        }
        if coordinator.is_paused_all()? {
            return Ok(Some(PrefetchHold::Paused));
        }
        if !coordinator.is_switch_enabled("optional_automation")?
            || !coordinator.is_switch_enabled("auto_prefetch")?
        {
            return Ok(Some(PrefetchHold::SwitchedOff));
        }
        match ScheduleStore(&self.catalog)
            .load()?
            .optional_hold(jiff::Timestamp::now().as_second())
        {
            Some(HoldReason::QuietHours) => return Ok(Some(PrefetchHold::QuietHours)),
            Some(_) => return Ok(Some(PrefetchHold::Paused)),
            None => {}
        }
        if coordinator.get_profile()?.1.prefetch_window == 0 {
            return Ok(Some(PrefetchHold::Profile));
        }
        let pools = self.background_pools();
        if pools.is_empty() {
            return Ok(Some(PrefetchHold::NoProvider));
        }
        if pools.iter().all(|pool| pool.is_unreachable()) {
            return Ok(Some(PrefetchHold::ProviderErrors));
        }
        if self.foreground_active() > 0
            || pools.iter().any(|pool| {
                let load = pool.load();
                // Leave one connection free for whatever the person asks for next.
                load.waiting > 0 || (load.active > 0 && load.active + 1 >= load.active_limit)
            })
        {
            return Ok(Some(PrefetchHold::RequestedWork));
        }
        if self
            .storage_root()
            .is_some_and(|root| disk_is_low(root.path()) || disk_is_low(root.cache_path()))
        {
            return Ok(Some(PrefetchHold::LowDisk));
        }
        Ok(None)
    }

    /// The next file to fetch, with the bytes reserved for it.
    fn next_prefetch(&self) -> Result<Option<(FileId, u64)>, ContractError> {
        let (current, candidates, held) = {
            let state = self.prefetch.lock();
            let Some((scope, since)) = &state.scope else {
                return Ok(None);
            };
            if since.elapsed() < SETTLE {
                return Ok(None);
            }
            let candidates: Vec<_> = scope
                .candidates
                .iter()
                .copied()
                .filter(|id| !state.tried.contains(id))
                .collect();
            (scope.current, candidates, state.ready.values().sum::<u64>())
        };
        // Fetching ahead must never push the open file out of the cache.
        let budget = BYTE_BUDGET.min(self.payload_room_beside(current));
        for file_id in candidates {
            if self.is_cached(file_id) || self.is_awaited(file_id) {
                continue;
            }
            let size = size_estimate(&self.catalog, file_id)?;
            if size > 0 && held.saturating_add(size) <= budget {
                return Ok(Some((file_id, size)));
            }
        }
        Ok(None)
    }

    async fn prefetch_one(&self, file_id: FileId, reserved: u64) {
        self.prefetch.lock().tried.insert(file_id);
        let outcome: Option<Reply> = tokio::select! {
            reply = tokio::time::timeout(
                FETCH_TIMEOUT,
                self.retrieve_for(file_id, Purpose::Prefetch { limit: reserved }),
            ) => Some(reply.unwrap_or_else(|_| {
                Err(ContractError::Persistence("prefetch time limit reached".into()))
            })),
            () = self.prefetch.unwanted(self, file_id) => None,
        };
        let outage = self
            .background_pools()
            .iter()
            .all(|pool| pool.is_unreachable());
        let mut state = self.prefetch.lock();
        match outcome {
            // It goes on when the connection is back, without a pause of its own.
            Some(Err(_)) if outage => {
                state.tried.remove(&file_id);
            }
            Some(Ok(bytes)) => {
                state.failures = 0;
                state.ready.insert(file_id, bytes.len() as u64);
                state.drop_unwanted();
            }
            // A blocked, incomplete or oversized file says nothing about the provider.
            Some(Err(ContractError::Persistence(message))) if message.contains("Transient") => {
                let wait = ERROR_COOLDOWN
                    .saturating_mul(1 << state.failures.min(5))
                    .min(MAX_ERROR_COOLDOWN);
                state.failures += 1;
                state.cooldown = Some((Instant::now() + wait, PrefetchHold::ProviderErrors));
            }
            Some(Err(_)) | None => {}
        }
    }

    /// Runs until `stopping` is set. Start it once.
    pub async fn run_prefetch(&self, stopping: &AtomicBool) {
        while !stopping.load(Ordering::Acquire) {
            let changed = self.prefetch.wake.notified();
            let next = self
                .next_prefetch()
                .inspect_err(|err| tracing::warn!(error = %err, "unable to plan prefetch"))
                .unwrap_or(None);
            let hold = match next {
                Some(_) => self.prefetch_hold().unwrap_or(Some(PrefetchHold::Paused)),
                None => None,
            };
            self.prefetch.lock().status.hold = hold;
            match next {
                Some((file_id, reserved)) if hold.is_none() => {
                    self.prefetch_one(file_id, reserved).await;
                }
                _ => {
                    let wait = if self.prefetch.lock().scope.is_some() {
                        SETTLE
                    } else {
                        RECHECK
                    };
                    let _ = tokio::time::timeout(wait, changed).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CrawlCandidate;
    use crate::catalog::test_support::{seed_epoch, unique_temp_dir};
    use crate::nntp::{Endpoint, Pool};
    use bindiggity_contracts::{ContentType, EpochId, ProviderEndpointId};
    use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
    use std::sync::Arc;

    const FILE_BYTES: usize = 100;

    struct Fixture {
        media: Arc<MediaCoordinator>,
        pool: Arc<Pool>,
        catalog: Arc<SqliteCatalog>,
        files: Vec<FileId>,
        dir: std::path::PathBuf,
        _sim: SimHandle,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Six one-article photos on a provider that allows four connections.
    async fn fixture(payload_budget: u64) -> Fixture {
        let dir = unique_temp_dir("prefetch");
        let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
        seed_epoch(&catalog);
        let mut articles = std::collections::BTreeMap::new();
        let mut candidates = Vec::new();
        for number in 1..=6u64 {
            let data = [number as u8; FILE_BYTES];
            let name = format!("photo{number}.jpg");
            let message_id = format!("<{number}@example.test>");
            articles.insert(
                number,
                SimArticle {
                    article_number: number,
                    message_id: message_id.clone(),
                    subject: name.clone(),
                    from: "poster".into(),
                    date: String::new(),
                    declared_bytes: FILE_BYTES as u64,
                    raw_body_lines: vec![
                        format!("=ybegin line=128 size={FILE_BYTES} name={name}"),
                        String::from_utf8(crate::reconstruction::encode_line(&data)).unwrap(),
                        format!(
                            "=yend size={FILE_BYTES} pcrc32={:08x}",
                            crc32fast::hash(&data)
                        ),
                    ],
                },
            );
            candidates.push(CrawlCandidate {
                message_id: Some(message_id),
                raw_subject: name.clone(),
                base_subject: name.clone(),
                sender: Some("poster".into()),
                post_date_utc: None,
                declared_bytes: Some(FILE_BYTES as i64),
                article_number: number as i64,
                observed_at_utc: 1,
                filename: Some(name),
                content_type: ContentType::Photos,
                part_number: 1,
                total_parts: 1,
                range_start: 0,
                range_end: FILE_BYTES as i64,
            });
        }
        catalog
            .ingest_crawl_batch(EpochId(1), 1, 6, "processed", &candidates)
            .unwrap();
        let group = SimGroup {
            name: "alt.test".into(),
            articles,
        };
        let sim = SimServer::start(SimConfig {
            groups: [(group.name.clone(), group)].into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(rustls_pki_types::CertificateDer::from(sim.cert_der.clone()))
            .unwrap();
        let pool = Arc::new(
            Pool::new(
                Endpoint {
                    id: ProviderEndpointId(1),
                    host: "127.0.0.1".into(),
                    port: sim.addr.port(),
                    server_name: "localhost".into(),
                    roots,
                    credentials: None,
                    compress: false,
                },
                4.try_into().unwrap(),
            )
            .unwrap(),
        );
        let files = {
            let handle = catalog.lock().unwrap();
            let mut stmt = handle
                .conn
                .prepare("SELECT file_id FROM files ORDER BY display_filename")
                .unwrap();
            stmt.query_map([], |r| r.get(0).map(FileId))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(files.len(), 6);
        let media = MediaCoordinator::new(catalog.clone(), payload_budget, 8);
        media.replace_pools(vec![pool.clone()]);
        Fixture {
            media,
            pool,
            catalog,
            files,
            dir,
            _sim: sim,
        }
    }

    impl Fixture {
        fn scope(&self, generation: u64, current: usize, candidates: &[usize]) -> usize {
            self.media
                .set_prefetch_scope(PrefetchScope {
                    generation,
                    current: self.files[current],
                    candidates: candidates.iter().map(|i| self.files[*i]).collect(),
                })
                .unwrap()
        }

        fn settle(&self) {
            let mut state = self.media.prefetch.lock();
            state.scope.as_mut().unwrap().1 = Instant::now() - SETTLE;
        }

        /// Fetches everything the current scope allows.
        async fn drain(&self) {
            self.settle();
            while let Some((file, reserved)) = self.media.next_prefetch().unwrap() {
                assert_eq!(self.media.prefetch_hold().unwrap(), None);
                self.media.prefetch_one(file, reserved).await;
            }
        }

        fn cached(&self) -> Vec<usize> {
            (0..self.files.len())
                .filter(|i| self.media.is_cached(self.files[*i]))
                .collect()
        }
    }

    #[tokio::test]
    async fn neighbours_are_ready_before_they_are_opened() {
        let f = fixture(10_000).await;
        f.media.get_or_retrieve(f.files[1]).await.unwrap();
        assert_eq!(f.scope(1, 1, &[2, 3, 0, 4]), MAX_CANDIDATES);
        f.drain().await;
        assert_eq!(f.cached(), [0, 1, 2, 3], "two ahead, one behind, no more");
        let commands = f.pool.load().completed_commands;
        f.media.get_or_retrieve(f.files[2]).await.unwrap();
        assert_eq!(f.pool.load().completed_commands, commands);
        let status = f.media.prefetch_status();
        assert_eq!((status.used, status.unused, status.ready_files), (1, 0, 2));
    }

    #[tokio::test]
    async fn the_background_loop_waits_for_the_scope_to_settle() {
        let f = fixture(10_000).await;
        let stopping = AtomicBool::new(false);
        let watch = async {
            for generation in 0..4 {
                f.scope(generation, 0, &[1 + generation as usize]);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(f.cached().is_empty(), "stepping quickly fetches nothing");
            while f.cached().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            stopping.store(true, Ordering::Release);
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(f.media.run_prefetch(&stopping), watch)
        })
        .await
        .unwrap();
        assert_eq!(f.cached(), [4], "only the last scope counts");
    }

    #[tokio::test]
    async fn the_open_file_keeps_its_place_in_a_full_cache() {
        let f = fixture(2 * FILE_BYTES as u64 + 50).await;
        f.media.get_or_retrieve(f.files[0]).await.unwrap();
        f.scope(1, 0, &[1, 2]);
        f.drain().await;
        assert_eq!(f.cached(), [0, 1], "the second neighbour does not fit");
    }

    #[tokio::test]
    async fn requested_work_switches_and_pauses_hold_it_back() {
        let f = fixture(10_000).await;
        let hold = || f.media.prefetch_hold().unwrap();
        assert_eq!(hold(), None);
        {
            let _opening = super::super::ForegroundGuard::new(&f.media.foreground.active);
            assert_eq!(hold(), Some(PrefetchHold::RequestedWork));
        }
        f.pool.set_active_limit(2);
        let downloading = f.pool.acquire().await.unwrap();
        assert_eq!(hold(), Some(PrefetchHold::RequestedWork), "one stays free");
        drop(downloading);
        let coordinator = Coordinator(&f.catalog);
        for (key, value, expected) in [
            ("offline_mode", true, PrefetchHold::Offline),
            ("pause_all", true, PrefetchHold::Paused),
            ("auto_prefetch", false, PrefetchHold::SwitchedOff),
            ("optional_automation", false, PrefetchHold::SwitchedOff),
        ] {
            coordinator.set_switch(key, value, None).unwrap();
            assert_eq!(hold(), Some(expected), "{key}");
            coordinator.set_switch(key, !value, None).unwrap();
        }
        let store = ScheduleStore(&f.catalog);
        let mut schedule = store.load().unwrap();
        schedule
            .providers
            .insert(ProviderEndpointId(1), Default::default());
        store.save(&schedule).unwrap();
        assert_eq!(hold(), Some(PrefetchHold::NoProvider));
        schedule.providers.clear();
        store.save(&schedule).unwrap();
        coordinator
            .set_profile("background", None, None, None)
            .unwrap();
        assert_eq!(hold(), Some(PrefetchHold::Profile));
        assert_eq!(f.scope(1, 0, &[1, 2]), 0);
    }

    #[tokio::test]
    async fn a_superseded_fetch_stops_unless_someone_waits_for_it() {
        let f = fixture(10_000).await;
        // All connections are busy, so the fetch cannot finish by itself.
        let mut busy = Vec::new();
        for _ in 0..4 {
            busy.push(f.pool.acquire().await.unwrap());
        }
        f.scope(1, 0, &[1]);
        let move_on = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            f.scope(2, 4, &[5]);
        };
        let fetch = f.media.prefetch_one(f.files[1], 1_000);
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(fetch, move_on)
        })
        .await
        .expect("the obsolete fetch must stop");
        assert!(f.cached().is_empty());

        f.scope(3, 0, &[1]);
        let open = f.media.get_or_retrieve(f.files[1]);
        let move_on = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            f.scope(4, 4, &[5]);
            tokio::time::sleep(Duration::from_millis(50)).await;
            busy.clear();
        };
        let (_, opened, ()) = tokio::join!(f.media.prefetch_one(f.files[1], 1_000), open, move_on);
        assert_eq!(opened.unwrap().len(), FILE_BYTES);
    }

    #[tokio::test]
    async fn it_rests_when_the_results_are_rarely_opened() {
        let f = fixture(10_000).await;
        for round in 0..MIN_OUTCOMES as u64 {
            f.scope(round * 2, 0, &[1 + (round as usize % 5)]);
            f.drain().await;
            f.media.payloads.lock().unwrap().purge(|_| true);
            f.scope(round * 2 + 1, 0, &[]);
        }
        assert_eq!(
            f.media.prefetch_hold().unwrap(),
            Some(PrefetchHold::RarelyUsed)
        );
    }

    #[tokio::test]
    async fn blocked_files_are_never_fetched_and_failures_cause_a_rest() {
        let f = fixture(10_000).await;
        f.catalog.record_personal_block(f.files[1]).unwrap();
        f.scope(1, 0, &[1]);
        f.drain().await;
        assert!(f.cached().is_empty());
        assert_eq!(f.pool.load().completed_commands, 0);

        let endpoint = Endpoint {
            id: ProviderEndpointId(1),
            host: "127.0.0.1".into(),
            port: 9,
            server_name: "localhost".into(),
            roots: rustls::RootCertStore::empty(),
            credentials: None,
            compress: false,
        };
        let dead = Pool::new(endpoint, 4.try_into().unwrap()).unwrap();
        f.media.replace_pools(vec![Arc::new(dead)]);
        f.scope(2, 0, &[2]);
        f.media.prefetch_one(f.files[2], 1_000).await;
        assert_eq!(
            f.media.prefetch_hold().unwrap(),
            Some(PrefetchHold::ProviderErrors)
        );
    }
}
