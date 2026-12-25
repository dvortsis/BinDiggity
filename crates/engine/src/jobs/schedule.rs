//! Pause levels, timed pauses and quiet hours (`AID-018`), stored in `settings`.
//!
//! Levels, from widest to narrowest: Pause All (the existing switch, optionally with an end
//! time), optional work, one provider, one group, and one job (already on the job itself).
//! Something a person opens or starts is never held by quiet hours or by the optional level.

use super::adaptive::{CADENCE_MAX_SECS, CADENCE_MIN_SECS, ScanCadence};
use super::crawl::{Reached, ReadBack};
use super::persistence;
use crate::catalog::SqliteCatalog;
use bindiggity_contracts::{ContractError, EpochId, GroupId, JobId, ProviderEndpointId};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

pub(crate) const SCHEDULE_KEY: &str = "work_schedule";
const CADENCE_KEY: &str = "crawl_cadence";
/// Belongs to this catalog's newsgroups, so settings backups leave it out.
pub(crate) const READ_BACK_KEY: &str = "crawl_read_back";
const ENVELOPE_KEY: &str = "connection_envelopes";
/// Automatic scans are found again after a restart by this dedupe key prefix.
const AUTO_SCAN_PREFIX: &str = "auto_crawl:";
pub const DEFAULT_HEADERS_PER_REFRESH: u64 = 500_000;
pub const MIN_HEADERS_PER_REFRESH: u64 = 1_000;
/// Also the most that a crawl reads without the user confirming its size.
pub const MAX_HEADERS_PER_REFRESH: u64 = super::crawl::UNCONFIRMED_CRAWL_LIMIT;
/// Without a limit one crawl follows another. Each ends after this many headers, so that new
/// posts are read in between and other newsgroups get their turn.
pub const UNLIMITED_PART: u64 = 5_000_000;
/// Newsgroups crawled side by side. They share the connections and the one writer of the catalog,
/// so more of them do not make the whole faster.
pub const DEFAULT_GROUPS_AT_ONCE: usize = 3;
pub const MAX_GROUPS_AT_ONCE: usize = 20;
/// Posts past the keep limit are looked at again after this long, in case a gap opened.
const RECHECK_KEPT_SECS: i64 = 86_400;
const MINUTES_PER_DAY: u16 = 24 * 60;

/// A daily window in a named time zone. The window is compared with the local clock at the
/// moment of asking, so on a day when clocks change it follows what the wall clock shows: a
/// skipped hour is skipped, and a repeated hour counts both times.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHours {
    pub enabled: bool,
    pub start_minute: u16,
    pub end_minute: u16,
    pub timezone: String,
    /// Also hold crawls and downloads that a person queued.
    #[serde(default)]
    pub hold_queue: bool,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start_minute: 23 * 60,
            end_minute: 7 * 60,
            timezone: "UTC".into(),
            hold_queue: false,
        }
    }
}

impl QuietHours {
    fn validate(&self) -> Result<(), ContractError> {
        if self.start_minute >= MINUTES_PER_DAY || self.end_minute >= MINUTES_PER_DAY {
            return Err(ContractError::InvalidQuery("invalid quiet hours".into()));
        }
        if self.enabled && self.start_minute == self.end_minute {
            return Err(ContractError::InvalidQuery(
                "quiet hours must start and end at different times".into(),
            ));
        }
        TimeZone::get(&self.timezone)
            .map(|_| ())
            .map_err(|_| ContractError::InvalidQuery("unknown time zone".into()))
    }

    pub fn contains(&self, now_utc: i64) -> bool {
        if !self.enabled {
            return false;
        }
        let (Ok(zone), Ok(now)) = (
            TimeZone::get(&self.timezone),
            Timestamp::from_second(now_utc),
        ) else {
            // An unreadable window must not silently let work through.
            return true;
        };
        let local = now.to_zoned(zone);
        let minute = local.hour() as u16 * 60 + local.minute() as u16;
        if self.start_minute < self.end_minute {
            (self.start_minute..self.end_minute).contains(&minute)
        } else {
            minute >= self.start_minute || minute < self.end_minute
        }
    }
}

