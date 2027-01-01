-- Compatible with schema 29
-- Names are for deployments and new pulls that have no repository ID yet.
CREATE TABLE archived (
  repo_id INTEGER NOT NULL,
  repo TEXT NOT NULL COLLATE NOCASE,
  PRIMARY KEY(repo_id,repo)
) STRICT, WITHOUT ROWID;
CREATE INDEX archived_name ON archived(repo);

-- Keep old names through renames unless another active repository takes the name.
CREATE VIEW archived_names AS SELECT repo FROM archived
WHERE NOT EXISTS (SELECT 1 FROM feed_repositories f WHERE f.repo=lower(archived.repo))
  AND NOT EXISTS (SELECT 1 FROM pulls p WHERE p.repo COLLATE NOCASE=archived.repo
                  AND p.facts->>'$.repo_id' NOT IN (SELECT repo_id FROM archived));

-- An old subject can still have a waiting state after an issue moves.
CREATE VIEW moved_to_archive AS
SELECT old.subject_id FROM items old JOIN items here ON here.id=old.moved_to
JOIN subjects s ON s.id=here.subject_id JOIN archived a ON a.repo_id=s.repo_id
WHERE old.moved_to IS NOT NULL AND old.subject_id IS NOT NULL;

-- Compare request start times, even for active repositories. Keep the catalog
-- in one row so a refresh doesn't write a timestamp for every installation ID.
ALTER TABLE feed_catalog ADD COLUMN listed_ids TEXT;
CREATE TABLE archive_checks (
  repo_id INTEGER PRIMARY KEY,
  requested INTEGER NOT NULL
) STRICT;
CREATE INDEX feed_by_id ON feed_repositories(github_id);
