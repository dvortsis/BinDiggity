//! Durable crash-resilient job queue backed by `durable_jobs` (`migrations/0002_durable_jobs.sql`).

pub mod coordinator;
pub mod crawl;
pub use crawl::{parse_binary_subject, parse_rfc5322_date_utc as parse_rfc5322_date};
#[cfg(test)]
mod tests;

use crate::catalog::SqliteCatalog;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use schmooze_contracts::{ContractError, FailureClass, JobId};
use serde::{Deserialize, Serialize};

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    HeaderCrawl,
    FileRetrieve,
    FileDownload,
    GroupingRefresh,
}

impl JobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HeaderCrawl => "header_crawl",
            Self::FileRetrieve => "file_retrieve",
            Self::FileDownload => "file_download",
            Self::GroupingRefresh => "grouping_refresh",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ContractError> {
        match s {
            "header_crawl" => Ok(Self::HeaderCrawl),
            "file_retrieve" => Ok(Self::FileRetrieve),
            "file_download" => Ok(Self::FileDownload),
            "grouping_refresh" => Ok(Self::GroupingRefresh),
            other => Err(persistence(format!("unknown job kind {other}"))),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ContractError> {
        match s {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "paused" => Ok(Self::Paused),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(persistence(format!("unknown job state {other}"))),
        }
    }
}

fn failure_class_str(fc: FailureClass) -> &'static str {
    match fc {
        FailureClass::TransientRemote => "transient_remote",
        FailureClass::SourceAbsent => "source_absent",
        FailureClass::UserOrConfigAction => "user_or_config_action",
        FailureClass::ResourcePressure => "resource_pressure",
        FailureClass::UnsupportedOrAmbiguous => "unsupported_or_ambiguous",
        FailureClass::IntegrityOrSecurity => "integrity_or_security",
        FailureClass::InternalPersistence => "internal_persistence",
        FailureClass::UserCancelled => "user_cancelled",
    }
}

fn parse_failure_class(s: &str) -> Result<FailureClass, ContractError> {
    match s {
        "transient_remote" => Ok(FailureClass::TransientRemote),
        "source_absent" => Ok(FailureClass::SourceAbsent),
        "user_or_config_action" => Ok(FailureClass::UserOrConfigAction),
        "resource_pressure" => Ok(FailureClass::ResourcePressure),
        "unsupported_or_ambiguous" => Ok(FailureClass::UnsupportedOrAmbiguous),
        "integrity_or_security" => Ok(FailureClass::IntegrityOrSecurity),
        "internal_persistence" => Ok(FailureClass::InternalPersistence),
        "user_cancelled" => Ok(FailureClass::UserCancelled),
        other => Err(persistence(format!("unknown failure_class {other}"))),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableJob {
    pub job_id: JobId,
    pub kind: JobKind,
    pub state: JobState,
    pub payload_json: String,
    pub dedupe_key: Option<String>,
    pub attempts: i64,
    pub max_attempts: i64,
    pub failure_class: Option<FailureClass>,
    pub last_error: Option<String>,
    pub progress_done: i64,
    pub progress_total: Option<i64>,
    pub created_at_utc: i64,
    pub updated_at_utc: i64,
}

fn read_job_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<DurableJob> {
    let kind_s: String = r.get(1)?;
    let state_s: String = r.get(2)?;
    let fc_s: Option<String> = r.get(7)?;
    let kind = JobKind::parse(&kind_s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let state = JobState::parse(&state_s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let failure_class = fc_s
        .as_deref()
        .map(parse_failure_class)
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e))
        })?;
    let raw_id: i64 = r.get(0)?;
    let job_id = JobId::new(raw_id).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            Box::new(persistence("invalid job_id")),
        )
    })?;
    Ok(DurableJob {
        job_id,
        kind,
        state,
        payload_json: r.get(3)?,
        dedupe_key: r.get(4)?,
        attempts: r.get(5)?,
        max_attempts: r.get(6)?,
        failure_class,
        last_error: r.get(8)?,
        progress_done: r.get(9)?,
        progress_total: r.get(10)?,
        created_at_utc: r.get(11)?,
        updated_at_utc: r.get(12)?,
    })
}

const JOB_SELECT_COLS: &str = "job_id,kind,state,payload_json,dedupe_key,attempts,max_attempts,failure_class,last_error,progress_done,progress_total,created_at_utc,updated_at_utc";

pub struct JobStore<'a>(pub &'a SqliteCatalog);

