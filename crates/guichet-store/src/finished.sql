-- Look once at everything that is claimed. Where it was closed after the claim began, that
-- ends the claim. Without the ETag, GitHub sends the time of closing again.
UPDATE states SET due_at = unixepoch(), etag = NULL
WHERE NOT hidden AND subject_id IN (
  SELECT i.subject_id FROM claims c JOIN items i ON coalesce(i.moved_to, i.id) = c.item_id
  WHERE c.ended_at IS NULL
);
