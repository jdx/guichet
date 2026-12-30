-- The user doesn't want to hear about it anymore, whoever writes there. For a moved issue,
-- it is on the item where the issue is now.
ALTER TABLE items ADD COLUMN ignored_at INTEGER;
CREATE INDEX items_ignored ON items (ignored_at) WHERE ignored_at IS NOT NULL;
