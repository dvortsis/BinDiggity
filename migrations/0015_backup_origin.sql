-- Who made a backup. Only automatic ones are ever removed without being asked for, so every
-- backup from before this version counts as made by hand and stays until the user deletes it.
ALTER TABLE backup_receipts
    ADD COLUMN origin TEXT NOT NULL DEFAULT 'manual' CHECK (origin IN ('manual', 'auto'));

INSERT INTO automation_switches(switch_key, enabled, updated_at_utc) VALUES
    ('auto_backup_full', 0, unixepoch()),
    ('auto_backup_cleanup', 1, unixepoch());
