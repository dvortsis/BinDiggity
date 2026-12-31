//! Shared verified payload and sandboxed thumbnail retrieval.
pub mod facts;
pub mod playback;
pub mod probe;
pub mod subtitles;

use crate::catalog::SqliteCatalog;
use crate::nntp::{NetworkGovernor, Pool};
pub use crate::retrieval::reader::MediaReader;
use crate::retrieval::reader::{ArticleCache, PROBES};
use crate::retrieval::{MAX_IN_MEMORY_RETRIEVE_BYTES, reconstruct};
use crate::storage::PrivateRootManager;
use bindiggity_contracts::{ContractError, FileId, ProviderEndpointId};
use probe::MediaFacts;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::watch;

mod thumbnail_metrics;
use thumbnail_metrics::Metrics;
pub use thumbnail_metrics::{Microseconds, ThumbnailMetrics};
mod thumb_store;
pub(crate) use thumb_store::ThumbStore;
pub use thumb_store::thumbnail_type;

mod still;
pub use still::{MAX_STILL_FETCH, ThumbnailPolicy};

mod notes;
use notes::{Note, Notes};

mod prefetch;
pub use prefetch::{PrefetchHold, PrefetchScope, PrefetchStatus};

pub trait ThumbnailDecoder: Send + Sync {
    fn decode_thumbnail(
        &self,
        raw_bytes: &[u8],
        edge: u32,
        timeout: Duration,
    ) -> Result<Vec<u8>, ContractError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub payload_entries: usize,
    pub payload_bytes: u64,
    pub payload_budget_bytes: u64,
    pub thumbnail_entries: usize,
    pub thumbnail_bytes: u64,
    pub thumbnail_budget_bytes: u64,
    pub thumbnail_disk_entries: usize,
    pub thumbnail_disk_bytes: u64,
    pub thumbnail_disk_budget_bytes: u64,
}

type Bytes = Arc<Vec<u8>>;
type Reply = Result<Bytes, ContractError>;
type Flight = watch::Sender<Option<Reply>>;

struct Cache<K> {
    entries: VecDeque<(K, Bytes)>,
    bytes: u64,
    budget: u64,
    flights: HashMap<K, Flight>,
}

impl<K: Copy + Eq + Hash> Cache<K> {
    fn new(budget: u64) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            budget,
            flights: HashMap::new(),
        }
    }

    fn hit(&mut self, key: K) -> Option<Bytes> {
        let index = self.entries.iter().position(|(k, _)| *k == key)?;
        let entry = self.entries.remove(index)?;
        let bytes = entry.1.clone();
        self.entries.push_back(entry);
        Some(bytes)
    }

    fn insert(&mut self, key: K, bytes: Bytes) {
        let len = bytes.len() as u64;
        if len > self.budget || bytes.is_empty() {
            return;
        }
        while self.bytes > self.budget - len {
            let (_, evicted) = self.entries.pop_front().expect("cached byte count");
            self.bytes -= evicted.len() as u64;
        }
        self.entries.push_back((key, bytes));
        self.bytes += len;
    }

    fn keys(&self) -> impl Iterator<Item = K> + '_ {
        self.entries
            .iter()
            .map(|(key, _)| *key)
            .chain(self.flights.keys().copied())
    }

    fn purge(&mut self, matches: impl Fn(K) -> bool) {
        self.entries.retain(|(k, b)| {
            if matches(*k) {
                self.bytes -= b.len() as u64;
                false
            } else {
                true
            }
        });
        self.flights.retain(|k, _| !matches(*k));
    }
}

// The leader owns a sender so existing waiters receive its result even if a purge
// detaches this flight. A detached leader cannot repopulate the cache.
struct Leader<'a, K: Eq + Hash> {
    cache: &'a Mutex<Cache<K>>,
    key: K,
    sender: Flight,
}

impl<K: Eq + Hash> Drop for Leader<'_, K> {
    fn drop(&mut self) {
        let mut cache = self.cache.lock().unwrap();
        if cache
            .flights
            .get(&self.key)
            .is_some_and(|f| f.same_channel(&self.sender))
        {
            cache.flights.remove(&self.key);
        }
    }
}

fn copy_error(err: &ContractError) -> ContractError {
    use ContractError::*;
    match err {
        Unauthorized(s) => Unauthorized(s.clone()),
        MandatorySandboxUnavailable(s) => MandatorySandboxUnavailable(s.clone()),
        PrivateRootInvalid(s) => PrivateRootInvalid(s.clone()),
        UnsafePathRedirection(s) => UnsafePathRedirection(s.clone()),
        ExternalFileConflict(s) => ExternalFileConflict(s.clone()),
        StaleRevision => StaleRevision,
        InvalidQuery(s) => InvalidQuery(s.clone()),
        Persistence(s) => Persistence(s.clone()),
    }
}

/// Also reports whether this call loaded the value, rather than joining another caller's load.
async fn cached<K: Copy + Eq + Hash>(
    cache: &Mutex<Cache<K>>,
    key: K,
    metrics: Option<&Metrics>,
    load: impl Future<Output = Reply>,
) -> (Reply, bool) {
    let mut load = std::pin::pin!(load);
    loop {
        let (leader, mut receiver) = {
            let _lookup = metrics.map(|m| m.cache_lookup_us.start());
            let mut state = cache.lock().unwrap();
            if let Some(bytes) = state.hit(key) {
                if let Some(m) = metrics {
                    m.ram_hits.fetch_add(1, Ordering::Relaxed);
                }
                return (Ok(bytes), false);
            }
            if let Some(flight) = state.flights.get(&key) {
                (None, flight.subscribe())
            } else {
                let (sender, receiver) = watch::channel(None);
                state.flights.insert(key, sender.clone());
                (Some(Leader { cache, key, sender }), receiver)
            }
        };
        let led = leader.is_some();
        if let Some(leader) = leader {
            let result = load.as_mut().await;
            let mut state = cache.lock().unwrap();
            if state
                .flights
                .get(&key)
                .is_some_and(|f| f.same_channel(&leader.sender))
            {
                state.flights.remove(&key);
                if let Ok(bytes) = &result {
                    state.insert(key, bytes.clone());
                }
            }
            leader.sender.send_replace(Some(result));
        } else if receiver.changed().await.is_err() {
            // The caller that loaded it has left, for example for another view of the same files.
            continue;
        }
        let reply = receiver
            .borrow()
            .as_ref()
            .expect("published result")
            .as_ref()
            .cloned()
            .map_err(copy_error);
        return (reply, led);
    }
}

/// Who asked for a file. Decides which provider accounts may be used to fetch it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    /// The user opened or downloads this file.
    Requested,
    /// Thumbnails and other work that nobody asked for.
    Optional,
    /// A neighbour of the open file, at most `limit` bytes.
    Prefetch { limit: u64 },
}

pub const DEFAULT_THUMBNAIL_RAM_BYTES: u64 = 32 * 1024 * 1024;

/// Space for thumbnails kept on disk.
const THUMBNAIL_DISK_BUDGET: u64 = 512 * MIB;
const LARGEST_THUMBNAIL: u32 = 512;
/// Encoded size above which a picture cannot be within the decoder's 16 MiB, so that it is not
/// fetched for nothing. Uuencoding adds two fifths.
const MAX_THUMBNAIL_SOURCE: u64 = 24 * MIB;

/// Files whose thumbnail could not be made, so that scrolling past them does not fetch them
/// again and again.
#[derive(Default)]
struct FailedThumbnails(Mutex<HashMap<FileId, (Instant, ContractError)>>);

impl FailedThumbnails {
    const KEEP: Duration = Duration::from_secs(3600);
    const MAX: usize = 4096;

    fn note(&self, file_id: FileId, err: &ContractError, now: Instant) {
        if !is_lasting_failure(err)
            || err.to_string().to_ascii_lowercase().contains("timeout")
            || err.to_string().to_ascii_lowercase().contains("timed out")
        {
            return;
        }
        let mut failed = self.0.lock().unwrap();
        if failed.len() >= Self::MAX {
            failed.retain(|_, (at, _)| now.duration_since(*at) < Self::KEEP);
        }
        if failed.len() >= Self::MAX
            && let Some(oldest) = failed.iter().min_by_key(|(_, (at, _))| *at)
        {
            let oldest = *oldest.0;
            failed.remove(&oldest);
        }
        failed.insert(file_id, (now, copy_error(err)));
    }

    fn recall(&self, file_id: FileId, now: Instant) -> Result<(), ContractError> {
        match self.0.lock().unwrap().get(&file_id) {
            Some((at, err)) if now.duration_since(*at) < Self::KEEP => Err(copy_error(err)),
            _ => Ok(()),
        }
    }

    fn purge(&self, matches: impl Fn(FileId) -> bool) {
        self.0.lock().unwrap().retain(|id, _| !matches(*id));
    }

    fn files(&self) -> Vec<FileId> {
        self.0.lock().unwrap().keys().copied().collect()
    }
}

