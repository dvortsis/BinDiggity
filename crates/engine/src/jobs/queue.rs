//! The download queue as the user arranges it: its order, its pause, and how many downloads run
//! side by side. All of it is durable, so a restart goes on exactly where the queue stood.

use super::schedule::{read_setting, write_setting};
use super::{JobKind, JobState, JobStore, persistence};
use bindiggity_contracts::{ContractError, JobId};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Left out when a settings backup is restored: a restore must not stop or start downloads.
pub(crate) const QUEUE_KEY: &str = "download_queue";
pub const MAX_DOWNLOADS_AT_ONCE: u32 = 16;
/// Waiting downloads in the order in which they start.
pub(super) const QUEUE_ORDER: &str = "priority DESC, coalesce(queue_rank, job_id), job_id";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueSettings {
    /// No download runs. Each keeps its own state, so one that was paused by hand stays paused
    /// when the queue goes on.
    pub paused: bool,
    /// The end of the pause. `None` means until the user resumes.
    pub paused_until_utc: Option<i64>,
    /// How many downloads run side by side. `None` follows the resource profile.
    pub at_once: Option<u32>,
}

impl QueueSettings {
    pub fn is_paused(&self, now_utc: i64) -> bool {
        self.paused && self.paused_until_utc.is_none_or(|until| now_utc < until)
    }
}

/// Where downloads are moved to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuePlace {
    First,
    Last,
    Before(JobId),
}

/// What can be done to many downloads in one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueAction {
    Pause,
    Resume,
    Cancel,
}

fn id_list(ids: &[JobId]) -> String {
    let ids: Vec<_> = ids.iter().map(|id| id.get()).collect();
    serde_json::json!(ids).to_string()
}

