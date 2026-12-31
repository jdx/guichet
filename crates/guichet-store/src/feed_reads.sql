-- Compatible with schema 25
-- One exact update per item. Repository removal or name reuse clears its marks.
CREATE TABLE feed_reads (
  repo TEXT NOT NULL REFERENCES feed_repositories(repo) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  number INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  PRIMARY KEY(repo,kind,number)
) STRICT, WITHOUT ROWID;
