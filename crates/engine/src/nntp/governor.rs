//! Shared network accounting: per-provider usage and allowance, and the aggregate bandwidth cap.
//!
//! One governor serves every pool, and outlives pool rebuilds, so observed bytes are never lost
//! when a provider is edited. Bytes are counted where they cross the NNTP connection, which
//! includes retries, headers and rejected bodies. TLS framing is not visible and is not counted.

use super::Error;
use bindiggity_contracts::ProviderEndpointId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::Instant;

/// Reserved for one article body before its size is known. Usenet articles stay below this.
pub(super) const BODY_ESTIMATE: u64 = 1024 * 1024;
/// Reserved per overview row.
pub(super) const OVERVIEW_ROW_ESTIMATE: u64 = 400;
/// Lowest accepted cap. Slower than this, a single response can outlast its protocol deadline.
pub const MIN_BANDWIDTH: u64 = 128 * 1024;
const UNLIMITED: u64 = u64::MAX;

/// Usage of one provider account within the current period.
#[derive(Debug)]
pub struct Meter {
    /// Everything since the application started, regardless of usage periods.
    transferred: AtomicU64,
    observed: AtomicU64,
    unsaved: AtomicU64,
    reserved: AtomicU64,
    allowance: AtomicU64,
    optional_denied: AtomicBool,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            transferred: AtomicU64::new(0),
            observed: AtomicU64::new(0),
            unsaved: AtomicU64::new(0),
            reserved: AtomicU64::new(0),
            allowance: AtomicU64::new(UNLIMITED),
            optional_denied: AtomicBool::new(false),
        }
    }
}

impl Meter {
    pub fn observed(&self) -> u64 {
        self.observed.load(Ordering::Acquire)
    }

    pub fn transferred(&self) -> u64 {
        self.transferred.load(Ordering::Relaxed)
    }

    pub fn reserved(&self) -> u64 {
        self.reserved.load(Ordering::Acquire)
    }

    fn committed(&self) -> u64 {
        self.observed().saturating_add(self.reserved())
    }

    pub fn exhausted(&self) -> bool {
        self.committed() >= self.allowance.load(Ordering::Acquire)
    }

    /// Whether work nobody asked for, such as prefetch and thumbnails, may use this account.
    /// It stops at 90% so that the last tenth stays available to requested downloads.
    pub fn allows_optional(&self) -> bool {
        if self.optional_denied.load(Ordering::Acquire) {
            return false;
        }
        let allowance = self.allowance.load(Ordering::Acquire);
        allowance == UNLIMITED || self.committed() < allowance - allowance / 10
    }

    fn record(&self, bytes: u64) {
        self.transferred.fetch_add(bytes, Ordering::Relaxed);
        self.observed.fetch_add(bytes, Ordering::AcqRel);
        self.unsaved.fetch_add(bytes, Ordering::AcqRel);
    }

    /// Admits work whose estimate still fits in the allowance.
    pub(super) fn reserve(self: &Arc<Self>, estimate: u64) -> Result<Reservation, Error> {
        self.reserved.fetch_add(estimate, Ordering::AcqRel);
        let reservation = Reservation {
            meter: self.clone(),
            bytes: estimate,
        };
        if self.committed() > self.allowance.load(Ordering::Acquire) {
            return Err(Error::AllowanceExhausted);
        }
        Ok(reservation)
    }
}

/// Estimated bytes held until the response has been read and counted.
pub(super) struct Reservation {
    meter: Arc<Meter>,
    bytes: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.meter.reserved.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy)]
struct Bandwidth {
    bytes_per_sec: Option<u64>,
    /// When the bytes read so far would have finished arriving at the capped rate.
    next_free: Option<Instant>,
}

pub struct NetworkGovernor {
    meters: Mutex<HashMap<ProviderEndpointId, Arc<Meter>>>,
    bandwidth: Mutex<Bandwidth>,
    bandwidth_changed: Notify,
    saving: Mutex<()>,
}

impl Default for NetworkGovernor {
    fn default() -> Self {
        Self {
            meters: Mutex::default(),
            bandwidth: Mutex::new(Bandwidth {
                bytes_per_sec: None,
                next_free: None,
            }),
            bandwidth_changed: Notify::new(),
            saving: Mutex::default(),
        }
    }
}

