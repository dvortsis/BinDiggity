//! TLS-only NNTP reader. Each lease owns its session through the final CRLF.

pub mod diagnostics;
mod governor;
mod reach;
#[cfg(test)]
mod tests;
mod wire;
mod xzver;
use crate::jobs::date_search::DateSearch;
use bindiggity_contracts::{
    EpochId, FailureClass, GroupId, ProviderEndpointId, ScopedArticleNumber,
};
pub use diagnostics::{ConnectionProbe, ConnectionReport, ThroughputLimits, ThroughputReport};
use governor::{BODY_ESTIMATE, OVERVIEW_ROW_ESTIMATE, Reservation, Slot, Slots, Tap, Use};
pub use governor::{MIN_BANDWIDTH, Meter, NetworkGovernor};
use reach::{Attempt, DIAL_TIMEOUT, Reach};
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::{CertificateDer, ServerName, pem::PemObject};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use wire::{IO_TIMEOUT, Wire};

/// How long a parked session may wait for reuse before it is discarded.
const IDLE_SESSION_TTL: Duration = Duration::from_secs(30);

const MAX_OVERVIEW_BYTES: usize = 32 * 1024 * 1024;
const MAX_OVERVIEW_UNRESOLVED: usize = 1024;
const MAX_OVERVIEW_SAMPLES: usize = 16;
const MAX_PREVIEW_BYTES: usize = 160;
const OVERVIEW_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("connection interrupted")]
    Interrupted,
    #[error("invalid NNTP response")]
    Protocol,
    #[error("response exceeds resource limit")]
    Limit,
    #[error("invalid endpoint, credentials or command argument")]
    Configuration,
    #[error("TLS peer validation or negotiation failed")]
    Tls,
    #[error("NNTP status {0}")]
    Status(u16),
    #[error("article number scope or identity conflict")]
    EpochConflict,
    #[error("provider usage allowance reached")]
    AllowanceExhausted,
    /// An account that worked a moment ago. See [`Pool::is_unreachable`] for no answer at all.
    #[error("the provider refuses new connections for now (NNTP status {0})")]
    TurnedAway(u16),
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        if err.kind() == std::io::ErrorKind::InvalidData
            && err.get_ref().is_some_and(|e| e.is::<rustls::Error>())
        {
            return Self::Tls;
        }
        Self::Interrupted
    }
}

impl Error {
    pub fn failure_class(&self) -> FailureClass {
        match self {
            Self::Status(423 | 430 | 411) => FailureClass::SourceAbsent,
            Self::Status(480..=483 | 502)
            | Self::Configuration
            | Self::Tls
            | Self::AllowanceExhausted => FailureClass::UserOrConfigAction,
            Self::Status(500 | 501 | 503) => FailureClass::UnsupportedOrAmbiguous,
            Self::Protocol | Self::EpochConflict => FailureClass::IntegrityOrSecurity,
            Self::Limit => FailureClass::ResourcePressure,
            Self::Interrupted | Self::TurnedAway(_) | Self::Status(_) => {
                FailureClass::TransientRemote
            }
        }
    }
}

pub fn default_root_cert_store(extra_pem_path: Option<&Path>) -> Result<RootCertStore> {
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = extra_pem_path {
        let initial = roots.len();
        for cert in CertificateDer::pem_file_iter(path).map_err(|_| Error::Configuration)? {
            roots
                .add(cert.map_err(|_| Error::Configuration)?)
                .map_err(|_| Error::Configuration)?;
        }
        if roots.len() == initial {
            return Err(Error::Configuration);
        }
    }
    Ok(roots)
}

pub struct Endpoint {
    pub id: ProviderEndpointId,
    pub host: String,
    pub port: u16,
    pub server_name: String,
    pub roots: RootCertStore,
    pub credentials: Option<(String, String)>,
    pub compress: bool,
}

type Capabilities = BTreeMap<String, Vec<String>>;
struct Session {
    wire: Wire,
    capabilities: Capabilities,
}

struct PoolInner {
    fill: bool,
    priority: AtomicU16,
    max_retention_days: AtomicU32,
    endpoint: Endpoint,
    starttls: bool,
    max_connections: NonZeroUsize,
    connector: TlsConnector,
    name: ServerName<'static>,
    slots: Arc<Slots>,
    /// The provider's configured maximum. Other limits may only lower it.
    connection_cap: usize,
    tap: Mutex<Tap>,
    idle: Mutex<Vec<(Instant, Session)>>,
    /// The last search for a date window in each group, to continue or reuse.
    date_searches: Mutex<BTreeMap<String, (Instant, DateSearch)>>,
    counters: Counters,
    compressed: CompressedOverview,
    reach: Reach,
}

/// How `XZVER` works out with this provider. A provider that offers it but answers
/// badly is asked for plain overview until the pool is rebuilt.
#[derive(Default)]
struct CompressedOverview {
    replies: AtomicU64,
    /// Replies in a row that broke off. One may be an ordinary lost connection.
    broken: AtomicU64,
    /// When the last of them broke off. One lost connection breaks all replies under way.
    broke_at: Mutex<Option<Instant>>,
    off: AtomicBool,
}

const MAX_BROKEN_COMPRESSED_REPLIES: u64 = 2;

impl CompressedOverview {
    fn give_up(&self, reason: &dyn std::fmt::Display) {
        if !self.off.swap(true, Ordering::Relaxed) {
            tracing::warn!(%reason, "compressed overview does not work; using plain overview");
        }
    }

    /// A reply that was asked for at `asked` broke off.
    fn broke_off(&self, asked: Instant, reason: &dyn std::fmt::Display) {
        let last = self
            .broke_at
            .lock()
            .expect("compressed overview lock")
            .replace(Instant::now());
        if last.is_some_and(|last| asked < last) {
            return;
        }
        if self.broken.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_BROKEN_COMPRESSED_REPLIES {
            self.give_up(reason);
        }
    }
}

#[derive(Default)]
struct Counters {
    connect_limit_errors: AtomicU64,
    transient_errors: AtomicU64,
    /// `transient_errors` when a command last succeeded. An outage takes back what came after.
    errors_before: AtomicU64,
    completed_commands: AtomicU64,
    /// How often long-running work went on without a connection it could have used.
    shortages: AtomicU64,
}

/// A pool's current occupancy and its running totals since it was built.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PoolLoad {
    pub active: usize,
    pub waiting: usize,
    pub active_limit: usize,
    pub hard_cap: usize,
    /// Sign-in attempts that the provider refused because of its own connection limit.
    pub connect_limit_errors: u64,
    pub transient_errors: u64,
    pub completed_commands: u64,
    /// See [`Pool::shortages`].
    pub shortages: u64,
    /// Bytes this provider account transferred while the application has been running.
    pub bytes_received: u64,
}

/// Long enough to size a crawl and then start it, short enough to notice renumbering.
const DATE_SEARCH_TTL: std::time::Duration = std::time::Duration::from_secs(3600);

/// How often a viewer tries again after the provider refused a connection.
const REFUSALS_PER_VIEWER: usize = 3;

