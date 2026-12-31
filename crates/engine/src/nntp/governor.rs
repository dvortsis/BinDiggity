//! Shared network accounting: per-provider usage and allowance, and the aggregate bandwidth cap.
//!
//! One governor serves every pool, and outlives pool rebuilds, so observed bytes are never lost
//! when a provider is edited. Bytes are counted where they cross the NNTP connection, which
//! includes retries, headers and rejected bodies. TLS framing is not visible and is not counted.

use super::Error;
use bindiggity_contracts::ProviderEndpointId;
use std::collections::{HashMap, VecDeque};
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

/// Who a connection is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Use {
    /// Crawls, downloads and prefetch. Automatic tuning decides how many they get.
    #[default]
    Background,
    /// Pictures and videos on someone's screen. Only the user's limit holds them back, so that
    /// they neither wait for a crawl nor slow it down.
    Viewer,
}

/// How long a provider's refusal keeps the number of connections below what it refused.
const CROWDED_FOR: Duration = Duration::from_secs(15 * 60);

const MAX_VIEWER_PREEMPTIONS: usize = 4;

struct Waiter {
    ticket: u64,
    use_: Use,
}

#[derive(Default)]
struct SlotState {
    active: usize,
    /// Those of `active` that are not for a viewer.
    background: usize,
    /// Blocked callers, oldest first.
    waiting: VecDeque<Waiter>,
    next_ticket: u64,
    viewer_preemptions: usize,
    /// Upper bound set by the user.
    hard: usize,
    /// Lower bound for background work that automatic tuning may choose. Never raises `hard`.
    soft: usize,
    /// What the provider accepted when it refused a viewer's connection, and when that was.
    crowded: Option<(usize, Instant)>,
    /// How often everything was given up. A slot from before no longer counts.
    generation: u64,
}

impl SlotState {
    /// The most connections in all.
    fn ceiling(&self) -> usize {
        self.crowded
            .filter(|(_, since)| since.elapsed() < CROWDED_FOR)
            .map_or(self.hard, |(accepted, _)| self.hard.min(accepted))
            .max(1)
    }

    /// The most connections for background work.
    fn limit(&self) -> usize {
        self.ceiling().min(self.soft).max(1)
    }

    /// Which of the waiting callers can go on once `released` background connections are free,
    /// and what is left after them, in all and for background work.
    fn admit(&self, released: usize) -> (Vec<u64>, usize, usize) {
        let mut free = (self.ceiling() + released).saturating_sub(self.active);
        let mut background = (self.limit() + released).saturating_sub(self.background);
        let mut admitted = Vec::new();
        let mut viewers = self
            .waiting
            .iter()
            .filter(|w| w.use_ == Use::Viewer)
            .peekable();
        let mut jobs = self
            .waiting
            .iter()
            .filter(|w| w.use_ == Use::Background)
            .peekable();
        let mut streak = self.viewer_preemptions;
        while free > 0 {
            let eligible = background > 0 && jobs.peek().is_some();
            if eligible && (viewers.peek().is_none() || streak >= MAX_VIEWER_PREEMPTIONS) {
                admitted.push(jobs.next().unwrap().ticket);
                background -= 1;
                streak = 0;
            } else if let Some(viewer) = viewers.next() {
                admitted.push(viewer.ticket);
                streak += usize::from(eligible);
            } else {
                break;
            }
            free -= 1;
        }
        (admitted, free, background.min(free))
    }

    fn occupy(&mut self, use_: Use) {
        if use_ == Use::Background || !self.waiting.iter().any(|w| w.use_ == Use::Background) {
            self.viewer_preemptions = 0;
        } else if self.background < self.limit() {
            self.viewer_preemptions += 1;
        }
        self.active += 1;
        self.background += usize::from(use_ == Use::Background);
    }
}

/// Connection slots whose limits can change while connections are open. Lowering a limit never
/// closes a connection. It only delays the next one.
#[derive(Default)]
pub(super) struct Slots {
    state: Mutex<SlotState>,
    changed: Notify,
}

