-- The place of a download in the queue, where the user moved it. Without one, the job number
-- counts, so that new downloads always come last. Moving exchanges the places of the jobs that
-- are open, and no two jobs ever have the same one.
ALTER TABLE durable_jobs ADD COLUMN queue_rank INTEGER;

-- Set when the user takes an ended download off the list. The job with the highest number has
-- to stay in the table, or its number would be given out again.
ALTER TABLE durable_jobs ADD COLUMN cleared INTEGER NOT NULL DEFAULT 0 CHECK (cleared IN (0, 1));