/// The right to hold one connection of a pool.
pub(crate) struct ReservedSlot(Slot);

#[derive(Clone)]
pub struct Pool(Arc<PoolInner>, Use);

/// Keep caller order. An implausible date must never rule out every provider.
pub fn pools_for_post_age(
    pools: &[Arc<Pool>],
    post_date_utc: Option<i64>,
    now_utc: i64,
    retention_skip_enabled: bool,
) -> Vec<Arc<Pool>> {
    let mut selected = pools.to_vec();
    if retention_skip_enabled {
        filter_post_age(&mut selected, post_date_utc, now_utc);
    }
    selected
}

pub(crate) fn filter_post_age<T: std::borrow::Borrow<Pool>>(
    pools: &mut Vec<T>,
    post: Option<i64>,
    now: i64,
) {
    let Some(ts) = post.filter(|&ts| ts > 0 && ts <= now) else {
        return;
    };
    let age = now - ts;
    let eligible: Vec<bool> = pools
        .iter()
        .map(|pool| {
            pool.borrow()
                .max_retention_days()
                .is_none_or(|days| age <= i64::from(days) * 86_400)
        })
        .collect();
    if eligible.iter().any(|&keep| keep) {
        let mut iter = eligible.into_iter();
        pools.retain(|_| iter.next().unwrap_or(false));
    }
}

impl Pool {
    pub fn set_max_retention_days(&self, days: Option<u32>) {
        self.0
            .max_retention_days
            .store(days.unwrap_or(0), Ordering::Relaxed);
    }
    pub fn max_retention_days(&self) -> Option<u32> {
        let n = self.0.max_retention_days.load(Ordering::Relaxed);
        (n != 0).then_some(n)
    }
    pub fn set_priority(&self, priority: u16) {
        self.0.priority.store(priority, Ordering::Relaxed);
    }
    pub fn priority(&self) -> u16 {
        self.0.priority.load(Ordering::Relaxed)
    }
    pub(crate) fn is_fill(&self) -> bool {
        self.0.fill
    }

    pub fn endpoint_id(&self) -> ProviderEndpointId {
        self.0.endpoint.id
    }

    pub fn max_connections(&self) -> usize {
        self.0.max_connections.get()
    }

    pub fn new(endpoint: Endpoint, max_connections: NonZeroUsize) -> Result<Self> {
        Self::new_with_tls_mode(endpoint, max_connections, false)
    }

    pub fn new_with_tls_mode(
        endpoint: Endpoint,
        max_connections: NonZeroUsize,
        starttls: bool,
    ) -> Result<Self> {
        Self::with_role(endpoint, max_connections, starttls, false)
    }

