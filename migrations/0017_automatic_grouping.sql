-- Sets are kept up to date in the background (catalog/auto_grouping.rs).

-- The grouping keys that each file supports, as 64-bit hashes, so that the files which
-- belong with a new one are found without reading the rest of the catalog. Derived from
-- `files`: a row whose file is gone is ignored.
CREATE TABLE grouping_keys (
    key INTEGER NOT NULL,
    file_id INTEGER NOT NULL,
    PRIMARY KEY (key, file_id)
) STRICT, WITHOUT ROWID;

-- Files up to this ID have been grouped. Existing catalogs start from the beginning.
CREATE TABLE grouping_progress (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    after_file_id INTEGER NOT NULL
) STRICT;
INSERT INTO grouping_progress(id, after_file_id) VALUES (1, 0);

-- A key now names its content type too. Photos and videos with the same title
-- are different sets, which the unique key did not allow before.
UPDATE set_group_keys
SET group_key = (SELECT s.content_type FROM sets s WHERE s.set_id = set_group_keys.set_id) || ':' || group_key
WHERE group_key NOT LIKE 'manual:%';
UPDATE grouping_rejections
SET group_key = (SELECT f.content_type FROM files f WHERE f.file_id = grouping_rejections.file_id) || ':' || group_key
WHERE group_key NOT LIKE 'manual:%';
