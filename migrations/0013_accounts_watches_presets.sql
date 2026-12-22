-- Provider allowances (CFW-002), saved-search watches (CFW-010), duplicate evidence (CFW-013),
-- media metadata (CFW-014) and destination presets with job priority (CFW-017).

CREATE TABLE provider_usage (
    endpoint_id INTEGER PRIMARY KEY REFERENCES provider_endpoints(endpoint_id) ON DELETE CASCADE,
    allowance_bytes INTEGER CHECK (allowance_bytes IS NULL OR allowance_bytes > 0),
    -- Set by the user. Consumed once when it passes, never repeated on a guessed billing period.
    reset_at_utc INTEGER,
    reset_timezone TEXT,
    allow_optional INTEGER NOT NULL DEFAULT 0 CHECK (allow_optional IN (0, 1)),
    observed_bytes INTEGER NOT NULL DEFAULT 0 CHECK (observed_bytes >= 0),
    period_started_at_utc INTEGER NOT NULL,
    -- What the provider's own account page says, typed in by the user.
    reported_remaining_bytes INTEGER CHECK (reported_remaining_bytes IS NULL OR reported_remaining_bytes >= 0),
    reported_at_utc INTEGER
) STRICT;

CREATE TABLE watches (
    watch_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    query_ast_json TEXT NOT NULL,
    search_phrase TEXT,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    watch_revision INTEGER NOT NULL DEFAULT 1,
    include_existing INTEGER NOT NULL DEFAULT 0 CHECK (include_existing IN (0, 1)),
    -- Files up to seed_file_id existed when this revision began.
    seed_file_id INTEGER NOT NULL,
    seed_state TEXT NOT NULL DEFAULT 'pending' CHECK (seed_state IN ('pending', 'complete', 'too_large')),
    cursor_file_id INTEGER NOT NULL,
    dirty_cursor INTEGER NOT NULL DEFAULT 0,
    dropped_items INTEGER NOT NULL DEFAULT 0,
    evaluated_at_utc INTEGER,
    last_error TEXT,
    created_at_utc INTEGER NOT NULL,
    updated_at_utc INTEGER NOT NULL
) STRICT;

-- Files already accounted for by a watch, so that replays never raise a second event.
CREATE TABLE watch_seen (
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    watch_id INTEGER NOT NULL REFERENCES watches(watch_id) ON DELETE CASCADE,
    PRIMARY KEY (file_id, watch_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX idx_watch_seen_watch ON watch_seen(watch_id);

CREATE TABLE review_items (
    item_id INTEGER PRIMARY KEY,
    watch_id INTEGER NOT NULL REFERENCES watches(watch_id) ON DELETE CASCADE,
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    watch_revision INTEGER NOT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('existing', 'new_file', 'new_evidence')),
    state TEXT NOT NULL DEFAULT 'new' CHECK (state IN ('new', 'reviewed')),
    created_at_utc INTEGER NOT NULL,
    UNIQUE (watch_id, file_id)
) STRICT;
CREATE INDEX idx_review_items_file ON review_items(file_id);
CREATE INDEX idx_review_items_state ON review_items(watch_id, state, item_id);

-- Files a watch has already passed whose searchable evidence changed afterwards. New files need
-- no row, because every watch reads them in file_id order, unless a purged ID was used again.
CREATE TABLE watch_dirty_files (
    change_id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id INTEGER NOT NULL UNIQUE ON CONFLICT REPLACE,
    is_new INTEGER NOT NULL DEFAULT 0 CHECK (is_new IN (0, 1))
) STRICT;
CREATE TRIGGER trg_watch_file_changed
AFTER UPDATE OF content_type, display_filename, extension, normalized_sender, normalized_subject,
    post_date_utc, known_bytes, completeness, availability ON files
WHEN EXISTS (SELECT 1 FROM watches WHERE enabled = 1 AND cursor_file_id >= new.file_id)
BEGIN
    INSERT INTO watch_dirty_files(file_id, is_new) VALUES (new.file_id,
        coalesce((SELECT is_new FROM watch_dirty_files WHERE file_id = new.file_id), 0));
END;
CREATE TRIGGER trg_watch_file_id_reused
AFTER INSERT ON files
WHEN EXISTS (SELECT 1 FROM watches WHERE enabled = 1 AND cursor_file_id >= new.file_id)
BEGIN
    INSERT INTO watch_dirty_files(file_id, is_new) VALUES (new.file_id, 1);
END;

-- Opt-in record of finished downloads. Holds content hashes only, never names or paths.
CREATE TABLE completed_downloads (
    blake3_hex TEXT PRIMARY KEY,
    byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
    source_digest TEXT NOT NULL,
    completed_at_utc INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX idx_completed_downloads_source ON completed_downloads(source_digest);
CREATE INDEX idx_completed_downloads_time ON completed_downloads(completed_at_utc);
CREATE INDEX idx_files_blake3 ON files(blake3_hex) WHERE blake3_hex IS NOT NULL;

-- Facts read from a media container's own header. Checked units: pixels, milliseconds,
-- thousandths of a frame per second, bits per second and hertz.
CREATE TABLE file_media_facts (
    file_id INTEGER PRIMARY KEY REFERENCES files(file_id) ON DELETE CASCADE,
    container TEXT NOT NULL,
    width INTEGER CHECK (width IS NULL OR width > 0),
    height INTEGER CHECK (height IS NULL OR height > 0),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    video_codec TEXT,
    audio_codec TEXT,
    frame_rate_milli INTEGER CHECK (frame_rate_milli IS NULL OR frame_rate_milli > 0),
    bit_rate INTEGER CHECK (bit_rate IS NULL OR bit_rate > 0),
    audio_sample_rate INTEGER CHECK (audio_sample_rate IS NULL OR audio_sample_rate > 0),
    audio_channels INTEGER CHECK (audio_channels IS NULL OR audio_channels > 0),
    duration_conflict INTEGER NOT NULL DEFAULT 0 CHECK (duration_conflict IN (0, 1)),
    -- 'verified_bytes': the whole file passed its checksums before the header was read.
    evidence TEXT NOT NULL CHECK (evidence IN ('verified_bytes')),
    read_at_utc INTEGER NOT NULL
) STRICT;

CREATE TRIGGER trg_watch_media_facts_read
AFTER INSERT ON file_media_facts
WHEN EXISTS (SELECT 1 FROM watches WHERE enabled = 1 AND cursor_file_id >= new.file_id)
BEGIN
    INSERT INTO watch_dirty_files(file_id, is_new) VALUES (new.file_id,
        coalesce((SELECT is_new FROM watch_dirty_files WHERE file_id = new.file_id), 0));
END;

CREATE TABLE destination_presets (
    preset_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    root_kind TEXT NOT NULL DEFAULT 'downloads' CHECK (root_kind IN ('downloads')),
    path_template TEXT NOT NULL,
    collision TEXT NOT NULL CHECK (collision IN ('reject', 'rename')),
    priority INTEGER NOT NULL DEFAULT 0 CHECK (priority BETWEEN -1 AND 1),
    created_at_utc INTEGER NOT NULL,
    updated_at_utc INTEGER NOT NULL
) STRICT;

ALTER TABLE durable_jobs ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;
CREATE INDEX idx_durable_jobs_priority ON durable_jobs(state, priority DESC, job_id);