    pub(crate) fn with_role(
        endpoint: Endpoint,
        max_connections: NonZeroUsize,
        starttls: bool,
        fill: bool,
    ) -> Result<Self> {
        if endpoint.id.get() <= 0 {
            return Err(Error::Configuration);
        }
        let name =
            ServerName::try_from(endpoint.server_name.clone()).map_err(|_| Error::Configuration)?;
        let config = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Configuration)?
        .with_root_certificates(endpoint.roots.clone())
        .with_no_client_auth();
        let governor = Arc::new(NetworkGovernor::default());
        let tap = Tap {
            meter: governor.meter(endpoint.id),
            governor,
        };
        let inner = Arc::new(PoolInner {
            fill,
            priority: AtomicU16::new(if fill { 10 } else { 0 }),
            max_retention_days: AtomicU32::new(0),
            endpoint,
            starttls,
            max_connections,
            connector: TlsConnector::from(Arc::new(config)),
            name,
            slots: Arc::new(Slots::new(max_connections.get())),
            connection_cap: max_connections.get(),
            tap: Mutex::new(tap),
            counters: Counters::default(),
            compressed: CompressedOverview::default(),
            reach: Reach::default(),
            idle: Mutex::default(),
            date_searches: Mutex::default(),
        });
        Ok(Self(inner, Use::Background))
    }

    /// The same pool for what someone is looking at. Its connections come on top of those that
    /// automatic tuning allows for crawls and downloads, within the user's limit.
    pub fn for_viewer(&self) -> Self {
        Self(self.0.clone(), Use::Viewer)
    }

    /// Reports usage to, and takes limits from, a governor shared with other pools.
    pub fn attach_governor(&self, governor: Arc<NetworkGovernor>) {
        *self.0.tap.lock().expect("pool tap lock") = Tap {
            meter: governor.meter(self.endpoint_id()),
            governor,
        };
    }

    fn tap(&self) -> Tap {
        self.0.tap.lock().expect("pool tap lock").clone()
    }

    /// This provider's usage counter.
    pub fn meter(&self) -> Arc<Meter> {
        self.tap().meter
    }

    pub fn connection_cap(&self) -> usize {
        self.0.connection_cap
    }

    pub fn connection_limit(&self) -> usize {
        self.0.slots.load().2
    }

    /// Lowers the concurrency of crawls and downloads below the user's limit, for automatic
    /// tuning. Open connections finish normally.
    pub fn set_active_limit(&self, limit: usize) {
        self.0.slots.set_soft(limit.max(1));
    }

    pub fn load(&self) -> PoolLoad {
        let (active, waiting, active_limit, hard_cap) = self.0.slots.load();
        let counters = &self.0.counters;
        PoolLoad {
            active,
            waiting,
            active_limit,
            hard_cap,
            connect_limit_errors: counters.connect_limit_errors.load(Ordering::Relaxed),
            transient_errors: counters.transient_errors.load(Ordering::Relaxed),
            completed_commands: counters.completed_commands.load(Ordering::Relaxed),
            shortages: counters.shortages.load(Ordering::Relaxed),
            bytes_received: self.meter().transferred(),
        }
    }

    fn count_error(&self, error: &Error, connecting: bool) {
        let counters = &self.0.counters;
        if connecting && matches!(error, Error::Status(400 | 502)) {
            // Tells tuning about background work only. A viewer's connection was one more than
            // tuning had allowed. After an outage the provider still counts the lost ones.
            if self.1 == Use::Viewer || self.0.reach.in_aftermath() {
                return;
            }
            counters
                .connect_limit_errors
                .fetch_add(1, Ordering::Relaxed);
        } else if error.failure_class() == FailureClass::TransientRemote
            && !(connecting && self.is_unreachable())
        {
            counters.transient_errors.fetch_add(1, Ordering::Relaxed);
            // What ended this session has probably ended the parked ones too, and each of them
            // would cost its next user a wait.
            if matches!(error, Error::Interrupted) {
                self.drop_idle();
            }
        }
    }

    fn drop_idle(&self) {
        self.0.idle.lock().expect("idle pool lock").clear();
    }

    /// The provider answered a command.
    fn worked(&self) {
        let counters = &self.0.counters;
        let errors = counters.transient_errors.load(Ordering::Relaxed);
        counters.errors_before.store(errors, Ordering::Relaxed);
        if self.0.reach.worked() {
            tracing::info!(endpoint = %self.endpoint_id(), "the provider can be reached again");
        }
    }

    /// Sorts out why no session came about. Only a certificate or an account that has never
    /// worked, or not for a while, is reported as the user's problem.
    fn not_connected(&self, error: Error, attempt: &Attempt<'_>) -> Error {
        let reach = &self.0.reach;
        match error {
            Error::Interrupted | Error::Tls
                if matches!(error, Error::Interrupted) || reach.settling() =>
            {
                if reach.failed(attempt) {
                    tracing::warn!(endpoint = %self.endpoint_id(), %error, "the provider cannot be reached");
                    // Not a sign of too many connections, so tuning must not hear of it.
                    let counters = &self.0.counters;
                    let before = counters.errors_before.load(Ordering::Relaxed);
                    counters.transient_errors.store(before, Ordering::Relaxed);
                    self.0.compressed.broken.store(0, Ordering::Relaxed);
                    self.drop_idle();
                }
                Error::Interrupted
            }
            Error::Status(code @ (400 | 480..=483 | 502)) if reach.settling() => {
                reach.turned_away();
                Error::TurnedAway(code)
            }
            error => error,
        }
    }

    /// No connection to the provider comes about. Background work is refused until one does.
    pub fn is_unreachable(&self) -> bool {
        self.0.reach.outage().is_some()
    }

    /// Since when, once a second attempt has failed too.
    pub fn unreachable_since(&self) -> Option<i64> {
        let (since, confirmed) = self.0.reach.outage()?;
        confirmed.then_some(since)
    }

    /// Whether the provider could not be reached, or turned connections away, at any time
    /// since `start`.
    pub fn disrupted_since(&self, start: Instant) -> bool {
        self.0.reach.disrupted_since(start)
    }

    /// Whether the pause after the last failed attempt is over. Then call [`Self::probe`].
    pub fn is_probe_due(&self) -> bool {
        self.0.reach.is_due()
    }

    /// Ends the pause before the next attempt.
    pub fn try_now(&self) {
        self.0.reach.try_now();
    }

    /// Starts afresh, as after a restart of the application. New connections take the places
    /// of all open ones, also of those that hang, and an outage is tested at once.
    pub fn renew(&self) {
        self.0.slots.renew();
        self.drop_idle();
        self.0.compressed.broken.store(0, Ordering::Relaxed);
        self.0.compressed.off.store(false, Ordering::Relaxed);
        self.0.reach.renew();
    }

    /// The account is known to have worked, so that a refusal soon after the start is likely
    /// to pass: the provider may still count the connections from before.
    pub fn trust(&self) {
        self.0.reach.trust();
    }

    /// Tries to connect, which ends the outage when it succeeds. The session stays for reuse.
    pub async fn probe(&self) -> Result<()> {
        self.acquire().await.map(drop)
    }

    /// Applies at once, also to callers already waiting. The result stays within 1 and the
    /// provider's configured maximum, and open connections are never cut.
    pub fn set_connection_limit(&self, limit: usize) {
        let limit = limit.clamp(1, self.0.connection_cap);
        if limit < self.connection_limit() {
            // Parked sessions still occupy the account's connections.
            self.drop_idle();
        }
        self.0.slots.set_hard(limit);
    }

    pub(crate) fn take_date_search(&self, group: &str) -> Option<(Instant, DateSearch)> {
        let mut searches = self.0.date_searches.lock().expect("date searches lock");
        searches.retain(|_, (started, _)| started.elapsed() < DATE_SEARCH_TTL);
        searches.remove(group)
    }

    pub(crate) fn keep_date_search(&self, group: &str, started: Instant, search: DateSearch) {
        let mut searches = self.0.date_searches.lock().expect("date searches lock");
        searches.insert(group.to_owned(), (started, search));
    }

    /// Connections that background work could have right now.
    pub fn spare(&self) -> usize {
        self.0.slots.spare()
    }

    /// Whether someone waits for a connection that a crawl could give up. Long-running users
    /// such as crawls check this between requests and hand theirs over.
    pub fn contended(&self) -> bool {
        self.0.slots.contended()
    }

    /// Overview replies that arrived compressed by `XZVER` and were used.
    pub fn compressed_overviews(&self) -> u64 {
        self.0.compressed.replies.load(Ordering::Relaxed)
    }

    /// Running count of the times a crawl or download had a request ready and no connection
    /// to send it on. They do not wait for connections, so `contended` stays false;
    /// whoever tunes the connection limit has to look at this as well.
    pub fn shortages(&self) -> u64 {
        self.0.counters.shortages.load(Ordering::Relaxed)
    }

    /// How many requests a download may have under way, at most `max`. Ask again while it
    /// runs, because the limit changes.
    pub(crate) fn lanes(pools: &[Self], max: usize) -> usize {
        pools
            .first()
            .map_or(1, |pool| pool.0.slots.limit(pool.1))
            .clamp(1, max)
    }

    pub(crate) fn note_shortage(&self) {
        self.0.counters.shortages.fetch_add(1, Ordering::Relaxed);
    }

    /// Reserve a connection only when at least one more stays free for others.
    pub(crate) fn reserve_beyond_last(&self) -> Option<ReservedSlot> {
        self.0.slots.take_beyond_last().map(ReservedSlot)
    }

    pub async fn acquire(&self) -> Result<Client> {
        if self.meter().exhausted() {
            return Err(Error::AllowanceExhausted);
        }
        let mut retries = REFUSALS_PER_VIEWER;
        loop {
            // Before the wait for a slot, which those who try in vain may hold.
            if self.1 == Use::Background && self.is_unreachable() && !self.is_probe_due() {
                return Err(Error::Interrupted);
            }
            let slot = self.0.slots.take(self.1).await;
            let refusal = match self.open(slot).await {
                // The account allows fewer connections than the user's limit, or another
                // program uses some. A viewer waits for one of those that work.
                Err((error @ (Error::Status(400 | 502) | Error::TurnedAway(400 | 502)), slot))
                    if self.1 == Use::Viewer && retries > 0 =>
                {
                    self.0.slots.refused(slot);
                    error
                }
                opened => return opened.map_err(|(error, _)| error),
            };
            retries -= 1;
            tracing::debug!(%refusal, "a connection was refused; doing with fewer");
        }
    }

    /// Open or reuse a session for a connection that is already reserved.
    pub(crate) async fn connect(&self, ReservedSlot(slot): ReservedSlot) -> Result<Client> {
        self.open(slot).await.map_err(|(error, _)| error)
    }

    /// Gives the slot back with the error.
    async fn open(&self, slot: Slot) -> std::result::Result<Client, (Error, Slot)> {
        let tap = self.tap();
        if tap.meter.exhausted() {
            return Err((Error::AllowanceExhausted, slot));
        }
        // Providers close idle sessions; reusing one that sat too long only
        // produces a transient failure, so drop those and connect fresh.
        let idle = {
            let mut idle = self.0.idle.lock().expect("idle pool lock");
            idle.retain(|(parked, _)| parked.elapsed() < IDLE_SESSION_TTL);
            idle.pop().map(|(_, session)| session)
        };
        if let Some(session) = idle {
            return Ok(self.client(session, slot, true));
        }
        let Some(attempt) = self.0.reach.attempt(self.1 == Use::Viewer) else {
            return Err((Error::Interrupted, slot));
        };
        let limit = if attempt.during_outage {
            DIAL_TIMEOUT
        } else {
            IO_TIMEOUT
        };
        let session = match async { self.secure(self.dial(limit).await?, tap).await }.await {
            Ok(session) => session,
            Err(error) => {
                self.count_error(&error, true);
                return Err((self.not_connected(error, &attempt), slot));
            }
        };
        let mut client = self.client(session, slot, false);
        if let Err(error) = client.initialize().await {
            client.ready = false;
            self.count_error(&error, true);
            return Err((self.not_connected(error, &attempt), client.into_slot()));
        }
        self.worked();
        Ok(client)
    }

    fn client(&self, session: Session, slot: Slot, ready: bool) -> Client {
        Client {
            pool: self.clone(),
            session: Some(session),
            reservation: None,
            slot: Some(slot),
            ready,
            signing_in: false,
            group: None,
        }
    }

    async fn dial(&self, limit: Duration) -> Result<TcpStream> {
        let endpoint = &self.0.endpoint;
        Ok(timeout(
            limit,
            TcpStream::connect((endpoint.host.as_str(), endpoint.port)),
        )
        .await
        .map_err(|_| Error::Interrupted)??)
    }

    async fn secure(&self, mut tcp: TcpStream, tap: Tap) -> Result<Session> {
        if self.0.starttls {
            // A lost connection is no verdict on the server. Either way nothing else is sent.
            match timeout(IO_TIMEOUT, negotiate_starttls(&mut tcp)).await {
                Ok(Ok(())) => {}
                Ok(Err(Error::Interrupted)) | Err(_) => return Err(Error::Interrupted),
                Ok(Err(_)) => return Err(Error::Tls),
            }
        }
        let tls = timeout(
            IO_TIMEOUT,
            self.0.connector.connect(self.0.name.clone(), tcp),
        )
        .await
        .map_err(|_| Error::Interrupted)?
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData {
                Error::Tls
            } else {
                Error::Interrupted
            }
        })?;
        Ok(Session {
            wire: Wire::new(tls, tap),
            capabilities: Capabilities::new(),
        })
    }
}

