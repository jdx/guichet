-- The beginning of the last word, while someone waits for the user. Anyone can have written it.
ALTER TABLE states ADD COLUMN word_text TEXT;

-- Read these again, even if nothing has changed, to get it.
UPDATE states SET etag = NULL WHERE waiting;
