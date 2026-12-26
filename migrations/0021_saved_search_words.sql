-- The search words belong to a saved search and to a collection as much as its filters do.
ALTER TABLE saved_searches ADD COLUMN search_phrase TEXT;
ALTER TABLE virtual_scopes ADD COLUMN search_phrase TEXT;