// Only consume the status line. No plaintext buffer crosses the TLS boundary.
async fn plaintext_status(stream: &mut TcpStream) -> Result<u16> {
    let mut line = Vec::new();
    while line.len() < 512 {
        let byte = stream.read_u8().await?;
        line.push(byte);
        if byte == b'\n' {
            let status = line.strip_suffix(b"\r\n").ok_or(Error::Protocol)?;
            if status.iter().any(u8::is_ascii_control) {
                return Err(Error::Protocol);
            }
            return status_code(status);
        }
    }
    Err(Error::Limit)
}

async fn negotiate_starttls(stream: &mut TcpStream) -> Result<()> {
    if !matches!(plaintext_status(stream).await?, 200 | 201) {
        return Err(Error::Tls);
    }
    stream.write_all(b"STARTTLS\r\n").await?;
    if plaintext_status(stream).await? != 382 {
        return Err(Error::Tls);
    }
    Ok(())
}

fn status_code(line: &[u8]) -> Result<u16> {
    let code = line.get(..3).and_then(decimal).ok_or(Error::Protocol)?;
    if !(100..600).contains(&code) || line.get(3).is_some_and(|&b| b != b' ') {
        return Err(Error::Protocol);
    }
    Ok(code as u16)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveGroupEntry {
    pub group_name: String,
    pub high: u64,
    pub low: u64,
    pub estimated_articles: u64,
    pub status: String,
}

pub struct Client {
    pool: Pool,
    session: Option<Session>,
    /// Estimate held for the response now being read.
    reservation: Option<Reservation>,
    slot: Option<Slot>,
    ready: bool,
    signing_in: bool,
    group: Option<(GroupId, EpochId)>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.ready
            && self.slot.as_ref().is_some_and(Slot::is_current)
            && let Some(session) = self.session.take()
        {
            self.pool
                .0
                .idle
                .lock()
                .expect("idle pool lock")
                .push((Instant::now(), session));
        }
    }
}

impl Client {
    /// Closes the connection and keeps its slot.
    fn into_slot(mut self) -> Slot {
        self.slot.take().expect("live lease")
    }

    fn session(&mut self) -> &mut Session {
        self.session.as_mut().expect("live lease")
    }

    pub fn capabilities(&self) -> &BTreeMap<String, Vec<String>> {
        &self.session.as_ref().expect("live lease").capabilities
    }

    async fn status(&mut self) -> Result<(u16, Vec<u8>)> {
        let line = self.session().wire.line().await?;
        let code = status_code(&line)?;
        Ok((code, line.get(4..).unwrap_or_default().to_vec()))
    }

    /// Refuses a transfer that could pass the provider's allowance. The session stays usable.
    fn reserve(&mut self, estimate: u64) -> Result<Reservation> {
        self.pool.meter().reserve(estimate)
    }

    async fn command(&mut self, command: &str, expected: &[u16]) -> Result<(u16, Vec<u8>)> {
        let result = self.exchange(command, expected).await;
        match &result {
            Ok(_) => {
                self.pool
                    .0
                    .counters
                    .completed_commands
                    .fetch_add(1, Ordering::Relaxed);
                // An account that may no longer sign in still gets its first answers.
                if !self.signing_in {
                    self.pool.worked();
                }
            }
            // Sign-in failures are counted once, by `acquire`.
            Err(error) if !self.signing_in => {
                self.pool.count_error(error, false);
            }
            Err(_) => {}
        }
        result
    }

    async fn exchange(&mut self, command: &str, expected: &[u16]) -> Result<(u16, Vec<u8>)> {
        if !self.ready {
            return Err(Error::Interrupted);
        }
        if command.len() > 510 || command.bytes().any(|b| b.is_ascii_control()) {
            return Err(Error::Configuration);
        }
        self.ready = false;
        self.reservation = None;
        self.session().wire.command(command).await?;
        let (code, detail) = self.status().await?;
        if !expected.contains(&code) {
            // Negative replies are single-line. A 400 closes the session.
            self.ready = code > 400;
            return Err(Error::Status(code));
        }
        Ok((code, detail))
    }

    async fn initialize(&mut self) -> Result<()> {
        self.signing_in = true;
        let result = self.sign_in().await;
        self.signing_in = false;
        result
    }

