-- Compatible with schema 29
-- Names are for deployments and new pulls that have no repository ID yet.
CREATE TABLE archived (
  repo_id INTEGER PRIMARY KEY,
  repo TEXT NOT NULL COLLATE NOCASE,
  installed INTEGER NOT NULL
) STRICT;
CREATE INDEX archived_name ON archived(repo);
