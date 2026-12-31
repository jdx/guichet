-- Compatible with schema 28
-- Old summaries remain readable while cron restarts affected lists from page one.
UPDATE feeds SET total=NULL, cursor=NULL, started=NULL, attempted=attempted+1
WHERE EXISTS (SELECT 1 FROM feed_entries e WHERE e.repo=feeds.repo AND e.kind=feeds.kind
              AND (e.metadata IS NULL OR e.metadata_at IS NOT e.updated));

-- Pull requests only have a seven-day webhook history. Retry unavailable revisions slowly.
ALTER TABLE activity_pulls ADD COLUMN repair_after INTEGER NOT NULL DEFAULT 0;
CREATE INDEX missing_pull_metadata ON activity_pulls(repair_after,updated)
WHERE metadata_at IS NULL AND closed IS NOT NULL;
