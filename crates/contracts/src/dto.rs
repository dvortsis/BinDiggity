use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerReportStatus {
    ReadyForReview,
    Blocked,
    Failed,
    InProgress,
}

/// Structured worker report matching `docs/contracts/worker_report.schema.json`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct WorkerReport {
    pub task_id: String,
    pub status: WorkerReportStatus,
    pub requirements: Vec<String>,
    pub commit_sha: String,
    pub files_changed: Vec<String>,
    pub tests_passed: u32,
    pub tests_failed: u32,
    pub tests_skipped: u32,
    pub contract_changed: bool,
    pub security_impact: String,
    pub performance_impact: String,
    pub blockers: Vec<String>,
    pub evidence_paths: Vec<String>,
    pub remaining_work: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub sqlite_version_number: i32,
    pub sqlite_version_string: String,
    pub catalog_revision: i64,
}