impl<'a> JobStore<'a> {
    pub fn enqueue(
        &self,
        kind: JobKind,
        payload_json: &str,
        dedupe_key: Option<&str>,
        max_attempts: i64,
    ) -> Result<JobId, ContractError> {
        if max_attempts < 1 {
            return Err(persistence("max_attempts must be >= 1"));
        }
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        if let Some(key) = dedupe_key
            && let Some(existing) = tx
                .query_row(
                    "SELECT job_id FROM durable_jobs
                     WHERE dedupe_key=?1 AND state IN ('queued','running','paused') LIMIT 1",
                    [key],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(persistence)?
        {
            return JobId::new(existing).ok_or_else(|| persistence("invalid job_id"));
        }
        tx.execute(
            "INSERT INTO durable_jobs(kind,state,payload_json,dedupe_key,attempts,max_attempts,progress_done,created_at_utc,updated_at_utc)
             VALUES(?1,'queued',?2,?3,0,?4,0,unixepoch(),unixepoch())",
            params![kind.as_str(), payload_json, dedupe_key, max_attempts],
        )
        .map_err(persistence)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(persistence)?;
        JobId::new(id).ok_or_else(|| persistence("invalid job_id"))
    }

    /// Recovers crashed `running` jobs on startup (`requeue` if attempts remain, else `failed`).
    pub fn reconcile_interrupted_jobs(&self) -> Result<usize, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let requeued = tx
            .execute(
                "UPDATE durable_jobs
                 SET state='queued', failure_class='internal_persistence',
                     last_error='interrupted before completion', updated_at_utc=unixepoch()
                 WHERE state='running' AND attempts < max_attempts",
                [],
            )
            .map_err(persistence)?;
        let exhausted = tx
            .execute(
                "UPDATE durable_jobs
                 SET state='failed', failure_class='internal_persistence',
                     last_error='interrupted after max attempts', updated_at_utc=unixepoch()
                 WHERE state='running' AND attempts >= max_attempts",
                [],
            )
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(requeued + exhausted)
    }

    pub fn claim_next(&self) -> Result<Option<DurableJob>, ContractError> {
        self.claim_next_matching(None)
    }

    pub fn claim_next_of_kind(&self, kind: JobKind) -> Result<Option<DurableJob>, ContractError> {
        self.claim_next_in_kinds(&[kind])
    }

    pub fn claim_next_in_kinds(
        &self,
        kinds: &[JobKind],
    ) -> Result<Option<DurableJob>, ContractError> {
        if kinds.is_empty() {
            return Ok(None);
        }
        self.claim_next_matching(Some(kinds))
    }

