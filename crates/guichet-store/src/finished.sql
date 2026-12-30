-- What never sent a notification has no state yet.
INSERT INTO states (subject_id)
SELECT s.id FROM claims c JOIN items i ON i.id = c.item_id JOIN subjects s ON s.id = i.subject_id
WHERE c.ended_at IS NULL AND s.type IN ('Issue', 'PullRequest', 'Discussion')
ON CONFLICT DO NOTHING;

-- Look once at everything that is claimed. Where it was closed after the claim began, that
-- ends the claim. Without the ETag, GitHub sends the time of closing again.
UPDATE states SET due_at = unixepoch(), etag = NULL
WHERE NOT hidden AND subject_id IN (
  SELECT i.subject_id FROM claims c JOIN items i ON coalesce(i.moved_to, i.id) = c.item_id
  WHERE c.ended_at IS NULL
);
