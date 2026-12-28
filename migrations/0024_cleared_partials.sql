-- Set when the user takes an interrupted download off the list. Its parts stay for as long as
-- those of any other, and it is listed again once a download goes on from them.
ALTER TABLE download_partials ADD COLUMN cleared INTEGER NOT NULL DEFAULT 0 CHECK (cleared IN (0, 1));
