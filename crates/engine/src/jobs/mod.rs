//! Durable crash-resilient job queue backed by `durable_jobs` (`migrations/0002_durable_jobs.sql`).

pub mod adaptive;
pub mod coordinator;
pub mod crawl;
pub(crate) mod date_search;
pub mod group_crawl;
pub(crate) mod header_text;
pub mod numbering;
pub mod queue;
pub mod schedule;
pub use crawl::{parse_binary_subject, parse_rfc5322_date_utc as parse_rfc5322_date};
#[cfg(test)]
mod tests;

use crate::catalog::{SqliteCatalog, posted_bytes};
use bindiggity_contracts::{ContractError, FailureClass, FileId, JobId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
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
    /// Jobs with a higher priority start first. New jobs have 0.
    pub priority: i64,
    /// Downloads of the same priority start in this order, the lowest first.
    pub queue_rank: i64,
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
        priority: r.get(13)?,
        queue_rank: r.get(14)?,
    })
}

const JOB_SELECT_COLS: &str = "job_id,kind,state,payload_json,dedupe_key,attempts,max_attempts,failure_class,last_error,progress_done,progress_total,created_at_utc,updated_at_utc,priority,coalesce(queue_rank,job_id)";

pub struct JobStore<'a>(pub &'a SqliteCatalog);

fn validate_job_target(
    db: &rusqlite::Connection,
    kind: JobKind,
    payload: &str,
) -> Result<(), ContractError> {
    let (key, sql) = match kind {
        JobKind::FileRetrieve | JobKind::FileDownload => (
            "file_id",
            "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?)",
        ),
        JobKind::HeaderCrawl => (
            "group_id",
            "SELECT EXISTS(SELECT 1 FROM newsgroups WHERE group_id=?)",
        ),
        JobKind::GroupingRefresh => return Ok(()),
    };
    let data: serde_json::Value =
        serde_json::from_str(payload).map_err(|e| ContractError::InvalidQuery(e.to_string()))?;
    if kind == JobKind::HeaderCrawl && data.get(key).is_none() {
        return Ok(());
    }
    let id = data[key]
        .as_i64()
        .or_else(|| data[key].as_str()?.parse().ok())
        .ok_or_else(|| ContractError::InvalidQuery(format!("missing or invalid {key}")))?;
    if !db
        .query_row(sql, [id], |r| r.get::<_, bool>(0))
        .map_err(persistence)?
    {
        return Err(ContractError::InvalidQuery(format!("unknown {key} {id}")));
    }
    Ok(())
}