/// A pause without an end lasts until it is resumed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub until_utc: Option<i64>,
    /// Jobs this pause stopped, so that resuming does not start jobs paused by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub job_ids: Vec<JobId>,
}

impl Pause {
    fn expired(&self, now_utc: i64) -> bool {
        self.until_utc.is_some_and(|until| now_utc >= until)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkSchedule {
    pub quiet_hours: QuietHours,
    /// End time for the Pause All switch. `None` means that the switch has no timer.
    pub pause_all_until_utc: Option<i64>,
    pub optional: Option<Pause>,
    /// Keep the connection count at the user's limit instead of tuning it.
    pub fixed_connections: bool,
    /// The most headers one refresh of a newsgroup reads. `None` means no limit.
    pub headers_per_refresh: Option<u64>,
    /// Go on to older posts once the new ones are read, until the whole newsgroup is covered.
    pub read_older: bool,
    /// How many newsgroups are crawled side by side, each at all of its providers. The others
    /// wait for their turn.
    pub groups_at_once: usize,
    pub providers: BTreeMap<ProviderEndpointId, Pause>,
    pub groups: BTreeMap<GroupId, Pause>,
}

impl Default for WorkSchedule {
    fn default() -> Self {
        Self {
            quiet_hours: QuietHours::default(),
            pause_all_until_utc: None,
            optional: None,
            fixed_connections: false,
            headers_per_refresh: Some(DEFAULT_HEADERS_PER_REFRESH),
            read_older: true,
            groups_at_once: DEFAULT_GROUPS_AT_ONCE,
            providers: BTreeMap::new(),
            groups: BTreeMap::new(),
        }
    }
}

/// The most headers of one refresh, where leaving it out means something else than no limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderLimit {
    #[serde(deserialize_with = "Option::deserialize")]
    pub most: Option<u64>,
}

pub(super) fn check_header_limit(limit: Option<u64>) -> Result<(), ContractError> {
    if limit.is_some_and(|n| !(MIN_HEADERS_PER_REFRESH..=MAX_HEADERS_PER_REFRESH).contains(&n)) {
        return Err(ContractError::InvalidQuery(format!(
            "headers per refresh must be between {MIN_HEADERS_PER_REFRESH} and {MAX_HEADERS_PER_REFRESH}, or unlimited"
        )));
    }
    Ok(())
}

/// How far one newsgroup has been read back at one provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupReadBack {
    pub epoch_id: EpochId,
    #[serde(flatten)]
    pub progress: ReadBack,
    /// The keep limit that applied.
    pub keep_days: Option<u32>,
    pub updated_utc: i64,
}

impl GroupReadBack {
    fn unfinished(&self, keep_days: Option<u32>) -> bool {
        // Posts are kept longer than they were, so removed ones are read again.
        let kept_longer = self
            .keep_days
            .is_some_and(|old| keep_days.is_none_or(|days| days > old));
        self.progress.reached == Reached::More || kept_longer
    }

    /// When the next part is due, while there is more to read. With a limit, refreshes keep
    /// the shortest interval between them; without one they follow each other.
    pub fn next_due_utc(&self, keep_days: Option<u32>, limited: bool) -> Option<i64> {
        let wait = if limited { CADENCE_MIN_SECS } else { 0 };
        self.unfinished(keep_days)
            .then(|| self.updated_utc.saturating_add(wait))
    }

    pub fn is_due(&self, keep_days: Option<u32>, limited: bool, now_utc: i64) -> bool {
        self.next_due_utc(keep_days, limited)
            // A clock that moved backwards must not stop it.
            .is_some_and(|due| now_utc >= due || due - now_utc > CADENCE_MAX_SECS)
    }

    /// Whether a refresh should look for older posts at all.
    pub fn wants_older(&self, keep_days: Option<u32>, now_utc: i64) -> bool {
        self.unfinished(keep_days)
            // Costs nothing when nothing is missing, and fills gaps left by a long absence.
            || self.progress.reached == Reached::Start
            || (now_utc - self.updated_utc).abs() >= RECHECK_KEPT_SECS
    }
}

