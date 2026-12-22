-- Resumable downloads. A staged file (`filesystem_operations.state='staging'`) with a row
-- here keeps its verified byte extents across retries and restarts, so an interrupted
-- large download continues instead of starting again.

CREATE TABLE download_partials (
    op_id TEXT PRIMARY KEY REFERENCES filesystem_operations(op_id) ON DELETE CASCADE,
    -- Size and whole-file CRC32 as declared by the poster; NULL until the first part is decoded.
    file_size INTEGER CHECK (file_size IS NULL OR file_size >= 0),
    file_crc32 INTEGER CHECK (file_crc32 IS NULL OR file_crc32 BETWEEN 0 AND 4294967295),
    updated_at_utc INTEGER NOT NULL
) STRICT;

-- Half-open, non-overlapping decoded ranges already flushed to the staged file.
CREATE TABLE download_partial_extents (
    op_id TEXT NOT NULL REFERENCES download_partials(op_id) ON DELETE CASCADE,
    range_start INTEGER NOT NULL CHECK (range_start >= 0),
    range_end INTEGER NOT NULL CHECK (range_end > range_start),
    crc32 INTEGER NOT NULL CHECK (crc32 BETWEEN 0 AND 4294967295),
    message_id TEXT NOT NULL,
    PRIMARY KEY (op_id, range_start)
) STRICT, WITHOUT ROWID;

-- Opening a file looks up its local copies, which had no index by file.
CREATE INDEX IF NOT EXISTS idx_local_copies_file ON local_copies(file_id);

-- Finding the recovery files of a post is a lookup by exact name prefix.
CREATE INDEX idx_files_par2 ON files(display_filename) WHERE extension='par2';

-- Newsgroups named by an imported NZB. Crawled files get theirs from article_locations;
-- a file known only from an NZB has no locations, so its groups are kept here.
CREATE TABLE nzb_file_groups (
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    group_name TEXT NOT NULL,
    PRIMARY KEY (file_id, group_name)
) STRICT, WITHOUT ROWID;
