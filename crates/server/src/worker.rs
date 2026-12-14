//! Background durable-job execution runner (`GroupingRefresh` and future pool-backed tasks).

use crate::sse::EventBus;
use schmooze_contracts::{ContentType, FailureClass, JobId};
use schmooze_engine::catalog::SqliteCatalog;
use schmooze_engine::jobs::{DurableJob, JobKind, JobState, JobStore};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Deserialize)]
struct GroupingRefreshPayload {
    #[serde(default = "default_content_type")]
    content_type: ContentType,
    #[serde(default = "default_block_cap")]
    block_cap: usize,
}

fn default_content_type() -> ContentType {
    ContentType::Photos
}

fn default_block_cap() -> usize {
    500
}

pub struct JobRunner {
    catalog: Arc<SqliteCatalog>,
    events: Arc<EventBus>,
    notify: Notify,
    cancels: Mutex<HashMap<JobId, Arc<AtomicBool>>>,
}

impl JobRunner {
    pub fn new(catalog: Arc<SqliteCatalog>, events: Arc<EventBus>) -> Arc<Self> {
        Arc::new(Self {
            catalog,
            events,
            notify: Notify::new(),
            cancels: Mutex::new(HashMap::new()),
        })
    }

    pub fn notify(&self) {
        self.notify.notify_one();
    }

    pub fn signal_cancel(&self, job_id: JobId) {
        if let Ok(guard) = self.cancels.lock()
            && let Some(flag) = guard.get(&job_id)
        {
            flag.store(true, Ordering::Release);
        }
    }

    pub fn spawn(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let runner = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                match runner.step_once().await {
                    Ok(true) => continue,
                    Ok(false) => {
                        tokio::select! {
                            _ = runner.notify.notified() => {}
                            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                        }
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        })
    }

    async fn step_once(&self) -> Result<bool, ()> {
        let catalog = Arc::clone(&self.catalog);
        let claimed = tokio::task::spawn_blocking(move || {
            JobStore(&catalog).claim_next_of_kind(JobKind::GroupingRefresh)
        })
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;

        let Some(job) = claimed else {
            return Ok(false);
        };
        self.execute_grouping_refresh(job).await;
        Ok(true)
    }

    async fn execute_grouping_refresh(&self, job: DurableJob) {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.cancels.lock() {
            guard.insert(job.job_id, Arc::clone(&cancel_flag));
        }

        self.events.publish(
            "job_updated",
            json!({ "job_id": job.job_id, "state": "running" }),
        );

        let parsed: Result<GroupingRefreshPayload, _> = if job.payload_json.trim().is_empty() {
            Ok(GroupingRefreshPayload {
                content_type: default_content_type(),
                block_cap: default_block_cap(),
            })
        } else {
            serde_json::from_str(&job.payload_json)
        };

        match parsed {
            Ok(req) => {
                let catalog = Arc::clone(&self.catalog);
                let job_id = job.job_id;
                let flag = Arc::clone(&cancel_flag);
                let result = tokio::task::spawn_blocking(move || {
                    if flag.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    catalog
                        .refresh_grouping(req.content_type, req.block_cap)
                        .map(Some)
                })
                .await;

                if let Ok(mut guard) = self.cancels.lock() {
                    guard.remove(&job_id);
                }

                match result {
                    Ok(Ok(Some(summary))) => {
                        // DB changes already committed inside `refresh_grouping`: always publish
                        // catalog_updated even if pause/cancel raced with completion.
                        self.events.publish(
                            "catalog_updated",
                            json!({
                                "catalog_revision": summary.meta.catalog_revision,
                                "policy_generation": summary.meta.policy_generation,
                            }),
                        );
                        let cancelled = cancel_flag.load(Ordering::Acquire);
                        if !cancelled && JobStore(&self.catalog).complete(job_id).unwrap_or(false) {
                            self.events.publish(
                                "job_updated",
                                json!({ "job_id": job_id, "state": "succeeded" }),
                            );
                        } else if let Ok(Some(cur)) = JobStore(&self.catalog).get(job_id) {
                            self.events.publish(
                                "job_updated",
                                json!({ "job_id": job_id, "state": cur.state }),
                            );
                        }
                    }
                    Ok(Ok(None)) => {
                        self.events.publish(
                            "job_updated",
                            json!({ "job_id": job_id, "state": "cancelled" }),
                        );
                    }
                    Ok(Err(err)) => {
                        let next_state = JobStore(&self.catalog)
                            .fail(job_id, FailureClass::InternalPersistence, &err.to_string())
                            .unwrap_or(JobState::Failed);
                        self.events.publish(
                            "job_updated",
                            json!({ "job_id": job_id, "state": next_state }),
                        );
                    }
                    Err(join_err) => {
                        let next_state = JobStore(&self.catalog)
                            .fail(
                                job_id,
                                FailureClass::InternalPersistence,
                                &join_err.to_string(),
                            )
                            .unwrap_or(JobState::Failed);
                        self.events.publish(
                            "job_updated",
                            json!({ "job_id": job_id, "state": next_state }),
                        );
                    }
                }
            }
            Err(err) => {
                if let Ok(mut guard) = self.cancels.lock() {
                    guard.remove(&job.job_id);
                }
                let next_state = JobStore(&self.catalog)
                    .fail(
                        job.job_id,
                        FailureClass::UserOrConfigAction,
                        &format!("invalid grouping_refresh payload: {err}"),
                    )
                    .unwrap_or(JobState::Failed);
                self.events.publish(
                    "job_updated",
                    json!({ "job_id": job.job_id, "state": next_state }),
                );
            }
        }
    }
}
