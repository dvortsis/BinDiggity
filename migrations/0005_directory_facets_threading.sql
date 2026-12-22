CREATE TABLE newsgroup_directory (
    endpoint_id INTEGER NOT NULL REFERENCES provider_endpoints(endpoint_id) ON DELETE CASCADE,
    group_name TEXT NOT NULL,
    low_water INTEGER NOT NULL CHECK (low_water >= 0),
    high_water INTEGER NOT NULL CHECK (high_water >= 0),
    estimated_articles INTEGER NOT NULL CHECK (estimated_articles >= 0),
    posting_status TEXT NOT NULL,
    description TEXT,
    synced_at_utc INTEGER NOT NULL,
    PRIMARY KEY (endpoint_id, group_name)
) STRICT;
CREATE INDEX idx_ng_dir_name ON newsgroup_directory(group_name);
CREATE INDEX idx_ng_dir_est ON newsgroup_directory(estimated_articles DESC, group_name ASC);
CREATE INDEX idx_ng_dir_ep_est ON newsgroup_directory(endpoint_id, estimated_articles DESC);
ALTER TABLE saved_searches ADD COLUMN thread_config_json TEXT;

CREATE TABLE IF NOT EXISTS pending_local_deletions (
    managed_rel_path TEXT PRIMARY KEY,
    local_copy_id INTEGER,
    expected_blake3_hex TEXT NOT NULL,
    expected_size INTEGER NOT NULL CHECK (expected_size >= 0),
    created_at_utc INTEGER NOT NULL
) STRICT;
