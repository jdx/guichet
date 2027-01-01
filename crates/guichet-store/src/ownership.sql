-- Compatible with schema 32
ALTER TABLE claims ADD COLUMN active_at INTEGER;
ALTER TABLE claims ADD COLUMN waiting TEXT;
