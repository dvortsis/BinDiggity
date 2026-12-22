CREATE INDEX IF NOT EXISTS idx_files_match_filename
    ON files(display_filename, normalized_sender, file_id DESC)
    WHERE display_filename IS NOT NULL AND completeness != 'structurally_complete';

CREATE INDEX IF NOT EXISTS idx_files_match_subject
    ON files(normalized_subject, normalized_sender, file_id DESC)
    WHERE display_filename IS NULL AND completeness != 'structurally_complete';

CREATE INDEX IF NOT EXISTS idx_crawl_ranges_epoch_state
    ON crawl_ranges(epoch_id, state, updated_at_utc, range_start);

CREATE INDEX IF NOT EXISTS idx_crawl_ranges_epoch_end
    ON crawl_ranges(epoch_id, range_end DESC, range_start DESC);