/// Whether fetching the file again soon would fail the same way. An outage, a pause or a
/// setting is not remembered, because it ends without notice.
fn is_lasting_failure(err: &ContractError) -> bool {
    match err {
        ContractError::Persistence(reason) => [
            "SourceAbsent",
            "IntegrityOrSecurity",
            "MAX_IN_MEMORY",
            "download it to open it",
        ]
        .iter()
        .any(|text| reason.contains(text)),
        ContractError::InvalidQuery(_) => true,
        _ => false,
    }
}

#[derive(Default)]
struct Sources {
    routing: crate::qol::ProviderRoutingSettings,
    root: Option<Arc<PrivateRootManager>>,
    thumbnails: Option<Arc<ThumbStore>>,
    pools: Vec<Arc<Pool>>,
    decoder: Option<Arc<dyn ThumbnailDecoder>>,
    player: Option<Arc<dyn playback::PlaybackEngine>>,
}

impl Sources {
    fn route(&mut self) {
        let routing = &self.routing;
        for pool in &self.pools {
            let rule = routing.overrides.get(&pool.endpoint_id().get());
            let priority =
                rule.and_then(|r| r.priority)
                    .unwrap_or(if pool.is_fill() { 10 } else { 0 });
            pool.set_priority(priority);
            pool.set_max_retention_days(
                rule.filter(|_| routing.retention_skip_enabled)
                    .and_then(|r| r.max_retention_days),
            );
        }
        self.pools.sort_by_key(|p| {
            (
                if routing.priority_tiers_enabled {
                    p.priority()
                } else {
                    0
                },
                p.is_fill(),
                p.endpoint_id().get(),
            )
        });
    }
}

const COLD_THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(15);
type PermissionKey = (i64, i64, FileId);
#[derive(Default)]
struct Permissions(VecDeque<(PermissionKey, bool)>);
impl Permissions {
    fn lookup(&mut self, key: PermissionKey) -> Option<bool> {
        let pos = self.0.iter().position(|(k, _)| *k == key)?;
        let entry = self.0.remove(pos)?;
        self.0.push_front(entry);
        Some(entry.1)
    }
    fn insert(&mut self, key: PermissionKey, value: bool) {
        if self.lookup(key).is_none() {
            self.0.push_front((key, value));
            self.0.truncate(4096);
        }
    }
}

struct Metadata {
    evidence: u64,
    encoded: u64,
    video: bool,
    date: Option<i64>,
    name: Option<String>,
    segments: Vec<crate::catalog::FileSegmentRef>,
    copies: Vec<crate::catalog::LocalCopyRow>,
    offline: bool,
    schedule: Option<crate::jobs::schedule::WorkSchedule>,
}

pub struct MediaCoordinator {
    coordinator: std::sync::Weak<Self>,
    permissions: Arc<Mutex<Permissions>>,
    catalog: Arc<SqliteCatalog>,
    governor: Arc<NetworkGovernor>,
    sources: Mutex<Sources>,
    payloads: Mutex<Cache<FileId>>,
    metrics: Arc<Metrics>,
    thumbnails: Mutex<Cache<(FileId, u32)>>,
    failed_thumbnails: FailedThumbnails,
    stills: Arc<tokio::sync::Semaphore>,
    prefetch: prefetch::Prefetcher,
    foreground: Foreground,
    articles: Arc<ArticleCache>,
    notes: Arc<Notes>,
}

/// Retrieval that a person is waiting for.
#[derive(Default)]
struct Foreground {
    active: AtomicUsize,
    /// Recent waits, in milliseconds per MiB, since the last [`MediaCoordinator::take_latency`].
    waits: Mutex<VecDeque<u64>>,
}

const MAX_WAIT_SAMPLES: usize = 256;
const MIN_WAIT_SAMPLES: usize = 3;
const MIB: u64 = 1024 * 1024;

struct ForegroundGuard<'a>(&'a AtomicUsize);

impl<'a> ForegroundGuard<'a> {
    fn new(active: &'a AtomicUsize) -> Self {
        active.fetch_add(1, Ordering::AcqRel);
        Self(active)
    }
}

impl Drop for ForegroundGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for MediaCoordinator {
    fn drop(&mut self) {
        self.notes.close();
    }
}

impl MediaCoordinator {
    pub fn new(
        catalog: Arc<SqliteCatalog>,
        payload_budget_bytes: u64,
        thumbnail_budget_bytes: u64,
    ) -> Arc<Self> {
        Arc::new_cyclic(|weak| Self {
            coordinator: weak.clone(),
            permissions: Default::default(),
            notes: Notes::new(&catalog),
            catalog,
            governor: Arc::default(),
            sources: Mutex::default(),
            payloads: Mutex::new(Cache::new(payload_budget_bytes)),
            metrics: Default::default(),
            thumbnails: Mutex::new(Cache::new(thumbnail_budget_bytes)),
            failed_thumbnails: Default::default(),
            stills: Arc::new(tokio::sync::Semaphore::new(still::MAX_STILLS)),
            prefetch: Default::default(),
            foreground: Default::default(),
            articles: ArticleCache::new(payload_budget_bytes),
        })
    }

    pub fn attach_storage_and_pools(&self, root: Arc<PrivateRootManager>, pools: Vec<Arc<Pool>>) {
        self.govern(&pools);
        self.failed_thumbnails.purge(|_| true);
        let mut sources = self.sources.lock().unwrap();
        sources.thumbnails = Some(Arc::new(ThumbStore::new(
            root.clone(),
            THUMBNAIL_DISK_BUDGET,
        )));
        sources.thumbnails.as_ref().unwrap().start_scan();
        sources.root = Some(root);
        sources.pools = pools;
        sources.route();
    }

    pub fn refresh_routing(&self, settings: &crate::qol::ProviderRoutingSettings) {
        self.failed_thumbnails.purge(|_| true);
        let mut sources = self.sources.lock().unwrap();
        sources.routing = settings.clone();
        sources.route();
    }

    pub fn attach_thumbnail_decoder(&self, decoder: Arc<dyn ThumbnailDecoder>) {
        self.sources.lock().unwrap().decoder = Some(decoder);
    }

    pub fn attach_playback_engine(&self, player: Arc<dyn playback::PlaybackEngine>) {
        self.sources.lock().unwrap().player = Some(player);
    }

    pub fn playback_engine(&self) -> Option<Arc<dyn playback::PlaybackEngine>> {
        self.sources.lock().unwrap().player.clone()
    }

    fn govern(&self, pools: &[Arc<Pool>]) {
        for pool in pools {
            pool.attach_governor(self.governor.clone());
        }
    }

    /// Usage counters and the bandwidth cap shared by every pool.
    pub fn governor(&self) -> &Arc<NetworkGovernor> {
        &self.governor
    }

    pub fn replace_pools(&self, pools: Vec<Arc<Pool>>) {
        self.govern(&pools);
        // Another provider may have what the earlier ones lacked.
        self.failed_thumbnails.purge(|_| true);
        let mut sources = self.sources.lock().unwrap();
        sources.pools = pools;
        sources.route();
    }

    pub fn has_pools(&self) -> bool {
        !self.sources.lock().unwrap().pools.is_empty()
    }

    pub fn has_storage_and_pools(&self) -> bool {
        let sources = self.sources.lock().unwrap();
        sources.root.is_some() && !sources.pools.is_empty()
    }

    pub fn storage_root(&self) -> Option<Arc<PrivateRootManager>> {
        self.sources.lock().unwrap().root.clone()
    }

    pub fn pool_for_endpoint(&self, endpoint_id: ProviderEndpointId) -> Option<Arc<Pool>> {
        self.sources
            .lock()
            .unwrap()
            .pools
            .iter()
            .find(|p| p.endpoint_id() == endpoint_id)
            .cloned()
    }

    /// Every file of which something is in memory, for `purge_files`.
    pub fn files_in_memory(&self) -> BTreeSet<FileId> {
        let mut files = BTreeSet::from_iter(self.failed_thumbnails.files());
        files.extend(self.prefetch.files());
        files.extend(self.notes.files());
        files.extend(self.payloads.lock().unwrap().keys());
        files.extend(self.articles.files());
        files.extend(self.thumbnails.lock().unwrap().keys().map(|(id, _)| id));
        files
    }

    /// Every file with a small picture on disk. The first call reads their folder.
    pub fn files_with_stored_thumbnails(&self) -> BTreeSet<FileId> {
        self.thumb_store()
            .map(|store| store.files())
            .unwrap_or_default()
    }

    pub fn purge_files(&self, file_ids: &[FileId]) {
        let ids: std::collections::HashSet<_> = file_ids.iter().copied().collect();
        self.failed_thumbnails.purge(|id| ids.contains(&id));
        self.prefetch.forget(|id| ids.contains(&id));
        self.notes.forget(|id| ids.contains(&id));
        self.payloads.lock().unwrap().purge(|id| ids.contains(&id));
        self.articles.purge(|id| ids.contains(&id));
        self.thumbnails
            .lock()
            .unwrap()
            .purge(|(id, _)| ids.contains(&id));
        if let Some(store) = self.thumb_store() {
            store.revoke_files(ids);
        }
        if let Some(engine) = self.playback_engine() {
            engine.drop_unused_copies();
        }
    }

    fn thumb_store(&self) -> Option<Arc<ThumbStore>> {
        self.sources.lock().unwrap().thumbnails.clone()
    }

