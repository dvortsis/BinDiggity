-- Passwords that came with a post. They are clues for the person who opens the archive
-- elsewhere: this application never opens one, so it cannot know whether a password is right.
CREATE TABLE archive_passwords (
    password_id INTEGER PRIMARY KEY,
    value TEXT NOT NULL CHECK (length(value) BETWEEN 1 AND 256),
    -- nzb: in the NZB document. nzb_name: in the name of the NZB file.
    -- text_file: in a text file of the same post. user: typed by the user.
    source TEXT NOT NULL CHECK (source IN ('nzb', 'nzb_name', 'text_file', 'user')),
    -- The name of the text file.
    source_name TEXT,
    created_at_utc INTEGER NOT NULL
) STRICT;

-- An NZB names one password for all of its files. The primary key also serves the lookup by
-- file, and the cascade when cleanup, a prune or the removal of a newsgroup deletes the file.
CREATE TABLE file_passwords (
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    password_id INTEGER NOT NULL REFERENCES archive_passwords(password_id) ON DELETE CASCADE,
    PRIMARY KEY (file_id, password_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX idx_file_passwords_password ON file_passwords(password_id);

-- A password goes with its last file. The trigger also runs for a cascade.
CREATE TRIGGER file_passwords_last_one AFTER DELETE ON file_passwords
WHEN NOT EXISTS (SELECT 1 FROM file_passwords WHERE password_id = OLD.password_id)
BEGIN
    DELETE FROM archive_passwords WHERE password_id = OLD.password_id;
END;