    async fn sign_in(&mut self) -> Result<()> {
        if !self.pool.0.starttls {
            let (greeting, _) = self.status().await?;
            if !matches!(greeting, 200 | 201) {
                return Err(Error::Status(greeting));
            }
        }
        self.ready = true;
        let credentials = self.pool.0.endpoint.credentials.clone();
        let must_auth = match self.refresh_capabilities().await {
            Err(Error::Status(480)) if credentials.is_some() => true,
            res => {
                res?;
                false
            }
        };
        let mut mode_pending =
            self.capabilities().contains_key("MODE-READER") || self.capabilities().is_empty();
        if mode_pending && !must_auth {
            match self.mode_reader().await {
                Err(Error::Status(480)) if credentials.is_some() => (),
                res => {
                    res?;
                    mode_pending = false;
                }
            }
        }
        if let Some((user, pass)) = credentials {
            let (code, _) = self
                .command(&format!("AUTHINFO USER {user}"), &[281, 381])
                .await?;
            self.ready = true;
            if code == 381 {
                self.command(&format!("AUTHINFO PASS {pass}"), &[281])
                    .await?;
                self.ready = true;
            }
            self.refresh_capabilities().await?;
            if mode_pending || self.capabilities().contains_key("MODE-READER") {
                self.mode_reader().await?;
            }
        }
        if self.pool.0.endpoint.compress
            && self
                .capabilities()
                .get("COMPRESS")
                .is_some_and(|v| v.iter().any(|s| s == "DEFLATE"))
        {
            self.command("COMPRESS DEFLATE", &[206]).await?;
            self.session().wire.compress();
            self.ready = true;
        }
        Ok(())
    }

    async fn refresh_capabilities(&mut self) -> Result<()> {
        match self.command("CAPABILITIES", &[101]).await {
            Err(Error::Status(500 | 501)) => {
                self.session().capabilities.clear();
                return Ok(());
            }
            result => {
                result?;
            }
        }
        let mut caps = Capabilities::new();
        let mut size = 0;
        let mut block = Block::new(self);
        while let Some(line) = block.next_line().await? {
            size += line.len() + 2;
            if size > 65536 {
                return Err(Error::Limit);
            }
            let mut fields = std::str::from_utf8(&line)
                .map_err(|_| Error::Protocol)?
                .split_ascii_whitespace()
                .map(str::to_ascii_uppercase);
            let name = fields.next().ok_or(Error::Protocol)?;
            caps.insert(name, fields.collect());
        }
        self.session().capabilities = caps;
        Ok(())
    }

    pub async fn mode_reader(&mut self) -> Result<()> {
        match self.command("MODE READER", &[200, 201]).await {
            Err(Error::Status(500 | 501)) if self.capabilities().is_empty() => Ok(()),
            result => {
                result?;
                self.ready = true;
                self.group = None;
                self.refresh_capabilities().await
            }
        }
    }

