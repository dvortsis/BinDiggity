//! Bounded feedback for background work: how many connections to use (`AID-013`, `AID-014`)
//! and how often to scan a followed group (`AID-015`). Everything here is pure state driven by
//! samples and explicit clocks. Hard limits are enforced where connections are admitted; this
//! only chooses a value inside them.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Starting connections per provider, unless the hard cap is lower.
pub const START_CONNECTIONS: u32 = 2;
/// Provisional tuning values from the plan. They are qualified per workload, not guarantees.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(30);
const HEALTHY_SAMPLES: u32 = 3;
const INCREASE_COOLDOWN: Duration = Duration::from_secs(90);
/// Wait after an increase that did not help, or after the provider refused a connection.
const FAILED_INCREASE_COOLDOWN: Duration = Duration::from_secs(15 * 60);
/// An extra connection has to add at least this much throughput to be kept, in thousandths.
const MIN_GAIN: u64 = 50;
/// Foreground latency above this multiple of the calm baseline counts as pressure.
const LATENCY_PRESSURE_PERCENT: u64 = 200;
const MIN_ERRORS_FOR_PRESSURE: u64 = 3;

/// One observation window. Counters are differences over the window, not totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EnvelopeSample {
    pub useful_bytes: u64,
    pub completed: u64,
    pub transient_errors: u64,
    /// The provider refused a connection because too many are open.
    pub connection_limit_errors: u64,
    /// Requests that waited for a connection at the time of the sample, plus one if work went
    /// on with fewer connections than it could have used.
    pub waiting: u32,
    /// `None` when nothing was requested in the foreground.
    pub foreground_p95_ms: Option<u64>,
    /// Storage or later pipeline stages cannot absorb more input.
    pub downstream_pressure: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeReason {
    HardCap,
    ConnectionRefused,
    Pressure,
    NoGain,
    ThroughputTrial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvelopeChange {
    pub previous: u32,
    pub limit: u32,
    pub reason: EnvelopeReason,
}

#[derive(Clone, Copy, Debug)]
struct Trial {
    previous: u32,
    baseline_bytes: u64,
    samples: u32,
    bytes: u64,
}

/// One state machine per provider. It changes at most one connection at a time on the way up.
#[derive(Clone, Debug)]
pub struct ConnectionEnvelope {
    limit: u32,
    hard_cap: u32,
    healthy: u32,
    window_bytes: u64,
    calm_latency_ms: Option<u64>,
    /// Monotonic time before which no increase is allowed.
    next_increase: Duration,
    trial: Option<Trial>,
}

impl ConnectionEnvelope {
    pub fn new(hard_cap: u32) -> Self {
        let hard_cap = hard_cap.max(1);
        Self {
            limit: START_CONNECTIONS.min(hard_cap),
            hard_cap,
            healthy: 0,
            window_bytes: 0,
            calm_latency_ms: None,
            next_increase: Duration::ZERO,
            trial: None,
        }
    }

    /// Continues from the last value that worked, for a restart under the same user limit.
    pub fn resume(hard_cap: u32, limit: u32) -> Self {
        let mut envelope = Self::new(hard_cap);
        envelope.limit = limit.clamp(1, envelope.hard_cap);
        envelope
    }

    pub fn limit(&self) -> u32 {
        self.limit
    }

    pub fn hard_cap(&self) -> u32 {
        self.hard_cap
    }

    /// Applies a new cap at once. A changed cap is a changed environment, so tuning restarts.
    pub fn set_hard_cap(&mut self, hard_cap: u32) -> Option<EnvelopeChange> {
        let hard_cap = hard_cap.max(1);
        if hard_cap == self.hard_cap {
            return None;
        }
        let previous = self.limit;
        self.hard_cap = hard_cap;
        self.limit = previous.min(hard_cap);
        self.restart_observation();
        self.calm_latency_ms = None;
        (self.limit != previous).then_some(EnvelopeChange {
            previous,
            limit: self.limit,
            reason: EnvelopeReason::HardCap,
        })
    }

    fn restart_observation(&mut self) {
        self.healthy = 0;
        self.window_bytes = 0;
        self.trial = None;
    }

    fn lower(&mut self, limit: u32, reason: EnvelopeReason) -> Option<EnvelopeChange> {
        let previous = self.limit;
        self.limit = limit.clamp(1, self.hard_cap);
        self.restart_observation();
        (self.limit != previous).then_some(EnvelopeChange {
            previous,
            limit: self.limit,
            reason,
        })
    }

    /// Order matters: a refusal, then pressure, then a finished trial, then one careful increase.
    /// `now` is monotonic time since any fixed start.
    pub fn observe(&mut self, now: Duration, sample: EnvelopeSample) -> Option<EnvelopeChange> {
        if sample.connection_limit_errors > 0 {
            self.next_increase = now + FAILED_INCREASE_COOLDOWN;
            return self.lower(
                self.limit.saturating_sub(1),
                EnvelopeReason::ConnectionRefused,
            );
        }
        let attempts = sample.completed + sample.transient_errors;
        let failing = sample.transient_errors >= MIN_ERRORS_FOR_PRESSURE
            && sample.transient_errors * 10 >= attempts;
        let slow = match (sample.foreground_p95_ms, self.calm_latency_ms) {
            (Some(p95), Some(calm)) => p95 * 100 > calm.max(50) * LATENCY_PRESSURE_PERCENT,
            _ => false,
        };
        if failing || slow || sample.downstream_pressure {
            self.next_increase = self.next_increase.max(now + INCREASE_COOLDOWN);
            return self.lower(self.limit.div_ceil(2), EnvelopeReason::Pressure);
        }
        if let Some(p95) = sample.foreground_p95_ms {
            // Follow improvements quickly and slow drift gradually.
            self.calm_latency_ms = Some(match self.calm_latency_ms {
                Some(calm) if p95 > calm => (calm * 7 + p95) / 8,
                _ => p95,
            });
        }
        // Without waiting work the window says nothing about the value of another connection.
        if sample.waiting == 0 {
            self.restart_observation();
            return None;
        }
        if let Some(trial) = &mut self.trial {
            trial.samples += 1;
            trial.bytes += sample.useful_bytes;
            if trial.samples < HEALTHY_SAMPLES {
                return None;
            }
            let trial = self.trial.take()?;
            self.healthy = HEALTHY_SAMPLES;
            self.window_bytes = trial.bytes;
            // Where many are open, one more cannot add 5%. Half of its fair share is enough.
            let gain = MIN_GAIN.min(500 / u64::from(trial.previous));
            if trial.bytes * 1000 < trial.baseline_bytes * (1000 + gain) {
                self.next_increase = now + FAILED_INCREASE_COOLDOWN;
                return self.lower(trial.previous, EnvelopeReason::NoGain);
            }
        } else {
            self.healthy += 1;
            // Compare windows of equal length: the baseline is the latest HEALTHY_SAMPLES samples.
            self.window_bytes = if self.healthy > HEALTHY_SAMPLES {
                self.window_bytes - self.window_bytes / u64::from(HEALTHY_SAMPLES)
                    + sample.useful_bytes
            } else {
                self.window_bytes + sample.useful_bytes
            };
        }
        if self.healthy < HEALTHY_SAMPLES || self.limit >= self.hard_cap || now < self.next_increase
        {
            return None;
        }
        let previous = self.limit;
        self.trial = Some(Trial {
            previous,
            baseline_bytes: self.window_bytes,
            samples: 0,
            bytes: 0,
        });
        self.limit += 1;
        self.next_increase = now + INCREASE_COOLDOWN;
        Some(EnvelopeChange {
            previous,
            limit: self.limit,
            reason: EnvelopeReason::ThroughputTrial,
        })
    }
}

pub const CADENCE_MIN_SECS: i64 = 5 * 60;
pub const CADENCE_START_SECS: i64 = 15 * 60;
pub const CADENCE_MAX_SECS: i64 = 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanOutcome {
    /// The provider answered fully. `new_articles` may be zero.
    Completed {
        new_articles: u64,
    },
    Failed,
    /// Paused, cancelled or cut short. This says nothing about how active the group is.
    Interrupted,
}

/// When one followed group is scanned next. It reacts to how often articles arrive, never to
/// what they contain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanCadence {
    pub interval_secs: i64,
    pub next_due_utc: i64,
    #[serde(default)]
    pub active_streak: u32,
    #[serde(default)]
    pub empty_streak: u32,
    #[serde(default)]
    pub error_streak: u32,
    #[serde(default)]
    pub last_completed_utc: Option<i64>,
    #[serde(default)]
    pub last_new_articles: Option<u64>,
}

