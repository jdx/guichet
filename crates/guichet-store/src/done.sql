-- "Nothing to do": the user has dealt with everything written until this time. It is the
-- time of the last word that they saw, so whatever is written later shows up again.
ALTER TABLE states ADD COLUMN done_until INTEGER;
-- When they said so.
ALTER TABLE states ADD COLUMN done_at INTEGER;
-- It is the user's own. NULL if guichet hasn't seen it since it knows about this.
ALTER TABLE states ADD COLUMN mine INTEGER;

CREATE INDEX states_done ON states (done_at) WHERE done_at IS NOT NULL;
-- To find all places of a moved issue. Few have moved.
CREATE INDEX items_by_new_place ON items (moved_to) WHERE moved_to IS NOT NULL;

-- Read these again, even if nothing has changed, to know whose they are.
UPDATE states SET etag = NULL WHERE waiting;
