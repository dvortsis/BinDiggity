//! Resource-profile, automation-switch and decision-evidence coordination over `settings`,
//! `automation_switches` and `decision_evidence` (`migrations/0004_complete_product.sql`),
//! plus a pure in-memory per-endpoint circuit breaker.

use super::adaptive::{EnvelopeChange, EnvelopeReason};
use super::persistence;
use crate::catalog::{MAX_INGEST_BATCH, SqliteCatalog};
use bindiggity_contracts::{ContractError, ProviderEndpointId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub(crate) const PROFILE_KEY: &str = "resource_profile";
const MAX_EVIDENCE_ROWS: usize = 200;

/// Switch keys seeded by the migrations; anything else is rejected.
pub const KNOWN_SWITCHES: [&str; 12] = [
    "offline_mode",
    "pause_all",
    "optional_automation",
    "auto_crawl",
    "auto_prefetch",
    "auto_maintenance",
    "auto_backup",
    "auto_backup_full",
    "auto_backup_cleanup",
    "auto_delete_on_block",
    "auto_extract",
    "auto_identify",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceProfile {
    Balanced,
    Browsing,
    Crawl,
    Download,
    Background,
    Custom,
}

impl ResourceProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::Browsing => "browsing",
            Self::Crawl => "crawl",
            Self::Download => "download",
            Self::Background => "background",
            Self::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ContractError> {
        match s {
            "balanced" => Ok(Self::Balanced),
            "browsing" => Ok(Self::Browsing),
            "crawl" => Ok(Self::Crawl),
            "download" => Ok(Self::Download),
            "background" => Ok(Self::Background),
            "custom" => Ok(Self::Custom),
            other => Err(persistence(format!("unknown resource profile {other}"))),
        }
    }

    /// Built-in limits before any user override. `Custom` starts from `Balanced`.
    pub fn base_limits(self) -> EffectiveLimits {
        let (max_connections_per_provider, prefetch_window, batch_size, max_concurrent_downloads) =
            match self {
                Self::Balanced | Self::Custom => (4, 4, 5000, 2),
                Self::Browsing => (2, 8, 2000, 1),
                Self::Crawl => (8, 2, 10_000, 1),
                Self::Download => (8, 2, 2000, 4),
                Self::Background => (1, 0, 500, 1),
            };
        EffectiveLimits {
            max_connections_per_provider,
            prefetch_window,
            batch_size,
            max_concurrent_downloads,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct EffectiveLimits {
    pub max_connections_per_provider: u32,
    pub prefetch_window: u32,
    pub batch_size: u32,
    pub max_concurrent_downloads: u32,
}

impl EffectiveLimits {
    /// Safe caps: connections `1..=16`, prefetch `0..=32`, batch `1..=MAX_INGEST_BATCH`,
    /// downloads `1..=16`.
    pub fn clamped(self) -> Self {
        Self {
            max_connections_per_provider: self.max_connections_per_provider.clamp(1, 16),
            prefetch_window: self.prefetch_window.min(32),
            batch_size: self.batch_size.clamp(1, MAX_INGEST_BATCH as u32),
            max_concurrent_downloads: self.max_concurrent_downloads.clamp(1, 16),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct AutomationSwitchRow {
    pub switch_key: String,
    pub enabled: bool,
    pub updated_at_utc: i64,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DecisionEvidenceRow {
    pub event_id: i64,
    pub policy_version: i64,
    pub trigger: String,
    pub scope_id: Option<String>,
    pub prev_value_json: Option<String>,
    pub effective_value_json: Option<String>,
    pub reason: String,
    pub recorded_at_utc: i64,
}

#[derive(Serialize, Deserialize)]
struct ProfileOverrides {
    max_connections: Option<u32>,
    prefetch_window: Option<u32>,
    batch_size: Option<u32>,
    max_concurrent_downloads: Option<u32>,
}

pub(crate) fn record_evidence(
    conn: &Connection,
    trigger: &str,
    scope_id: Option<&str>,
    prev_value_json: Option<&str>,
    effective_value_json: Option<&str>,
    reason: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO decision_evidence(policy_version,trigger,scope_id,prev_value_json,
             effective_value_json,reason,recorded_at_utc)
         SELECT policy_generation,?1,?2,?3,?4,?5,unixepoch() FROM catalog_meta WHERE id=1",
        params![
            trigger,
            scope_id,
            prev_value_json,
            effective_value_json,
            reason
        ],
    )?;
    Ok(())
}

fn read_profile(conn: &Connection) -> Result<(String, EffectiveLimits), ContractError> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT profile_name,effective_value_json FROM settings WHERE key=?1",
            [PROFILE_KEY],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(persistence)?;
    match row {
        None => Ok((
            ResourceProfile::Balanced.as_str().to_owned(),
            ResourceProfile::Balanced.base_limits(),
        )),
        Some((name, json)) => {
            let profile = ResourceProfile::parse(&name)?;
            let limits = serde_json::from_str::<EffectiveLimits>(&json)
                .map(EffectiveLimits::clamped)
                .unwrap_or_else(|_| profile.base_limits());
            Ok((profile.as_str().to_owned(), limits))
        }
    }
}

fn read_switches(conn: &Connection) -> Result<Vec<AutomationSwitchRow>, ContractError> {
    let mut stmt = conn
        .prepare(
            "SELECT switch_key,enabled,updated_at_utc FROM automation_switches ORDER BY switch_key",
        )
        .map_err(persistence)?;
    stmt.query_map([], |r| {
        Ok(AutomationSwitchRow {
            switch_key: r.get(0)?,
            enabled: r.get(1)?,
            updated_at_utc: r.get(2)?,
        })
    })
    .and_then(|rows| rows.collect())
    .map_err(persistence)
}

/// Thin coordinator view over the catalog's settings, switches and evidence tables.
pub struct Coordinator<'a>(pub &'a SqliteCatalog);

impl Coordinator<'_> {
    pub fn get_profile(&self) -> Result<(String, EffectiveLimits), ContractError> {
        self.0.with_reader(read_profile)
    }

    pub fn set_profile(
        &self,
        profile_name: &str,
        max_connections: Option<u32>,
        prefetch_window: Option<u32>,
        batch_size: Option<u32>,
    ) -> Result<(String, EffectiveLimits), ContractError> {
        self.set_profile_with_downloads(
            profile_name,
            max_connections,
            prefetch_window,
            batch_size,
            None,
        )
    }

    pub fn set_profile_with_downloads(
        &self,
        profile_name: &str,
        max_connections: Option<u32>,
        prefetch_window: Option<u32>,
        batch_size: Option<u32>,
        max_concurrent_downloads: Option<u32>,
    ) -> Result<(String, EffectiveLimits), ContractError> {
        let profile = ResourceProfile::parse(profile_name)?;
        let base = profile.base_limits();
        let limits = EffectiveLimits {
            max_connections_per_provider: max_connections
                .unwrap_or(base.max_connections_per_provider),
            prefetch_window: prefetch_window.unwrap_or(base.prefetch_window),
            batch_size: batch_size.unwrap_or(base.batch_size),
            max_concurrent_downloads: max_concurrent_downloads
                .unwrap_or(base.max_concurrent_downloads),
        }
        .clamped();
        let overrides = serde_json::to_string(&ProfileOverrides {
            max_connections,
            prefetch_window,
            batch_size,
            max_concurrent_downloads,
        })
        .map_err(persistence)?;
        let effective = serde_json::to_string(&limits).map_err(persistence)?;

        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let (prev_name, prev_limits) = read_profile(&tx)?;
        let prev = serde_json::json!({ "profile": prev_name, "limits": prev_limits }).to_string();
        tx.execute(
            "INSERT INTO settings(key,user_value_json,profile_name,effective_value_json,updated_at_utc)
             VALUES(?1,?2,?3,?4,unixepoch())
             ON CONFLICT(key) DO UPDATE SET user_value_json=excluded.user_value_json,
                 profile_name=excluded.profile_name,
                 effective_value_json=excluded.effective_value_json,
                 updated_at_utc=excluded.updated_at_utc",
            params![PROFILE_KEY, overrides, profile.as_str(), effective],
        )
        .map_err(persistence)?;
        let next = serde_json::json!({ "profile": profile.as_str(), "limits": limits }).to_string();
        record_evidence(
            &tx,
            "set_profile",
            Some(PROFILE_KEY),
            Some(&prev),
            Some(&next),
            &format!("resource profile set to {}", profile.as_str()),
        )
        .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok((profile.as_str().to_owned(), limits))
    }

    pub fn get_switches(&self) -> Result<Vec<AutomationSwitchRow>, ContractError> {
        self.0.with_reader(read_switches)
    }

    /// Unknown or missing switches read as disabled.
    pub fn is_switch_enabled(&self, key: &str) -> Result<bool, ContractError> {
        let enabled: Option<bool> = self
            .0
            .checkout_reader()?
            .query_row(
                "SELECT enabled FROM automation_switches WHERE switch_key=?1",
                [key],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        Ok(enabled.unwrap_or(false))
    }

    pub fn is_offline(&self) -> Result<bool, ContractError> {
        self.is_switch_enabled("offline_mode")
    }

    pub fn is_paused_all(&self) -> Result<bool, ContractError> {
        self.is_switch_enabled("pause_all")
    }

    pub fn set_switch(
        &self,
        key: &str,
        enabled: bool,
        reason: Option<&str>,
    ) -> Result<Vec<AutomationSwitchRow>, ContractError> {
        if !KNOWN_SWITCHES.contains(&key) {
            return Err(ContractError::InvalidQuery(format!("unknown switch {key}")));
        }
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let prev: Option<bool> = tx
            .query_row(
                "SELECT enabled FROM automation_switches WHERE switch_key=?1",
                [key],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        tx.execute(
            "INSERT INTO automation_switches(switch_key,enabled,updated_at_utc)
             VALUES(?1,?2,unixepoch())
             ON CONFLICT(switch_key) DO UPDATE SET enabled=excluded.enabled,
                 updated_at_utc=excluded.updated_at_utc",
            params![key, enabled],
        )
        .map_err(persistence)?;
        let reason = reason
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(|r| r.chars().take(500).collect::<String>())
            .unwrap_or_else(|| format!("switch {key} set to {enabled}"));
        record_evidence(
            &tx,
            "set_switch",
            Some(key),
            prev.map(|p| p.to_string()).as_deref(),
            Some(&enabled.to_string()),
            &reason,
        )
        .map_err(persistence)?;
        let rows = read_switches(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok(rows)
    }

    /// Records an automatic change of the connection count, and forgets those older than a week.
    pub fn record_connection_change(
        &self,
        endpoint: ProviderEndpointId,
        change: EnvelopeChange,
    ) -> Result<(), ContractError> {
        let reason = match change.reason {
            EnvelopeReason::HardCap => "your connection limit changed",
            EnvelopeReason::ConnectionRefused => "the provider refused another connection",
            EnvelopeReason::Pressure => "errors, slow previews or a backlog",
            EnvelopeReason::NoGain => "the extra connection did not make it faster",
            EnvelopeReason::ThroughputTrial => "work is waiting and the connections are healthy",
        };
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        tx.execute(
            "DELETE FROM decision_evidence
             WHERE trigger='tune_connections' AND recorded_at_utc < unixepoch() - 604800",
            [],
        )
        .map_err(persistence)?;
        record_evidence(
            &tx,
            "tune_connections",
            Some(&endpoint.to_string()),
            Some(&change.previous.to_string()),
            Some(&change.limit.to_string()),
            reason,
        )
        .map_err(persistence)?;
        tx.commit().map_err(persistence)
    }

    /// Newest first, capped at 200 rows.
    pub fn list_decision_evidence(
        &self,
        limit: usize,
    ) -> Result<Vec<DecisionEvidenceRow>, ContractError> {
        let limit = i64::try_from(limit.min(MAX_EVIDENCE_ROWS)).unwrap_or(0);
        let handle = self.0.checkout_reader()?;
        let mut stmt = handle
            .prepare(
                "SELECT event_id,policy_version,trigger,scope_id,prev_value_json,
                        effective_value_json,reason,recorded_at_utc
                 FROM decision_evidence ORDER BY recorded_at_utc DESC, event_id DESC LIMIT ?1",
            )
            .map_err(persistence)?;
        stmt.query_map([limit], |r| {
            Ok(DecisionEvidenceRow {
                event_id: r.get(0)?,
                policy_version: r.get(1)?,
                trigger: r.get(2)?,
                scope_id: r.get(3)?,
                prev_value_json: r.get(4)?,
                effective_value_json: r.get(5)?,
                reason: r.get(6)?,
                recorded_at_utc: r.get(7)?,
            })
        })
        .and_then(|rows| rows.collect())
        .map_err(persistence)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CircuitState {
    Closed,
    Open { until_secs: u64 },
    HalfOpen,
}

/// Pure in-memory per-endpoint breaker with bounded exponential backoff.
/// `Closed` admits everything; after `failure_threshold` consecutive failures it opens for
/// `base_backoff_secs * 2^(opens-1)` (capped at `max_backoff_secs`). When the window expires a
/// single half-open probe is admitted; its success closes the circuit, its failure re-opens it.
#[derive(Clone, Debug)]
pub struct EndpointCircuitBreaker {
    state: CircuitState,
    consecutive_failures: u32,
    consecutive_opens: u32,
    failure_threshold: u32,
    base_backoff_secs: u64,
    max_backoff_secs: u64,
}

impl Default for EndpointCircuitBreaker {
    fn default() -> Self {
        Self::new(3, 5, 600)
    }
}

impl EndpointCircuitBreaker {
    pub fn new(failure_threshold: u32, base_backoff_secs: u64, max_backoff_secs: u64) -> Self {
        let base_backoff_secs = base_backoff_secs.max(1);
        Self {
            state: CircuitState::Closed,
            consecutive_failures: 0,
            consecutive_opens: 0,
            failure_threshold: failure_threshold.max(1),
            base_backoff_secs,
            max_backoff_secs: max_backoff_secs.max(base_backoff_secs),
        }
    }

    pub fn state(&self) -> CircuitState {
        self.state
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// Backoff the next opening would use.
    pub fn next_backoff_secs(&self) -> u64 {
        let shift = self.consecutive_opens.min(32);
        self.base_backoff_secs
            .saturating_mul(1u64 << shift)
            .min(self.max_backoff_secs)
    }

    pub fn record_failure(&mut self, now_secs: u64) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let trip = matches!(self.state, CircuitState::HalfOpen)
            || self.consecutive_failures >= self.failure_threshold;
        if trip {
            let backoff = self.next_backoff_secs();
            self.consecutive_opens = self.consecutive_opens.saturating_add(1);
            self.state = CircuitState::Open {
                until_secs: now_secs.saturating_add(backoff),
            };
        }
    }

    pub fn record_success(&mut self) {
        self.state = CircuitState::Closed;
        self.consecutive_failures = 0;
        self.consecutive_opens = 0;
    }

    /// Admits work when closed, or exactly one probe once the open window has elapsed.
    pub fn should_allow(&mut self, now_secs: u64) -> bool {
        match self.state {
            CircuitState::Closed => true,
            CircuitState::HalfOpen => false,
            CircuitState::Open { until_secs } if now_secs >= until_secs => {
                self.state = CircuitState::HalfOpen;
                true
            }
            CircuitState::Open { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{count, unique_temp_dir};

    fn catalog(label: &str) -> SqliteCatalog {
        SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap()
    }

    #[test]
    fn profile_defaults_clamps_and_records_evidence() {
        let cat = catalog("coord_profile");
        let c = Coordinator(&cat);
        let (name, limits) = c.get_profile().unwrap();
        assert_eq!(name, "balanced");
        assert_eq!(limits, ResourceProfile::Balanced.base_limits());

        let (name, limits) = c
            .set_profile("custom", Some(99), Some(1000), Some(0))
            .unwrap();
        assert_eq!(name, "custom");
        assert_eq!(limits.max_connections_per_provider, 16);
        assert_eq!(limits.prefetch_window, 32);
        assert_eq!(limits.batch_size, 1);
        assert_eq!(c.get_profile().unwrap(), (name, limits));

        let (_, limits) = c.set_profile("crawl", Some(0), None, Some(50_000)).unwrap();
        assert_eq!(limits.max_connections_per_provider, 1);
        assert_eq!(limits.batch_size, MAX_INGEST_BATCH as u32);
        assert_eq!(c.get_profile().unwrap().0, "crawl");

        assert!(c.set_profile("turbo", None, None, None).is_err());
        let evidence = c.list_decision_evidence(10).unwrap();
        assert_eq!(evidence.len(), 2);
        assert_eq!(evidence[0].trigger, "set_profile");
        assert!(evidence[0].event_id > evidence[1].event_id);
        assert!(
            evidence[0]
                .effective_value_json
                .as_deref()
                .unwrap()
                .contains("crawl")
        );
        assert!(
            evidence[0]
                .prev_value_json
                .as_deref()
                .unwrap()
                .contains("custom")
        );
    }

    #[test]
    fn switches_validate_persist_and_record_evidence() {
        let cat = catalog("coord_switch");
        let c = Coordinator(&cat);
        let switches = c.get_switches().unwrap();
        assert_eq!(switches.len(), KNOWN_SWITCHES.len());
        assert!(!c.is_offline().unwrap());
        assert!(!c.is_paused_all().unwrap());
        assert!(c.is_switch_enabled("auto_crawl").unwrap());
        assert!(!c.is_switch_enabled("does_not_exist").unwrap());

        let rows = c
            .set_switch("offline_mode", true, Some("airplane"))
            .unwrap();
        assert!(
            rows.iter()
                .any(|r| r.switch_key == "offline_mode" && r.enabled)
        );
        assert!(c.is_offline().unwrap());
        c.set_switch("pause_all", true, None).unwrap();
        assert!(c.is_paused_all().unwrap());

        assert!(c.set_switch("rm_rf", true, None).is_err());
        assert_eq!(
            count(
                &cat,
                "SELECT count(*) FROM automation_switches WHERE switch_key='rm_rf'"
            ),
            0
        );

        let evidence = c.list_decision_evidence(500).unwrap();
        assert_eq!(evidence.len(), 2);
        assert_eq!(evidence[0].scope_id.as_deref(), Some("pause_all"));
        assert_eq!(evidence[1].reason, "airplane");
        assert_eq!(evidence[1].prev_value_json.as_deref(), Some("false"));
        assert_eq!(evidence[1].effective_value_json.as_deref(), Some("true"));
        assert_eq!(c.list_decision_evidence(1).unwrap().len(), 1);
        assert!(c.list_decision_evidence(0).unwrap().is_empty());
    }

    #[test]
    fn evidence_listing_is_capped() {
        let cat = catalog("coord_cap");
        let c = Coordinator(&cat);
        for i in 0..205 {
            c.set_switch("auto_extract", i % 2 == 0, None).unwrap();
        }
        assert_eq!(
            c.list_decision_evidence(usize::MAX).unwrap().len(),
            MAX_EVIDENCE_ROWS
        );
    }

    #[test]
    fn circuit_breaker_backs_off_exponentially_and_half_opens() {
        let mut b = EndpointCircuitBreaker::new(2, 10, 35);
        assert!(b.should_allow(0));
        b.record_failure(0);
        assert_eq!(b.state(), CircuitState::Closed);
        b.record_failure(0);
        assert_eq!(b.state(), CircuitState::Open { until_secs: 10 });
        assert!(!b.should_allow(9));
        assert!(b.should_allow(10));
        assert_eq!(b.state(), CircuitState::HalfOpen);
        assert!(!b.should_allow(10), "only one half-open probe");

        b.record_failure(10);
        assert_eq!(b.state(), CircuitState::Open { until_secs: 30 });
        assert!(b.should_allow(30));
        b.record_failure(30);
        assert_eq!(b.state(), CircuitState::Open { until_secs: 65 });
        assert!(b.should_allow(65));
        b.record_failure(65);
        assert_eq!(
            b.state(),
            CircuitState::Open { until_secs: 100 },
            "backoff stays capped"
        );

        assert!(b.should_allow(100));
        b.record_success();
        assert_eq!(b.state(), CircuitState::Closed);
        assert_eq!(b.consecutive_failures(), 0);
        assert_eq!(b.next_backoff_secs(), 10);
        assert!(b.should_allow(100));
    }
}
