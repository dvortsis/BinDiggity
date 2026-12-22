//! Pause levels, timed pauses and quiet hours (`AID-018`), stored in `settings`.
//!
//! Levels, from widest to narrowest: Pause All (the existing switch, optionally with an end
//! time), optional work, one provider, one group, and one job (already on the job itself).
//! Something a person opens or starts is never held by quiet hours or by the optional level.

use super::adaptive::ScanCadence;
use super::persistence;
use crate::catalog::SqliteCatalog;
use bindiggity_contracts::{ContractError, GroupId, JobId, ProviderEndpointId};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

const SCHEDULE_KEY: &str = "work_schedule";
const CADENCE_KEY: &str = "crawl_cadence";
const ENVELOPE_KEY: &str = "connection_envelopes";
/// Automatic scans are found again after a restart by this dedupe key prefix.
const AUTO_SCAN_PREFIX: &str = "auto_crawl:";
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkSchedule {
    pub quiet_hours: QuietHours,
    /// End time for the Pause All switch. `None` means that the switch has no timer.
    pub pause_all_until_utc: Option<i64>,
    pub optional: Option<Pause>,
    /// Keep the connection count at the user's limit instead of tuning it.
    pub fixed_connections: bool,
    pub providers: BTreeMap<ProviderEndpointId, Pause>,
    pub groups: BTreeMap<GroupId, Pause>,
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
    pub endpoint_ids: Vec<ProviderEndpointId>,
}

/// A header scan that has not finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenScan {
    pub job_id: JobId,
    pub group_id: Option<GroupId>,
    pub endpoint_id: Option<ProviderEndpointId>,
    pub automatic: bool,
    pub history: bool,
    pub paused: bool,
}

fn read_setting<T: DeserializeOwned + Default>(
    catalog: &SqliteCatalog,
    key: &str,
) -> Result<T, ContractError> {
    let row: Option<String> = catalog
        .lock()?
        .conn
        .query_row(
            "SELECT effective_value_json FROM settings WHERE key=?1",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?;
    row.map_or_else(
        || Ok(T::default()),
        |json| serde_json::from_str(&json).map_err(persistence),
    )
}

fn write_setting(
    catalog: &SqliteCatalog,
    key: &str,
    value: &impl Serialize,
) -> Result<(), ContractError> {
    let json = serde_json::to_string(value).map_err(persistence)?;
    catalog
        .lock()?
        .conn
        .execute(
            "INSERT INTO settings(key,user_value_json,effective_value_json,updated_at_utc)
             VALUES(?1,?2,?2,unixepoch())
             ON CONFLICT(key) DO UPDATE SET user_value_json=excluded.user_value_json,
                 effective_value_json=excluded.effective_value_json,
                 updated_at_utc=excluded.updated_at_utc",
            params![key, json],
        )
        .map_err(persistence)?;
    Ok(())
}

pub struct ScheduleStore<'a>(pub &'a SqliteCatalog);

impl ScheduleStore<'_> {
    pub fn load(&self) -> Result<WorkSchedule, ContractError> {
        read_setting(self.0, SCHEDULE_KEY)
    }

    pub fn save(&self, schedule: &WorkSchedule) -> Result<(), ContractError> {
        schedule.quiet_hours.validate()?;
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
        let handle = self.0.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT g.group_id, g.group_name,
                        (SELECT json_group_array(endpoint_id ORDER BY endpoint_id) FROM (
                            SELECT endpoint_id FROM numbering_epochs WHERE group_id=g.group_id
                            UNION
                            SELECT endpoint_id FROM newsgroup_directory WHERE group_name=g.group_name))
                 FROM newsgroups g WHERE g.followed=1 ORDER BY g.group_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(persistence)?;
        rows.into_iter()
            .map(|(id, group_name, endpoints)| {
                Ok(FollowedGroup {
                    group_id: GroupId(id),
                    group_name,
                    endpoint_ids: serde_json::from_str::<Vec<i64>>(&endpoints)
                        .map_err(persistence)?
                        .into_iter()
                        .map(ProviderEndpointId)
                        .collect(),
                })
            })
            .collect()
    }

    /// The dedupe key of a group's automatic scan. A group has at most one at a time.
    pub fn auto_scan_key(group_id: GroupId) -> String {
        format!("{AUTO_SCAN_PREFIX}{}", group_id.get())
    }

    /// Unfinished scans, so that recent scans, history and other work can share a provider.
    pub fn open_scans(&self) -> Result<Vec<OpenScan>, ContractError> {
        let handle = self.0.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT j.job_id, CAST(json_extract(j.payload_json,'$.group_id') AS INTEGER),
                        e.endpoint_id,
                        COALESCE(j.dedupe_key,'') GLOB ?1 || '*',
                        COALESCE(json_extract(j.payload_json,'$.direction')='backward',0)
                            OR COALESCE(json_extract(j.payload_json,'$.backfill'),0),
                        j.state='paused'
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
                paused: r.get(5)?,
            })
        })
        .and_then(|rows| rows.collect())
        .map_err(persistence)
    }

    /// Queued work that turns scanned headers into browsable files.
    pub fn waiting_grouping_jobs(&self) -> Result<u64, ContractError> {
        self.0
            .lock()?
            .conn
            .query_row(
                "SELECT COUNT(*) FROM durable_jobs WHERE state='queued' AND kind='grouping_refresh'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(i64::unsigned_abs)
            .map_err(persistence)
    }

    pub fn load_cadence(&self) -> Result<BTreeMap<GroupId, ScanCadence>, ContractError> {
        read_setting(self.0, CADENCE_KEY)
    }

    pub fn save_cadence(
        &self,
        cadence: &BTreeMap<GroupId, ScanCadence>,
    ) -> Result<(), ContractError> {
        write_setting(self.0, CADENCE_KEY, cadence)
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
