-- A compact copy of what lists read about each file, so that grouping, counting and sorting
-- millions of files does not read a row of `files` and of three other tables for each of them.
-- `catalog/file_index` fills it in the background and describes it. All of it is derived: with
-- these tables empty, every list is still right, only slower.
--
-- Nothing that is stored is read or written here, however large the catalog is.

-- Files with neighbouring IDs form a block. `version` grows each time a block is stored, and
-- each time so much of it changed that it has to be read again as a whole. `stored` tells which
-- of its columns `file_index` has.
CREATE TABLE file_index_blocks (
    block INTEGER PRIMARY KEY,
    version INTEGER NOT NULL,
    stored INTEGER NOT NULL
) STRICT;

-- The columns of one block for one type of file.
CREATE TABLE file_index (
    part INTEGER PRIMARY KEY,
    data BLOB NOT NULL
) STRICT;

-- Files that changed since their block was stored. Lists read these anew.
CREATE TABLE file_index_changes (
    file_id INTEGER PRIMARY KEY,
    change INTEGER NOT NULL
) STRICT;

-- Crawls, the joining of split files and the removal of files write with triggers off, and note
-- the changes themselves. A file that was just added needs no note where its block is not stored
-- yet, but the triggers can't tell cheaply and note it anyway.
CREATE TRIGGER file_index_file_insert AFTER INSERT ON files BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (NEW.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_file_update AFTER UPDATE OF content_type, display_filename, extension,
    normalized_sender, normalized_subject, post_date_utc, known_bytes, completeness, availability
ON files BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (NEW.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_file_delete AFTER DELETE ON files BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (OLD.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_group_insert AFTER INSERT ON file_groups BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (NEW.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_group_delete AFTER DELETE ON file_groups BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (OLD.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_member_insert AFTER INSERT ON set_members BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (NEW.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_member_update AFTER UPDATE OF set_id, file_id, ordinal ON set_members BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (OLD.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
    INSERT INTO file_index_changes(file_id, change) VALUES (NEW.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_member_delete AFTER DELETE ON set_members BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (OLD.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_segment_insert AFTER INSERT ON file_segments BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (NEW.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_segment_update AFTER UPDATE OF file_id, part_number, range_start, range_end, variant_id
ON file_segments BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (OLD.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
    INSERT INTO file_index_changes(file_id, change) VALUES (NEW.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
CREATE TRIGGER file_index_segment_delete AFTER DELETE ON file_segments BEGIN
    INSERT INTO file_index_changes(file_id, change) VALUES (OLD.file_id, 1)
    ON CONFLICT(file_id) DO UPDATE SET change = change + 1;
END;