impl NetworkGovernor {
    pub fn meter(&self, id: ProviderEndpointId) -> Arc<Meter> {
        self.meters
            .lock()
            .expect("usage meter lock")
            .entry(id)
            .or_default()
            .clone()
    }

    /// Sets the allowance and the saved usage. Bytes not yet saved are kept on top.
    pub fn load_usage(
        &self,
        id: ProviderEndpointId,
        saved: u64,
        allowance: Option<u64>,
        allow_optional: bool,
    ) {
        let meter = self.meter(id);
        let unsaved = meter.unsaved.load(Ordering::Acquire);
        meter
            .observed
            .store(saved.saturating_add(unsaved), Ordering::Release);
        meter
            .allowance
            .store(allowance.unwrap_or(UNLIMITED), Ordering::Release);
        meter
            .optional_denied
            .store(!allow_optional, Ordering::Release);
    }

    /// Held while usage moves between memory and the catalog, so no count is lost or doubled.
    pub fn lock_saving(&self) -> std::sync::MutexGuard<'_, ()> {
        self.saving.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Takes every unsaved count. The caller must save them or give them back with
    /// [`Self::restore_unsaved`].
    pub fn take_unsaved(&self) -> Vec<(ProviderEndpointId, u64)> {
        self.meters
            .lock()
            .expect("usage meter lock")
            .iter()
            .map(|(&id, meter)| (id, meter.unsaved.swap(0, Ordering::AcqRel)))
            .filter(|(_, bytes)| *bytes > 0)
            .collect()
    }

    pub fn restore_unsaved(&self, counts: &[(ProviderEndpointId, u64)]) {
        for &(id, bytes) in counts {
            self.meter(id).unsaved.fetch_add(bytes, Ordering::AcqRel);
        }
    }

    pub fn set_bandwidth(&self, bytes_per_sec: Option<u64>) {
        let mut state = self.bandwidth.lock().expect("bandwidth lock");
        let limit = bytes_per_sec.map(|n| n.max(MIN_BANDWIDTH));
        if state.bytes_per_sec != limit {
            *state = Bandwidth {
                bytes_per_sec: limit,
                next_free: None,
            };
            drop(state);
            self.bandwidth_changed.notify_waiters();
        }
    }

    pub fn bandwidth(&self) -> Option<u64> {
        self.bandwidth.lock().expect("bandwidth lock").bytes_per_sec
    }

    /// Waits until `bytes` already received fit under the aggregate cap.
    pub(super) async fn pay(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let changed = self.bandwidth_changed.notified();
        let wake = {
            let mut state = self.bandwidth.lock().expect("bandwidth lock");
            let Some(rate) = state.bytes_per_sec else {
                return;
            };
            let now = Instant::now();
            let cost = Duration::from_secs_f64(bytes as f64 / rate as f64);
            let wake = state.next_free.filter(|&t| t > now).unwrap_or(now) + cost;
            state.next_free = Some(wake);
            wake
        };
        // A changed cap releases everyone waiting under the old one.
        tokio::select! {
            _ = tokio::time::sleep_until(wake) => {}
            _ = changed => {}
        }
    }
}

/// Handle a connection uses to report what it transfers.
#[derive(Clone)]
pub(super) struct Tap {
    pub governor: Arc<NetworkGovernor>,
    pub meter: Arc<Meter>,
}

impl Tap {
    pub fn record(&self, bytes: usize) {
        self.meter.record(bytes as u64);
    }
}

#[derive(Default)]
struct SlotState {
    active: usize,
    waiting: usize,
    /// Upper bound set by the user.
    hard: usize,
    /// Lower bound that automatic tuning may choose. Never raises `hard`.
    soft: usize,
}

impl SlotState {
    fn limit(&self) -> usize {
        self.hard.min(self.soft).max(1)
    }
}

/// Connection slots whose limits can change while connections are open. Lowering a limit never
/// closes a connection. It only delays the next one.
#[derive(Default)]
pub(super) struct Slots {
    state: Mutex<SlotState>,
    changed: Notify,
}

/// Counts a waiter even when its future is dropped.
struct Waiting<'a>(&'a Slots);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.lock().waiting -= 1;
    }
}