/// A place in the queue, given up when the caller stops waiting.
struct Waiting<'a>(&'a Slots, u64);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let was_waiting = {
            let mut state = self.0.lock();
            let before = state.waiting.len();
            state.waiting.retain(|waiter| waiter.ticket != self.1);
            if !state.waiting.iter().any(|w| w.use_ == Use::Background) {
                state.viewer_preemptions = 0;
            }
            state.waiting.len() < before
        };
        if was_waiting {
            // The callers behind this one moved up.
            self.0.changed.notify_waiters();
        }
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

    /// Returns `(active, waiting, limit for background work, hard limit)`.
    pub fn load(&self) -> (usize, usize, usize, usize) {
        let state = self.lock();
        (state.active, state.waiting.len(), state.limit(), state.hard)
    }

    /// The most connections that one use may hold.
    pub fn limit(&self, use_: Use) -> usize {
        let state = self.lock();
        match use_ {
            Use::Background => state.limit(),
            Use::Viewer => state.ceiling(),
        }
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

    /// Forgets the connections that are open now, so that new ones can take their places even
    /// if an old one is never given back.
    pub fn renew(&self) {
        {
            let mut state = self.lock();
            state.generation += 1;
            (state.active, state.background, state.crowded) = (0, 0, None);
        }
        self.changed.notify_waiters();
    }

    fn slot(self: &Arc<Self>, state: &mut SlotState, use_: Use) -> Slot {
        state.occupy(use_);
        Slot(self.clone(), use_, state.generation)
    }

    /// The provider refused the connection in `slot`: do with fewer for a while.
    pub fn refused(&self, slot: Slot) {
        {
            let mut state = self.lock();
            let accepted = state.active.saturating_sub(1).max(1);
            state.crowded = Some((accepted, Instant::now()));
        }
        drop(slot);
    }

    /// Slots that new background work would get at once.
    pub fn spare(&self) -> usize {
        self.lock().admit(0).2
    }

    /// Whether someone waits who could go on if one background connection was given up.
    pub fn contended(&self) -> bool {
        !self.lock().admit(1).0.is_empty()
    }

    /// Takes a slot for background work only when another one stays free for it.
    pub fn take_beyond_last(self: &Arc<Self>) -> Option<Slot> {
        let mut state = self.lock();
        let (_, free, background) = state.admit(0);
        if background.min(free) < 2 {
            return None;
        }
        Some(self.slot(&mut state, Use::Background))
    }

    /// FIFO within each class, with bounded viewer priority.
    pub async fn take(self: &Arc<Self>, use_: Use) -> Slot {
        let ticket = {
            let mut state = self.lock();
            let (_, free, background) = state.admit(0);
            if free > 0
                && (use_ == Use::Viewer || background > 0)
                && !state
                    .waiting
                    .iter()
                    .any(|w| w.use_ == use_ || use_ == Use::Background)
            {
                return self.slot(&mut state, use_);
            }
            let ticket = state.next_ticket;
            state.next_ticket += 1;
            state.waiting.push_back(Waiter { ticket, use_ });
            ticket
        };
        let _waiting = Waiting(self, ticket);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            // Register before checking, so a release in between is not missed.
            changed.as_mut().enable();
            {
                let mut state = self.lock();
                if state.admit(0).0.first() == Some(&ticket) {
                    self.changed.notify_waiters();
                    state.waiting.retain(|waiter| waiter.ticket != ticket);
                    return self.slot(&mut state, use_);
                }
            }
            changed.await;
        }
    }
}

pub(super) struct Slot(Arc<Slots>, Use, u64);