    pub fn pools(&self) -> Vec<Arc<Pool>> {
        self.sources.lock().unwrap().pools.clone()
    }

    /// Pools that work nobody asked for may use. Fill accounts are left out unless the user
    /// allowed them, and so is any account close to its allowance.
    pub fn optional_pools(&self) -> Vec<Arc<Pool>> {
        let mut pools = self.pools();
        pools.retain(|pool| pool.meter().allows_optional());
        pools
    }

    /// Pools for queued downloads and scans: every provider that is not paused.
    pub fn queue_pools(&self) -> Vec<Arc<Pool>> {
        self.without_paused(self.pools())
    }

    /// Pools for work nobody asked for: [`Self::optional_pools`] without paused providers.
    pub fn background_pools(&self) -> Vec<Arc<Pool>> {
        self.without_paused(self.optional_pools())
    }

    fn without_paused(&self, mut pools: Vec<Arc<Pool>>) -> Vec<Arc<Pool>> {
        match crate::jobs::schedule::ScheduleStore(&self.catalog).load() {
            Ok(schedule) => {
                let now = jiff::Timestamp::now().as_second();
                pools.retain(|pool| !schedule.provider_paused(pool.endpoint_id(), now));
                pools
            }
            // A pause that cannot be read must not be ignored.
            Err(_) => Vec::new(),
        }
    }

    /// Retrievals that a person is waiting for now.
    pub fn foreground_active(&self) -> usize {
        self.foreground.active.load(Ordering::Acquire)
    }

    /// The 95th percentile wait for media since the last call, in milliseconds per MiB. `None`
    /// when too little was opened to tell.
    pub fn take_latency(&self) -> Option<u64> {
        let mut waits = self.foreground.waits.lock().unwrap();
        if waits.len() < MIN_WAIT_SAMPLES {
            return None;
        }
        let mut sorted: Vec<_> = waits.drain(..).collect();
        sorted.sort_unstable();
        Some(sorted[(sorted.len() * 95).div_ceil(100) - 1])
    }

    fn is_cached(&self, file_id: FileId) -> bool {
        self.payloads
            .lock()
            .unwrap()
            .entries
            .iter()
            .any(|(id, _)| *id == file_id)
    }

    /// Whether another caller is waiting for the retrieval of this file.
    fn is_awaited(&self, file_id: FileId) -> bool {
        let payloads = self.payloads.lock().unwrap();
        // The caller doing the work holds one receiver itself.
        payloads
            .flights
            .get(&file_id)
            .is_some_and(|flight| flight.receiver_count() > 1)
    }

    /// Cache space that can be filled without evicting `file_id`, which becomes the newest entry.
    fn payload_room_beside(&self, file_id: FileId) -> u64 {
        let mut payloads = self.payloads.lock().unwrap();
        let held = payloads.hit(file_id).map_or(0, |bytes| bytes.len() as u64);
        payloads.budget - held
    }

    fn check_access(&self, file_id: FileId) -> Result<(), ContractError> {
        check_access(&self.catalog, file_id)
    }

    pub async fn get_or_retrieve(&self, file_id: FileId) -> Reply {
        self.retrieve_for(file_id, Purpose::Requested).await
    }

    pub async fn retrieve_for(&self, file_id: FileId, purpose: Purpose) -> Reply {
        let requested = purpose == Purpose::Requested;
        let _waiting = requested.then(|| ForegroundGuard::new(&self.foreground.active));
        if requested {
            self.prefetch.note_use(file_id);
        }
        let (reply, led) = self.retrieve_once(file_id, purpose, None).await;
        if reply.is_err() && !led && requested {
            // The load that this call joined may have been dropped, or limited to fewer providers.
            return self.retrieve_once(file_id, purpose, None).await.0;
        }
        reply
    }

    async fn fresh_access(&self, id: FileId) -> Result<(), ContractError> {
        let catalog = self.catalog.clone();
        blocking(move || check_access(&catalog, id)).await
    }

    async fn retrieve_once(
        &self,
        file_id: FileId,
        purpose: Purpose,
        snapshot: Option<Metadata>,
    ) -> (Reply, bool) {
        let (reply, led) = cached(&self.payloads, file_id, None, async {
            let metadata = match snapshot {
                Some(m) => m,
                None => {
                    let catalog = self.catalog.clone();
                    let permissions = self.permissions.clone();
                    blocking(move || metadata(&catalog, &permissions, file_id)).await?
                }
            };
            let Metadata {
                copies,
                offline,
                schedule,
                segments,
                date,
                name,
                ..
            } = metadata;
            let pools = match purpose {
                Purpose::Requested => self.pools(),
                Purpose::Optional | Purpose::Prefetch { .. } => {
                    let now = jiff::Timestamp::now().as_second();
                    self.optional_pools()
                        .into_iter()
                        .filter(|p| {
                            schedule
                                .as_ref()
                                .is_some_and(|s| !s.provider_paused(p.endpoint_id(), now))
                        })
                        .collect()
                }
            };
            let local = if let Some(root) = self.storage_root() {
                blocking(move || read_local(copies, &root)).await?
            } else {
                None
            };
            let (bytes, verified) = match local {
                Some(bytes) => (bytes, None),
                None => {
                    if offline {
                        return Err(ContractError::Persistence(
                            "offline mode enabled; network retrieval disabled".into(),
                        ));
                    }
                    if pools.is_empty() {
                        let reason = if self.has_pools() {
                            "provider accounts are reserved for requested downloads"
                        } else {
                            "no NNTP provider pools configured"
                        };
                        return Err(ContractError::Persistence(reason.into()));
                    }
                    // Someone looks at everything but what is fetched in advance.
                    let mut pools: Vec<_> = pools
                        .iter()
                        .map(|pool| match purpose {
                            Purpose::Prefetch { .. } => pool.as_ref().clone(),
                            Purpose::Requested | Purpose::Optional => pool.for_viewer(),
                        })
                        .collect();
                    if pools.len() > 1 && pools.iter().any(|p| p.max_retention_days().is_some()) {
                        crate::nntp::filter_post_age(
                            &mut pools,
                            date,
                            jiff::Timestamp::now().as_second(),
                        );
                    }
                    let started = Instant::now();
                    let payload = reconstruct(pools, file_id, segments, name).await?;
                    let catalog = self.catalog.clone();
                    let digest = payload.blake3_hex.clone();
                    blocking(move || catalog.check_digest(file_id, &digest)).await?;
                    let bytes = payload.bytes;
                    if purpose == Purpose::Requested {
                        let wait = started.elapsed().as_millis() as u64 * MIB
                            / (bytes.len() as u64).max(MIB);
                        let mut waits = self.foreground.waits.lock().unwrap();
                        if waits.len() == MAX_WAIT_SAMPLES {
                            waits.pop_front();
                        }
                        waits.push_back(wait);
                    }
                    let size = bytes.len() as u64;
                    (bytes, Some((payload.blake3_hex, size)))
                }
            };
            if matches!(purpose, Purpose::Prefetch { limit } if bytes.len() as u64 > limit) {
                return Err(ContractError::Persistence(
                    "larger than the space reserved for it".into(),
                ));
            }
            self.fresh_access(file_id).await?;
            let facts = probe::probe_media(&mut std::io::Cursor::new(&bytes));
            self.notes.add(file_id, Note { verified, facts });
            Ok(Arc::new(bytes))
        })
        .await;
        let reply = match reply {
            Ok(bytes) => self.fresh_access(file_id).await.map(|()| bytes),
            Err(err) => Err(err),
        };
        (reply, led)
    }

    /// Stores what a verified file's own header says. Metadata is a by-product, so a failure
    /// here never fails the retrieval.
    pub fn note_media_facts(
        &self,
        file_id: FileId,
        source: &mut (impl std::io::Read + std::io::Seek),
    ) {
        if let Some(facts) = probe::probe_media(source)
            && let Err(err) = facts::record_media_facts(&self.catalog, file_id, &facts)
        {
            tracing::warn!(file_id = %file_id, error = %err, "unable to store media metadata");
        }
    }

    /// What the file's header says, also when it is not in the catalog yet.
    pub fn known_facts(&self, file_id: FileId) -> Result<Option<MediaFacts>, ContractError> {
        if let Some(facts) = self.notes.facts(file_id) {
            return Ok(Some(facts));
        }
        Ok(facts::media_facts(&self.catalog, file_id)?.map(|row| row.facts))
    }

    /// Waits until the catalog holds what was learned from the files opened so far. While it is
    /// being compacted that has to wait, and this returns at once.
    pub async fn settle_notes(&self) {
        self.notes.settle().await;
    }

    /// Path below the data folder and size of each finished local copy.
    fn finished_copies(&self, file_id: FileId) -> Result<Vec<(String, u64)>, ContractError> {
        self.catalog.with_reader(|db| {
            db.prepare(
                "SELECT managed_rel_path,byte_size FROM local_copies
                 WHERE file_id=? AND state='finalized'",
            )
            .and_then(|mut q| {
                q.query_map([file_id.get()], |r| {
                    Ok((r.get(0)?, r.get::<_, i64>(1)? as u64))
                })?
                .collect()
            })
            .map_err(|e| ContractError::Persistence(e.to_string()))
        })
    }

