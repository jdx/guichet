-- Compatible with schema 25
-- Older writers can replace a summary without its metadata. Only use matching versions.
ALTER TABLE feed_entries ADD COLUMN metadata TEXT;
ALTER TABLE feed_entries ADD COLUMN metadata_at INTEGER;
ALTER TABLE activity_pulls ADD COLUMN metadata TEXT;
ALTER TABLE activity_pulls ADD COLUMN metadata_at INTEGER;