impl Slot {
    /// Whether it still counts, see [`Slots::renew`].
    pub fn is_current(&self) -> bool {
        self.0.lock().generation == self.2
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        {
            let mut state = self.0.lock();
            if state.generation != self.2 {
                return;
            }
            state.active -= 1;
            state.background -= usize::from(self.1 == Use::Background);
        }
        self.0.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_priority_is_bounded_and_fifo() {
        let mut state = SlotState {
            hard: 1,
            soft: 1,
            ..Default::default()
        };
        for ticket in 0..8 {
            state.waiting.push_back(Waiter {
                ticket,
                use_: if ticket < 2 {
                    Use::Background
                } else {
                    Use::Viewer
                },
            });
        }
        for expected in [2, 3, 4, 5, 0, 6, 7, 1] {
            assert_eq!(state.admit(0).0, [expected]);
            let pos = state
                .waiting
                .iter()
                .position(|w| w.ticket == expected)
                .unwrap();
            let w = state.waiting.remove(pos).unwrap();
            state.occupy(w.use_);
            state.active = 0;
            state.background = 0;
        }
    }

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
        let a = slots.take(Use::Background).await;
        let _b = slots.take(Use::Background).await;
        slots.set_hard(1);
        drop(a);
        let blocked =
            tokio::time::timeout(Duration::from_secs(1), slots.take(Use::Background)).await;
        assert!(blocked.is_err());
        assert_eq!(
            slots.load(),
            (1, 0, 1, 1),
            "a dropped waiter is not counted"
        );
        slots.set_soft(5);
        assert_eq!(slots.load().2, 1, "tuning cannot pass the user's limit");
        slots.set_hard(2);
        let _c = slots.take(Use::Background).await;
    }

    /// Polls once.
    async fn blocked(future: &mut (impl Future + Unpin)) -> bool {
        std::future::poll_fn(|cx| {
            std::task::Poll::Ready(std::pin::Pin::new(&mut *future).poll(cx).is_pending())
        })
        .await
    }

    #[tokio::test]
    async fn newcomer_cannot_jump_a_woken_waiter_with_two_free_slots() {
        for class in [Use::Viewer, Use::Background] {
            let slots = Arc::new(Slots::new(2));
            let held = (slots.take(class).await, slots.take(class).await);
            let mut older = Box::pin(slots.take(class));
            assert!(blocked(&mut older).await);
            drop(held);
            let mut newer = Box::pin(slots.take(class));
            assert!(blocked(&mut newer).await);
            let _first = older.await;
            let _second = newer.await;
        }
    }

    #[tokio::test]
    async fn a_released_slot_goes_to_the_oldest_waiter() {
        let slots = Arc::new(Slots::new(1));
        let crawl = slots.take(Use::Background).await;
        let mut user = Box::pin(slots.take(Use::Background));
        assert!(blocked(&mut user).await);
        drop(crawl);
        // The crawl asks again before the user's task runs.
        let mut crawl = Box::pin(slots.take(Use::Background));
        assert!(blocked(&mut crawl).await);
        let served = user.await;
        assert!(slots.take_beyond_last().is_none());
        // A caller that gives up does not hold back the ones behind it.
        let mut next = Box::pin(slots.take(Use::Background));
        assert!(blocked(&mut next).await);
        drop(crawl);
        drop(served);
        next.await;
        assert_eq!((slots.load().1, slots.spare()), (0, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn viewers_and_background_work_do_not_wait_for_each_other() {
        let slots = Arc::new(Slots::new(4));
        slots.set_soft(2);
        let crawl = slots.take_beyond_last().unwrap();
        assert!(slots.take_beyond_last().is_none(), "one stays free");
        let _other = slots.take(Use::Background).await;
        let mut download = Box::pin(slots.take(Use::Background));
        assert!(blocked(&mut download).await);
        // The download that waits for a background slot is not in the way.
        let first = slots.take(Use::Viewer).await;
        let _second = slots.take(Use::Viewer).await;
        let mut third = Box::pin(slots.take(Use::Viewer));
        assert!(blocked(&mut third).await, "the user's limit holds");
        assert!(slots.contended());
        drop(first);
        let third = third.await;
        drop(crawl);
        let _download = download.await;
        assert_eq!(slots.load(), (4, 0, 2, 4));
        drop(third);
        assert!(!slots.contended());
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_holds_viewers_back_for_a_while() {
        let slots = Arc::new(Slots::new(8));
        slots.set_soft(1);
        let _crawl = slots.take(Use::Background).await;
        let _first = slots.take(Use::Viewer).await;
        let refused = slots.take(Use::Viewer).await;
        slots.refused(refused);
        assert_eq!(slots.limit(Use::Viewer), 2);
        let mut next = Box::pin(slots.take(Use::Viewer));
        assert!(blocked(&mut next).await);
        drop(next);
        tokio::time::advance(CROWDED_FOR).await;
        assert_eq!(slots.limit(Use::Viewer), 8);
        let _next = slots.take(Use::Viewer).await;
    }
}
