-- schmoozeNET Phase 2 migration: durable crash-resilient job queue (`JQM-*`, `PRD-004`).

CREATE TABLE durable_jobs (
    job_id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('header_crawl', 'file_retrieve', 'file_download', 'grouping_refresh')),
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'paused', 'succeeded', 'failed', 'cancelled')),
    payload_json TEXT NOT NULL,
    dedupe_key TEXT,
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    max_attempts INTEGER NOT NULL DEFAULT 3 CHECK (max_attempts >= 1),
    failure_class TEXT,
    last_error TEXT,
    progress_done INTEGER NOT NULL DEFAULT 0 CHECK (progress_done >= 0),
    progress_total INTEGER CHECK (progress_total IS NULL OR progress_total >= 0),
    created_at_utc INTEGER NOT NULL,
    updated_at_utc INTEGER NOT NULL
) STRICT;

-- Only active (non-terminal) jobs participate in deduplication so re-running finished work stays safe.
CREATE UNIQUE INDEX idx_durable_jobs_active_dedupe
    ON durable_jobs(dedupe_key)
    WHERE dedupe_key IS NOT NULL AND state IN ('queued', 'running', 'paused');

CREATE INDEX idx_durable_jobs_state ON durable_jobs(state, job_id);
