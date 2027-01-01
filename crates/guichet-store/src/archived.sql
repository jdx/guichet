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
WHERE repo NOT IN (SELECT repo FROM feed_repositories);
