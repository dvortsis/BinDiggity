-- Part 1: Message-IDs leave SQLite's own index.
--
-- A Message-ID is random text, so with `UNIQUE` every stored article changed a
-- random page of an index as large as the rest of the catalog. Beyond a few
-- million articles that was nearly all of the crawl's work. The mapping now lives
-- in a derived, rebuildable index beside this database (catalog/message_index.rs),
-- and the single writer keeps Message-IDs unique through it. AUTOINCREMENT, because
-- that index must never see an article ID used again.
-- The opener turns foreign keys off around this migration, so the tables that
-- refer to `articles` keep doing so by name.
CREATE TABLE articles_new (
    article_id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Exact case-sensitive RFC 5536 Message-ID (DAT-001, NNT-010); NULL only for isolated unresolved malformed posts.
    message_id TEXT,
    raw_subject TEXT NOT NULL,
    raw_sender TEXT,
    post_date_utc INTEGER,
    post_date_raw TEXT,
    declared_bytes INTEGER CHECK (declared_bytes IS NULL OR declared_bytes >= 0),
    sender_id INTEGER REFERENCES senders(sender_id)
) STRICT;
INSERT INTO articles_new
SELECT article_id, message_id, raw_subject, raw_sender, post_date_utc, post_date_raw, declared_bytes, sender_id
FROM articles ORDER BY article_id;
DROP TABLE articles;
ALTER TABLE articles_new RENAME TO articles;

-- Ties the derived index to this catalog.
CREATE TABLE message_index_owner (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    token TEXT NOT NULL
) STRICT;
INSERT INTO message_index_owner VALUES (1, lower(hex(randomblob(16))));

-- A post of one part never takes further parts, so matching does not index it.
-- Most of the random writes into these two indexes were for such posts.
ALTER TABLE files ADD COLUMN single_part INTEGER NOT NULL DEFAULT 0 CHECK (single_part IN (0, 1));
DROP INDEX idx_files_match_filename;
DROP INDEX idx_files_match_subject;
CREATE INDEX idx_files_match_filename ON files(display_filename, normalized_sender, file_id DESC)
    WHERE display_filename IS NOT NULL AND completeness != 'structurally_complete' AND single_part = 0;
CREATE INDEX idx_files_match_subject ON files(normalized_subject, normalized_sender, file_id DESC)
    WHERE display_filename IS NULL AND completeness != 'structurally_complete' AND single_part = 0;

-- Part 2: browsing.
--
-- One row per (newsgroup, logical file). Browsing a newsgroup previously had to
-- walk file_segments -> article_locations -> numbering_epochs for every file.
-- A file without any article location, known only from an NZB, is in the newsgroups
-- that the NZB names (nzb_file_groups). The table is derived: triggers below keep it
-- equal to those joins, and it can be rebuilt from those tables at any time.
-- `kind` encodes files.content_type: 0 photos, 1 videos, 2 archives, 3 unidentified.
CREATE TABLE file_groups (
    group_id INTEGER NOT NULL,
    kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 3),
    file_id INTEGER NOT NULL,
    post_date_utc INTEGER,
    PRIMARY KEY (group_id, kind, file_id)
) STRICT, WITHOUT ROWID;

-- Exact number of file_groups rows, so an unfiltered newsgroup count is a point read.
CREATE TABLE group_file_counts (
    group_id INTEGER NOT NULL,
    kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 3),
    file_count INTEGER NOT NULL CHECK (file_count >= 0),
    PRIMARY KEY (group_id, kind)
) STRICT, WITHOUT ROWID;

INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
SELECT DISTINCT ep.group_id,
       CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END,
       f.file_id, f.post_date_utc
FROM file_segments s
JOIN files f ON f.file_id = s.file_id
JOIN article_locations l ON l.article_id = s.article_id
JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id;

CREATE INDEX idx_nzb_file_groups_name ON nzb_file_groups(group_name);
INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
FROM nzb_file_groups n
CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
CROSS JOIN files f ON f.file_id = n.file_id
WHERE 1
  AND NOT EXISTS (
    SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
    WHERE s.file_id = n.file_id)
  AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);

INSERT INTO group_file_counts(group_id, kind, file_count)
SELECT group_id, kind, count(*) FROM file_groups GROUP BY group_id, kind;

-- Newest first with ascending IDs inside one timestamp: exactly the default browse order.
CREATE INDEX idx_file_groups_date ON file_groups(group_id, kind, post_date_utc DESC, file_id);
CREATE INDEX idx_file_groups_file ON file_groups(file_id, group_id);

-- Ordered walks for the other browse sorts. Unidentified files are mostly
-- one-part obfuscated posts, where these columns carry no useful order and the
-- indexes would cost more than the row, so they are left out.
CREATE INDEX idx_files_browse_size ON files(content_type, known_bytes DESC, file_id)
    WHERE content_type <> 'unidentified';
CREATE INDEX idx_files_browse_name ON files(content_type, display_filename, file_id)
    WHERE content_type <> 'unidentified';
CREATE INDEX idx_files_browse_subject ON files(content_type, normalized_subject, file_id)
    WHERE content_type <> 'unidentified';
