-- Older writers use ON CONFLICT(repo,workflow), so this upgrade is incompatible.
ALTER TABLE workflow_results RENAME TO previous_results;
CREATE TABLE workflow_results (
  repo TEXT NOT NULL REFERENCES feed_repositories(repo) ON DELETE CASCADE,
  workflow INTEGER NOT NULL,
  number INTEGER NOT NULL,
  run INTEGER NOT NULL,
  attempt INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  name TEXT NOT NULL,
  failed INTEGER NOT NULL,
  event TEXT NOT NULL,
  checked INTEGER,
  retry_until INTEGER,
  PRIMARY KEY(repo,workflow,event)
) STRICT, WITHOUT ROWID;

-- Don't guess the trigger. Keep old failures visible until GitHub identifies the run.
INSERT INTO workflow_results SELECT *, '', NULL, NULL FROM previous_results;
DROP TABLE previous_results;
CREATE INDEX workflow_failures ON workflow_results(updated) WHERE failed = 1;
