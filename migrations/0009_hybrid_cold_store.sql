-- First hybrid open binds this database to the UUID of its empty cold store.
CREATE TABLE IF NOT EXISTS hybrid_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    catalog_uuid TEXT NOT NULL,
    last_applied_batch_id INTEGER NOT NULL DEFAULT 0 CHECK (last_applied_batch_id >= 0),
    updated_at_utc INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

CREATE TABLE IF NOT EXISTS id_reservations (
    kind TEXT PRIMARY KEY,
    next_id INTEGER NOT NULL CHECK (next_id >= 1),
    block_size INTEGER NOT NULL DEFAULT 100000 CHECK (block_size >= 1)
) STRICT;
INSERT OR IGNORE INTO id_reservations(kind, next_id)
VALUES ('article_id', 1), ('location_id', 1), ('file_id', 1), ('segment_id', 1);

CREATE TABLE IF NOT EXISTS file_epochs (
    file_id INTEGER NOT NULL,
    epoch_id INTEGER NOT NULL,
    distinct_loc_count INTEGER NOT NULL CHECK (distinct_loc_count >= 0),
    PRIMARY KEY (file_id, epoch_id)
) STRICT;
CREATE TABLE IF NOT EXISTS policy_ruled_locations (
    location_id INTEGER NOT NULL,
    rule_id INTEGER NOT NULL,
    PRIMARY KEY (location_id, rule_id)
) STRICT;
CREATE TABLE IF NOT EXISTS policy_affected_file_rules (
    file_id INTEGER NOT NULL,
    rule_id INTEGER NOT NULL,
    PRIMARY KEY (file_id, rule_id)
) STRICT;
CREATE TABLE IF NOT EXISTS unpromoted_epoch_counts (
    epoch_id INTEGER PRIMARY KEY,
    unpromoted_count INTEGER NOT NULL DEFAULT 0 CHECK (unpromoted_count >= 0)
) STRICT;
CREATE TABLE IF NOT EXISTS group_retirement_state (
    group_id INTEGER PRIMARY KEY,
    epoch_id INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('retiring', 'pruned')),
    cursor_article_number INTEGER NOT NULL DEFAULT 0,
    enumeration_complete INTEGER NOT NULL DEFAULT 0 CHECK (enumeration_complete IN (0, 1)),
    updated_at_utc INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