    /// Reads media facts from a finished download without loading the whole file.
    pub fn note_local_media_facts(&self, file_id: FileId) -> Result<(), ContractError> {
        let Some(root) = self.storage_root() else {
            return Ok(());
        };
        let copies = self.finished_copies(file_id)?;
        for (path, size) in copies {
            if let Some(file) = crate::storage::open_managed_file(&root, &path)?
                && file.metadata().is_ok_and(|meta| meta.len() == size)
            {
                self.note_media_facts(file_id, &mut std::io::BufReader::new(file));
                // The download may have found what the thumbnail lacked.
                self.failed_thumbnails.purge(|id| id == file_id);
                return Ok(());
            }
        }
        Ok(())
    }

    /// Opens a file of any size for random access. A small file is retrieved whole and
    /// verified as before. A large one is read from its finished local copy, or else
    /// article by article as bytes are asked for, so opening it costs one article.
    pub async fn open_reader(&self, file_id: FileId) -> Result<MediaReader, ContractError> {
        self.check_access(file_id)?;
        let (root, pools, budget) = {
            let sources = self.sources.lock().unwrap();
            let budget = self.payloads.lock().unwrap().budget;
            (sources.root.clone(), sources.pools.clone(), budget)
        };
        let whole = budget.min(MAX_IN_MEMORY_RETRIEVE_BYTES);
        let catalog = self.catalog.clone();
        let (local, declared) = tokio::task::spawn_blocking(move || {
            let local = match root {
                Some(root) => open_local(&catalog, &root, file_id, whole)?,
                None => None,
            };
            let declared: u64 = catalog
                .get_file_segments(file_id)?
                .iter()
                .filter_map(|s| s.declared_bytes)
                .fold(0, u64::saturating_add);
            Ok::<_, ContractError>((local, declared))
        })
        .await
        .map_err(|e| ContractError::Persistence(e.to_string()))??;
        if let Some((file, size)) = local {
            return Ok(MediaReader::from_file(file, size));
        }
        if declared > whole && !pools.is_empty() {
            let pools = pools.iter().map(|p| p.for_viewer()).collect();
            return MediaReader::open_remote(
                self.catalog.clone(),
                pools,
                self.articles.clone(),
                file_id,
                PROBES,
            )
            .await;
        }
        self.get_or_retrieve(file_id)
            .await
            .map(MediaReader::from_bytes)
    }

    /// Opens a file for article-by-article reading even when it is small, so that one
    /// missing article costs only the bytes it held.
    pub(crate) async fn open_articles(
        &self,
        file_id: FileId,
    ) -> Result<MediaReader, ContractError> {
        self.check_access(file_id)?;
        if let Some(root) = self.storage_root()
            && let Some((file, size)) = open_local(&self.catalog, &root, file_id, 0)?
        {
            return Ok(MediaReader::from_file(file, size));
        }
        let pools = self.pools().iter().map(|p| p.for_viewer()).collect();
        MediaReader::open_remote(
            self.catalog.clone(),
            pools,
            self.articles.clone(),
            file_id,
            PROBES,
        )
        .await
    }

    pub(crate) fn catalog(&self) -> &Arc<SqliteCatalog> {
        &self.catalog
    }

    async fn thumbnail_access(&self, id: FileId) -> Result<(), ContractError> {
        let (catalog, metrics) = (self.catalog.clone(), self.metrics.clone());
        blocking(move || metrics.check_access(&catalog, id)).await
    }

    pub async fn get_or_create_thumbnail(&self, file_id: FileId, edge: u32) -> Reply {
        self.get_or_create_thumbnail_until(file_id, edge, Instant::now() + COLD_THUMBNAIL_TIMEOUT)
            .await
    }

    pub async fn get_or_create_thumbnail_until(
        &self,
        file_id: FileId,
        edge: u32,
        deadline: Instant,
    ) -> Reply {
        tokio::time::timeout_at(
            deadline.into(),
            self.thumbnail_request(file_id, edge, deadline),
        )
        .await
        .unwrap_or_else(|_| Err(thumbnail_timeout_error()))
    }

    async fn thumbnail_request(&self, file_id: FileId, edge: u32, deadline: Instant) -> Reply {
        let _total = self.metrics.total_us.start();
        if !(16..=512).contains(&edge) {
            return Err(ContractError::InvalidQuery("invalid thumbnail edge".into()));
        }
        let decoder = self.sources.lock().unwrap().decoder.clone();
        if decoder.is_none() {
            match self.thumbnail_access(file_id).await {
                Err(ContractError::InvalidQuery(_)) => {}
                access => access?,
            }
        }
        let decoder = decoder.ok_or_else(|| {
            ContractError::MandatorySandboxUnavailable(
                "no sandboxed thumbnail decoder attached".into(),
            )
        })?;
        let result = cached(
            &self.thumbnails,
            (file_id, edge),
            Some(&self.metrics),
            async {
                let thumb = self
                    .load_thumbnail(decoder, file_id, edge, deadline)
                    .await?;
                self.thumbnail_access(file_id).await?;
                Ok(Arc::new(thumb))
            },
        )
        .await
        .0?;
        self.thumbnail_access(file_id).await?;
        Ok(result)
    }

    /// A thumbnail that was made before. Fetches and makes nothing.
    pub async fn stored_thumbnail(
        &self,
        file_id: FileId,
        edge: u32,
    ) -> Result<Option<Bytes>, ContractError> {
        let _total = self.metrics.total_us.start();
        let held = {
            let _lookup = self.metrics.cache_lookup_us.start();
            self.thumbnails.lock().unwrap().hit((file_id, edge))
        };
        if held.is_some() {
            self.metrics.ram_hits.fetch_add(1, Ordering::Relaxed);
        }
        let stored = match (held, self.thumb_store()) {
            (None, Some(store)) => {
                let permissions = self.permissions.clone();
                let catalog = self.catalog.clone();
                let metrics = self.metrics.clone();
                blocking(move || {
                    metrics.policy_checks.fetch_add(1, Ordering::Relaxed);
                    let evidence = metadata(&catalog, &permissions, file_id)?.evidence;
                    let _read = metrics.disk_read_us.start();
                    let bytes = store.get(file_id, edge, evidence);
                    if bytes.is_some() {
                        metrics.disk_exact_hits.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(bytes.map(Arc::new))
                })
                .await?
            }
            (held, _) => {
                self.thumbnail_access(file_id).await?;
                held
            }
        };
        self.thumbnail_access(file_id).await?;
        Ok(stored)
    }

    /// From disk, or made from a larger thumbnail, or made from the file itself.
    async fn load_thumbnail(
        &self,
        decoder: Arc<dyn ThumbnailDecoder>,
        file_id: FileId,
        edge: u32,
        deadline: Instant,
    ) -> Result<Vec<u8>, ContractError> {
        let store = self.thumb_store();
        let clear_gen = store.as_ref().map(|s| s.clear_generation());
        enum Source {
            Exact(Vec<u8>),
            Larger(Vec<u8>),
            Original,
        }
        let (snapshot, source) = {
            let permissions = self.permissions.clone();
            let catalog = self.catalog.clone();
            let store = store.clone();
            let metrics = self.metrics.clone();
            blocking(move || {
                metrics.policy_checks.fetch_add(1, Ordering::Relaxed);
                let snapshot = metadata(&catalog, &permissions, file_id)?;
                let evidence = snapshot.evidence;
                if let Some(store) = store {
                    let _read = metrics.disk_read_us.start();
                    if let Some(bytes) = store.get(file_id, edge, evidence) {
                        metrics.disk_exact_hits.fetch_add(1, Ordering::Relaxed);
                        return Ok((snapshot, Source::Exact(bytes)));
                    }
                    if edge < LARGEST_THUMBNAIL
                        && let Some(bytes) = store.get(file_id, LARGEST_THUMBNAIL, evidence)
                    {
                        metrics.disk_larger_hits.fetch_add(1, Ordering::Relaxed);
                        return Ok((snapshot, Source::Larger(bytes)));
                    }
                }
                Ok((snapshot, Source::Original))
            })
            .await?
        };
        let Metadata {
            evidence,
            encoded,
            video,
            ..
        } = snapshot;
        let active = Arc::new(());
        let alive = Arc::downgrade(&active);
        let remaining = move || {
            if alive.upgrade().is_none() || Instant::now() >= deadline {
                return Err(thumbnail_timeout_error());
            }
            Ok(deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(5)))
        };
        let keep = {
            let (store, catalog) = (store.clone(), self.catalog.clone());
            let metrics = self.metrics.clone();
            let remaining = remaining.clone();
            move |thumb: Vec<u8>| {
                remaining()?;
                if let (Some(store), Some(gen_before)) = (store, clear_gen) {
                    store.put_if_generation(file_id, edge, evidence, &thumb, gen_before);
                    // A block that came meanwhile has already emptied the store. This runs even
                    // when nobody waits for the thumbnail any more.
                    if let Err(err) = metrics
                        .check_access(&catalog, file_id)
                        .and_then(|()| remaining())
                    {
                        store.revoke_files([file_id]);
                        return Err(err);
                    }
                }
                Ok(thumb)
            }
        };
        let decode = |bytes: Bytes| {
            let metrics = self.metrics.clone();
            let remaining = remaining.clone();
            let (decoder, keep) = (decoder.clone(), keep.clone());
            blocking(move || {
                keep(metrics.decode(|| decoder.decode_thumbnail(&bytes, edge, remaining()?))?)
            })
        };
        let video = match source {
            Source::Exact(bytes) => return Ok(bytes),
            Source::Original => video,
            Source::Larger(larger) => {
                match decode(Arc::new(larger)).await {
                    Ok(thumb) => return Ok(thumb),
                    Err(err @ ContractError::Unauthorized(_)) => return Err(err),
                    Err(_) => {}
                }
                video
            }
        };
        let cold = if video {
            &self.metrics.cold_video
        } else {
            &self.metrics.cold_photo
        };
        cold.fetch_add(1, Ordering::Relaxed);
        self.failed_thumbnails.recall(file_id, Instant::now())?;
        if video {
            if edge < LARGEST_THUMBNAIL {
                // Every size comes from one still, so that the video is read once.
                let still =
                    self.get_or_create_thumbnail_until(file_id, LARGEST_THUMBNAIL, deadline);
                return decode(Box::pin(still).await?).await;
            }
            // still_input also performs synchronous policy and local-copy queries.
            // Drive it off the executor and drop it when the caller leaves.
            let coordinator = self
                .coordinator
                .upgrade()
                .ok_or(ContractError::StaleRevision)?;
            let runtime = tokio::runtime::Handle::current();
            let (_cancel, mut cancelled) = tokio::sync::oneshot::channel::<()>();
            return blocking(move || {
                runtime.block_on(async move {
                    tokio::select! {
                        biased;
                        _=&mut cancelled=>Err(thumbnail_timeout_error()),
                        result=coordinator.load_still(file_id,encoded,keep)=>result,
                    }
                })
            })
            .await;
        }
        if encoded > MAX_THUMBNAIL_SOURCE {
            return Err(ContractError::InvalidQuery(
                "the file is too large for a thumbnail".into(),
            ));
        }
        let bytes = self
            .retrieve_once(file_id, Purpose::Optional, Some(snapshot))
            .await
            .0
            .inspect_err(|err| {
                self.failed_thumbnails.note(file_id, err, Instant::now());
            })?;
        decode(bytes).await.inspect_err(|err| {
            self.failed_thumbnails.note(file_id, err, Instant::now());
        })
    }