    fn claim_next_matching(
        &self,
        kinds: Option<&[JobKind]>,
    ) -> Result<Option<DurableJob>, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut names: Vec<_> = kinds
            .unwrap_or_default()
            .iter()
            .map(|kind| kind.as_str())
            .collect();
        let mut sql = String::from("SELECT job_id FROM durable_jobs WHERE state='queued'");
        names.sort_unstable();
        names.dedup();
        if !names.is_empty() {
            sql.push_str(&format!(
                " AND kind IN ({})",
                vec!["?"; names.len()].join(",")
            ));
        }
        sql.push_str(" ORDER BY job_id LIMIT 1");
        let next_id: Option<i64> = tx
            .query_row(&sql, rusqlite::params_from_iter(names), |row| row.get(0))
            .optional()
            .map_err(persistence)?;
        let Some(job_id) = next_id else {
            return Ok(None);
        };
        tx.execute(
            "UPDATE durable_jobs
             SET state='running', attempts=attempts+1, updated_at_utc=unixepoch()
             WHERE job_id=?1 AND state='queued'",
            [job_id],
        )
        .map_err(persistence)?;
        let job = tx
            .query_row(
                &format!("SELECT {JOB_SELECT_COLS} FROM durable_jobs WHERE job_id=?1"),
                [job_id],
                read_job_row,
            )
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(Some(job))
    }

    pub fn update_progress(
        &self,
        job_id: JobId,
        done: i64,
        total: Option<i64>,
    ) -> Result<(), ContractError> {
        if done < 0 || total.is_some_and(|t| t < 0) {
            return Err(persistence("progress values must be non-negative"));
        }
        self.0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET progress_done=?2, progress_total=?3, updated_at_utc=unixepoch() WHERE job_id=?1",
                params![job_id.get(), done, total],
            )
            .map_err(persistence)?;
        Ok(())
    }

    pub fn pause(&self, job_id: JobId) -> Result<bool, ContractError> {
        let changed = self
            .0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET state='paused', updated_at_utc=unixepoch()
                 WHERE job_id=?1 AND state IN ('queued','running')",
                [job_id.get()],
            )
            .map_err(persistence)?;
        Ok(changed > 0)
    }

    pub fn resume(&self, job_id: JobId) -> Result<bool, ContractError> {
        let changed = self
            .0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET state='queued', updated_at_utc=unixepoch()
                 WHERE job_id=?1 AND state='paused'",
                [job_id.get()],
            )
            .map_err(persistence)?;
        Ok(changed > 0)
    }

    pub fn cancel(&self, job_id: JobId) -> Result<bool, ContractError> {
        let changed = self
            .0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET state='cancelled', failure_class='user_cancelled', updated_at_utc=unixepoch()
                 WHERE job_id=?1 AND state IN ('queued','running','paused')",
                [job_id.get()],
            )
            .map_err(persistence)?;
        Ok(changed > 0)
    }

    pub fn complete(&self, job_id: JobId) -> Result<bool, ContractError> {
        let changed = self
            .0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET state='succeeded', updated_at_utc=unixepoch()
                 WHERE job_id=?1 AND state='running'",
                [job_id.get()],
            )
            .map_err(persistence)?;
        Ok(changed > 0)
    }

    pub fn fail(
        &self,
        job_id: JobId,
        class: FailureClass,
        message: &str,
    ) -> Result<JobState, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let row: Option<(String, i64, i64)> = tx
            .query_row(
                "SELECT state,attempts,max_attempts FROM durable_jobs WHERE job_id=?1",
                [job_id.get()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persistence)?;
        let Some((state_s, attempts, max_attempts)) = row else {
            return Err(persistence(format!("unknown job_id {}", job_id.get())));
        };
        let current_state = JobState::parse(&state_s)?;
        if current_state != JobState::Running {
            return Ok(current_state);
        }
        let next_state = if class == FailureClass::TransientRemote && attempts < max_attempts {
            JobState::Queued
        } else {
            JobState::Failed
        };
        let changed = tx
            .execute(
                "UPDATE durable_jobs
                 SET state=?2, failure_class=?3, last_error=?4, updated_at_utc=unixepoch()
                 WHERE job_id=?1 AND state='running'",
                params![
                    job_id.get(),
                    next_state.as_str(),
                    failure_class_str(class),
                    message
                ],
            )
            .map_err(persistence)?;
        if changed != 1 {
            return Err(persistence(format!(
                "job {} state changed before fail update",
                job_id.get()
            )));
        }
        tx.commit().map_err(persistence)?;
        Ok(next_state)
    }

    pub fn get(&self, job_id: JobId) -> Result<Option<DurableJob>, ContractError> {
        self.0
            .lock()?
            .conn
            .query_row(
                &format!("SELECT {JOB_SELECT_COLS} FROM durable_jobs WHERE job_id=?1"),
                [job_id.get()],
                read_job_row,
            )
            .optional()
            .map_err(persistence)
    }

    pub fn list(&self) -> Result<Vec<DurableJob>, ContractError> {
        let handle = self.0.lock()?;
        let mut stmt = handle
            .conn
            .prepare(&format!(
                "SELECT {JOB_SELECT_COLS} FROM durable_jobs ORDER BY job_id"
            ))
            .map_err(persistence)?;
        let rows = stmt.query_map([], read_job_row).map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(persistence)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
#[test]
fn multi_kind_claim_preserves_queue_order_and_ignores_other_kinds() {
    let dir = crate::catalog::test_support::unique_temp_dir("multi_claim");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&catalog);
    let crawl = store.enqueue(JobKind::HeaderCrawl, "{}", None, 1).unwrap();
    let download = store.enqueue(JobKind::FileDownload, "{}", None, 1).unwrap();
    let retrieve = store.enqueue(JobKind::FileRetrieve, "{}", None, 1).unwrap();
    let kinds = [
        JobKind::FileRetrieve,
        JobKind::FileDownload,
        JobKind::FileRetrieve,
    ];
    assert!(store.claim_next_in_kinds(&[]).unwrap().is_none());
    for id in [download, retrieve] {
        let job = store.claim_next_in_kinds(&kinds).unwrap().unwrap();
        assert_eq!(
            (job.job_id, job.state, job.attempts),
            (id, JobState::Running, 1)
        );
    }
    assert!(store.claim_next_in_kinds(&kinds).unwrap().is_none());
    assert_eq!(store.claim_next().unwrap().unwrap().job_id, crawl);
    drop(catalog);
    std::fs::remove_dir_all(dir).unwrap();
}
