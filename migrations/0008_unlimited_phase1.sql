CREATE TABLE IF NOT EXISTS senders (
    sender_id INTEGER PRIMARY KEY,
    normalized_sender TEXT NOT NULL UNIQUE
) STRICT;

ALTER TABLE articles ADD COLUMN sender_id INTEGER REFERENCES senders(sender_id);

CREATE TABLE IF NOT EXISTS crawl_range_leases (
    epoch_id INTEGER NOT NULL REFERENCES numbering_epochs(epoch_id) ON DELETE CASCADE,
    range_start INTEGER NOT NULL CHECK (range_start > 0),
    range_end INTEGER NOT NULL CHECK (range_end >= range_start),
    owner_token TEXT NOT NULL,
    expires_at_utc INTEGER NOT NULL,
    PRIMARY KEY (epoch_id, range_start, range_end)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_crawl_ranges_epoch_bounds
    ON crawl_ranges(epoch_id, state, range_start, range_end);
