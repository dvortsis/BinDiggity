-- schmoozeNET initial schema (Phase 0 frozen by Lead; 0002+ owned by catalog module owner).
-- Requires SQLite >= 3.51.3 (numeric >= 3051003), WAL, synchronous=FULL, foreign_keys=ON.

CREATE TABLE schema_migrations (
    version INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    applied_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE catalog_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    catalog_revision INTEGER NOT NULL DEFAULT 1,
    policy_generation INTEGER NOT NULL DEFAULT 1
) STRICT;

INSERT INTO catalog_meta (id, catalog_revision, policy_generation) VALUES (1, 1, 1);

CREATE TABLE provider_endpoints (
    endpoint_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port > 0 AND port <= 65535),
    tls_mode TEXT NOT NULL CHECK (tls_mode IN ('implicit_tls', 'starttls')),
    role TEXT NOT NULL CHECK (role IN ('primary', 'fill', 'disabled')),
    max_connections INTEGER NOT NULL CHECK (max_connections >= 0),
    config_generation INTEGER NOT NULL DEFAULT 1
) STRICT;

CREATE TABLE newsgroups (
    group_id INTEGER PRIMARY KEY,
    group_name TEXT NOT NULL UNIQUE,
    followed INTEGER NOT NULL DEFAULT 0 CHECK (followed IN (0, 1))
) STRICT;

CREATE TABLE numbering_epochs (
    epoch_id INTEGER PRIMARY KEY,
    endpoint_id INTEGER NOT NULL REFERENCES provider_endpoints(endpoint_id),
    group_id INTEGER NOT NULL REFERENCES newsgroups(group_id),
    epoch_seq INTEGER NOT NULL CHECK (epoch_seq >= 1),
    status TEXT NOT NULL CHECK (status IN ('active', 'obsolete')),
    created_at_utc INTEGER NOT NULL,
    UNIQUE (endpoint_id, group_id, epoch_seq)
) STRICT;