/// What ended when a schedule was brought up to date.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Expired {
    pub pause_all: bool,
    pub any: bool,
    pub resume_jobs: Vec<JobId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldReason {
    OptionalPaused,
    QuietHours,
}

impl WorkSchedule {
    /// Why work that nobody asked for right now has to wait, if it does.
    pub fn optional_hold(&self, now_utc: i64) -> Option<HoldReason> {
        if self.optional.as_ref().is_some_and(|p| !p.expired(now_utc)) {
            return Some(HoldReason::OptionalPaused);
        }
        self.quiet_hours
            .contains(now_utc)
            .then_some(HoldReason::QuietHours)
    }

    /// Whether queued network jobs have to wait.
    pub fn holds_queue(&self, now_utc: i64) -> bool {
        self.quiet_hours.hold_queue && self.quiet_hours.contains(now_utc)
    }

    pub fn provider_paused(&self, id: ProviderEndpointId, now_utc: i64) -> bool {
        self.providers.get(&id).is_some_and(|p| !p.expired(now_utc))
    }

    pub fn group_paused(&self, id: GroupId, now_utc: i64) -> bool {
        self.groups.get(&id).is_some_and(|p| !p.expired(now_utc))
    }

    /// Removes pauses whose time is over.
    pub fn expire(&mut self, now_utc: i64) -> Expired {
        let mut out = Expired::default();
        if self
            .pause_all_until_utc
            .is_some_and(|until| now_utc >= until)
        {
            self.pause_all_until_utc = None;
            out.pause_all = true;
            out.any = true;
        }
        if self.optional.as_ref().is_some_and(|p| p.expired(now_utc)) {
            self.optional = None;
            out.any = true;
        }
        let mut keep = |pause: &mut Pause| {
            if !pause.expired(now_utc) {
                return true;
            }
            out.any = true;
            out.resume_jobs.append(&mut pause.job_ids);
            false
        };
        self.providers.retain(|_, pause| keep(pause));
        self.groups.retain(|_, pause| keep(pause));
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowedGroup {
    pub group_id: GroupId,
    pub group_name: String,
    /// The providers that carry it, each with its active numbering when it has one.
    pub sources: Vec<(ProviderEndpointId, Option<EpochId>)>,
}

/// One newsgroup at one provider. Each is scanned on its own, because providers number and keep
/// different posts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScanTarget {
    pub group_id: GroupId,
    pub endpoint_id: ProviderEndpointId,
}

impl std::fmt::Display for ScanTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.group_id, self.endpoint_id)
    }
}

impl std::str::FromStr for ScanTarget {
    type Err = ();
    fn from_str(text: &str) -> Result<Self, ()> {
        let (group, endpoint) = text.split_once(':').ok_or(())?;
        Ok(Self {
            group_id: group.parse().map_err(|_| ())?,
            endpoint_id: endpoint.parse().map_err(|_| ())?,
        })
    }
}

/// A header scan that has not finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenScan {
    pub job_id: JobId,
    pub group_id: Option<GroupId>,
    pub endpoint_id: Option<ProviderEndpointId>,
    pub automatic: bool,
    pub history: bool,
    /// A refresh that goes on to older posts.
    pub older: bool,
    pub paused: bool,
    pub running: bool,
}

fn saved_setting(catalog: &SqliteCatalog, key: &str) -> Result<Option<String>, ContractError> {
    catalog
        .checkout_reader()?
        .query_row(
            "SELECT effective_value_json FROM settings WHERE key=?1",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)
}

pub(super) fn read_setting<T: DeserializeOwned + Default>(
    catalog: &SqliteCatalog,
    key: &str,
) -> Result<T, ContractError> {
    saved_setting(catalog, key)?.map_or_else(
        || Ok(T::default()),
        |json| serde_json::from_str(&json).map_err(persistence),
    )
}

pub(super) fn write_setting(
    catalog: &SqliteCatalog,
    key: &str,
    value: &impl Serialize,
) -> Result<(), ContractError> {
    let json = serde_json::to_string(value).map_err(persistence)?;
    // During a crawl every write waits its turn, so nothing is written without a change.
    if saved_setting(catalog, key)?.is_some_and(|saved| saved == json) {
        return Ok(());
    }
    crate::settings::write(&catalog.lock()?.conn, key, &json)
}

