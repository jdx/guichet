-- Compatible with schema 39
-- GitHub creation times in Unix seconds. Existing rows stay unknown until refreshed.
ALTER TABLE states ADD COLUMN created_at INTEGER;
ALTER TABLE pulls ADD COLUMN created_at INTEGER;
