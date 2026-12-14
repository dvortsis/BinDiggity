-- schmoozeNET Phase 5: saved searches, bookmarks, virtual scopes, settings, automation switches,
-- policy rule exceptions, decision evidence, backup receipts, and archive member listings.

CREATE TABLE saved_searches (
    search_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    query_ast_json TEXT NOT NULL,
    presentation TEXT NOT NULL,
    created_at_utc INTEGER NOT NULL,
    updated_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE bookmarks (
    bookmark_id INTEGER PRIMARY KEY,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('file', 'set')),
    target_id INTEGER NOT NULL,
    label TEXT NOT NULL,
    note TEXT,
    created_at_utc INTEGER NOT NULL,
    UNIQUE (target_kind, target_id)
) STRICT;

CREATE TABLE virtual_scopes (
    scope_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    query_ast_json TEXT NOT NULL,
    last_reviewed_revision INTEGER NOT NULL DEFAULT 0,
    created_at_utc INTEGER NOT NULL,
    updated_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    user_value_json TEXT,
    profile_name TEXT NOT NULL DEFAULT 'balanced',
    effective_value_json TEXT NOT NULL,
    updated_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE automation_switches (
    switch_key TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    updated_at_utc INTEGER NOT NULL
) STRICT;

-- Safe defaults: destructive or unattended automation starts disabled.
INSERT OR IGNORE INTO automation_switches(switch_key, enabled, updated_at_utc) VALUES
    ('offline_mode', 0, unixepoch()),
    ('pause_all', 0, unixepoch()),
    ('optional_automation', 1, unixepoch()),
    ('auto_crawl', 1, unixepoch()),
    ('auto_prefetch', 1, unixepoch()),
    ('auto_maintenance', 0, unixepoch()),
    ('auto_backup', 0, unixepoch()),
    ('auto_delete_on_block', 0, unixepoch()),
    ('auto_extract', 0, unixepoch());

CREATE TABLE policy_rule_exceptions (
    exception_id INTEGER PRIMARY KEY,
    rule_id INTEGER NOT NULL REFERENCES policy_rules(rule_id) ON DELETE CASCADE,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('logical_file', 'membership', 'real_set', 'source_observation')),
    target_id INTEGER NOT NULL,
    created_at_utc INTEGER NOT NULL,
    UNIQUE (rule_id, target_kind, target_id)
) STRICT;

CREATE TABLE decision_evidence (
    event_id INTEGER PRIMARY KEY,
    policy_version INTEGER NOT NULL,
    trigger TEXT NOT NULL,
    scope_id TEXT,
    prev_value_json TEXT,
    effective_value_json TEXT,
    reason TEXT NOT NULL,
    recorded_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE backup_receipts (
    receipt_id INTEGER PRIMARY KEY,
    tier TEXT NOT NULL CHECK (tier IN ('tier_a', 'tier_b')),
    rel_path TEXT NOT NULL,
    blake3_hex TEXT NOT NULL,
    byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
    schema_version INTEGER NOT NULL,
    created_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE archive_entries (
    entry_id INTEGER PRIMARY KEY,
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    format TEXT NOT NULL,
    member_path TEXT NOT NULL,
    uncompressed_bytes INTEGER CHECK (uncompressed_bytes IS NULL OR uncompressed_bytes >= 0),
    compressed_bytes INTEGER CHECK (compressed_bytes IS NULL OR compressed_bytes >= 0),
    encrypted INTEGER NOT NULL DEFAULT 0 CHECK (encrypted IN (0, 1)),
    observed_at_utc INTEGER NOT NULL,
    UNIQUE (file_id, member_path)
) STRICT;

CREATE INDEX idx_archive_entries_file ON archive_entries(file_id);
CREATE INDEX idx_policy_rule_exceptions_rule ON policy_rule_exceptions(rule_id, target_kind, target_id);
CREATE INDEX idx_decision_evidence_recorded ON decision_evidence(recorded_at_utc DESC);
