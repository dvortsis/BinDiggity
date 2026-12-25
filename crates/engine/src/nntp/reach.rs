//! Whether a provider can be reached, learned from its connections (AID-017).
//!
//! An outage starts when a new connection fails and no other one has worked since that attempt
//! began. From then on background work is refused at once, except for one attempt after each
//! pause, and the pauses grow. Someone who opens a file always gets an attempt.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Pauses between attempts, in seconds. The last one repeats.
const PAUSES: [u64; 6] = [1, 2, 4, 8, 15, 30];
/// Time limit for opening a connection during an outage.
pub(super) const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long after it last worked a refused sign-in is taken for a passing problem. Providers
/// go on counting connections that broke for a few minutes.
const SETTLING: Duration = Duration::from_secs(15 * 60);
/// How long after an outage a refusal says nothing about the account's connection limit.
const AFTERMATH: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct Reach(Mutex<State>);

#[derive(Default)]
struct State {
    last_good: Option<Instant>,
    outage: Option<Outage>,
    /// Start or end of the last outage, whichever came last.
    changed: Option<Instant>,
    /// The last sign-in that was refused for the moment.
    turned_away: Option<Instant>,
}

struct Outage {
    since_utc: i64,
    /// Failed attempts that followed a pause, and the first failure.
    failures: usize,
    next_try: Instant,
    /// The one attempt that is allowed now is under way.
    trying: bool,
}

/// One attempt to open a connection.
pub(super) struct Attempt<'a> {
    reach: &'a Reach,
    started: Instant,
    /// It is the one that decides about the next pause.
    probe: bool,
    pub during_outage: bool,
}

impl Drop for Attempt<'_> {
    /// Whoever waited for it may have given up, and then someone else may try.
    fn drop(&mut self) {
        if self.probe
            && let Some(outage) = &mut self.reach.lock().outage
        {
            outage.trying = false;
        }
    }
}

impl Outage {
    fn is_due(&self) -> bool {
        !self.trying && Instant::now() >= self.next_try
    }
}

fn pause(failures: usize) -> Duration {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let secs = PAUSES[failures.clamp(1, PAUSES.len()) - 1];
    // Up to a quarter less, so that several providers or installations do not try in step.
    let jitter = u64::from(now.unwrap_or_default().subsec_micros()) % 250;
    Duration::from_millis(secs * (1000 - jitter))
}

fn within(at: Option<Instant>, limit: Duration) -> bool {
    at.is_some_and(|at| at.elapsed() < limit)
}

