-- Additive metadata-only migration for scaling, persistent per-level manual group
-- combining, clean-block zone maps, and chunked staging selection manifests.
-- Preserves FileIndex FORMAT = 1 and all existing tables/rows.

-- Persistent manual aliases combining groupings at the same level (e.g., sender,
-- subject_pattern, group_name). member_key and canonical_key store normalized
-- grouping identities (never transient dictionary codes or display labels).
CREATE TABLE group_aliases (
    group_key TEXT NOT NULL,
    member_key TEXT NOT NULL,
    canonical_key TEXT NOT NULL,
    display_label TEXT,
    created_at_utc INTEGER NOT NULL,
    PRIMARY KEY (group_key, member_key)
) STRICT;

CREATE INDEX idx_group_aliases_canonical
    ON group_aliases(group_key, canonical_key);

-- Monotonic generation bumped on every combine/uncombine mutation.
CREATE TABLE group_alias_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    alias_generation INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT INTO group_alias_meta(id, alias_generation) VALUES (1, 0);

-- Clean-block zone maps for skipping impossible blocks before loading Parts.
-- All rows are derived and rebuildable; missing/stale/overflow blocks fail open.
CREATE TABLE file_index_block_meta (
    block INTEGER PRIMARY KEY,
    base_version INTEGER NOT NULL,
    kinds_mask INTEGER NOT NULL,
    min_date INTEGER,
    max_date INTEGER,
    has_null_date INTEGER NOT NULL CHECK (has_null_date IN (0, 1)),
    min_bytes INTEGER,
    max_bytes INTEGER,
    has_null_bytes INTEGER NOT NULL CHECK (has_null_bytes IN (0, 1)),
    groups_overflow INTEGER NOT NULL CHECK (groups_overflow IN (0, 1)),
    group_ids_blob BLOB NOT NULL
) STRICT;

-- Chunked staging manifest support: existing manifests default to 'ready'.
-- Newly created large manifests insert as 'building' and flip to 'ready'
-- atomically on completion (invisible to consumers while building).
ALTER TABLE selection_manifests
    ADD COLUMN state TEXT NOT NULL DEFAULT 'ready'
    CHECK (state IN ('building', 'ready', 'cancelled', 'failed'));

ALTER TABLE selection_manifests
    ADD COLUMN total_files INTEGER;

ALTER TABLE selection_manifests
    ADD COLUMN progress_done INTEGER NOT NULL DEFAULT 0;