CREATE INDEX idx_files_browse_sender ON files(content_type, normalized_sender, file_id)
    WHERE content_type <> 'unidentified';
CREATE INDEX idx_files_browse_ext ON files(content_type, extension, file_id)
    WHERE content_type <> 'unidentified';

-- No query orders the whole catalog by these any more.
DROP INDEX idx_files_sender;
DROP INDEX idx_files_ext;

-- Every visible row is checked against direct hide and block rules.
CREATE INDEX idx_policy_rules_target ON policy_rules(target_kind, target_id);

CREATE TRIGGER file_groups_count_insert AFTER INSERT ON file_groups BEGIN
    INSERT INTO group_file_counts(group_id, kind, file_count) VALUES (NEW.group_id, NEW.kind, 1)
    ON CONFLICT(group_id, kind) DO UPDATE SET file_count = file_count + 1;
END;
CREATE TRIGGER file_groups_count_delete AFTER DELETE ON file_groups BEGIN
    UPDATE group_file_counts SET file_count = file_count - 1
    WHERE group_id = OLD.group_id AND kind = OLD.kind;
END;

-- NOT EXISTS rather than OR IGNORE: an outer statement's conflict clause
-- replaces the one written inside a trigger.
CREATE TRIGGER file_groups_segment_insert AFTER INSERT ON file_segments BEGIN
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT DISTINCT ep.group_id,
           CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END,
           f.file_id, f.post_date_utc
    FROM article_locations l
    CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
    CROSS JOIN files f ON f.file_id = NEW.file_id
    WHERE l.article_id = NEW.article_id AND NOT EXISTS (
        SELECT 1 FROM file_groups g WHERE g.file_id = NEW.file_id AND g.group_id = ep.group_id);
    -- The first location of an NZB file replaces the newsgroups that the NZB named.
    DELETE FROM file_groups WHERE file_id IN (SELECT n.file_id FROM nzb_file_groups n WHERE n.file_id = NEW.file_id
        AND EXISTS (SELECT 1 FROM article_locations l WHERE l.article_id = NEW.article_id)) AND NOT EXISTS (
        SELECT 1 FROM file_segments s
        CROSS JOIN article_locations l ON l.article_id = s.article_id
        CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
        WHERE s.file_id = file_groups.file_id AND ep.group_id = file_groups.group_id);
END;
CREATE TRIGGER file_groups_location_insert AFTER INSERT ON article_locations BEGIN
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT DISTINCT ep.group_id,
           CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END,
           f.file_id, f.post_date_utc
    FROM file_segments s
    CROSS JOIN files f ON f.file_id = s.file_id
    CROSS JOIN numbering_epochs ep ON ep.epoch_id = NEW.epoch_id
    WHERE s.article_id = NEW.article_id AND NOT EXISTS (
        SELECT 1 FROM file_groups g WHERE g.file_id = f.file_id AND g.group_id = ep.group_id);
    -- The first location of an NZB file replaces the newsgroups that the NZB named.
    DELETE FROM file_groups WHERE file_id IN (SELECT s.file_id FROM file_segments s CROSS JOIN nzb_file_groups n ON n.file_id = s.file_id
        WHERE s.article_id = NEW.article_id) AND NOT EXISTS (
        SELECT 1 FROM file_segments s
        CROSS JOIN article_locations l ON l.article_id = s.article_id
        CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
        WHERE s.file_id = file_groups.file_id AND ep.group_id = file_groups.group_id);
END;

CREATE TRIGGER file_groups_segment_delete AFTER DELETE ON file_segments BEGIN
    DELETE FROM file_groups WHERE file_id = OLD.file_id AND NOT EXISTS (
        SELECT 1 FROM file_segments s
        CROSS JOIN article_locations l ON l.article_id = s.article_id
        CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
        WHERE s.file_id = OLD.file_id AND ep.group_id = file_groups.group_id);
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
    FROM nzb_file_groups n
    CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
    CROSS JOIN files f ON f.file_id = n.file_id
    WHERE n.file_id = OLD.file_id
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = n.file_id)
      AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);
END;
-- A prune deletes the segments first, so for its locations there is nothing left to do.
CREATE TRIGGER file_groups_location_delete AFTER DELETE ON article_locations
WHEN EXISTS (SELECT 1 FROM file_segments WHERE article_id = OLD.article_id) BEGIN
    -- `+` keeps SQLite from reading the whole newsgroup for every deleted location.
    DELETE FROM file_groups
    WHERE file_id IN (SELECT s.file_id FROM file_segments s WHERE s.article_id = OLD.article_id)
      AND +group_id = (SELECT group_id FROM numbering_epochs WHERE epoch_id = OLD.epoch_id)
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s
        CROSS JOIN article_locations l ON l.article_id = s.article_id
        CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
        WHERE s.file_id = file_groups.file_id AND ep.group_id = file_groups.group_id);
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
    FROM nzb_file_groups n
    CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
    CROSS JOIN files f ON f.file_id = n.file_id
    WHERE n.file_id IN (SELECT s.file_id FROM file_segments s WHERE s.article_id = OLD.article_id)
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = n.file_id)
      AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);