    pub fn purge_file(&self, file_id: FileId) {
        self.purge_files(&[file_id]);
    }

    pub fn purge_all(&self) {
        self.prefetch.forget(|_| true);
        self.notes.forget(|_| true);
        self.payloads.lock().unwrap().purge(|_| true);
        self.articles.purge(|_| true);
        self.thumbnails.lock().unwrap().purge(|_| true);
        self.failed_thumbnails.purge(|_| true);
        if let Some(store) = self.thumb_store() {
            store.clear();
        }
        if let Some(engine) = self.playback_engine() {
            engine.drop_unused_copies();
        }
    }

    pub fn cache_stats(&self) -> CacheStats {
        let (disk, disk_budget) = self
            .thumb_store()
            .map_or(((0, 0), 0), |store| (store.usage(), store.budget()));
        let payloads = self.payloads.lock().unwrap();
        let thumbnails = self.thumbnails.lock().unwrap();
        CacheStats {
            payload_entries: payloads.entries.len(),
            payload_bytes: payloads.bytes,
            payload_budget_bytes: payloads.budget,
            thumbnail_entries: thumbnails.entries.len(),
            thumbnail_bytes: thumbnails.bytes,
            thumbnail_budget_bytes: thumbnails.budget,
            thumbnail_disk_entries: disk.0,
            thumbnail_disk_bytes: disk.1,
            thumbnail_disk_budget_bytes: disk_budget,
        }
    }
}

fn thumbnail_timeout_error() -> ContractError {
    ContractError::MandatorySandboxUnavailable("thumbnail deadline exceeded".into())
}

fn check_access(catalog: &SqliteCatalog, file_id: FileId) -> Result<(), ContractError> {
    if !crate::policies::PolicyEngine(catalog)
        .evaluate_file_permissions(file_id)?
        .retrievable
    {
        return Err(ContractError::Unauthorized(format!(
            "file {file_id} is personally blocked"
        )));
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ContractError> + Send + 'static,
) -> Result<T, ContractError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| ContractError::MandatorySandboxUnavailable(err.to_string()))?
}