CREATE TABLE crawl_ranges (
    range_id INTEGER PRIMARY KEY,
    epoch_id INTEGER NOT NULL REFERENCES numbering_epochs(epoch_id),
    range_start INTEGER NOT NULL CHECK (range_start >= 1),
    range_end INTEGER NOT NULL CHECK (range_end >= range_start),
    state TEXT NOT NULL CHECK (state IN ('unscanned', 'partial', 'processed', 'unresolved', 'pruned')),
    updated_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE articles (
    article_id INTEGER PRIMARY KEY,
    -- Exact case-sensitive RFC 5536 Message-ID (DAT-001, NNT-010); NULL only for isolated unresolved malformed posts.
    message_id TEXT UNIQUE,
    raw_subject TEXT NOT NULL,
    raw_sender TEXT,
    post_date_utc INTEGER,
    post_date_raw TEXT,
    declared_bytes INTEGER CHECK (declared_bytes IS NULL OR declared_bytes >= 0)
) STRICT;

CREATE TABLE article_locations (
    location_id INTEGER PRIMARY KEY,
    article_id INTEGER NOT NULL REFERENCES articles(article_id),
    epoch_id INTEGER NOT NULL REFERENCES numbering_epochs(epoch_id),
    article_number INTEGER NOT NULL CHECK (article_number >= 1),
    observed_at_utc INTEGER NOT NULL,
    UNIQUE (epoch_id, article_number)
) STRICT;

CREATE TABLE files (
    file_id INTEGER PRIMARY KEY,
    content_type TEXT NOT NULL CHECK (content_type IN ('photos', 'videos', 'archives', 'unidentified')),
    display_filename TEXT,
    extension TEXT,
    normalized_sender TEXT,
    normalized_subject TEXT,
    post_date_utc INTEGER,
    known_bytes INTEGER CHECK (known_bytes IS NULL OR known_bytes >= 0),
    completeness TEXT NOT NULL CHECK (completeness IN ('unknown', 'known_incomplete', 'structurally_complete')),
    availability TEXT NOT NULL CHECK (availability IN ('unknown', 'available', 'unavailable')),
    blake3_hex TEXT,
    created_revision INTEGER NOT NULL
) STRICT;

CREATE TABLE file_segments (
    segment_id INTEGER PRIMARY KEY,
    file_id INTEGER NOT NULL REFERENCES files(file_id),
    article_id INTEGER NOT NULL REFERENCES articles(article_id),
    part_number INTEGER NOT NULL CHECK (part_number >= 1),
    range_start INTEGER NOT NULL CHECK (range_start >= 0),
    range_end INTEGER NOT NULL CHECK (range_end >= range_start),
    variant_id INTEGER NOT NULL DEFAULT 1,
    crc32_valid INTEGER CHECK (crc32_valid IS NULL OR crc32_valid IN (0, 1)),
    UNIQUE (file_id, variant_id, part_number)
) STRICT;

CREATE TABLE sets (
    set_id INTEGER PRIMARY KEY,
    title TEXT,
    content_type TEXT NOT NULL CHECK (content_type IN ('photos', 'videos', 'archives', 'unidentified')),
    user_confirmed INTEGER NOT NULL DEFAULT 0 CHECK (user_confirmed IN (0, 1)),
    membership_locked INTEGER NOT NULL DEFAULT 0 CHECK (membership_locked IN (0, 1)),
    sequence_locked INTEGER NOT NULL DEFAULT 0 CHECK (sequence_locked IN (0, 1)),
    set_tag TEXT,
    created_revision INTEGER NOT NULL
) STRICT;

CREATE TABLE set_members (
    membership_id INTEGER PRIMARY KEY,
    set_id INTEGER NOT NULL REFERENCES sets(set_id),
    file_id INTEGER NOT NULL REFERENCES files(file_id),
    ordinal INTEGER NOT NULL,
    origin TEXT NOT NULL CHECK (origin IN ('inferred', 'user_confirmed')),
    membership_revision INTEGER NOT NULL DEFAULT 1,
    UNIQUE (set_id, file_id)
) STRICT;

CREATE TABLE local_copies (
    local_copy_id INTEGER PRIMARY KEY,
    file_id INTEGER NOT NULL REFERENCES files(file_id),
    managed_rel_path TEXT NOT NULL UNIQUE,
    blake3_hex TEXT NOT NULL,
    byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
    state TEXT NOT NULL CHECK (state IN ('finalized', 'missing', 'modified')),
    verified_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE policy_rules (
    rule_id INTEGER PRIMARY KEY,
    axis TEXT NOT NULL CHECK (axis IN ('hide', 'block', 'auto_delete', 'protect', 'group_exclude')),
    target_kind TEXT NOT NULL CHECK (target_kind IN ('logical_file', 'membership', 'real_set', 'source_observation', 'predicate')),
    target_id INTEGER,
    predicate_json TEXT,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    rule_revision INTEGER NOT NULL DEFAULT 1
) STRICT;

CREATE TABLE selection_manifests (
    manifest_id INTEGER PRIMARY KEY,
    digest_hex TEXT NOT NULL,
    action_kind TEXT NOT NULL,
    catalog_revision INTEGER NOT NULL,
    policy_generation INTEGER NOT NULL,
    created_at_utc INTEGER NOT NULL
) STRICT;

CREATE TABLE selection_manifest_items (
    manifest_id INTEGER NOT NULL REFERENCES selection_manifests(manifest_id),
    file_id INTEGER NOT NULL REFERENCES files(file_id),
    PRIMARY KEY (manifest_id, file_id)
) STRICT;

CREATE TABLE filesystem_operations (
    op_id TEXT PRIMARY KEY,
    file_id INTEGER NOT NULL REFERENCES files(file_id),
    staging_rel_path TEXT NOT NULL,
    dest_root_kind TEXT NOT NULL CHECK (dest_root_kind IN ('downloads', 'cache', 'backups')),
    dest_rel_path TEXT NOT NULL,
    expected_blake3_hex TEXT NOT NULL,
    expected_size INTEGER NOT NULL CHECK (expected_size >= 0),
    -- OS file-object identity recorded BEFORE publication for restart provenance (`EFM-027`).
    staged_dev_or_vol TEXT NOT NULL,
    staged_ino_or_file_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('staging', 'publishing', 'finalized', 'conflict_external_file_exists', 'unsafe_path_redirection', 'abandoned')),
    updated_at_utc INTEGER NOT NULL
) STRICT;

-- Full-text search index for token/prefix search on files (rebuildable derived table).
CREATE VIRTUAL TABLE files_fts USING fts5(
    display_filename,
    normalized_subject,
    normalized_sender,
    content='files',
    content_rowid='file_id'
);

CREATE INDEX idx_files_type_id ON files(content_type, file_id);
CREATE INDEX idx_files_sender ON files(normalized_sender, file_id);
CREATE INDEX idx_files_ext ON files(extension, file_id);
CREATE INDEX idx_set_members_file ON set_members(file_id, set_id);
CREATE INDEX idx_article_locations_article ON article_locations(article_id);