/// About how much a download will fetch, so that the queue can tell how much waits. The first
/// part of the file has the exact size.
fn size_to_expect(db: &Connection, payload_json: &str) -> Result<Option<i64>, ContractError> {
    let found: Option<(i64, Option<i64>)> = db
        .query_row(
            "SELECT file_id,known_bytes FROM files WHERE file_id=CAST(?1->>'file_id' AS INTEGER)",
            [payload_json],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(persistence)?;
    let Some((id, known)) = found else {
        return Ok(None);
    };
    let size = match (known, FileId::new(id)) {
        (None, Some(id)) => posted_bytes(db, id)?,
        _ => known,
    };
    Ok(size.filter(|&bytes| bytes > 0))
}

/// Queues a job, or finds the unfinished one with the same key.
fn insert_job(
    db: &rusqlite::Connection,
    kind: JobKind,
    payload_json: &str,
    dedupe_key: Option<&str>,
    max_attempts: i64,
    priority: i64,
) -> Result<JobId, ContractError> {
    validate_job_target(db, kind, payload_json)?;
    if let Some(key) = dedupe_key
        && let Some(existing) = db
            .prepare_cached(
                "SELECT job_id FROM durable_jobs
                 WHERE dedupe_key=?1 AND state IN ('queued','running','paused') LIMIT 1",
            )
            .and_then(|mut stmt| stmt.query_row([key], |r| r.get::<_, i64>(0)).optional())
            .map_err(persistence)?
    {
        return JobId::new(existing).ok_or_else(|| persistence("invalid job_id"));
    }
    let total = if kind == JobKind::FileDownload {
        size_to_expect(db, payload_json)?
    } else {
        None
    };
    db.prepare_cached(
        "INSERT INTO durable_jobs(kind,state,payload_json,dedupe_key,attempts,max_attempts,progress_done,created_at_utc,updated_at_utc,priority,progress_total)
         VALUES(?1,'queued',?2,?3,0,?4,0,unixepoch(),unixepoch(),?5,?6)",
    )
    .and_then(|mut stmt| {
        stmt.execute(params![
            kind.as_str(),
            payload_json,
            dedupe_key,
            max_attempts,
            priority,
            total
        ])
    })
    .map_err(persistence)?;
    JobId::new(db.last_insert_rowid()).ok_or_else(|| persistence("invalid job_id"))
}

impl<'a> JobStore<'a> {
    pub fn enqueue(
        &self,
        kind: JobKind,
        payload_json: &str,
        dedupe_key: Option<&str>,
        max_attempts: i64,
    ) -> Result<JobId, ContractError> {
        self.enqueue_with_priority(kind, payload_json, dedupe_key, max_attempts, 0)
    }

    pub fn enqueue_with_priority(
        &self,
        kind: JobKind,
        payload_json: &str,
        dedupe_key: Option<&str>,
        max_attempts: i64,
        priority: i64,
    ) -> Result<JobId, ContractError> {
        if max_attempts < 1 {
            return Err(persistence("max_attempts must be >= 1"));
        }
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let id = insert_job(&tx, kind, payload_json, dedupe_key, max_attempts, priority)?;
        tx.commit().map_err(persistence)?;
        Ok(id)
    }

    /// Queues downloads, given by dedupe key and payload, in one write. A file that is queued
    /// already keeps its job. One that is gone from the catalog is left out.
    pub fn enqueue_downloads(
        &self,
        downloads: &[(String, String)],
        priority: i64,
    ) -> Result<Vec<DurableJob>, ContractError> {
        if downloads.is_empty() {
            return Ok(Vec::new());
        }
        let ids = {
            let mut handle = self.0.lock()?;
            let tx = handle
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(persistence)?;
            let mut ids = Vec::with_capacity(downloads.len());
            for (key, payload) in downloads {
                let kind = JobKind::FileDownload;
                match insert_job(&tx, kind, payload, Some(key), 3, priority) {
                    Ok(id) => ids.push(id),
                    Err(ContractError::InvalidQuery(_)) => {}
                    Err(err) => return Err(err),
                }
            }
            tx.commit().map_err(persistence)?;
            ids
        };
        let mut jobs = Vec::with_capacity(ids.len());
        for id in ids {
            jobs.extend(self.get(id)?);
        }
        Ok(jobs)
    }

    /// Recovers crashed `running` jobs on startup (`requeue` if attempts remain, else `failed`).
    ///
    /// Also drops every crawl lease: the instance lock leaves no other process
    /// that could hold one, and a restarted crawl must not pass over the ranges
    /// its predecessor was fetching. Call this before any crawl starts.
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
                     last_error='BinDiggity ended unexpectedly several times while this was running. Retry it to go on.', updated_at_utc=unixepoch()
                 WHERE state='running' AND attempts >= max_attempts",
                [],
            )
            .map_err(persistence)?;
        tx.execute("DELETE FROM crawl_range_leases", [])
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(requeued + exhausted)
    }

    pub fn claim_next(&self) -> Result<Option<DurableJob>, ContractError> {
        self.claim_next_matching(None, &[], None)
    }

    pub fn claim_next_of_kind(&self, kind: JobKind) -> Result<Option<DurableJob>, ContractError> {
        self.claim_next_in_kinds(&[kind])
    }

    pub fn claim_next_in_kinds(
        &self,
        kinds: &[JobKind],
    ) -> Result<Option<DurableJob>, ContractError> {
        self.claim_next_excluding(kinds, &[])
    }

    /// Like [`Self::claim_next_in_kinds`], but passes over jobs in `busy`. A job
    /// that was paused and resumed can be queued while its last run winds down.
    pub fn claim_next_excluding(
        &self,
        kinds: &[JobKind],
        busy: &[JobId],
    ) -> Result<Option<DurableJob>, ContractError> {
        if kinds.is_empty() {
            return Ok(None);
        }
        self.claim_next_matching(Some(kinds), busy, None)
    }

    /// Apply the worker's group limit in the same transaction as the claim.
    pub fn claim_with_crawl_limit(
        &self,
        kinds: &[JobKind],
        busy: &[JobId],
        places: usize,
    ) -> Result<Option<DurableJob>, ContractError> {
        if kinds.is_empty() {
            return Ok(None);
        }
        self.claim_next_matching(Some(kinds), busy, Some(places))
    }

    fn claim_next_matching(
        &self,
        kinds: Option<&[JobKind]>,
        busy: &[JobId],
        places: Option<usize>,
    ) -> Result<Option<DurableJob>, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let busy_set: std::collections::HashSet<JobId> = busy.iter().copied().collect();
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
        // Only the first eligible crawl competes against other kinds on its own priority.
        if kinds.is_none_or(|k| k.contains(&JobKind::HeaderCrawl)) {
            let (first, _) = group_crawl::first_in_order(&tx, busy, places)?;
            sql.push_str(" AND (kind != 'header_crawl'");
            if let Some(id) = first {
                sql.push_str(&format!(" OR job_id = {}", id.get()));
            }
            sql.push(')');
        }
        sql.push_str(&format!(
            " ORDER BY {} LIMIT 64 OFFSET ?",
            queue::QUEUE_ORDER
        ));
        let mut stmt = tx.prepare(&sql).map_err(persistence)?;
        let mut offset: i64 = 0;
        let next: Option<i64> = loop {
            let mut params: Vec<rusqlite::types::Value> = names
                .iter()
                .map(|s| rusqlite::types::Value::Text((*s).to_owned()))
                .collect();
            params.push(rusqlite::types::Value::Integer(offset));
            let batch: Vec<i64> = stmt
                .query_map(rusqlite::params_from_iter(params), |row| row.get(0))
                .and_then(Iterator::collect)
                .map_err(persistence)?;
            if let Some(&id) = batch.iter().find(|&&id| !busy_set.contains(&JobId(id))) {
                break Some(id);
            }
            if batch.len() < 64 {
                break None;
            }
            offset = offset.saturating_add(64);
        };
        drop(stmt);
        let Some(job_id) = next else {
            return Ok(None);
        };
        tx.execute(
            "UPDATE durable_jobs
             SET state='running', attempts=attempts+1, failure_class=NULL, last_error=NULL,
                 updated_at_utc=unixepoch()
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

    /// Without a `total`, the one from before stays.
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
                "UPDATE durable_jobs SET progress_done=?2, progress_total=coalesce(?3,progress_total), updated_at_utc=unixepoch() WHERE job_id=?1",
                params![job_id.get(), done, total],
            )
            .map_err(persistence)?;
        Ok(())
    }

    /// Changes the place of a waiting job in the queue. Running jobs are not interrupted.
    pub fn set_priority(&self, job_id: JobId, priority: i64) -> Result<bool, ContractError> {
        self.0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET priority=?2, updated_at_utc=unixepoch()
                 WHERE job_id=?1 AND state IN ('queued','paused')",
                params![job_id.get(), priority],
            )
            .map(|n| n > 0)
            .map_err(persistence)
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

    pub fn retry(&self, job_id: JobId) -> Result<bool, ContractError> {
        let mut h = self.0.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let target:Option<(String,String)>=tx.query_row("SELECT kind,payload_json FROM durable_jobs WHERE job_id=? AND state IN ('failed','cancelled')",[job_id.get()],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(persistence)?;
        let Some((kind, payload)) = target else {
            return Ok(false);
        };
        let kind = JobKind::parse(&kind)?;
        if matches!(kind, JobKind::FileDownload | JobKind::FileRetrieve) {
            let floor: String = tx.query_row(
                "SELECT effective_value_json FROM settings WHERE key='legacy_file_job_retry_floor'",[],|r| r.get(0)
            ).map_err(persistence)?;
            if job_id.get() <= floor.parse::<i64>().map_err(persistence)? {
                return Err(ContractError::InvalidQuery(
                    "legacy download job cannot be retried after upgrade; re-queue from Browse"
                        .into(),
                ));
            }
        }
        if kind == JobKind::HeaderCrawl {
            let data: serde_json::Value = serde_json::from_str(&payload)
                .map_err(|e| ContractError::InvalidQuery(e.to_string()))?;
            let id = |key: &str| {
                data[key]
                    .as_i64()
                    .or_else(|| data[key].as_str()?.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| ContractError::InvalidQuery(format!("missing or invalid {key}")))
            };
            let group = id("group_id")?;
            let name = data["group_name"]
                .as_str()
                .ok_or_else(|| ContractError::InvalidQuery("missing group_name".into()))?;
            let epoch = data
                .get("epoch_id")
                .filter(|v| !v.is_null())
                .map(|_| id("epoch_id"))
                .transpose()?;
            let valid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM newsgroups WHERE group_id=?1 AND group_name=?2
                AND (?3 IS NULL OR EXISTS(SELECT 1 FROM numbering_epochs WHERE epoch_id=?3 AND group_id=?1 AND status='active')))",
                rusqlite::params![group,name,epoch],|r|r.get(0)).map_err(persistence)?;
            if !valid {
                return Err(ContractError::InvalidQuery(
                    "crawl target is no longer active".into(),
                ));
            }
        } else {
            validate_job_target(&tx, kind, &payload)?;
        }
        // A failed download goes on from its finished parts. A cancelled one gave them up.
        let changed=tx.execute("UPDATE durable_jobs SET state='queued', cleared=0, attempts=0, failure_class=NULL,
            last_error=NULL, progress_done=iif(kind='file_download' AND state='failed',progress_done,0), updated_at_utc=unixepoch()
            WHERE job_id=? AND NOT EXISTS (
                SELECT 1 FROM durable_jobs active WHERE active.dedupe_key=durable_jobs.dedupe_key AND active.state IN ('queued','running','paused'))",
            [job_id.get()]).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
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

    /// Completes the running job together with its final figures, so that nobody sees an ended
    /// job with the figures of its start. `size` is the real one, if it is known. A crawl that
    /// found everything on record already keeps its 0 of 0.
    pub fn complete_in_full(
        &self,
        job_id: JobId,
        size: Option<i64>,
    ) -> Result<bool, ContractError> {
        self.0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET state='succeeded', updated_at_utc=unixepoch(),
                     progress_done=CASE WHEN ?2>0 THEN ?2
                         WHEN progress_total>0 THEN max(progress_done,progress_total)
                         WHEN progress_total=0 AND kind='header_crawl' THEN progress_done ELSE 1 END,
                     progress_total=CASE WHEN ?2>0 THEN ?2
                         WHEN progress_total>0 OR progress_total=0 AND kind='header_crawl'
                         THEN progress_total ELSE 1 END
                 WHERE job_id=?1 AND state='running'",
                params![job_id.get(), size],
            )
            .map(|n| n > 0)
            .map_err(persistence)
    }

    /// The running job made durable progress, so earlier failures no longer count
    /// against it. A crawl of days may survive any number of separate outages.
    pub fn restart_attempts(&self, job_id: JobId) -> Result<(), ContractError> {
        self.0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET attempts=1 WHERE job_id=?1 AND state='running' AND attempts>1",
                [job_id.get()],
            )
            .map_err(persistence)?;
        Ok(())
    }

    /// Puts a running job back in the queue without counting the attempt. `trouble` is what
    /// the provider did, for a job that waits until that is over.
    pub fn requeue(&self, job_id: JobId, trouble: Option<&str>) -> Result<bool, ContractError> {
        self.0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs
                 SET state='queued', attempts=max(attempts-1,0), updated_at_utc=unixepoch(),
                     failure_class=iif(?2 IS NULL, failure_class, 'transient_remote'),
                     last_error=coalesce(?2, last_error)
                 WHERE job_id=?1 AND state='running'",
                params![job_id.get(), trouble],
            )
            .map(|n| n > 0)
            .map_err(persistence)
    }

    /// Queues the crawls and downloads again that an earlier version gave up because of the
    /// provider, unless a later job has the same target.
    pub fn retry_unreachable(&self) -> Result<Vec<JobId>, ContractError> {
        let mut seen = std::collections::HashSet::new();
        let mut again = Vec::new();
        for job in self.list()?.into_iter().rev() {
            let key = match job.kind {
                JobKind::HeaderCrawl => "epoch_id",
                JobKind::FileDownload => "file_id",
                _ => continue,
            };
            let payload: serde_json::Value =
                serde_json::from_str(&job.payload_json).unwrap_or_default();
            let target = payload[key].to_string();
            if seen.insert((key, target.trim_matches('"').to_owned()))
                && job.state == JobState::Failed
                && job.failure_class == Some(FailureClass::TransientRemote)
            {
                again.push(job.job_id);
            }
        }
        again.reverse();
        again.retain(|&id| {
            self.retry(id).unwrap_or_else(|err| {
                tracing::info!(job_id = %id, error = %err, "not queued again");
                false
            })
        });
        Ok(again)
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
            .checkout_reader()?
            .query_row(
                &format!("SELECT {JOB_SELECT_COLS} FROM durable_jobs WHERE job_id=?1"),
                [job_id.get()],
                read_job_row,
            )
            .optional()
            .map_err(persistence)
    }

    /// Hide terminal transfers without changing their outcome, files or IDs.
    pub fn auto_clear_downloads(
        &self,
        states: &[JobState],
        older_than_utc: Option<i64>,
    ) -> Result<usize, ContractError> {
        let selected = |state: JobState| states.contains(&state).then_some(state.as_str());
        self.0
            .lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET cleared=1 WHERE cleared=0
             AND kind IN ('file_download','file_retrieve') AND state IN (?1,?2,?3)
             AND (?4 IS NULL OR updated_at_utc <= ?4)",
                params![
                    selected(JobState::Succeeded),
                    selected(JobState::Cancelled),
                    selected(JobState::Failed),
                    older_than_utc
                ],
            )
            .map_err(persistence)
    }

    /// All jobs except those that the user took off the list.
    pub fn list(&self) -> Result<Vec<DurableJob>, ContractError> {
        self.list_where("cleared=0")
    }

    pub fn list_downloads(&self) -> Result<Vec<DurableJob>, ContractError> {
        self.list_where("cleared=0 AND kind='file_download'")
    }

    /// Jobs that wait, run or are paused.
    pub fn list_unfinished(&self) -> Result<Vec<DurableJob>, ContractError> {
        self.list_where("cleared=0 AND state IN ('queued','running','paused')")
    }

    fn list_where(&self, condition: &str) -> Result<Vec<DurableJob>, ContractError> {
        let handle = self.0.checkout_reader()?;
        let mut stmt = handle
            .prepare(&format!(
                "SELECT {JOB_SELECT_COLS} FROM durable_jobs WHERE {condition} ORDER BY job_id"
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
fn auto_clear_downloads_only_hides_requested_terminal_transfers() {
    use JobState::*;
    let dir = crate::catalog::test_support::unique_temp_dir("clear_downloads");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&catalog);
    crate::catalog::test_support::seed_epoch(&catalog);
    catalog
        .ingest_batch(&crate::catalog::generate_synthetic_corpus(1, 1))
        .unwrap();
    for (kind, state) in [
        (JobKind::HeaderCrawl, Succeeded),
        (JobKind::FileDownload, Queued),
        (JobKind::FileDownload, Paused),
        (JobKind::FileRetrieve, Running),
        (JobKind::FileRetrieve, Cancelled),
        (JobKind::FileDownload, Succeeded),
        (JobKind::FileDownload, Failed),
    ] {
        let id = store.enqueue(kind, r#"{"file_id":1}"#, None, 1).unwrap();
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE durable_jobs SET state=?1, updated_at_utc=10 WHERE job_id=?2",
                params![state.as_str(), id.get()],
            )
            .unwrap();
    }
    let states = [Queued, Running, Paused, Succeeded, Cancelled];
    assert_eq!(store.auto_clear_downloads(&states, Some(9)).unwrap(), 0);
    assert_eq!(store.auto_clear_downloads(&states, Some(10)).unwrap(), 2);
    assert_eq!(store.auto_clear_downloads(&[Failed], None).unwrap(), 1);
    assert_eq!(store.list().unwrap().len(), 4);
    drop(catalog);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(test)]
#[test]
fn auto_clear_downloads_retry_restores_visibility_before_and_after_claim() {
    let dir = crate::catalog::test_support::unique_temp_dir("clear_retry");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&catalog);
    crate::catalog::test_support::seed_epoch(&catalog);
    catalog
        .ingest_batch(&crate::catalog::generate_synthetic_corpus(1, 1))
        .unwrap();
    let id = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":1}"#, None, 1)
        .unwrap();
    assert!(store.cancel(id).unwrap());
    assert_eq!(
        store
            .auto_clear_downloads(&[JobState::Cancelled], None)
            .unwrap(),
        1
    );
    assert!(store.list_downloads().unwrap().is_empty());
    assert!(store.retry(id).unwrap());
    for state in [JobState::Queued, JobState::Running] {
        if state == JobState::Running {
            assert_eq!(store.claim_next().unwrap().unwrap().job_id, id);
        }
        for jobs in [store.list().unwrap(), store.list_downloads().unwrap()] {
            assert_eq!(jobs.len(), 1);
            assert_eq!((jobs[0].job_id, jobs[0].state), (id, state));
        }
    }
    drop(catalog);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(test)]
#[test]
fn multi_kind_claim_preserves_queue_order_and_ignores_other_kinds() {
    let dir = crate::catalog::test_support::unique_temp_dir("multi_claim");
    let catalog = SqliteCatalog::open(&dir).unwrap();
    let store = JobStore(&catalog);
    crate::catalog::test_support::seed_epoch(&catalog);
    catalog
        .ingest_batch(&crate::catalog::generate_synthetic_corpus(1, 1))
        .unwrap();
    let crawl = store.enqueue(JobKind::HeaderCrawl, "{}", None, 1).unwrap();
    let download = store
        .enqueue(JobKind::FileDownload, r#"{"file_id":1}"#, None, 1)
        .unwrap();
    let retrieve = store
        .enqueue(JobKind::FileRetrieve, r#"{"file_id":1}"#, None, 1)
        .unwrap();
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
