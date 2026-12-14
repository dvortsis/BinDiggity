-- schmoozeNET Phase 3: persistent deterministic grouping identity keys and survived rejection ledger.

CREATE TABLE set_group_keys (
    set_id INTEGER PRIMARY KEY REFERENCES sets(set_id) ON DELETE CASCADE,
    group_key TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE grouping_rejections (
    group_key TEXT NOT NULL,
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    rejected_at_utc INTEGER NOT NULL,
    PRIMARY KEY (group_key, file_id)
) STRICT;

CREATE TABLE monotonic_id_floors (
    entity_kind TEXT PRIMARY KEY CHECK (entity_kind IN ('set_id', 'membership_id')),
    next_id INTEGER NOT NULL CHECK (next_id >= 1)
) STRICT;

INSERT INTO monotonic_id_floors(entity_kind, next_id)
SELECT 'set_id', COALESCE(MAX(set_id), 0) + 1 FROM sets;

INSERT INTO monotonic_id_floors(entity_kind, next_id)
SELECT 'membership_id', COALESCE(MAX(membership_id), 0) + 1 FROM set_members;
