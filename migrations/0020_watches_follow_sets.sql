-- A watch can follow a set or a set tag. Files join a set after they arrived, often long after,
-- so such a watch has to look at them again. Other watches don't care about sets.
CREATE TRIGGER trg_watch_file_joined_set AFTER INSERT ON set_members
WHEN EXISTS (SELECT 1 FROM watches WHERE enabled = 1 AND cursor_file_id >= NEW.file_id
    AND (query_ast_json LIKE '%"scope":"set"%' OR query_ast_json LIKE '%"set_tag"%'))
BEGIN
    INSERT INTO watch_dirty_files(file_id, is_new) VALUES (NEW.file_id,
        coalesce((SELECT is_new FROM watch_dirty_files WHERE file_id = NEW.file_id), 0));
END;

CREATE TRIGGER trg_watch_file_changed_set AFTER UPDATE OF set_id ON set_members
WHEN EXISTS (SELECT 1 FROM watches WHERE enabled = 1 AND cursor_file_id >= NEW.file_id
    AND (query_ast_json LIKE '%"scope":"set"%' OR query_ast_json LIKE '%"set_tag"%'))
BEGIN
    INSERT INTO watch_dirty_files(file_id, is_new) VALUES (NEW.file_id,
        coalesce((SELECT is_new FROM watch_dirty_files WHERE file_id = NEW.file_id), 0));
END;

CREATE TRIGGER trg_watch_set_tag_changed AFTER UPDATE OF set_tag ON sets
WHEN NEW.set_tag IS NOT NULL AND NEW.set_tag IS NOT OLD.set_tag
    AND EXISTS (SELECT 1 FROM watches WHERE enabled = 1 AND query_ast_json LIKE '%"set_tag"%')
BEGIN
    INSERT INTO watch_dirty_files(file_id, is_new)
    SELECT m.file_id, coalesce((SELECT is_new FROM watch_dirty_files d WHERE d.file_id = m.file_id), 0)
    FROM set_members m WHERE m.set_id = NEW.set_id;
END;