/// A digest of the articles that make up a file, and their total size. A file number alone does
/// not identify a file for good: restoring an older catalog gives later numbers out again.
fn metadata(
    catalog: &SqliteCatalog,
    permissions: &Mutex<Permissions>,
    file_id: FileId,
) -> Result<Metadata, ContractError> {
    let db_error = |e: rusqlite::Error| ContractError::Persistence(e.to_string());
    catalog.with_reader(|reader|{
        let db=reader.unchecked_transaction().map_err(db_error)?;
        let meta=crate::policies::publication_meta(&db)?;
        let key=(meta.catalog_revision,meta.policy_generation,file_id);
        let cached=permissions.lock().unwrap().lookup(key);
        let retrievable=match cached {
            Some(value)=>value,
            None=>{
                let value=crate::policies::evaluate_permissions(&db,file_id)?.retrievable;
                permissions.lock().unwrap().insert(key,value);
                value
            }
        };
        if !retrievable{return Err(ContractError::Unauthorized(format!("file {file_id} is personally blocked")));}
        let (video,date,name)=db.query_row("SELECT content_type IS 'videos',post_date_utc,display_filename FROM files WHERE file_id=?",[file_id.get()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(db_error)?;
        let offline=db.query_row("SELECT COALESCE((SELECT enabled FROM automation_switches WHERE switch_key='offline_mode'),0)",[],|r|r.get(0)).map_err(db_error)?;
        // Unreadable schedules fail closed for optional network work.
        let schedule=crate::settings::read(&db,crate::jobs::schedule::SCHEDULE_KEY).map(Option::unwrap_or_default).ok();
        let copies=db.prepare_cached(
            "SELECT local_copy_id,file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc
             FROM local_copies WHERE file_id=? AND state='finalized' ORDER BY local_copy_id DESC").map_err(db_error)?
            .query_map([file_id.get()],crate::catalog::LocalCopyRow::from_row).map_err(db_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
        let segments=db.prepare_cached("SELECT s.segment_id,a.message_id,s.part_number,s.range_start,s.range_end,s.variant_id,a.declared_bytes
            FROM file_segments s JOIN articles a ON a.article_id=s.article_id
            WHERE s.file_id=? AND a.message_id IS NOT NULL ORDER BY s.variant_id,s.part_number,s.segment_id").map_err(db_error)?
            .query_map([file_id.get()],|r|{
                let unsigned=|i:usize,v:i64|u64::try_from(v).map_err(|_|rusqlite::Error::IntegralValueOutOfRange(i,v));
                Ok(crate::catalog::FileSegmentRef{
                    segment_id:r.get(0)?,message_id:r.get(1)?,part_number:r.get(2)?,
                    range_start:unsigned(3,r.get(3)?)?,range_end:unsigned(4,r.get(4)?)?,
                    variant_id:r.get(5)?,declared_bytes:r.get::<_,Option<i64>>(6)?.map(|v|unsigned(6,v)).transpose()?
                })
            }).map_err(db_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
        db.commit().map_err(db_error)?;
        let mut hasher=blake3::Hasher::new();
        let mut encoded=0u64;
        for segment in &segments {
            hasher.update(segment.message_id.as_bytes());
            hasher.update(b"\n");
            encoded=encoded.saturating_add(segment.declared_bytes.unwrap_or(0));
        }
        let evidence=u64::from_be_bytes(*hasher.finalize().as_bytes().first_chunk().unwrap());
        Ok(Metadata{evidence,encoded,video,date,name,segments,copies,offline,schedule})
    })
}

/// Finalized local copies of `file_id` that still have their recorded size.
pub(crate) fn local_files(
    catalog: &SqliteCatalog,
    root: &PrivateRootManager,
    file_id: FileId,
) -> Result<Vec<(std::fs::File, crate::catalog::LocalCopyRow)>, ContractError> {
    Ok(open_copies(catalog.local_copies_of(file_id)?, root))
}

fn open_copies(
    rows: Vec<crate::catalog::LocalCopyRow>,
    root: &PrivateRootManager,
) -> Vec<(std::fs::File, crate::catalog::LocalCopyRow)> {
    let mut files = Vec::new();
    for row in rows.into_iter().filter(|row| row.state == "finalized") {
        let Some((parent, leaf)) = row.managed_rel_path.rsplit_once('/') else {
            continue;
        };
        let mut parts = parent.split('/');
        if !matches!(parts.next(), Some("downloads" | "cache" | "backups"))
            || !parent.split('/').chain([leaf]).all(safe_component)
        {
            continue;
        }
        let Ok(file) = open_managed(root, parent, leaf) else {
            continue;
        };
        if file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == row.byte_size)
        {
            files.push((file, row));
        }
    }
    files
}

/// A local copy larger than `larger_than`. Hashing it on every open would take
/// minutes, so it is trusted while it has not been written since it was verified.
fn open_local(
    catalog: &SqliteCatalog,
    root: &PrivateRootManager,
    file_id: FileId,
    larger_than: u64,
) -> Result<Option<(std::fs::File, u64)>, ContractError> {
    for (file, row) in local_files(catalog, root, file_id)? {
        if row.byte_size > larger_than && crate::downloads::is_untouched(&file, &row) {
            return Ok(Some((file, row.byte_size)));
        }
    }
    Ok(None)
}

fn read_local(
    rows: Vec<crate::catalog::LocalCopyRow>,
    root: &PrivateRootManager,
) -> Result<Option<Vec<u8>>, ContractError> {
    use std::io::Read;
    for (file, row) in open_copies(rows, root) {
        if row.byte_size > MAX_IN_MEMORY_RETRIEVE_BYTES {
            return Err(ContractError::Persistence(format!(
                "local copy of {} bytes is too large to hold in memory",
                row.byte_size
            )));
        }
        let mut bytes = Vec::new();
        if file
            .take(row.byte_size.saturating_add(1))
            .read_to_end(&mut bytes)
            .is_ok()
            && bytes.len() as u64 == row.byte_size
            && blake3::hash(&bytes).to_hex().as_str() == row.blake3_hex
        {
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

fn safe_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"]
            .iter()
            .filter_map(|p| stem.strip_prefix(p))
            .any(|s| {
                s.chars().count() == 1 && s.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))
            })
}

fn open_managed(
    root: &PrivateRootManager,
    parent: &str,
    leaf: &str,
) -> Result<std::fs::File, ContractError> {
    crate::storage::open_managed_with_mode(
        root,
        &format!("{parent}/{leaf}"),
        crate::storage::OpenMode::Media,
    )?
    .ok_or_else(|| ContractError::Persistence("missing managed file".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CrawlCandidate;
    use crate::catalog::test_support::{seed_epoch, unique_temp_dir};
    use crate::retrieval::retrieve_verified_range;
    use crate::storage::{DestinationRoot, FilesystemIntentManager};
    use bindiggity_contracts::{ContentType, EpochId, ProviderEndpointId};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Decoder(AtomicUsize);
    impl ThumbnailDecoder for Decoder {
        fn decode_thumbnail(
            &self,
            bytes: &[u8],
            edge: u32,
            timeout: Duration,
        ) -> Result<Vec<u8>, ContractError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            assert_eq!(timeout, Duration::from_secs(5));
            Ok(vec![bytes[0], edge as u8])
        }
    }

    #[tokio::test]
    async fn local_payload_and_thumbnail_eviction_promotion_and_purge() {
        let dir = unique_temp_dir("media");
        let root = Arc::new(PrivateRootManager::open(&dir.join("root")).unwrap());
        let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
        for id in 1..=3 {
            catalog.lock().unwrap().conn.execute(
                "INSERT INTO files(file_id,content_type,completeness,availability,created_revision)
                VALUES(?1,'photos','structurally_complete','available',1)", [id]).unwrap();
            FilesystemIntentManager::new(&root, &catalog)
                .publish(
                    FileId(id),
                    DestinationRoot::Downloads,
                    &format!("{id}.jpg"),
                    &[id as u8; 3][..],
                )
                .unwrap();
        }
        let media = MediaCoordinator::new(catalog.clone(), 6, 4);
        media.attach_storage_and_pools(root.clone(), vec![]);
        let (a, b, c) = (FileId(1), FileId(2), FileId(3));
        assert!(matches!(
            media.get_or_create_thumbnail(a, 32).await,
            Err(ContractError::MandatorySandboxUnavailable(_))
        ));
        let decoder = Arc::new(Decoder(AtomicUsize::new(0)));
        media.attach_thumbnail_decoder(decoder.clone());
        let (one, two, three) = tokio::join!(
            media.get_or_create_thumbnail(a, 32),
            media.get_or_create_thumbnail(a, 32),
            media.get_or_create_thumbnail(a, 32)
        );
        let one = one.unwrap();
        assert!(Arc::ptr_eq(&one, &two.unwrap()) && Arc::ptr_eq(&one, &three.unwrap()));
        assert_eq!(*one, [1, 32]);
        assert_eq!(decoder.0.load(Ordering::Relaxed), 1);

        media.get_or_create_thumbnail(b, 16).await.unwrap();
        media.get_or_create_thumbnail(a, 32).await.unwrap();
        media.get_or_retrieve(a).await.unwrap();
        media.get_or_create_thumbnail(c, 64).await.unwrap();
        assert_eq!(
            media.cache_stats(),
            CacheStats {
                payload_bytes: 6,
                payload_entries: 2,
                payload_budget_bytes: 6,
                thumbnail_bytes: 4,
                thumbnail_entries: 2,
                thumbnail_budget_bytes: 4,
                // The test decoder's output is not a picture, so nothing is kept on disk.
                thumbnail_disk_bytes: 0,
                thumbnail_disk_entries: 0,
                thumbnail_disk_budget_bytes: THUMBNAIL_DISK_BUDGET,
            }
        );
        assert!(media.payloads.lock().unwrap().hit(b).is_none());
        assert!(media.thumbnails.lock().unwrap().hit((b, 16)).is_none());
        media.get_or_create_thumbnail(a, 32).await.unwrap();
        media.get_or_create_thumbnail(a, 64).await.unwrap();
        media.purge_file(a);
        assert_eq!(media.cache_stats().payload_entries, 1);
        assert_eq!(media.cache_stats().thumbnail_entries, 0);
        media.purge_all();
        assert_eq!(media.cache_stats().payload_bytes, 0);
        std::fs::write(root.path().join("downloads/1.jpg"), b"bad").unwrap();
        assert!(matches!(
            media.get_or_retrieve(a).await,
            Err(ContractError::Persistence(_))
        ));
        drop((media, catalog, root));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Makes a real JPEG header, records the size it was asked for, and refuses one byte.
    #[derive(Default)]
    struct JpegDecoder(Mutex<Vec<(usize, u32)>>);
    impl ThumbnailDecoder for JpegDecoder {
        fn decode_thumbnail(
            &self,
            bytes: &[u8],
            edge: u32,
            _: Duration,
        ) -> Result<Vec<u8>, ContractError> {
            self.0.lock().unwrap().push((bytes.len(), edge));
            if bytes.len() == 1 {
                return Err(ContractError::InvalidQuery("refused".into()));
            }
            Ok([&[0xff, 0xd8, 0xff][..], &edge.to_be_bytes()].concat())
        }
    }

    /// Finished downloads with the given sizes, numbered from 1.
    fn with_downloads(name: &str, sizes: &[usize]) -> (std::path::PathBuf, Arc<MediaCoordinator>) {
        let dir = unique_temp_dir(name);
        let root = Arc::new(PrivateRootManager::open(&dir.join("root")).unwrap());
        let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
        for (i, size) in sizes.iter().enumerate() {
            let id = i as i64 + 1;
            catalog
                .lock()
                .unwrap()
                .conn
                .execute(
                    "INSERT INTO files(file_id,content_type,completeness,availability,created_revision)
                     VALUES(?1,'photos','structurally_complete','available',1)",
                    [id],
                )
                .unwrap();
            let name = format!("{id}.jpg");
            FilesystemIntentManager::new(&root, &catalog)
                .publish(
                    FileId(id),
                    DestinationRoot::Downloads,
                    &name,
                    &vec![1; *size][..],
                )
                .unwrap();
        }
        let media = MediaCoordinator::new(catalog, 1000, 1000);
        media.attach_storage_and_pools(root, vec![]);
        (dir, media)
    }

    #[tokio::test]
    async fn thumbnails_on_disk_need_neither_the_file_nor_the_decoder_again() {
        let (dir, media) = with_downloads("thumbs_reuse", &[3, 4]);
        let decoder = Arc::new(JpegDecoder::default());
        media.attach_thumbnail_decoder(decoder.clone());
        let (a, b) = (FileId(1), FileId(2));
        let large = media.get_or_create_thumbnail(a, 512).await.unwrap();
        media.get_or_create_thumbnail(b, 256).await.unwrap();
        assert_eq!(media.cache_stats().thumbnail_disk_entries, 2);

        // As after a restart, with the download gone.
        let root = media.storage_root().unwrap();
        std::fs::remove_file(root.path().join("downloads/1.jpg")).unwrap();
        let again = MediaCoordinator::new(media.catalog.clone(), 1000, 1000);
        again.attach_storage_and_pools(root, vec![]);
        again.attach_thumbnail_decoder(decoder.clone());
        assert_eq!(again.get_or_create_thumbnail(a, 512).await.unwrap(), large);
        assert_eq!(*decoder.0.lock().unwrap(), [(3, 512), (4, 256)]);
        assert_eq!(again.cache_stats().payload_entries, 0);

        // A smaller one is made from the larger one, not from the file.
        again.get_or_create_thumbnail(a, 256).await.unwrap();
        assert_eq!(decoder.0.lock().unwrap()[2], (large.len(), 256));
        assert_eq!(again.cache_stats().thumbnail_disk_entries, 3);
        assert_eq!(
            again.stored_thumbnail(a, 512).await.unwrap().unwrap(),
            large
        );
        let stats = again.thumbnail_metrics();
        assert_eq!(
            (
                stats.ram_hits,
                stats.disk_exact_hits,
                stats.disk_larger_hits
            ),
            (1, 1, 1)
        );
        assert_eq!(
            (stats.cold_photo, stats.cold_video, stats.decode_count),
            (0, 0, 1)
        );
        assert_eq!((stats.cache_entries, stats.cache_bytes), (2, 14));
        assert_eq!(stats.policy_checks, 9);
        assert_eq!(media.thumbnail_metrics().cold_photo, 2);
        for timing in [
            stats.cache_lookup_us,
            stats.disk_read_us,
            stats.decode_us,
            stats.total_us,
        ] {
            assert!(timing.max <= timing.cumulative);
        }

        again.purge_file(a);
        assert_eq!(again.cache_stats().thumbnail_disk_entries, 1);
        assert!(again.get_or_create_thumbnail(a, 256).await.is_err());
        again.purge_all();
        assert_eq!(again.cache_stats().thumbnail_disk_bytes, 0);
        drop((media, again));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_waiter_rechecks_access_even_after_the_leader_succeeded() {
        let (dir, media) = with_downloads("thumbs_waiter_block", &[3]);
        let id = FileId(1);
        media.attach_thumbnail_decoder(Arc::new(JpegDecoder::default()));
        let mut leader = Box::pin(media.get_or_create_thumbnail(id, 512));
        let mut follower = Box::pin(media.get_or_create_thumbnail(id, 512));
        tokio::select! {
            biased;
            _ = &mut leader => panic!("expected a load"),
            _ = &mut follower => panic!("expected a waiter"),
            _ = std::future::ready(()) => {}
        }
        leader.await.unwrap();
        media.catalog.record_personal_block(id).unwrap();
        media.purge_file(id);
        assert!(matches!(
            follower.await,
            Err(ContractError::Unauthorized(_))
        ));
        assert_eq!(media.thumbnail_metrics().decode_count, 1);
        assert_eq!(media.thumbnail_metrics().cache_entries, 0);
        assert_eq!(media.cache_stats().thumbnail_disk_entries, 0);
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_block_before_disk_results_are_delivered_denies_both_paths() {
        let (dir, media) = with_downloads("thumbs_disk_block", &[3]);
        let id = FileId(1);
        media.attach_thumbnail_decoder(Arc::new(JpegDecoder::default()));
        media.get_or_create_thumbnail(id, 256).await.unwrap();
        media.thumbnails.lock().unwrap().purge(|_| true);
        // Poll each request up to its disk read, then withhold both continuations.
        let mut normal = Box::pin(media.get_or_create_thumbnail(id, 256));
        let mut stored = Box::pin(media.stored_thumbnail(id, 256));
        tokio::select! {
            biased;
            _ = &mut normal => panic!("expected a disk read"),
            _ = &mut stored => panic!("expected a disk read"),
            _ = std::future::ready(()) => {}
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while media.thumbnail_metrics().disk_exact_hits < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        media.catalog.record_personal_block(id).unwrap();
        media.purge_file(id);
        assert!(matches!(normal.await, Err(ContractError::Unauthorized(_))));
        assert!(matches!(stored.await, Err(ContractError::Unauthorized(_))));
        assert_eq!(media.thumbnail_metrics().cache_entries, 0);
        assert_eq!(media.cache_stats().thumbnail_disk_entries, 0);
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn purge_during_decode_prevents_late_disk_publication() {
        struct Purge(std::sync::Weak<MediaCoordinator>);
        impl ThumbnailDecoder for Purge {
            fn decode_thumbnail(
                &self,
                _: &[u8],
                _: u32,
                _: Duration,
            ) -> Result<Vec<u8>, ContractError> {
                self.0.upgrade().unwrap().purge_all();
                Ok(vec![255, 216, 255, 1])
            }
        }
        let (dir, media) = with_downloads("late_purge", &[3]);
        media.attach_thumbnail_decoder(Arc::new(Purge(Arc::downgrade(&media))));
        media.get_or_create_thumbnail(FileId(1), 256).await.unwrap();
        assert_eq!(media.cache_stats().thumbnail_disk_entries, 0);
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn publication_database_failure_can_be_retried_immediately() {
        struct Interrupt(Arc<SqliteCatalog>);
        impl ThumbnailDecoder for Interrupt {
            fn decode_thumbnail(
                &self,
                _: &[u8],
                _: u32,
                _: Duration,
            ) -> Result<Vec<u8>, ContractError> {
                self.0
                    .lock()?
                    .conn
                    .execute_batch("ALTER TABLE policy_rules RENAME TO offline_rules")
                    .unwrap();
                Ok(vec![255, 216, 255, 1])
            }
        }
        let (dir, media) = with_downloads("publication_db", &[3]);
        media.attach_thumbnail_decoder(Arc::new(Interrupt(media.catalog.clone())));
        let id = FileId(1);
        assert!(matches!(
            media.get_or_create_thumbnail(id, 256).await,
            Err(ContractError::Persistence(_))
        ));
        assert!(media.failed_thumbnails.recall(id, Instant::now()).is_ok());
        assert_eq!(media.cache_stats().thumbnail_disk_entries, 0);
        media
            .catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch("ALTER TABLE offline_rules RENAME TO policy_rules")
            .unwrap();
        media.attach_thumbnail_decoder(Arc::new(JpegDecoder::default()));
        media.get_or_create_thumbnail(id, 256).await.unwrap();
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_block_during_decoding_leaves_nothing_on_disk() {
        struct Blocks(Arc<SqliteCatalog>);
        impl ThumbnailDecoder for Blocks {
            fn decode_thumbnail(
                &self,
                _: &[u8],
                _: u32,
                _: Duration,
            ) -> Result<Vec<u8>, ContractError> {
                self.0.record_personal_block(FileId(1))?;
                Ok(vec![0xff, 0xd8, 0xff])
            }
        }
        let (dir, media) = with_downloads("thumbs_block", &[3]);
        media.attach_thumbnail_decoder(Arc::new(Blocks(media.catalog.clone())));
        let request = || media.get_or_create_thumbnail(FileId(1), 256);
        let (leader, follower) = tokio::join!(biased; request(), request());
        assert!(matches!(leader, Err(ContractError::Unauthorized(_))));
        assert!(matches!(follower, Err(ContractError::Unauthorized(_))));
        let stats = media.thumbnail_metrics();
        assert_eq!(
            (stats.decode_count, stats.cold_photo, stats.cache_entries),
            (1, 1, 0)
        );
        assert_eq!(media.cache_stats().thumbnail_disk_entries, 0);
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn permissions_require_both_revisions_and_file_id() {
        let mut permissions = Permissions::default();
        permissions.insert((1, 2, FileId(3)), true);
        for key in [(2, 2, FileId(3)), (1, 3, FileId(3)), (1, 2, FileId(4))] {
            assert_eq!(permissions.lookup(key), None);
        }
        assert_eq!(permissions.lookup((1, 2, FileId(3))), Some(true));
    }

    #[tokio::test]
    async fn sandbox_failure_is_retried_immediately() {
        struct Busy(AtomicUsize);
        impl ThumbnailDecoder for Busy {
            fn decode_thumbnail(
                &self,
                _: &[u8],
                _: u32,
                _: Duration,
            ) -> Result<Vec<u8>, ContractError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Err(ContractError::MandatorySandboxUnavailable("busy".into()))
            }
        }
        let (dir, media) = with_downloads("thumbs_busy", &[3]);
        let decoder = Arc::new(Busy(AtomicUsize::new(0)));
        media.attach_thumbnail_decoder(decoder.clone());
        for _ in 0..2 {
            assert!(matches!(
                media.get_or_create_thumbnail(FileId(1), 256).await,
                Err(ContractError::MandatorySandboxUnavailable(_))
            ));
        }
        assert_eq!(decoder.0.load(Ordering::Relaxed), 2);
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn expired_decode_cannot_publish() {
        struct Slow(Arc<AtomicUsize>);
        impl ThumbnailDecoder for Slow {
            fn decode_thumbnail(
                &self,
                _: &[u8],
                _: u32,
                timeout: Duration,
            ) -> Result<Vec<u8>, ContractError> {
                assert!(timeout <= Duration::from_millis(500));
                self.0.store(1, Ordering::Release);
                std::thread::sleep(timeout + Duration::from_millis(50));
                self.0.store(2, Ordering::Release);
                Ok(vec![255, 216, 255, 7])
            }
        }
        let (dir, media) = with_downloads("thumbs_expire", &[3]);
        let progress = Arc::new(AtomicUsize::new(0));
        media.attach_thumbnail_decoder(Arc::new(Slow(progress.clone())));
        let deadline = Instant::now() + Duration::from_millis(500);
        assert!(matches!(
            media
                .get_or_create_thumbnail_until(FileId(1), 256, deadline)
                .await,
            Err(ContractError::MandatorySandboxUnavailable(_))
        ));
        assert_eq!(progress.load(Ordering::Acquire), 1);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(progress.load(Ordering::Acquire), 2);
        assert_eq!(media.cache_stats().thumbnail_disk_entries, 0);
        assert!(
            media
                .stored_thumbnail(FileId(1), 256)
                .await
                .unwrap()
                .is_none()
        );
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_failed_thumbnail_is_not_tried_again_for_an_hour() {
        let (dir, media) = with_downloads("thumbs_failed", &[1]);
        let decoder = Arc::new(JpegDecoder::default());
        media.attach_thumbnail_decoder(decoder.clone());
        let file = FileId(1);
        for edge in [256, 256, 512] {
            assert!(matches!(
                media.get_or_create_thumbnail(file, edge).await,
                Err(ContractError::InvalidQuery(reason)) if reason == "refused"
            ));
        }
        assert_eq!(decoder.0.lock().unwrap().len(), 1);
        let failed = &media.failed_thumbnails;
        let later = Instant::now() + FailedThumbnails::KEEP;
        assert!(failed.recall(file, Instant::now()).is_err());
        assert!(failed.recall(file, later).is_ok());

        // New providers and a cleared cache are reasons to try again.
        media.replace_pools(vec![]);
        assert!(media.get_or_create_thumbnail(file, 256).await.is_err());
        assert_eq!(decoder.0.lock().unwrap().len(), 2);
        media.purge_all();
        assert!(failed.recall(file, Instant::now()).is_ok());

        // An outage is not remembered: nothing can be fetched here for want of a provider.
        std::fs::remove_file(media.storage_root().unwrap().path().join("downloads/1.jpg")).unwrap();
        assert!(media.get_or_create_thumbnail(file, 256).await.is_err());
        assert!(failed.recall(file, Instant::now()).is_ok());

        for id in 0..FailedThumbnails::MAX as i64 + 10 {
            let err = ContractError::InvalidQuery("refused".into());
            failed.note(FileId(id + 1), &err, Instant::now());
        }
        assert_eq!(failed.0.lock().unwrap().len(), FailedThumbnails::MAX);
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_failures_of_the_post_itself_are_lasting() {
        let persistence = |text: &str| ContractError::Persistence(text.into());
        for lasting in [
            "SourceAbsent: article",
            "IntegrityOrSecurity: checksum",
            "a uuencoded file has no offsets; download it to open it",
        ] {
            assert!(is_lasting_failure(&persistence(lasting)));
        }
        for passing in [
            "TransientRemote: connection reset",
            "offline mode enabled; network retrieval disabled",
            "provider accounts are reserved for requested downloads",
        ] {
            assert!(!is_lasting_failure(&persistence(passing)));
        }
    }

    #[tokio::test]
    async fn personal_block_during_decode_prevents_publication() {
        struct BlockingDecoder(Arc<SqliteCatalog>, FileId);
        impl ThumbnailDecoder for BlockingDecoder {
            fn decode_thumbnail(
                &self,
                _: &[u8],
                _: u32,
                _: Duration,
            ) -> Result<Vec<u8>, ContractError> {
                self.0.record_personal_block(self.1)?;
                Ok(vec![42])
            }
        }
        let dir = unique_temp_dir("media_block");
        let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
        let media = MediaCoordinator::new(catalog.clone(), 8, 8);
        let file = FileId(1);
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO files(file_id,content_type,completeness,availability,created_revision)
             VALUES(1,'photos','structurally_complete','available',1)",
                [],
            )
            .unwrap();
        media
            .payloads
            .lock()
            .unwrap()
            .insert(file, Arc::new(vec![1]));
        media.attach_thumbnail_decoder(Arc::new(BlockingDecoder(catalog, file)));
        assert!(matches!(
            media.get_or_create_thumbnail(file, 32).await,
            Err(ContractError::Unauthorized(_))
        ));
        assert_eq!(media.cache_stats().thumbnail_entries, 0);
        assert!(matches!(
            media.get_or_retrieve(file).await,
            Err(ContractError::Unauthorized(_))
        ));
        drop(media);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_waiter_takes_over_a_cancelled_flight() {
        let cache = Mutex::new(Cache::new(1));
        let started = std::cell::Cell::new(0);
        let mut first = Box::pin(cached(&cache, 1, None, std::future::pending()));
        let mut second = Box::pin(cached(&cache, 1, None, async {
            started.set(started.get() + 1);
            Ok(Arc::new(vec![3, 4]))
        }));
        tokio::select! { biased; _ = &mut first => panic!(), _ = &mut second => panic!(), _ = std::future::ready(()) => {} }
        assert_eq!(started.get(), 0, "only one caller loads at a time");
        drop(first);
        let (reply, led) = second.await;
        assert_eq!(
            (&**reply.unwrap(), led, started.get()),
            (&[3, 4][..], true, 1)
        );
        assert!(cache.lock().unwrap().flights.is_empty());
        let bytes = cached(&cache, 1, None, async { Ok(Arc::new(vec![1, 2])) })
            .await
            .0
            .unwrap();
        assert_eq!(*bytes, [1, 2]);
        assert!(cache.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn verified_range_skips_absent_nonoverlapping_article_and_handles_fallbacks() {
        use crate::nntp::Endpoint;
        use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimServer};
        let dir = unique_temp_dir("range");
        let catalog = SqliteCatalog::open(&dir).unwrap();
        seed_epoch(&catalog);
        let mut articles = std::collections::BTreeMap::new();
        let mut candidates = Vec::new();
        for (index, data) in [b"123", b"456", b"789"].into_iter().enumerate() {
            let number = index as i64 + 1;
            let single = number == 3;
            let part = if single { 1 } else { number };
            let filename = if single { "single.jpg" } else { "multi.jpg" };
            let message = format!("<{number}@example.test>");
            let mut lines = if single {
                vec![format!("=ybegin line=128 size=3 name={filename}")]
            } else {
                vec![
                    format!("=ybegin part={part} total=2 line=128 size=6 name={filename}"),
                    format!("=ypart begin={} end={}", (part - 1) * 3 + 1, part * 3),
                ]
            };
            lines.push(String::from_utf8(crate::reconstruction::encode_line(data)).unwrap());
            lines.push(format!("=yend size=3 pcrc32={:08x}", crc32fast::hash(data)));
            articles.insert(
                number as u64,
                SimArticle {
                    article_number: number as u64,
                    message_id: message.clone(),
                    subject: filename.into(),
                    from: "poster".into(),
                    date: String::new(),
                    declared_bytes: 3,
                    raw_body_lines: lines,
                },
            );
            candidates.push(CrawlCandidate {
                message_id: Some(if number == 1 {
                    "<missing@example.test>".into()
                } else {
                    message
                }),
                raw_subject: filename.into(),
                base_subject: filename.into(),
                sender: Some("poster".into()),
                post_date_utc: None,
                declared_bytes: Some(3),
                article_number: number,
                observed_at_utc: 1,
                filename: Some(filename.into()),
                content_type: ContentType::Photos,
                part_number: part,
                total_parts: if single { 1 } else { 2 },
                range_start: (part - 1) * 3,
                range_end: part * 3,
            });
        }
        catalog
            .ingest_crawl_batch(EpochId(1), 1, 3, "processed", &candidates)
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
        let pool = Pool::new(
            Endpoint {
                id: ProviderEndpointId(1),
                host: "127.0.0.1".into(),
                port: sim.addr.port(),
                server_name: "localhost".into(),
                roots,
                credentials: None,
                compress: false,
            },
            1.try_into().unwrap(),
        )
        .unwrap();
        let multi = catalog
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT file_id FROM files WHERE display_filename='multi.jpg'",
                [],
                |r| r.get(0).map(FileId),
            )
            .unwrap();
        let single = catalog
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT file_id FROM files WHERE display_filename='single.jpg'",
                [],
                |r| r.get(0).map(FileId),
            )
            .unwrap();
        assert_eq!(
            retrieve_verified_range(&catalog, &[&pool], multi, 4, 5)
                .await
                .unwrap(),
            (b"56".to_vec(), 6)
        );
        assert!(
            retrieve_verified_range(&catalog, &[&pool], multi, 2, 3)
                .await
                .is_err()
        );
        catalog.lock().unwrap().conn.execute("UPDATE articles SET message_id='<1@example.test>' WHERE message_id='<missing@example.test>'",[]).unwrap();
        assert_eq!(
            retrieve_verified_range(&catalog, &[&pool], multi, 2, 3)
                .await
                .unwrap(),
            (b"34".to_vec(), 6)
        );
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE file_segments SET range_start=0 WHERE file_id=?1",
                [multi.get()],
            )
            .unwrap();
        assert_eq!(
            retrieve_verified_range(&catalog, &[&pool], multi, 1, 4)
                .await
                .unwrap(),
            (b"2345".to_vec(), 6)
        );
        assert_eq!(
            retrieve_verified_range(&catalog, &[&pool], single, 1, 2)
                .await
                .unwrap(),
            (b"89".to_vec(), 3)
        );
        assert!(matches!(
            retrieve_verified_range(&catalog, &[&pool], single, 2, 3).await,
            Err(ContractError::InvalidQuery(_))
        ));
        drop(catalog);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