impl Slots {
    pub fn new(limit: usize) -> Self {
        Self {
            state: Mutex::new(SlotState {
                hard: limit,
                soft: limit,
                ..Default::default()
            }),
            changed: Notify::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SlotState> {
        self.state.lock().expect("connection slot lock")
    }

    /// Returns `(active, waiting, effective limit, hard limit)`.
    pub fn load(&self) -> (usize, usize, usize, usize) {
        let state = self.lock();
        (state.active, state.waiting, state.limit(), state.hard)
    }

    pub fn set_hard(&self, limit: usize) {
        {
            let mut state = self.lock();
            // An untouched soft limit follows the hard one.
            if state.soft == state.hard {
                state.soft = limit;
            }
            state.hard = limit;
        }
        self.changed.notify_waiters();
    }

    pub fn set_soft(&self, limit: usize) {
        self.lock().soft = limit;
        self.changed.notify_waiters();
    }

    fn try_take(&self) -> bool {
        let mut state = self.lock();
        let free = state.active < state.limit();
        state.active += usize::from(free);
        free
    }

    pub async fn take(self: &Arc<Self>) -> Slot {
        if self.try_take() {
            return Slot(self.clone());
        }
        self.lock().waiting += 1;
        let _waiting = Waiting(self);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            // Register before checking, so a release in between is not missed.
            changed.as_mut().enable();
            if self.try_take() {
                return Slot(self.clone());
            }
            changed.await;
        }
    }
}

pub(super) struct Slot(Arc<Slots>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.lock().active -= 1;
        self.0.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: i64) -> ProviderEndpointId {
        ProviderEndpointId::new(n).unwrap()
    }

    #[test]
    fn reservations_never_pass_the_allowance_and_are_released() {
        let governor = NetworkGovernor::default();
        governor.load_usage(id(1), 100, Some(1000), true);
        let meter = governor.meter(id(1));
        let first = meter.reserve(600).unwrap();
        assert!(matches!(meter.reserve(400), Err(Error::AllowanceExhausted)));
        assert_eq!(meter.reserved(), 600, "a refused estimate is given back");
        drop(first);
        meter.record(750);
        assert_eq!(meter.observed(), 850);
        assert!(meter.allows_optional() && !meter.exhausted());
        meter.record(60);
        assert!(!meter.allows_optional(), "optional work stops at 90%");
        assert!(!meter.exhausted());
        meter.record(500);
        assert!(meter.exhausted());
        governor.load_usage(id(2), 0, None, false);
        assert!(!governor.meter(id(2)).allows_optional());
    }

    #[test]
    fn unsaved_usage_survives_a_reload_and_a_failed_save() {
        let governor = NetworkGovernor::default();
        governor.meter(id(1)).record(70);
        governor.load_usage(id(1), 1000, None, true);
        assert_eq!(governor.meter(id(1)).observed(), 1070);
        let taken = governor.take_unsaved();
        assert_eq!(taken, vec![(id(1), 70)]);
        assert!(governor.take_unsaved().is_empty());
        governor.restore_unsaved(&taken);
        assert_eq!(governor.take_unsaved(), taken);
    }

    #[tokio::test(start_paused = true)]
    async fn bandwidth_is_shared_and_a_new_cap_releases_waiters() {
        let governor = Arc::new(NetworkGovernor::default());
        governor.set_bandwidth(Some(1024 * 1024));
        let start = Instant::now();
        tokio::join!(governor.pay(1024 * 1024), governor.pay(1024 * 1024));
        assert_eq!(start.elapsed().as_secs(), 2);

        let waiting = governor.clone();
        let task = tokio::spawn(async move { waiting.pay(600 * 1024 * 1024).await });
        tokio::task::yield_now().await;
        governor.set_bandwidth(None);
        task.await.unwrap();
        assert_eq!(start.elapsed().as_secs(), 2);
        governor.set_bandwidth(Some(1));
        assert_eq!(governor.bandwidth(), Some(MIN_BANDWIDTH));
    }

    #[tokio::test(start_paused = true)]
    async fn slot_limit_changes_apply_to_waiters_without_dropping_holders() {
        let slots = Arc::new(Slots::new(2));
        let a = slots.take().await;
        let _b = slots.take().await;
        slots.set_hard(1);
        drop(a);
        let blocked = tokio::time::timeout(Duration::from_secs(1), slots.take()).await;
        assert!(blocked.is_err());
        assert_eq!(
            slots.load(),
            (1, 0, 1, 1),
            "a dropped waiter is not counted"
        );
        slots.set_soft(5);
        assert_eq!(slots.load().2, 1, "tuning cannot pass the user's limit");
        slots.set_hard(2);
        let _c = slots.take().await;
    }
}