    async fn list<T>(
        &mut self,
        verb: &str,
        wildmat: Option<&str>,
        parse: impl Fn(&str) -> Option<T>,
    ) -> Result<Vec<T>> {
        const MAX_LIST_BYTES: usize = 64 * 1024 * 1024;
        const MAX_LIST_ENTRIES: usize = 500_000;
        const LIST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);
        let command = match wildmat {
            Some(w)
                if w.is_empty()
                    || w.len() > 256
                    || w.chars().any(|c| c.is_ascii_control() || c.is_whitespace()) =>
            {
                return Err(Error::Configuration);
            }
            Some(w) => format!("LIST {verb} {w}"),
            None => format!("LIST {verb}"),
        };
        if self.pool.meter().exhausted() {
            return Err(Error::AllowanceExhausted);
        }
        self.command(&command, &[215]).await?;
        timeout(LIST_DEADLINE, async {
            let mut block = Block::new(self);
            let mut entries = Vec::new();
            let (mut bytes, mut lines) = (0, 0);
            while let Some(line) = block.next_line().await? {
                bytes += line.len() + 2;
                lines += 1;
                if bytes > MAX_LIST_BYTES || lines > MAX_LIST_ENTRIES {
                    return Err(Error::Limit);
                }
                if let Some(entry) = std::str::from_utf8(&line).ok().and_then(&parse) {
                    entries.push(entry);
                }
            }
            Ok(entries)
        })
        .await
        .map_err(|_| Error::Interrupted)?
    }

    pub async fn list_active(&mut self, wildmat: Option<&str>) -> Result<Vec<ActiveGroupEntry>> {
        self.list("ACTIVE", wildmat, |line| {
            let mut fields = line.split_ascii_whitespace();
            let group_name = fields.next()?.to_owned();
            let high = decimal(fields.next()?.as_bytes())?;
            let low = decimal(fields.next()?.as_bytes())?;
            let status = fields.next()?.to_owned();
            if fields.next().is_some() || !atom(&group_name) || !atom(&status) {
                return None;
            }
            let estimated_articles = if high >= low && high > 0 {
                (high - low).saturating_add(1)
            } else {
                0
            };
            Some(ActiveGroupEntry {
                group_name,
                high,
                low,
                estimated_articles,
                status,
            })
        })
        .await
    }

    pub async fn list_newsgroups(
        &mut self,
        wildmat: Option<&str>,
    ) -> Result<Vec<(String, String)>> {
        match self
            .list("NEWSGROUPS", wildmat, |line| {
                let (group, description) = line.split_once(char::is_whitespace)?;
                atom(group).then(|| (group.to_owned(), description.trim().to_owned()))
            })
            .await
        {
            Err(Error::Status(500 | 501 | 503)) => Ok(Vec::new()),
            result => result,
        }
    }

    pub async fn group(&mut self, name: &str, group: GroupId, epoch: EpochId) -> Result<GroupInfo> {
        if !atom(name) || group.get() <= 0 || epoch.get() <= 0 {
            return Err(Error::Configuration);
        }
        let (_, detail) = self.command(&format!("GROUP {name}"), &[211]).await?;
        let mut fields = detail.split(|&b| b == b' ').filter(|s| !s.is_empty());
        let count = fields.next().and_then(decimal).ok_or(Error::Protocol)?;
        let low = fields.next().and_then(decimal).ok_or(Error::Protocol)?;
        let high = fields.next().and_then(decimal).ok_or(Error::Protocol)?;
        if fields.next() != Some(name.as_bytes()) {
            return Err(Error::EpochConflict);
        }
        self.group = Some((group, epoch));
        self.ready = true;
        Ok(GroupInfo {
            count,
            low: self.number(low)?,
            high: self.number(high)?,
        })
    }

    fn number(&self, article_number: u64) -> Result<ScopedArticleNumber> {
        let (group_id, epoch_id) = self.group.ok_or(Error::EpochConflict)?;
        Ok(ScopedArticleNumber {
            endpoint_id: self.pool.0.endpoint.id,
            group_id,
            epoch_id,
            article_number,
        })
    }

    fn check(&self, n: ScopedArticleNumber) -> Result<u64> {
        if self.number(n.article_number)? != n || n.article_number == 0 {
            return Err(Error::EpochConflict);
        }
        Ok(n.article_number)
    }

    pub async fn overview(
        &mut self,
        first: ScopedArticleNumber,
        last: ScopedArticleNumber,
    ) -> Result<Overview> {
        let mut overview = Overview::default();
        self.overview_stream(first, last, usize::MAX, |chunk| {
            overview = chunk;
            Ok(())
        })
        .await?;
        Ok(overview)
    }

    /// Delivers nonempty chunks in wire order. Only a successful summary confirms
    /// that the entire response was received and all callbacks succeeded.
    pub async fn overview_stream<F>(
        &mut self,
        first: ScopedArticleNumber,
        last: ScopedArticleNumber,
        chunk_size: usize,
        mut on_chunk: F,
    ) -> Result<OverviewStreamSummary>
    where
        F: FnMut(Overview) -> Result<()>,
    {
        use tokio::time::{Instant, timeout_at};

        let deadline = Instant::now() + OVERVIEW_DEADLINE;
        let mut summary = OverviewStreamSummary::default();
        let Some(mut rows) = timeout_at(deadline, self.overview_rows(first, last))
            .await
            .map_err(|_| Error::Interrupted)??
        else {
            return Ok(summary);
        };
        let range = first.article_number..=last.article_number;
        let max_rows = (last.article_number - first.article_number + 1)
            .saturating_add(MAX_OVERVIEW_UNRESOLVED as u64);
        let mut chunk = Overview::default();
        loop {
            if Instant::now() >= deadline {
                return Err(Error::Interrupted);
            }
            let Some(line) = timeout_at(deadline, rows.next_line())
                .await
                .map_err(|_| Error::Interrupted)??
            else {
                break;
            };
            summary.total_bytes += line.len() as u64;
            if summary.total_bytes > MAX_OVERVIEW_BYTES as u64
                || summary.total_records + summary.total_unresolved >= max_rows
            {
                return Err(Error::Limit);
            }
            match parse_overview(&line, first, &range) {
                Ok(row) => {
                    chunk.records.push(row);
                    summary.total_records += 1;
                }
                Err(reason) => {
                    summary.total_unresolved += 1;
                    if summary.total_unresolved > MAX_OVERVIEW_UNRESOLVED as u64 {
                        return Err(Error::Limit);
                    }
                    chunk.record_unresolved(line, reason, &range);
                }
            }
            if chunk.records.len() + chunk.unresolved.len() >= chunk_size.max(1) {
                summary.deliver(std::mem::take(&mut chunk), &mut on_chunk)?;
            }
        }
        // next_line consumed the dot. Guard the lease during the final callback too.
        let client = rows.client();
        client.ready = false;
        if !chunk.records.is_empty() || !chunk.unresolved.is_empty() {
            summary.deliver(chunk, &mut on_chunk)?;
        }
        if Instant::now() >= deadline {
            return Err(Error::Interrupted);
        }
        summary.unresolved_numbers.sort_unstable();
        summary.unresolved_numbers.dedup();
        client.ready = true;
        Ok(summary)
    }

    async fn overview_rows(
        &mut self,
        first: ScopedArticleNumber,
        last: ScopedArticleNumber,
    ) -> Result<Option<Rows<'_>>> {
        if self.number(first.article_number)? != first || self.number(last.article_number)? != last
        {
            return Err(Error::EpochConflict);
        }
        // RFC 3977 §6.1.1.2 empty-group bounds: `0..=0` or `high + 1 == low` (e.g. `1..=0`, `4000..=3999`).
        if (first.article_number == 0 && last.article_number == 0)
            || first.article_number.checked_sub(1) == Some(last.article_number)
        {
            return Ok(None);
        }
        let (lo, hi) = (self.check(first)?, self.check(last)?);
        if lo > hi {
            return Err(Error::Configuration);
        }
        let range = format!("{lo}-{hi}");
        let reservation = self.reserve((hi - lo + 1).saturating_mul(OVERVIEW_ROW_ESTIMATE))?;
        if self.offers_xzver()
            && let Some(rows) = self.compressed_overview(&range).await?
        {
            return Ok(Some(Rows::Unpacked {
                client: self,
                rows,
                at: 0,
            }));
        }
        let result = if self.capabilities().contains_key("OVER") {
            self.command(&format!("OVER {range}"), &[224]).await
        } else {
            Err(Error::Status(500))
        };
        // RFC 2980 §2.8 specifies 420 for an empty XOVER range. Some servers use it for OVER too.
        match result {
            Err(Error::Status(500 | 501)) => {
                match self.command(&format!("XOVER {range}"), &[224]).await {
                    Err(Error::Status(420 | 423)) => return Ok(None),
                    res => {
                        res?;
                    }
                }
            }
            Err(Error::Status(420 | 423)) => return Ok(None),
            res => {
                res?;
            }
        }
        self.reservation = Some(reservation);
        Ok(Some(Rows::Wire(Block::new(self))))
    }

    fn offers_xzver(&mut self) -> bool {
        self.pool.0.endpoint.compress
            && !self.pool.0.compressed.off.load(Ordering::Relaxed)
            && self.capabilities().contains_key("XZVER")
            && !self.session().wire.compressed()
    }

    /// The rows from `XZVER`, or `None` when plain overview has to be asked for on
    /// this connection. An empty range is left to plain overview as well.
    async fn compressed_overview(&mut self, range: &str) -> Result<Option<Vec<u8>>> {
        let pool = self.pool.clone();
        let state = &pool.0.compressed;
        let asked = Instant::now();
        match self.command(&format!("XZVER {range}"), &[224]).await {
            Ok(_) => {}
            Err(Error::Status(420 | 423)) => return Ok(None),
            Err(Error::Status(code)) if self.ready => {
                state.give_up(&format_args!("status {code}"));
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        // Compression that makes a reply larger than the plain one is of no use.
        let reply = async {
            let wire = &mut self.session().wire;
            if wire.peek().await? != 0x78 {
                let body = wire.body(MAX_OVERVIEW_BYTES).await?;
                return Ok((true, xzver::unpack(&body, MAX_OVERVIEW_BYTES)));
            }
            let rows = wire.zlib(MAX_OVERVIEW_BYTES).await?;
            // The terminator is either the last thing in the stream or follows it.
            let ended = |rows: &[u8]| rows == b".\r\n" || rows.ends_with(b"\r\n.\r\n");
            if rows.as_deref().is_ok_and(|rows| !ended(rows)) && wire.line().await? != b"." {
                return Err(Error::Protocol);
            }
            // Without a complete stream there is no telling where the reply ends.
            Ok((rows.is_ok(), rows))
        };
        let (in_step, rows) = match reply.await {
            Ok(reply) => reply,
            Err(error) => {
                state.broke_off(asked, &error);
                return Err(error);
            }
        };
        self.ready = in_step;
        state.broken.store(0, Ordering::Relaxed);
        match rows {
            Ok(rows) => {
                state.replies.fetch_add(1, Ordering::Relaxed);
                Ok(Some(rows))
            }
            Err(fault) => {
                state.give_up(&fault);
                if in_step {
                    Ok(None)
                } else {
                    // The caller asks again on a new connection, without compression.
                    Err(Error::Interrupted)
                }
            }
        }
    }

    async fn article_command(
        &mut self,
        verb: &str,
        selector: Selector<'_>,
        expected: u16,
    ) -> Result<String> {
        let arg = match selector {
            Selector::Number(n) => self.check(n)?.to_string(),
            Selector::MessageId(id) if message_id(id) => id.to_owned(),
            _ => return Err(Error::Configuration),
        };
        let (_, detail) = self.command(&format!("{verb} {arg}"), &[expected]).await?;
        Self::check_article_reply(&detail, selector)
    }

    fn check_article_reply(detail: &[u8], selector: Selector<'_>) -> Result<String> {
        let mut fields = std::str::from_utf8(detail)
            .map_err(|_| Error::Protocol)?
            .split_ascii_whitespace();
        let number = fields
            .next()
            .and_then(|s| decimal(s.as_bytes()))
            .ok_or(Error::Protocol)?;
        let id = fields
            .next()
            .filter(|s| message_id(s))
            .ok_or(Error::Protocol)?;
        match selector {
            Selector::Number(n) if number != n.article_number => Err(Error::EpochConflict),
            Selector::MessageId(expected_id) if expected_id != id => Err(Error::EpochConflict),
            _ => Ok(id.to_owned()),
        }
    }

    pub async fn stat(&mut self, selector: Selector<'_>) -> Result<String> {
        let id = self.article_command("STAT", selector, 223).await?;
        self.ready = true;
        Ok(id)
    }

    pub async fn body(&mut self, selector: Selector<'_>) -> Result<Block<'_>> {
        let reservation = self.reserve(BODY_ESTIMATE)?;
        self.article_command("BODY", selector, 222).await?;
        self.reservation = Some(reservation);
        Ok(Block::new(self))
    }

    /// Fetches several article bodies over this lease with pipelined `BODY`
    /// commands (RFC 3977 section 3.5), so only the first one pays a round trip.
    ///
    /// Bodies are still dot-stuffed and arrive in request order. `each` receives
    /// one outcome per answered command: an absent article is an `Err` outcome
    /// and the others continue. An `Err` return means the session broke, and
    /// commands without an outcome were not answered. Cancelling retires the
    /// session, because later responses are still on the wire.
    ///
    /// Only as many commands are sent as the provider's allowance admits. When it refuses
    /// some, the result is [`Error::AllowanceExhausted`] and the session stays usable.
    pub async fn bodies<F, Fut>(
        &mut self,
        message_ids: &[&str],
        max_body_bytes: usize,
        each: F,
    ) -> Result<()>
    where
        F: FnMut(usize, Result<Vec<u8>>) -> Fut,
        Fut: Future<Output = ()>,
    {
        let result = self.pipeline(message_ids, max_body_bytes, each).await;
        if let Err(error) = &result {
            self.pool.count_error(error, false);
        }
        result
    }

    async fn pipeline<F, Fut>(
        &mut self,
        message_ids: &[&str],
        max_body_bytes: usize,
        mut each: F,
    ) -> Result<()>
    where
        F: FnMut(usize, Result<Vec<u8>>) -> Fut,
        Fut: Future<Output = ()>,
    {
        if !self.ready {
            return Err(Error::Interrupted);
        }
        if message_ids.is_empty() {
            return Ok(());
        }
        if message_ids
            .iter()
            .any(|id| !message_id(id) || id.len() > 500)
        {
            return Err(Error::Configuration);
        }
        let reservations: Vec<_> = message_ids
            .iter()
            .map_while(|_| self.reserve(BODY_ESTIMATE).ok())
            .collect();
        let admitted = &message_ids[..reservations.len()];
        if admitted.is_empty() {
            return Err(Error::AllowanceExhausted);
        }
        let mut commands = String::new();
        for (i, id) in admitted.iter().enumerate() {
            if i > 0 {
                commands.push_str("\r\n");
            }
            commands.push_str("BODY ");
            commands.push_str(id);
        }
        self.ready = false;
        self.session().wire.command(&commands).await?;
        for (i, (id, reservation)) in admitted.iter().zip(reservations).enumerate() {
            let (code, detail) = self.status().await?;
            let outcome = if code == 222 {
                Self::check_article_reply(&detail, Selector::MessageId(id))?;
                Ok(self.session().wire.body(max_body_bytes).await?)
            } else if code > 400 {
                Err(Error::Status(code))
            } else {
                return Err(Error::Status(code));
            };
            drop(reservation);
            self.pool
                .0
                .counters
                .completed_commands
                .fetch_add(1, Ordering::Relaxed);
            self.pool.worked();
            if i + 1 == admitted.len() {
                self.ready = true;
            }
            each(i, outcome).await;
        }
        if admitted.len() < message_ids.len() {
            return Err(Error::AllowanceExhausted);
        }
        Ok(())
    }

    pub async fn article(&mut self, selector: Selector<'_>) -> Result<Block<'_>> {
        let reservation = self.reserve(BODY_ESTIMATE)?;
        self.article_command("ARTICLE", selector, 220).await?;
        self.reservation = Some(reservation);
        Ok(Block::new(self))
    }

    pub async fn quit(mut self) -> Result<()> {
        let reply = self.command("QUIT", &[205]).await;
        self.ready = false;
        reply.map(|_| ())
    }
}

#[derive(Clone, Copy)]
pub enum Selector<'a> {
    Number(ScopedArticleNumber),
    MessageId(&'a str),
}

pub struct GroupInfo {
    pub count: u64,
    pub low: ScopedArticleNumber,
    pub high: ScopedArticleNumber,
}

#[derive(Debug, Default)]
pub struct Overview {
    pub records: Vec<OverviewRow>,
    /// Original malformed rows. May contain sensitive headers.
    pub unresolved: Vec<Vec<u8>>,
    pub unresolved_stats: OverviewUnresolvedStats,
    /// Sorted, distinct article numbers from malformed rows inside the requested range.
    pub unresolved_numbers: Vec<u64>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OverviewUnresolvedReason {
    MissingColumns,
    InvalidArticleNumber,
    OutOfRangeArticleNumber,
    InvalidMessageId,
    InvalidBytes,
    InvalidLines,
    InvalidUtf8,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct OverviewUnresolvedSample {
    pub reason: OverviewUnresolvedReason,
    pub article_number: Option<u64>,
    pub preview: String,
}

#[derive(Serialize, Deserialize, Debug, Default, PartialEq, Eq)]
pub struct OverviewUnresolvedStats {
    pub total: u64,
    pub by_reason: BTreeMap<OverviewUnresolvedReason, u64>,
    pub samples: Vec<OverviewUnresolvedSample>,
}

#[derive(Debug, Default)]
pub struct OverviewStreamSummary {
    pub total_records: u64,
    /// Sum of unstuffed row lengths, excluding CRLF and the terminator.
    pub total_bytes: u64,
    pub total_unresolved: u64,
    pub unresolved_stats: OverviewUnresolvedStats,
    pub unresolved_numbers: Vec<u64>,
}

impl OverviewStreamSummary {
    fn deliver(
        &mut self,
        mut chunk: Overview,
        on_chunk: &mut impl FnMut(Overview) -> Result<()>,
    ) -> Result<()> {
        chunk.unresolved_numbers.sort_unstable();
        chunk.unresolved_numbers.dedup();
        self.unresolved_numbers
            .extend_from_slice(&chunk.unresolved_numbers);
        let stats = &mut self.unresolved_stats;
        stats.total += chunk.unresolved_stats.total;
        for (&reason, count) in &chunk.unresolved_stats.by_reason {
            *stats.by_reason.entry(reason).or_default() += count;
        }
        let remaining = MAX_OVERVIEW_SAMPLES - stats.samples.len();
        stats.samples.extend(
            chunk
                .unresolved_stats
                .samples
                .iter()
                .take(remaining)
                .cloned(),
        );
        on_chunk(chunk)
    }
}

impl Overview {
    fn record_unresolved(
        &mut self,
        line: Vec<u8>,
        reason: OverviewUnresolvedReason,
        range: &RangeInclusive<u64>,
    ) {
        let article_number = line
            .split(|&b| b == b'\t')
            .next()
            .and_then(decimal)
            .filter(|n| range.contains(n));
        self.unresolved_numbers.extend(article_number);
        let stats = &mut self.unresolved_stats;
        stats.total += 1;
        *stats.by_reason.entry(reason).or_default() += 1;
        if stats.samples.len() < MAX_OVERVIEW_SAMPLES {
            stats.samples.push(OverviewUnresolvedSample {
                reason,
                article_number,
                preview: overview_preview(&line),
            });
        }
        self.unresolved.push(line);
    }
}

// Mask every run of field content: credentials can occur in any column.
fn overview_preview(line: &[u8]) -> String {
    let mut preview = String::new();
    let mut masked = false;
    for &byte in line {
        if byte.is_ascii_control() {
            let escape = std::ascii::escape_default(byte);
            if preview.len() + escape.len() > MAX_PREVIEW_BYTES {
                break;
            }
            preview.extend(escape.map(char::from));
            masked = false;
        } else if !masked {
            preview.push('*');
            masked = true;
        }
        if preview.len() == MAX_PREVIEW_BYTES {
            break;
        }
    }
    preview
}

#[derive(Debug)]
pub struct OverviewRow {
    pub number: ScopedArticleNumber,
    pub subject: Vec<u8>,
    pub from: Vec<u8>,
    pub date: Vec<u8>,
    pub message_id: String,
    pub references: Vec<u8>,
    /// Advisory counts. `None` when the server sent nothing usable.
    pub bytes: Option<u64>,
    pub lines: Option<u64>,
}

fn atom(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic())
}
fn message_id(s: &str) -> bool {
    s.strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .is_some_and(|s| atom(s) && !s.contains(['<', '>']))
}
fn decimal(s: &[u8]) -> Option<u64> {
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
fn parse_overview(
    line: &[u8],
    scope: ScopedArticleNumber,
    range: &RangeInclusive<u64>,
) -> std::result::Result<OverviewRow, OverviewUnresolvedReason> {
    use OverviewUnresolvedReason::*;

    let mut f = line.split(|&b| b == b'\t');
    let n = f.next().and_then(decimal).ok_or(InvalidArticleNumber)?;
    if !range.contains(&n) {
        return Err(OutOfRangeArticleNumber);
    }
    let mut column = || f.next().ok_or(MissingColumns);
    let subject = column()?;
    let from = column()?;
    let date = column()?;
    let id = std::str::from_utf8(column()?).map_err(|_| InvalidUtf8)?;
    if !message_id(id) {
        return Err(InvalidMessageId);
    }
    let references = column()?;
    // RFC 3977 section 8.3.2: the counts are advisory and may be empty, so a
    // malformed or absent one never costs the article.
    let bytes = f.next().and_then(decimal);
    let lines = f.next().and_then(decimal);
    Ok(OverviewRow {
        number: ScopedArticleNumber {
            article_number: n,
            ..scope
        },
        subject: subject.to_vec(),
        from: from.to_vec(),
        date: date.to_vec(),
        message_id: id.to_owned(),
        references: references.to_vec(),
        bytes,
        lines,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum YencBlockError {
    #[error(transparent)]
    Transport(#[from] Error),
    #[error(transparent)]
    Decode(#[from] crate::reconstruction::DecodeError),
}

impl YencBlockError {
    pub fn failure_class(&self) -> FailureClass {
        match self {
            Self::Transport(err) => err.failure_class(),
            Self::Decode(_) => FailureClass::IntegrityOrSecurity,
        }
    }
}

/// Overview rows, read from the connection or unpacked from a compressed reply.
enum Rows<'a> {
    Wire(Block<'a>),
    Unpacked {
        client: &'a mut Client,
        rows: Vec<u8>,
        at: usize,
    },
}

impl<'a> Rows<'a> {
    async fn next_line(&mut self) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Wire(block) => block.next_line().await,
            Self::Unpacked { rows, at, .. } => {
                let rest = &rows[*at..];
                // Some servers compress the terminator too.
                if rest.is_empty() || rest == b".\r\n" {
                    return Ok(None);
                }
                let len = memchr::memchr(b'\n', rest).map_or(rest.len(), |i| i + 1);
                *at += len;
                let line = rest[..len].strip_suffix(b"\n").unwrap_or(&rest[..len]);
                Ok(Some(line.strip_suffix(b"\r").unwrap_or(line).to_vec()))
            }
        }
    }

    fn client(self) -> &'a mut Client {
        match self {
            Self::Wire(block) => block.client,
            Self::Unpacked { client, .. } => client,
        }
    }
}

pub struct Block<'a> {
    client: &'a mut Client,
    done: bool,
}

impl<'a> Block<'a> {
    fn new(client: &'a mut Client) -> Self {
        Self {
            client,
            done: false,
        }
    }

    /// Drains the entire NNTP multiline block through its terminating `.` before finalizing `YencDecoder`.
    pub async fn decode_yenc<W: std::io::Write>(
        mut self,
        decoder: crate::reconstruction::YencDecoder<W>,
    ) -> std::result::Result<(crate::reconstruction::Part, W), YencBlockError> {
        let mut decoder = decoder;
        while let Some(line) = self.next_line().await? {
            decoder.push_line(&line)?;
        }
        Ok(decoder.finish()?)
    }

    /// Lines exclude CRLF. Dropping or cancelling a partial response retires the session.
    pub async fn next_line(&mut self) -> Result<Option<Vec<u8>>> {
        if self.done {
            return if self.client.ready {
                Ok(None)
            } else {
                Err(Error::Interrupted)
            };
        }
        // A cancelled read may have consumed part of a line. Never resume it.
        self.done = true;
        let mut line = self.client.session().wire.line().await?;
        if line == b"." {
            self.client.ready = true;
            self.client.reservation = None;
            return Ok(None);
        }
        if line.starts_with(b".") {
            if !line.starts_with(b"..") {
                return Err(Error::Protocol);
            }
            line.remove(0);
        }
        self.done = false;
        Ok(Some(line))
    }
}