END;
CREATE TRIGGER file_groups_file_delete AFTER DELETE ON files BEGIN
    DELETE FROM file_groups WHERE file_id = OLD.file_id;
END;

CREATE TRIGGER file_groups_file_update AFTER UPDATE OF content_type, post_date_utc ON files
WHEN NEW.content_type IS NOT OLD.content_type OR NEW.post_date_utc IS NOT OLD.post_date_utc BEGIN
    DELETE FROM file_groups WHERE file_id = NEW.file_id;
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT DISTINCT ep.group_id,
           CASE NEW.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END,
           NEW.file_id, NEW.post_date_utc
    FROM file_segments s
    CROSS JOIN article_locations l ON l.article_id = s.article_id
    CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
    WHERE s.file_id = NEW.file_id;
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
    FROM nzb_file_groups n
    CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
    CROSS JOIN files f ON f.file_id = n.file_id
    WHERE n.file_id = NEW.file_id
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = n.file_id)
      AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);
END;

CREATE TRIGGER file_groups_segment_update AFTER UPDATE OF file_id, article_id ON file_segments
WHEN NEW.file_id <> OLD.file_id OR NEW.article_id <> OLD.article_id BEGIN
    DELETE FROM file_groups WHERE file_id IN (OLD.file_id, NEW.file_id);
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT DISTINCT ep.group_id,
           CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END,
           f.file_id, f.post_date_utc
    FROM files f
    CROSS JOIN file_segments s ON s.file_id = f.file_id
    CROSS JOIN article_locations l ON l.article_id = s.article_id
    CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
    WHERE f.file_id IN (OLD.file_id, NEW.file_id);
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
    FROM nzb_file_groups n
    CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
    CROSS JOIN files f ON f.file_id = n.file_id
    WHERE n.file_id IN (OLD.file_id, NEW.file_id)
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = n.file_id)
      AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);
END;
CREATE TRIGGER file_groups_location_update AFTER UPDATE OF article_id, epoch_id ON article_locations
WHEN NEW.article_id <> OLD.article_id OR NEW.epoch_id <> OLD.epoch_id BEGIN
    DELETE FROM file_groups WHERE file_id IN (
        SELECT s.file_id FROM file_segments s WHERE s.article_id IN (OLD.article_id, NEW.article_id));
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT DISTINCT ep.group_id,
           CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END,
           f.file_id, f.post_date_utc
    FROM files f
    CROSS JOIN file_segments s ON s.file_id = f.file_id
    CROSS JOIN article_locations l ON l.article_id = s.article_id
    CROSS JOIN numbering_epochs ep ON ep.epoch_id = l.epoch_id
    WHERE f.file_id IN (
        SELECT s2.file_id FROM file_segments s2 WHERE s2.article_id IN (OLD.article_id, NEW.article_id));
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
    FROM nzb_file_groups n
    CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
    CROSS JOIN files f ON f.file_id = n.file_id
    WHERE n.file_id IN (SELECT s.file_id FROM file_segments s WHERE s.article_id IN (OLD.article_id, NEW.article_id))
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = n.file_id)
      AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);
END;

CREATE TRIGGER file_groups_nzb_insert AFTER INSERT ON nzb_file_groups BEGIN
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
    FROM nzb_file_groups n
    CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
    CROSS JOIN files f ON f.file_id = n.file_id
    WHERE n.file_id = NEW.file_id AND n.group_name = NEW.group_name
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = n.file_id)
      AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);
END;
CREATE TRIGGER file_groups_nzb_delete AFTER DELETE ON nzb_file_groups BEGIN
    -- `+` as in file_groups_location_delete.
    DELETE FROM file_groups WHERE file_id = OLD.file_id
      AND +group_id = (SELECT group_id FROM newsgroups WHERE group_name = OLD.group_name)
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = OLD.file_id);
END;
CREATE TRIGGER file_groups_newsgroup_insert AFTER INSERT ON newsgroups BEGIN
    INSERT INTO file_groups(group_id, kind, file_id, post_date_utc)
    SELECT ng.group_id, CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 ELSE 3 END, f.file_id, f.post_date_utc
    FROM nzb_file_groups n
    CROSS JOIN newsgroups ng ON ng.group_name = n.group_name
    CROSS JOIN files f ON f.file_id = n.file_id
    WHERE n.group_name = NEW.group_name
      AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id = s.article_id
        WHERE s.file_id = n.file_id)
      AND NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id = n.file_id AND g.group_id = ng.group_id);
END;

-- A file that reaches another newsgroup can match a watch that has already passed it.
CREATE TRIGGER trg_watch_file_joined_group AFTER INSERT ON file_groups
WHEN EXISTS (SELECT 1 FROM watches WHERE enabled = 1 AND cursor_file_id >= NEW.file_id)
BEGIN
    INSERT INTO watch_dirty_files(file_id, is_new) VALUES (NEW.file_id,
        coalesce((SELECT is_new FROM watch_dirty_files WHERE file_id = NEW.file_id), 0));
END;