impl JobStore<'_> {
    pub fn queue_settings(&self) -> Result<QueueSettings, ContractError> {
        read_setting(self.0, QUEUE_KEY)
    }

    pub fn save_queue_settings(&self, settings: &QueueSettings) -> Result<(), ContractError> {
        if settings
            .at_once
            .is_some_and(|n| !(1..=MAX_DOWNLOADS_AT_ONCE).contains(&n))
        {
            return Err(ContractError::InvalidQuery(format!(
                "downloads at once must be between 1 and {MAX_DOWNLOADS_AT_ONCE}"
            )));
        }
        write_setting(self.0, QUEUE_KEY, settings)
    }

    /// The running downloads in the order of the queue.
    pub fn running_downloads(&self) -> Result<Vec<JobId>, ContractError> {
        let reader = self.0.checkout_reader()?;
        let mut stmt = reader
            .prepare(&format!(
                "SELECT job_id FROM durable_jobs WHERE state='running' AND kind='file_download'
                 ORDER BY {QUEUE_ORDER}"
            ))
            .map_err(persistence)?;
        stmt.query_map([], |r| r.get(0).map(JobId))
            .and_then(|rows| rows.collect())
            .map_err(persistence)
    }

    /// Moves downloads that have not ended, and keeps their order among each other. A download
    /// takes over the priority of its new neighbours where its own does not fit between them.
    /// Returns whether anything changed.
    pub fn move_downloads(&self, ids: &[JobId], place: QueuePlace) -> Result<bool, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let before: Vec<(i64, i64, i64)> = tx
            .prepare(&format!(
                "SELECT job_id, priority, coalesce(queue_rank, job_id) FROM durable_jobs
                 WHERE kind='file_download' AND state IN ('queued','running','paused')
                 ORDER BY {QUEUE_ORDER}"
            ))
            .and_then(|mut stmt| {
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect()
            })
            .map_err(persistence)?;
        let wanted: HashSet<i64> = ids.iter().map(|id| id.get()).collect();
        let (mut moved, rest): (Vec<(i64, i64, i64)>, Vec<_>) = before
            .iter()
            .copied()
            .partition(|job| wanted.contains(&job.0));
        let at = match place {
            QueuePlace::First => 0,
            QueuePlace::Last => rest.len(),
            // The jobs that stay and stand before it. One that has ended meanwhile stood first.
            QueuePlace::Before(id) => {
                before
                    .iter()
                    .position(|job| job.0 == id.get())
                    .map_or(0, |end| {
                        before[..end]
                            .iter()
                            .filter(|job| !wanted.contains(&job.0))
                            .count()
                    })
            }
        };
        let above = at.checked_sub(1).map(|n| rest[n].1);
        let below = rest.get(at).map(|job| job.1);
        for job in &mut moved {
            job.1 = job.1.max(below.unwrap_or(job.1));
            job.1 = job.1.min(above.unwrap_or(job.1));
        }
        let after = [&rest[..at], &moved, &rest[at..]].concat();
        let mut ranks: Vec<_> = before.iter().map(|job| job.2).collect();
        ranks.sort_unstable();
        let before: HashSet<_> = before.into_iter().collect();
        let mut changed = false;
        {
            let mut update = tx
                .prepare("UPDATE durable_jobs SET priority=?2, queue_rank=?3 WHERE job_id=?1")
                .map_err(persistence)?;
            for (job, rank) in after.into_iter().zip(ranks) {
                let job = (job.0, job.1, rank);
                if !before.contains(&job) {
                    update
                        .execute(params![job.0, job.1, job.2])
                        .map_err(persistence)?;
                    changed = true;
                }
            }
        }
        tx.commit().map_err(persistence)?;
        Ok(changed)
    }

    /// Changes many downloads in one step, and returns those that changed.
    pub fn change_all(
        &self,
        ids: &[JobId],
        action: QueueAction,
    ) -> Result<Vec<JobId>, ContractError> {
        let (state, class, from) = match action {
            QueueAction::Pause => (JobState::Paused, None, "'queued','running'"),
            QueueAction::Resume => (JobState::Queued, None, "'paused'"),
            QueueAction::Cancel => (
                JobState::Cancelled,
                Some("user_cancelled"),
                "'queued','running','paused'",
            ),
        };
        let handle = self.0.lock()?;
        let mut stmt = handle
            .conn
            .prepare(&format!(
                "UPDATE durable_jobs SET state=?2, failure_class=coalesce(?3, failure_class),
                     updated_at_utc=unixepoch()
                 WHERE job_id IN (SELECT value FROM json_each(?1)) AND state IN ({from})
                   AND kind IN ('file_download','file_retrieve')
                 RETURNING job_id"
            ))
            .map_err(persistence)?;
        stmt.query_map(params![id_list(ids), state.as_str(), class], |r| {
            r.get(0).map(JobId)
        })
        .and_then(|rows| rows.collect())
        .map_err(persistence)
    }

    /// Takes downloads that do not run or wait off the list: these, or without a selection all
    /// in these states. A paused one counts as cancelled from then on. Everything on the disk
    /// stays. Returns how many there were.
    pub fn clear(
        &self,
        ids: Option<&[JobId]>,
        states: &[JobState],
    ) -> Result<usize, ContractError> {
        let states: Vec<_> = states
            .iter()
            .filter(|state| {
                matches!(
                    state,
                    JobState::Succeeded | JobState::Failed | JobState::Cancelled | JobState::Paused
                )
            })
            .map(|state| format!("'{}'", state.as_str()))
            .collect();
        let kinds = [JobKind::FileDownload, JobKind::FileRetrieve]
            .map(|kind| format!("'{}'", kind.as_str()))
            .join(",");
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let cleared = tx
            .execute(
                &format!(
                    "UPDATE durable_jobs SET cleared=1,
                         state=CASE state WHEN 'paused' THEN 'cancelled' ELSE state END
                     WHERE cleared=0 AND kind IN ({kinds}) AND state IN ({})
                       AND (?1 IS NULL OR job_id IN (SELECT value FROM json_each(?1)))",
                    states.join(",")
                ),
                [ids.map(id_list)],
            )
            .map_err(persistence)?;
        if cleared > 0 {
            tx.execute(
                "DELETE FROM durable_jobs WHERE cleared=1
                 AND job_id < (SELECT max(job_id) FROM durable_jobs)",
                [],
            )
            .map_err(persistence)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(cleared)
    }
}
