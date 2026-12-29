-- What the independent check didn't find, as a JSON list of names.
ALTER TABLE comparison ADD COLUMN names TEXT NOT NULL DEFAULT '[]';