impl ScanCadence {
    /// A newly followed group is due at once.
    pub fn new(now_utc: i64) -> Self {
        Self {
            interval_secs: CADENCE_START_SECS,
            next_due_utc: now_utc,
            active_streak: 0,
            empty_streak: 0,
            error_streak: 0,
            last_completed_utc: None,
            last_new_articles: None,
        }
    }

    /// Scans missed while the application was stopped collapse into the one that is due now.
    /// A clock that moved backwards cannot postpone a scan by more than one interval.
    pub fn is_due(&self, now_utc: i64) -> bool {
        now_utc >= self.next_due_utc || self.next_due_utc - now_utc > CADENCE_MAX_SECS
    }

    /// A scan that ran ahead of time for older posts also read the new ones. So soon after the
    /// last scan, their number says nothing about how active the group is.
    pub fn record_early(&mut self, now_utc: i64, new_articles: u64) {
        self.error_streak = 0;
        self.last_completed_utc = Some(now_utc);
        self.last_new_articles = Some(new_articles);
        self.next_due_utc = now_utc.saturating_add(self.interval_secs);
    }

    pub fn record(&mut self, now_utc: i64, outcome: ScanOutcome) {
        let wait = match outcome {
            ScanOutcome::Completed { new_articles } => {
                self.error_streak = 0;
                self.last_completed_utc = Some(now_utc);
                self.last_new_articles = Some(new_articles);
                if new_articles > 0 {
                    self.empty_streak = 0;
                    self.active_streak = self.active_streak.saturating_add(1);
                    if self.active_streak >= 2 {
                        self.interval_secs = self.interval_secs * 2 / 3;
                    }
                } else {
                    self.active_streak = 0;
                    self.empty_streak = self.empty_streak.saturating_add(1);
                    if self.empty_streak >= 2 {
                        self.interval_secs = self.interval_secs * 3 / 2;
                    }
                }
                self.interval_secs = self.interval_secs.clamp(CADENCE_MIN_SECS, CADENCE_MAX_SECS);
                self.interval_secs
            }
            ScanOutcome::Failed => {
                // Backs off separately, so an outage does not make an active group look quiet.
                let doubled = CADENCE_MIN_SECS << self.error_streak.min(4);
                self.error_streak = self.error_streak.saturating_add(1);
                doubled.min(CADENCE_MAX_SECS)
            }
            ScanOutcome::Interrupted => self.interval_secs,
        };
        self.next_due_utc = now_utc.saturating_add(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUSY: EnvelopeSample = EnvelopeSample {
        useful_bytes: 1_000,
        completed: 100,
        transient_errors: 0,
        connection_limit_errors: 0,
        waiting: 4,
        foreground_p95_ms: None,
        downstream_pressure: false,
    };

    fn at(step: u32) -> Duration {
        SAMPLE_INTERVAL * step
    }

    /// Feeds samples whose throughput depends on the limit in use.
    fn run(
        envelope: &mut ConnectionEnvelope,
        steps: std::ops::Range<u32>,
        bytes: impl Fn(u32) -> u64,
    ) -> Vec<EnvelopeChange> {
        steps
            .filter_map(|step| {
                let useful_bytes = bytes(envelope.limit());
                envelope.observe(
                    at(step),
                    EnvelopeSample {
                        useful_bytes,
                        ..BUSY
                    },
                )
            })
            .collect()
    }

    #[test]
    fn starts_low_and_climbs_one_at_a_time_to_the_cap() {
        let mut envelope = ConnectionEnvelope::new(5);
        assert_eq!(envelope.limit(), 2);
        assert!(run(&mut envelope, 1..3, |n| u64::from(n) * 1000).is_empty());
        let changes = run(&mut envelope, 3..60, |n| u64::from(n) * 1000);
        assert_eq!(envelope.limit(), 5);
        assert!(changes.iter().all(|c| c.limit == c.previous + 1));
        assert_eq!(changes.len(), 3);
        assert_eq!(ConnectionEnvelope::new(1).limit(), 1);
    }

    #[test]
    fn a_large_account_can_use_all_of_its_connections() {
        let mut envelope = ConnectionEnvelope::new(50);
        for step in 1..400 {
            let useful_bytes = u64::from(envelope.limit()) * 10_000;
            envelope.observe(
                at(step),
                EnvelopeSample {
                    useful_bytes,
                    ..BUSY
                },
            );
        }
        assert_eq!(envelope.limit(), 50);
    }

    #[test]
    fn an_increase_that_adds_nothing_is_undone_and_not_retried_soon() {
        let mut envelope = ConnectionEnvelope::new(8);
        let changes = run(&mut envelope, 1..20, |_| 10_000);
        assert_eq!(changes[0].reason, EnvelopeReason::ThroughputTrial);
        assert_eq!(changes[1].reason, EnvelopeReason::NoGain);
        assert_eq!((changes.len(), envelope.limit()), (2, 2));
    }

    #[test]
    fn refusal_and_pressure_lower_the_limit_at_once() {
        let mut envelope = ConnectionEnvelope::new(6);
        run(&mut envelope, 1..80, |n| u64::from(n) * 1000);
        assert_eq!(envelope.limit(), 6);
        let refused = EnvelopeSample {
            connection_limit_errors: 1,
            ..BUSY
        };
        let change = envelope.observe(at(80), refused).unwrap();
        assert_eq!(
            (change.limit, change.reason),
            (5, EnvelopeReason::ConnectionRefused)
        );
        // The refused value is not tried again until the cooldown ends.
        assert!(run(&mut envelope, 81..100, |n| u64::from(n) * 1000).is_empty());
        let failing = EnvelopeSample {
            completed: 10,
            transient_errors: 5,
            ..BUSY
        };
        assert_eq!(envelope.observe(at(101), failing).unwrap().limit, 3);
    }

    #[test]
    fn slower_browsing_lowers_background_connections() {
        let mut envelope = ConnectionEnvelope::new(4);
        let with = |ms| EnvelopeSample {
            foreground_p95_ms: Some(ms),
            ..BUSY
        };
        assert!(envelope.observe(at(1), with(100)).is_none());
        let change = envelope.observe(at(2), with(400)).unwrap();
        assert_eq!((change.limit, change.reason), (1, EnvelopeReason::Pressure));
    }

    #[test]
    fn idle_time_never_justifies_an_increase() {
        let mut envelope = ConnectionEnvelope::new(4);
        for step in 1..40 {
            assert!(
                envelope
                    .observe(at(step), EnvelopeSample { waiting: 0, ..BUSY })
                    .is_none()
            );
        }
        assert_eq!(envelope.limit(), 2);
    }

    #[test]
    fn a_lower_cap_applies_immediately() {
        let mut envelope = ConnectionEnvelope::new(5);
        run(&mut envelope, 1..60, |n| u64::from(n) * 1000);
        let change = envelope.set_hard_cap(3).unwrap();
        assert_eq!(
            (envelope.limit(), change.reason),
            (3, EnvelopeReason::HardCap)
        );
        assert!(envelope.set_hard_cap(3).is_none());
    }

    #[test]
    fn active_groups_are_scanned_more_often_and_quiet_ones_less() {
        let mut cadence = ScanCadence::new(1_000);
        assert!(cadence.is_due(1_000));
        cadence.record(1_000, ScanOutcome::Completed { new_articles: 9 });
        assert_eq!(cadence.interval_secs, CADENCE_START_SECS);
        assert_eq!(cadence.next_due_utc, 1_000 + CADENCE_START_SECS);
        assert!(!cadence.is_due(1_001));
        for _ in 0..10 {
            cadence.record(1_000, ScanOutcome::Completed { new_articles: 9 });
        }
        assert_eq!(cadence.interval_secs, CADENCE_MIN_SECS);
        for _ in 0..12 {
            cadence.record(1_000, ScanOutcome::Completed { new_articles: 0 });
        }
        assert_eq!(cadence.interval_secs, CADENCE_MAX_SECS);
    }

    #[test]
    fn failures_and_interruptions_do_not_change_the_activity_estimate() {
        let mut cadence = ScanCadence::new(0);
        let waits: Vec<i64> = (0..6)
            .map(|_| {
                cadence.record(0, ScanOutcome::Failed);
                cadence.next_due_utc
            })
            .collect();
        assert_eq!(waits, [300, 600, 1200, 2400, 3600, 3600]);
        cadence.record(0, ScanOutcome::Interrupted);
        assert_eq!(cadence.next_due_utc, CADENCE_START_SECS);
        assert_eq!(cadence.interval_secs, CADENCE_START_SECS);
        assert_eq!((cadence.empty_streak, cadence.active_streak), (0, 0));
    }

    #[test]
    fn missed_scans_collapse_and_a_clock_change_cannot_block_scanning() {
        let mut cadence = ScanCadence::new(0);
        cadence.record(0, ScanOutcome::Completed { new_articles: 1 });
        assert!(cadence.is_due(10 * 86_400));
        cadence.record(10 * 86_400, ScanOutcome::Completed { new_articles: 1 });
        assert!(!cadence.is_due(10 * 86_400 + 60));
        assert!(cadence.is_due(86_400), "the wall clock was set back");
    }
}
