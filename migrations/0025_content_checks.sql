-- Many posts have a random name, or none, so that their headers don't tell what they are. The app
-- reads the first article of the promising ones and keeps here what it found
-- (`catalog/content_checks`). Nothing that is stored is read or written by this migration.

-- Files whose contents will be looked at. `stage` is the order (`content_checks::Stage`).
CREATE TABLE content_queue (
    file_id INTEGER PRIMARY KEY REFERENCES files(file_id) ON DELETE CASCADE,
    stage INTEGER NOT NULL,
    -- One of its newsgroups, or 0.
    group_id INTEGER NOT NULL,
    -- About how much has to be fetched for it.
    bytes INTEGER NOT NULL CHECK (bytes >= 0)
) STRICT;
CREATE INDEX idx_content_queue_next ON content_queue(stage, group_id, file_id);

-- How many files of a stage wait in each newsgroup, and what the checks there have brought.
CREATE TABLE content_yield (
    stage INTEGER NOT NULL,
    group_id INTEGER NOT NULL,
    waiting INTEGER NOT NULL DEFAULT 0,
    waiting_bytes INTEGER NOT NULL DEFAULT 0,
    checked INTEGER NOT NULL DEFAULT 0,
    found INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (stage, group_id)
) STRICT, WITHOUT ROWID;

-- What was found about a file, also if that was nothing.
CREATE TABLE content_checks (
    file_id INTEGER PRIMARY KEY REFERENCES files(file_id) ON DELETE CASCADE,
    -- `unscramble::Format`, `missing` or `unreadable`. NULL if only the name was found, through
    -- another file of the same post.
    found TEXT,
    -- The file has a new name. `posted_name` is the one in the subject, if there was one.
    renamed INTEGER NOT NULL DEFAULT 0 CHECK (renamed IN (0, 1)),
    posted_name TEXT,
    -- By this one the later parts of a renamed file without a name in its subject are found.
    posted_subject TEXT,
    -- Where the new name comes from (`unscramble::NameSource`).
    source TEXT,
    -- Of the first 16 KiB, for files that a repair file may still name.
    head_md5 BLOB,
    -- What an NZB says about itself. Never a password.
    details TEXT,
    checked_at INTEGER NOT NULL
) STRICT;
-- Later parts and copies of a renamed file still come under the name that it was posted with.
CREATE INDEX idx_content_checks_posted ON content_checks(posted_name) WHERE posted_name IS NOT NULL;
CREATE INDEX idx_content_checks_subject ON content_checks(posted_subject)
    WHERE posted_subject IS NOT NULL;
CREATE INDEX idx_content_checks_head ON content_checks(head_md5) WHERE head_md5 IS NOT NULL;
CREATE INDEX idx_content_checks_finds ON content_checks(checked_at)
    WHERE found IN ('nzb', 'rar', 'zip', '7z', '7z.001', 'gz', 'tar', 'par2');

-- The real title of a post whose files share a random name, such as `random.part01.rar`.
CREATE TABLE content_titles (
    posted_stem TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    source TEXT NOT NULL,
    -- Stored files with the random name may be left.
    waiting INTEGER NOT NULL DEFAULT 1 CHECK (waiting IN (0, 1))
) STRICT, WITHOUT ROWID;
CREATE INDEX idx_content_titles_waiting ON content_titles(posted_stem) WHERE waiting = 1;

-- Names that repair files give for files with this start.
CREATE TABLE content_names (
    head_md5 BLOB PRIMARY KEY,
    name TEXT NOT NULL,
    bytes INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- What the checks did on each day of the user's calendar (year, month and day as one number).
CREATE TABLE content_days (
    day INTEGER PRIMARY KEY,
    checked INTEGER NOT NULL DEFAULT 0,
    nzb INTEGER NOT NULL DEFAULT 0,
    archives INTEGER NOT NULL DEFAULT 0,
    named INTEGER NOT NULL DEFAULT 0,
    bytes INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT OR IGNORE INTO automation_switches(switch_key, enabled, updated_at_utc)
VALUES ('auto_identify', 1, unixepoch());
