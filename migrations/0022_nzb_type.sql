-- NZB files get a type of their own, `nzb`. Until now they counted as archives.
--
-- Only the text of the schema changes: the CHECKs allow one value more, and the triggers know
-- its number in `file_groups.kind`, which is 4. The stored rows meet the wider CHECKs as they
-- are, so no table is read or written again, however large the catalog is. This is the way
-- that SQLite describes for such a change (https://sqlite.org/lang_altertable.html#otheralter).
-- `catalog/nzb_files.rs` runs this file, makes sure that every place was found, and raises
-- `schema_version`. It also moves the known .nzb files to the new type, in short steps.
PRAGMA writable_schema=ON;
UPDATE sqlite_schema
SET sql = replace(sql, 'CHECK (content_type IN (''photos'', ''videos'', ''archives'', ''unidentified''))',
                       'CHECK (content_type IN (''photos'', ''videos'', ''archives'', ''unidentified'', ''nzb''))')
WHERE type = 'table' AND name IN ('files', 'sets');
UPDATE sqlite_schema
SET sql = replace(sql, 'CHECK (kind BETWEEN 0 AND 3)', 'CHECK (kind BETWEEN 0 AND 4)')
WHERE type = 'table' AND name IN ('file_groups', 'group_file_counts');
UPDATE sqlite_schema
SET sql = replace(sql, 'WHEN ''archives'' THEN 2 ELSE 3 END', 'WHEN ''archives'' THEN 2 WHEN ''nzb'' THEN 4 ELSE 3 END')
WHERE type = 'trigger' AND name GLOB 'file_groups_*';