pub struct ScheduleStore<'a>(pub &'a SqliteCatalog);

impl ScheduleStore<'_> {
    pub fn load(&self) -> Result<WorkSchedule, ContractError> {
        read_setting(self.0, SCHEDULE_KEY)
    }

    pub fn save(&self, schedule: &WorkSchedule) -> Result<(), ContractError> {
        schedule.quiet_hours.validate()?;
        check_header_limit(schedule.headers_per_refresh)?;
        if !(1..=MAX_GROUPS_AT_ONCE).contains(&schedule.groups_at_once) {
            return Err(ContractError::InvalidQuery(format!(
                "newsgroups crawled at once must be between 1 and {MAX_GROUPS_AT_ONCE}"
            )));
        }
        write_setting(self.0, SCHEDULE_KEY, schedule)
    }

    /// The connection count each provider had settled on, with the user's limit at that time.
    pub fn load_envelopes(
        &self,
    ) -> Result<BTreeMap<ProviderEndpointId, (u32, u32)>, ContractError> {
        read_setting(self.0, ENVELOPE_KEY)
    }

    pub fn save_envelopes(
        &self,
        limits: &BTreeMap<ProviderEndpointId, (u32, u32)>,
    ) -> Result<(), ContractError> {
        write_setting(self.0, ENVELOPE_KEY, limits)
    }

    pub fn followed_groups(&self) -> Result<Vec<FollowedGroup>, ContractError> {
        let reader = self.0.checkout_reader()?;
        let mut stmt = reader
            .prepare(
                "SELECT g.group_id, g.group_name,
                        (SELECT json_group_array(json_array(p.endpoint_id,
                                (SELECT e.epoch_id FROM numbering_epochs e
                                 WHERE e.endpoint_id=p.endpoint_id AND e.group_id=g.group_id
                                   AND e.status='active' ORDER BY e.epoch_seq DESC LIMIT 1))
                                ORDER BY p.endpoint_id)
                         FROM provider_endpoints p
                         WHERE EXISTS(SELECT 1 FROM numbering_epochs e
                                      WHERE e.endpoint_id=p.endpoint_id AND e.group_id=g.group_id)
                            OR EXISTS(SELECT 1 FROM newsgroup_directory d
                                      WHERE d.endpoint_id=p.endpoint_id AND d.group_name=g.group_name))
                 FROM newsgroups g WHERE g.followed=1 ORDER BY g.group_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(persistence)?;
        rows.into_iter()
            .map(|(id, group_name, sources)| {
                Ok(FollowedGroup {
                    group_id: GroupId(id),
                    group_name,
                    sources: serde_json::from_str::<Vec<(i64, Option<i64>)>>(&sources)
                        .map_err(persistence)?
                        .into_iter()
                        .map(|(endpoint, epoch)| (ProviderEndpointId(endpoint), epoch.map(EpochId)))
                        .collect(),
                })
            })
            .collect()
    }

    /// The dedupe key of an automatic scan. A group has at most one at a time at each provider.
    pub fn auto_scan_key(target: ScanTarget) -> String {
        format!("{AUTO_SCAN_PREFIX}{target}")
    }

    /// Unfinished scans, so that recent scans, history and other work can share a provider.
    pub fn open_scans(&self) -> Result<Vec<OpenScan>, ContractError> {
        let reader = self.0.checkout_reader()?;
        let mut stmt = reader
            .prepare(
                "SELECT j.job_id, CAST(json_extract(j.payload_json,'$.group_id') AS INTEGER),
                        e.endpoint_id,
                        COALESCE(j.dedupe_key,'') GLOB ?1 || '*',
                        COALESCE(json_extract(j.payload_json,'$.direction')='backward',0)
                            OR COALESCE(json_extract(j.payload_json,'$.backfill'),0),
                        COALESCE(json_extract(j.payload_json,'$.then_older'),0),
                        j.state='paused', j.state='running'
                 FROM durable_jobs j LEFT JOIN numbering_epochs e
                   ON e.epoch_id=CAST(json_extract(j.payload_json,'$.epoch_id') AS INTEGER)
                 WHERE j.state IN ('queued','running','paused') AND j.kind='header_crawl'
                 ORDER BY j.job_id",
            )
            .map_err(persistence)?;
        stmt.query_map([AUTO_SCAN_PREFIX], |r| {
            Ok(OpenScan {
                job_id: JobId(r.get(0)?),
                group_id: r.get::<_, Option<i64>>(1)?.map(GroupId),
                endpoint_id: r.get::<_, Option<i64>>(2)?.map(ProviderEndpointId),
                automatic: r.get(3)?,
                history: r.get(4)?,
                older: r.get(5)?,
                paused: r.get(6)?,
                running: r.get(7)?,
            })
        })
        .and_then(|rows| rows.collect())
        .map_err(persistence)
    }

    /// Queued work that turns scanned headers into browsable files.
    pub fn waiting_grouping_jobs(&self) -> Result<u64, ContractError> {
        self.0
            .checkout_reader()?
            .query_row(
                "SELECT COUNT(*) FROM durable_jobs WHERE state='queued' AND kind='grouping_refresh'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(i64::unsigned_abs)
            .map_err(persistence)
    }

    /// By numbering, so that each provider of a newsgroup has its own.
    pub fn load_read_back(&self) -> Result<BTreeMap<EpochId, GroupReadBack>, ContractError> {
        // Versions that read one provider for each newsgroup saved it by newsgroup.
        let saved: BTreeMap<String, GroupReadBack> = read_setting(self.0, READ_BACK_KEY)?;
        Ok(saved.into_values().map(|r| (r.epoch_id, r)).collect())
    }

    /// Keeps the oldest date of an earlier crawl when this one read no older posts.
    pub fn record_read_back(&self, mut read: GroupReadBack) -> Result<(), ContractError> {
        // Two crawls can finish at once.
        static CHANGING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.load_read_back()?;
        if let Some(old) = all.get(&read.epoch_id) {
            let oldest = &mut read.progress.oldest_post_utc;
            *oldest = oldest.or(old.progress.oldest_post_utc);
        }
        all.insert(read.epoch_id, read);
        write_setting(self.0, READ_BACK_KEY, &all)
    }

    pub fn load_cadence(&self) -> Result<BTreeMap<ScanTarget, ScanCadence>, ContractError> {
        let saved: BTreeMap<String, ScanCadence> = read_setting(self.0, CADENCE_KEY)?;
        // One that was saved for a whole newsgroup is left out: its scans are due once more.
        Ok(saved
            .into_iter()
            .filter_map(|(key, cadence)| Some((key.parse().ok()?, cadence)))
            .collect())
    }

    pub fn save_cadence(
        &self,
        cadence: &BTreeMap<ScanTarget, ScanCadence>,
    ) -> Result<(), ContractError> {
        let saved: BTreeMap<_, _> = cadence.iter().map(|(t, c)| (t.to_string(), c)).collect();
        write_setting(self.0, CADENCE_KEY, &saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_second()
    }

    fn quiet(start: u16, end: u16, timezone: &str) -> QuietHours {
        QuietHours {
            enabled: true,
            start_minute: start * 60,
            end_minute: end * 60,
            timezone: timezone.into(),
            hold_queue: false,
        }
    }

    #[test]
    fn quiet_hours_cross_midnight_in_the_chosen_zone() {
        let hours = quiet(23, 7, "America/New_York");
        assert!(hours.contains(utc("2026-01-10T05:00:00Z"))); // 00:00 local
        assert!(hours.contains(utc("2026-01-10T11:59:00Z"))); // 06:59
        assert!(!hours.contains(utc("2026-01-10T12:00:00Z"))); // 07:00
        assert!(!hours.contains(utc("2026-01-10T20:00:00Z")));
        let day = quiet(9, 17, "UTC");
        assert!(day.contains(utc("2026-01-10T09:00:00Z")));
        assert!(!day.contains(utc("2026-01-10T17:00:00Z")));
    }

    #[test]
    fn quiet_hours_follow_the_wall_clock_when_it_changes() {
        // Clocks go from 02:00 to 03:00 on 2026-03-08 and from 02:00 back to 01:00 on 2026-11-01.
        let hours = quiet(2, 4, "America/New_York");
        assert!(!hours.contains(utc("2026-03-08T06:59:00Z"))); // 01:59 EST
        assert!(hours.contains(utc("2026-03-08T07:00:00Z"))); // 03:00 EDT
        assert!(!hours.contains(utc("2026-03-08T08:00:00Z"))); // 04:00 EDT
        let repeated = quiet(1, 2, "America/New_York");
        assert!(repeated.contains(utc("2026-11-01T05:30:00Z"))); // 01:30 EDT
        assert!(repeated.contains(utc("2026-11-01T06:30:00Z"))); // 01:30 EST
        assert!(!repeated.contains(utc("2026-11-01T07:00:00Z"))); // 02:00 EST
    }

    #[test]
    fn invalid_windows_are_rejected_and_unreadable_ones_hold_work() {
        assert!(quiet(1, 1, "UTC").validate().is_err());
        assert!(quiet(1, 2, "Mars/Olympus").validate().is_err());
        assert!(quiet(1, 2, "Mars/Olympus").contains(0));
        assert!(QuietHours::default().validate().is_ok());
        assert!(!QuietHours::default().contains(0));
    }

    #[test]
    fn a_longer_keep_limit_reopens_a_group_and_a_shorter_one_does_not() {
        let epoch = EpochId(4);
        let read = |reached, keep_days| GroupReadBack {
            epoch_id: epoch,
            progress: ReadBack {
                reached,
                ..Default::default()
            },
            keep_days,
            updated_utc: 1_000,
        };
        let limited = read(Reached::KeepLimit, Some(14));
        assert!(!limited.is_due(Some(14), false, 5_000));
        assert!(!limited.is_due(Some(7), false, 5_000));
        assert!(limited.is_due(Some(30), false, 5_000));
        assert!(limited.is_due(None, false, 5_000));
        assert!(!limited.wants_older(Some(14), 5_000));
        assert!(limited.wants_older(Some(14), 1_000 + RECHECK_KEPT_SECS));
        assert!(!read(Reached::Start, None).is_due(None, false, 5_000));
        assert!(read(Reached::Start, Some(14)).is_due(None, false, 5_000));
        let more = read(Reached::More, None);
        assert!(more.is_due(None, false, 1_000));
        assert!(!more.is_due(None, true, 1_299));
        assert!(more.is_due(None, true, 1_300));
    }

    #[test]
    fn a_schedule_saved_before_the_refresh_limit_gets_the_default_and_null_means_none() {
        let old: WorkSchedule = serde_json::from_str(r#"{"fixed_connections":true}"#).unwrap();
        assert_eq!(old.headers_per_refresh, Some(DEFAULT_HEADERS_PER_REFRESH));
        assert!(old.read_older);
        let none: WorkSchedule = serde_json::from_str(r#"{"headers_per_refresh":null}"#).unwrap();
        assert_eq!(none.headers_per_refresh, None);
    }

    #[test]
    fn timed_pauses_end_and_return_only_their_own_jobs() {
        let group = GroupId::new(7).unwrap();
        let provider = ProviderEndpointId::new(3).unwrap();
        let mut schedule = WorkSchedule {
            pause_all_until_utc: Some(100),
            optional: Some(Pause {
                until_utc: Some(200),
                ..Default::default()
            }),
            ..Default::default()
        };
        schedule.groups.insert(
            group,
            Pause {
                until_utc: Some(100),
                job_ids: vec![JobId::new(9).unwrap()],
            },
        );
        schedule.providers.insert(provider, Pause::default());
        assert!(schedule.group_paused(group, 99));
        assert_eq!(
            schedule.optional_hold(150),
            Some(HoldReason::OptionalPaused)
        );
        assert_eq!(schedule.expire(50), Expired::default());
        let ended = schedule.expire(100);
        assert!(ended.pause_all);
        assert_eq!(ended.resume_jobs, [JobId::new(9).unwrap()]);
        assert!(!schedule.group_paused(group, 100));
        assert!(schedule.provider_paused(provider, i64::MAX));
        assert!(schedule.expire(200).any);
        assert_eq!(schedule.optional_hold(200), None);
    }
}
