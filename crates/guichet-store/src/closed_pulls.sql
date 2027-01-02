-- Compatible with schema 42
-- Recently closed, merged or draft pull requests, so a lagging GitHub search
-- doesn't put them back on Ship before the index catches up.
CREATE TABLE closed_pulls (
  repo       TEXT NOT NULL,
  number     INTEGER NOT NULL,
  closed_at  INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  PRIMARY KEY (repo, number)
) STRICT, WITHOUT ROWID;
