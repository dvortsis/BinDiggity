//! Provider usage allowances and the aggregate bandwidth cap (CFW-002, CFW-017).
//!
//! The application only knows what it transferred itself. What other programs used, and how the
//! provider counts, stay unknown, so observed usage and the provider's own figure are separate.

use crate::catalog::SqliteCatalog;
use crate::jobs::coordinator::record_evidence;
use crate::nntp::{MIN_BANDWIDTH, NetworkGovernor};
use crate::settings;
use bindiggity_contracts::{ContractError, EpochId, FileId, GroupId, ProviderEndpointId};
use rusqlite::{OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub(crate) const BANDWIDTH_KEY: &str = "bandwidth_limit";
/// 100 Gbit/s. Anything above it is a typing mistake.
const MAX_BANDWIDTH: u64 = 12_500_000_000;
const MAX_ALLOWANCE: u64 = 1 << 50;

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

fn invalid(message: impl Into<String>) -> ContractError {
    ContractError::InvalidQuery(message.into())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderUsageRow {
    pub endpoint_id: ProviderEndpointId,
    pub name: String,
    pub role: String,
    pub allowance_bytes: Option<u64>,
    pub reset_at_utc: Option<i64>,
    pub reset_timezone: Option<String>,
    pub allow_optional: bool,
    pub observed_bytes: u64,
    /// Estimates held for responses still being read.
    pub reserved_bytes: u64,
    pub period_started_at_utc: Option<i64>,
    pub reported_remaining_bytes: Option<u64>,
    pub reported_at_utc: Option<i64>,
    pub exhausted: bool,
    /// Whether prefetch, thumbnails and other unrequested work may use this account now.
    pub optional_work_allowed: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsagePolicyInput {
    pub allowance_bytes: Option<u64>,
    pub reset_at_utc: Option<i64>,
    pub reset_timezone: Option<String>,
    #[serde(default)]
    pub allow_optional: bool,
    pub reported_remaining_bytes: Option<u64>,
}

fn unsigned(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<u64>> {
    Ok(row.get::<_, Option<i64>>(index)?.map(|n| n.max(0) as u64))
}

fn require_provider(
    db: &rusqlite::Connection,
    id: ProviderEndpointId,
) -> Result<(), ContractError> {
    let known: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM provider_endpoints WHERE endpoint_id=?)",
            [id.get()],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    known
        .then_some(())
        .ok_or_else(|| invalid("unknown provider"))
}

/// Usage and allowance per provider account.
pub struct ProviderAccounts<'a> {
    pub catalog: &'a SqliteCatalog,
    pub governor: &'a NetworkGovernor,
}

impl ProviderAccounts<'_> {
    /// Copies saved usage and allowances into the governor. Run it after providers change.
    pub fn load(&self) -> Result<(), ContractError> {
        let _saving = self.governor.lock_saving();
        self.load_locked()
    }

    fn load_locked(&self) -> Result<(), ContractError> {
        let rows = self.catalog.with_reader(|db| {
            db.prepare(
                "SELECT p.endpoint_id,coalesce(u.observed_bytes,0),u.allowance_bytes,
                        p.role<>'fill' OR coalesce(u.allow_optional,0)
                 FROM provider_endpoints p LEFT JOIN provider_usage u USING(endpoint_id)",
            )
            .and_then(|mut stmt| {
                stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        unsigned(r, 1)?.unwrap_or(0),
                        unsigned(r, 2)?,
                        r.get::<_, bool>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(persistence)
        })?;
        for (id, saved, allowance, optional) in rows {
            self.governor
                .load_usage(ProviderEndpointId(id), saved, allowance, optional);
        }
        Ok(())
    }

    /// Saves bytes counted since the last call. A crash loses at most the time between calls.
    pub fn save(&self) -> Result<(), ContractError> {
        let _saving = self.governor.lock_saving();
        self.save_locked()
    }

    fn save_locked(&self) -> Result<(), ContractError> {
        let counts = self.governor.take_unsaved();
        if counts.is_empty() {
            return Ok(());
        }
        let result = (|| {
            let mut handle = self.catalog.lock()?;
            let tx = handle
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(persistence)?;
            for (id, bytes) in &counts {
                // A provider deleted in the meantime has no row to add to.
                tx.execute(
                    "INSERT INTO provider_usage(endpoint_id,observed_bytes,period_started_at_utc)
                     SELECT endpoint_id,?2,unixepoch() FROM provider_endpoints WHERE endpoint_id=?1
                     ON CONFLICT(endpoint_id) DO UPDATE SET observed_bytes=observed_bytes+excluded.observed_bytes",
                    params![id.get(), *bytes as i64],
                )
                .map_err(persistence)?;
            }
            tx.commit().map_err(persistence)
        })();
        if result.is_err() {
            self.governor.restore_unsaved(&counts);
        }
        result
    }

    pub fn list(&self) -> Result<Vec<ProviderUsageRow>, ContractError> {
        let mut rows = self.catalog.with_reader(|db| {
            db.prepare(
                "SELECT p.endpoint_id,p.name,p.role,u.allowance_bytes,u.reset_at_utc,u.reset_timezone,
                        coalesce(u.allow_optional,0),coalesce(u.observed_bytes,0),
                        u.period_started_at_utc,u.reported_remaining_bytes,u.reported_at_utc
                 FROM provider_endpoints p LEFT JOIN provider_usage u USING(endpoint_id)
                 ORDER BY p.role<>'primary',p.name,p.endpoint_id",
            )
            .and_then(|mut stmt| {
                stmt.query_map([], |r| {
                    Ok(ProviderUsageRow {
                        endpoint_id: ProviderEndpointId(r.get(0)?),
                        name: r.get(1)?,
                        role: r.get(2)?,
                        allowance_bytes: unsigned(r, 3)?,
                        reset_at_utc: r.get(4)?,
                        reset_timezone: r.get(5)?,
                        allow_optional: r.get(6)?,
                        observed_bytes: unsigned(r, 7)?.unwrap_or(0),
                        reserved_bytes: 0,
                        period_started_at_utc: r.get(8)?,
                        reported_remaining_bytes: unsigned(r, 9)?,
                        reported_at_utc: r.get(10)?,
                        exhausted: false,
                        optional_work_allowed: false,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(persistence)
        })?;
        for row in &mut rows {
            let meter = self.governor.meter(row.endpoint_id);
            row.observed_bytes = row.observed_bytes.max(meter.observed());
            row.reserved_bytes = meter.reserved();
            row.exhausted = meter.exhausted();
            row.optional_work_allowed = row.role != "disabled" && meter.allows_optional();
        }
        Ok(rows)
    }

    pub fn set_policy(
        &self,
        id: ProviderEndpointId,
        input: &UsagePolicyInput,
        now: i64,
    ) -> Result<(), ContractError> {
        if input
            .allowance_bytes
            .is_some_and(|n| !(1..=MAX_ALLOWANCE).contains(&n))
            || input
                .reported_remaining_bytes
                .is_some_and(|n| n > MAX_ALLOWANCE)
        {
            return Err(invalid("allowance is outside the supported range"));
        }
        if input.reset_at_utc.is_some_and(|at| at <= now) {
            return Err(invalid("the reset date must be in the future"));
        }
        if input
            .reset_timezone
            .as_ref()
            .is_some_and(|zone| zone.is_empty() || zone.len() > 64 || !zone.is_ascii())
        {
            return Err(invalid("invalid time zone name"));
        }
        let _saving = self.governor.lock_saving();
        self.save_locked()?;
        {
            let mut handle = self.catalog.lock()?;
            let tx = handle
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(persistence)?;
            require_provider(&tx, id)?;
            tx.execute(
                "INSERT INTO provider_usage(endpoint_id,allowance_bytes,reset_at_utc,reset_timezone,
                    allow_optional,reported_remaining_bytes,reported_at_utc,period_started_at_utc)
                 VALUES(?1,?2,?3,?4,?5,?6,CASE WHEN ?6 IS NOT NULL THEN ?7 END,?7)
                 ON CONFLICT(endpoint_id) DO UPDATE SET allowance_bytes=excluded.allowance_bytes,
                    reset_at_utc=excluded.reset_at_utc,reset_timezone=excluded.reset_timezone,
                    allow_optional=excluded.allow_optional,
                    reported_at_utc=CASE WHEN excluded.reported_remaining_bytes IS reported_remaining_bytes
                        THEN reported_at_utc ELSE excluded.reported_at_utc END,
                    reported_remaining_bytes=excluded.reported_remaining_bytes",
                params![
                    id.get(),
                    input.allowance_bytes.map(|n| n as i64),
                    input.reset_at_utc,
                    input.reset_timezone,
                    input.allow_optional,
                    input.reported_remaining_bytes.map(|n| n as i64),
                    now
                ],
            )
            .map_err(persistence)?;
            record_evidence(
                &tx,
                "set_provider_allowance",
                Some(&id.to_string()),
                None,
                input.allowance_bytes.map(|n| n.to_string()).as_deref(),
                "provider allowance changed by the user",
            )
            .map_err(persistence)?;
            tx.commit().map_err(persistence)?;
        }
        self.load_locked()
    }

    /// Starts a new usage period now, because the user asked for it.
    pub fn reset(&self, id: ProviderEndpointId, now: i64) -> Result<(), ContractError> {
        let _saving = self.governor.lock_saving();
        self.save_locked()?;
        self.restart_period(id, now, "usage period restarted by the user", false)?;
        self.load_locked()
    }

    fn restart_period(
        &self,
        id: ProviderEndpointId,
        started_at: i64,
        reason: &str,
        clear_date: bool,
    ) -> Result<(), ContractError> {
        let mut handle = self.catalog.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        require_provider(&tx, id)?;
        let previous: Option<i64> = tx
            .query_row(
                "SELECT observed_bytes FROM provider_usage WHERE endpoint_id=?",
                [id.get()],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        tx.execute(
            "INSERT INTO provider_usage(endpoint_id,period_started_at_utc) VALUES(?1,?2)
             ON CONFLICT(endpoint_id) DO UPDATE SET observed_bytes=0,
                period_started_at_utc=excluded.period_started_at_utc,
                reported_remaining_bytes=NULL,reported_at_utc=NULL,
                reset_at_utc=CASE WHEN ?3 THEN NULL ELSE reset_at_utc END",
            params![id.get(), started_at, clear_date],
        )
        .map_err(persistence)?;
        record_evidence(
            &tx,
            "reset_provider_usage",
            Some(&id.to_string()),
            previous.map(|n| n.to_string()).as_deref(),
            Some("0"),
            reason,
        )
        .map_err(persistence)?;
        tx.commit().map_err(persistence)
    }

    /// Applies each reset date the user entered, once. The next date has to be entered again:
    /// billing periods are never guessed.
    pub fn apply_due_resets(&self, now: i64) -> Result<Vec<ProviderEndpointId>, ContractError> {
        let due = self.catalog.with_reader(|db| {
            db.prepare("SELECT endpoint_id,reset_at_utc FROM provider_usage WHERE reset_at_utc<=?")
                .and_then(|mut stmt| {
                    stmt.query_map([now], |r| Ok((ProviderEndpointId(r.get(0)?), r.get(1)?)))?
                        .collect::<rusqlite::Result<Vec<(_, i64)>>>()
                })
                .map_err(persistence)
        })?;
        if due.is_empty() {
            return Ok(Vec::new());
        }
        let _saving = self.governor.lock_saving();
        self.save_locked()?;
        for (id, at) in &due {
            self.restart_period(*id, *at, "the reset date entered by the user passed", true)?;
        }
        self.load_locked()?;
        Ok(due.into_iter().map(|(id, _)| id).collect())
    }
}

/// What a provider test may ask for. Every value comes from the local catalog.
#[derive(Clone, Debug, Default)]
pub struct TestSamples {
    pub group: Option<(String, GroupId, EpochId)>,
    pub message_ids: Vec<String>,
}

/// Picks a group and articles this provider listed, or the articles of one file the user chose.
pub fn test_samples(
    catalog: &SqliteCatalog,
    id: ProviderEndpointId,
    group: Option<GroupId>,
    file: Option<FileId>,
    limit: usize,
) -> Result<TestSamples, ContractError> {
    catalog.with_reader(|db| {
        require_provider(db, id)?;
        let group = db
            .query_row(
                "SELECT ng.group_name,ng.group_id,e.epoch_id FROM numbering_epochs e
                 JOIN newsgroups ng USING(group_id)
                 WHERE e.endpoint_id=?1 AND e.status='active' AND (?2 IS NULL OR ng.group_id=?2)
                 ORDER BY ng.followed DESC,ng.group_name LIMIT 1",
                params![id.get(), group.map(|g| g.get())],
                |r| Ok((r.get(0)?, GroupId(r.get(1)?), EpochId(r.get(2)?))),
            )
            .optional()
            .map_err(persistence)?;
        let ids = |sql: &str, key: i64| {
            db.prepare(sql)
                .and_then(|mut q| {
                    q.query_map(params![key, limit as i64], |r| r.get(0))?
                        .collect::<rusqlite::Result<Vec<String>>>()
                })
                .map_err(persistence)
        };
        let message_ids = match (file, &group) {
            (Some(file), _) => ids(
                "SELECT a.message_id FROM file_segments s JOIN articles a USING(article_id)
                 WHERE s.file_id=?1 AND a.message_id IS NOT NULL
                 ORDER BY s.variant_id,s.part_number LIMIT ?2",
                file.get(),
            )?,
            (None, Some((_, _, epoch))) => ids(
                "SELECT a.message_id FROM article_locations l CROSS JOIN articles a USING(article_id)
                 WHERE l.epoch_id=?1 AND a.message_id IS NOT NULL
                 ORDER BY l.article_number DESC LIMIT ?2",
                epoch.get(),
            )?,
            (None, None) => Vec::new(),
        };
        Ok(TestSamples { group, message_ids })
    })
}

/// The aggregate cap across all providers. `None` means unlimited.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BandwidthPolicy {
    pub bytes_per_sec: Option<u64>,
    /// When `bytes_per_sec` stops applying. `None` keeps it until it is changed.
    #[serde(default)]
    pub until_utc: Option<i64>,
    /// The cap that applies after `until_utc`.
    #[serde(default)]
    pub then_bytes_per_sec: Option<u64>,
}

impl BandwidthPolicy {
    pub fn effective(&self, now: i64) -> Option<u64> {
        if self.until_utc.is_some_and(|until| until <= now) {
            self.then_bytes_per_sec
        } else {
            self.bytes_per_sec
        }
    }
}

pub fn bandwidth_policy(catalog: &SqliteCatalog) -> Result<BandwidthPolicy, ContractError> {
    Ok(catalog
        .with_reader(|db| settings::read(db, BANDWIDTH_KEY))?
        .unwrap_or_default())
}

pub fn set_bandwidth_policy(
    catalog: &SqliteCatalog,
    policy: BandwidthPolicy,
    now: i64,
) -> Result<(), ContractError> {
    if [policy.bytes_per_sec, policy.then_bytes_per_sec]
        .into_iter()
        .flatten()
        .any(|n| !(MIN_BANDWIDTH..=MAX_BANDWIDTH).contains(&n))
    {
        return Err(invalid(format!(
            "the bandwidth cap must be between {MIN_BANDWIDTH} and {MAX_BANDWIDTH} bytes per second"
        )));
    }
    if policy.until_utc.is_some_and(|until| until <= now) {
        return Err(invalid("the end time must be in the future"));
    }
    if policy.until_utc.is_none() && policy.then_bytes_per_sec.is_some() {
        return Err(invalid("a following cap needs an end time"));
    }
    let previous = serde_json::to_string(&bandwidth_policy(catalog)?).map_err(persistence)?;
    let json = serde_json::to_string(&policy).map_err(persistence)?;
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persistence)?;
    settings::write(&tx, BANDWIDTH_KEY, &json)?;
    record_evidence(
        &tx,
        "set_bandwidth",
        Some(BANDWIDTH_KEY),
        Some(&previous),
        Some(&json),
        "bandwidth cap changed by the user",
    )
    .map_err(persistence)?;
    tx.commit().map_err(persistence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ProviderEndpointInput, test_support::unique_temp_dir};

    struct Fixture {
        catalog: SqliteCatalog,
        governor: NetworkGovernor,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            Self {
                catalog: SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap(),
                governor: NetworkGovernor::default(),
            }
        }
        fn accounts(&self) -> ProviderAccounts<'_> {
            ProviderAccounts {
                catalog: &self.catalog,
                governor: &self.governor,
            }
        }
        fn provider(&self, name: &str, role: &str) -> ProviderEndpointId {
            self.catalog
                .upsert_provider_endpoint(
                    None,
                    &ProviderEndpointInput {
                        name: name.into(),
                        host: format!("{name}.example"),
                        port: 563,
                        tls_mode: "implicit_tls".into(),
                        role: role.into(),
                        max_connections: 4,
                    },
                )
                .unwrap()
                .endpoint_id
        }
    }

    fn policy(allowance: Option<u64>) -> UsagePolicyInput {
        UsagePolicyInput {
            allowance_bytes: allowance,
            reset_at_utc: None,
            reset_timezone: None,
            allow_optional: false,
            reported_remaining_bytes: None,
        }
    }

    #[test]
    fn usage_is_saved_once_and_survives_a_restart() {
        let f = Fixture::new("usage_save");
        let id = f.provider("primary", "primary");
        let accounts = f.accounts();
        accounts.load().unwrap();
        f.governor.restore_unsaved(&[(id, 500)]);
        accounts.save().unwrap();
        accounts.save().unwrap();
        accounts.set_policy(id, &policy(Some(2000)), 10).unwrap();

        let restarted = NetworkGovernor::default();
        let accounts = ProviderAccounts {
            catalog: &f.catalog,
            governor: &restarted,
        };
        accounts.load().unwrap();
        let row = &accounts.list().unwrap()[0];
        assert_eq!((row.observed_bytes, row.allowance_bytes), (500, Some(2000)));
        assert!(!row.exhausted && row.optional_work_allowed);
    }

    #[test]
    fn fill_accounts_get_no_optional_work_until_allowed() {
        let f = Fixture::new("usage_fill");
        let id = f.provider("fill", "fill");
        let accounts = f.accounts();
        accounts.load().unwrap();
        assert!(!accounts.list().unwrap()[0].optional_work_allowed);
        let allowed = UsagePolicyInput {
            allow_optional: true,
            ..policy(None)
        };
        accounts.set_policy(id, &allowed, 10).unwrap();
        assert!(accounts.list().unwrap()[0].optional_work_allowed);
    }

    #[test]
    fn an_exhausted_allowance_resets_only_on_the_users_date_or_request() {
        let f = Fixture::new("usage_reset");
        let id = f.provider("primary", "primary");
        let accounts = f.accounts();
        accounts.load().unwrap();
        f.governor.restore_unsaved(&[(id, 900)]);
        let input = UsagePolicyInput {
            reset_at_utc: Some(5_000),
            reset_timezone: Some("Europe/Oslo".into()),
            ..policy(Some(800))
        };
        accounts.set_policy(id, &input, 1_000).unwrap();
        assert!(accounts.list().unwrap()[0].exhausted);
        assert!(accounts.apply_due_resets(4_999).unwrap().is_empty());
        assert!(accounts.list().unwrap()[0].exhausted);

        assert_eq!(accounts.apply_due_resets(5_000).unwrap(), vec![id]);
        let row = accounts.list().unwrap().remove(0);
        assert_eq!((row.observed_bytes, row.exhausted), (0, false));
        assert_eq!(row.period_started_at_utc, Some(5_000));
        assert_eq!(row.reset_at_utc, None, "the period is not repeated");

        f.governor.restore_unsaved(&[(id, 900)]);
        accounts.save().unwrap();
        accounts.load().unwrap();
        assert!(accounts.apply_due_resets(i64::MAX).unwrap().is_empty());
        assert!(accounts.list().unwrap()[0].exhausted);
        accounts.reset(id, 9_000).unwrap();
        assert!(!accounts.list().unwrap()[0].exhausted);
        assert!(accounts.reset(ProviderEndpointId(99), 1).is_err());
        assert!(accounts.set_policy(id, &input, 5_000).is_err(), "past date");
    }

    #[test]
    fn a_timed_bandwidth_cap_falls_back_to_the_chosen_one() {
        let f = Fixture::new("bandwidth");
        assert_eq!(bandwidth_policy(&f.catalog).unwrap().effective(0), None);
        let policy = BandwidthPolicy {
            bytes_per_sec: Some(1_000_000),
            until_utc: Some(100),
            then_bytes_per_sec: Some(5_000_000),
        };
        set_bandwidth_policy(&f.catalog, policy, 50).unwrap();
        let saved = bandwidth_policy(&f.catalog).unwrap();
        assert_eq!(saved.effective(99), Some(1_000_000));
        assert_eq!(saved.effective(100), Some(5_000_000));
        for bad in [
            BandwidthPolicy {
                bytes_per_sec: Some(1),
                ..Default::default()
            },
            BandwidthPolicy {
                until_utc: Some(10),
                ..policy
            },
            BandwidthPolicy {
                until_utc: None,
                ..policy
            },
        ] {
            assert!(set_bandwidth_policy(&f.catalog, bad, 50).is_err());
        }
        assert_eq!(bandwidth_policy(&f.catalog).unwrap(), saved);
    }
}