impl Reach {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `None` while there is an outage and it is not yet time to try again. `always` is for
    /// someone who waits for the answer.
    pub fn attempt(&self, always: bool) -> Option<Attempt<'_>> {
        let mut state = self.lock();
        let during_outage = state.outage.is_some();
        let mut probe = false;
        if let Some(outage) = &mut state.outage {
            if outage.is_due() {
                outage.trying = true;
                probe = true;
            } else if !always {
                return None;
            }
        }
        Some(Attempt {
            reach: self,
            started: Instant::now(),
            probe,
            during_outage,
        })
    }

    /// The provider answered usefully. Returns true when that ends an outage.
    pub fn worked(&self) -> bool {
        let mut state = self.lock();
        let now = Instant::now();
        state.last_good = Some(now);
        let over = state.outage.take().is_some();
        if over {
            state.changed = Some(now);
        }
        over
    }

    /// The provider was reached, but it turned the new connection away.
    pub fn turned_away(&self) {
        let now = Instant::now();
        let mut state = self.lock();
        state.turned_away = Some(now);
        if state.outage.take().is_some() {
            state.changed = Some(now);
        }
    }

    /// No connection came about. Returns true when an outage begins.
    pub fn failed(&self, attempt: &Attempt<'_>) -> bool {
        let now = Instant::now();
        let mut state = self.lock();
        if let Some(outage) = &mut state.outage {
            if attempt.probe {
                outage.failures += 1;
                outage.next_try = now + pause(outage.failures);
            }
            return false;
        }
        // Others got through in the meantime, so this one was just unlucky.
        if state.last_good.is_some_and(|good| good >= attempt.started) {
            return false;
        }
        let utc = SystemTime::now().duration_since(UNIX_EPOCH);
        state.outage = Some(Outage {
            since_utc: utc.map_or(0, |d| d.as_secs() as i64),
            failures: 1,
            next_try: now + pause(1),
            trying: false,
        });
        state.changed = Some(now);
        true
    }

    /// Whether this account worked so recently that a refusal is likely to pass.
    pub fn settling(&self) -> bool {
        let state = self.lock();
        within(state.last_good, SETTLING) || within(state.changed, SETTLING)
    }

    pub fn in_aftermath(&self) -> bool {
        within(self.lock().changed, AFTERMATH)
    }

    /// When the outage began, and whether a second attempt has confirmed it.
    pub fn outage(&self) -> Option<(i64, bool)> {
        let state = self.lock();
        let outage = state.outage.as_ref()?;
        Some((outage.since_utc, outage.failures > 1))
    }

    pub fn is_due(&self) -> bool {
        self.lock().outage.as_ref().is_some_and(Outage::is_due)
    }

    pub fn try_now(&self) {
        if let Some(outage) = &mut self.lock().outage {
            outage.next_try = Instant::now();
            outage.failures = outage.failures.min(2);
        }
    }

    /// Like [`Self::try_now`], also when an attempt under way never ends.
    pub fn renew(&self) {
        self.try_now();
        if let Some(outage) = &mut self.lock().outage {
            outage.trying = false;
        }
    }

    /// The account worked before the application was started.
    pub fn trust(&self) {
        self.lock().last_good.get_or_insert_with(Instant::now);
    }

    /// Whether an outage or a refusal got in the way since `start`.
    pub fn disrupted_since(&self, start: Instant) -> bool {
        let state = self.lock();
        let since = |at: Option<Instant>| at.is_some_and(|at| at >= start);
        state.outage.is_some() || since(state.changed) || since(state.turned_away)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outage_lets_one_background_attempt_through_after_each_pause() {
        let reach = Reach::default();
        let first = reach.attempt(false).unwrap();
        assert!(reach.failed(&first));
        assert!(matches!(reach.outage(), Some((_, false))));
        assert!(reach.attempt(false).is_none(), "the pause is not over");
        let viewer = reach.attempt(true).unwrap();
        assert!(!reach.failed(&viewer));
        assert!(
            matches!(reach.outage(), Some((_, false))),
            "a viewer who tries again must not lengthen the pause"
        );

        reach.try_now();
        assert!(reach.is_due());
        drop(reach.attempt(false).unwrap());
        assert!(
            reach.is_due(),
            "an attempt that was given up counts for nothing"
        );
        let probe = reach.attempt(false).unwrap();
        assert!(!reach.is_due() && reach.attempt(false).is_none());
        assert!(!reach.failed(&probe));
        drop(probe);
        assert!(matches!(reach.outage(), Some((_, true))));

        assert!(reach.worked());
        assert!(reach.outage().is_none() && reach.attempt(false).is_some());
        assert!(reach.disrupted_since(first.started));
        assert!(!reach.disrupted_since(Instant::now()));
    }

    #[test]
    fn one_failure_among_working_connections_is_no_outage() {
        let reach = Reach::default();
        let unlucky = reach.attempt(false).unwrap();
        reach.worked();
        assert!(!reach.failed(&unlucky));
        assert!(reach.outage().is_none());
    }

    #[test]
    fn a_refusal_passes_only_for_an_account_that_worked() {
        let reach = Reach::default();
        assert!(!reach.settling());
        reach.worked();
        assert!(reach.settling() && !reach.in_aftermath());

        let restarted = Reach::default();
        restarted.trust();
        assert!(restarted.settling() && !restarted.in_aftermath());
    }

    #[test]
    fn pauses_grow_to_half_a_minute() {
        let range = |n| (Duration::from_millis(750 * n), Duration::from_secs(n));
        for (failures, secs) in [(1, 1), (2, 2), (5, 15), (6, 30), (99, 30)] {
            let (least, most) = range(secs);
            assert!((least..=most).contains(&pause(failures)), "{failures}");
        }
    }
}
