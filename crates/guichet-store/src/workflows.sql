-- Keep the latest completion, including successes so a delayed failure
-- cannot undo recovery. Forget all state when a repository leaves the app.
CREATE TABLE workflow_results (
  repo TEXT NOT NULL REFERENCES feed_repositories(repo) ON DELETE CASCADE,
  workflow INTEGER NOT NULL,
  number INTEGER NOT NULL,
  run INTEGER NOT NULL,
  attempt INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  name TEXT NOT NULL,
  failed INTEGER NOT NULL,
  PRIMARY KEY(repo,workflow)
) STRICT, WITHOUT ROWID;
CREATE INDEX workflow_failures ON workflow_results(updated) WHERE failed = 1;
