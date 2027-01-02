-- Compatible with schema 38
ALTER TABLE inventory ADD COLUMN private_issues TEXT;
ALTER TABLE inventory ADD COLUMN private_checked INTEGER;
ALTER TABLE inventory ADD COLUMN private_turn INTEGER NOT NULL DEFAULT 0;
