-- The repositories where guichet looks for deployments that wait for the user. One that had
-- neither an open pull request of theirs nor a deployment for a week is deleted.
CREATE TABLE deploys (
  repo    TEXT PRIMARY KEY COLLATE NOCASE,
  seen_at INTEGER NOT NULL,
  due_at  INTEGER NOT NULL,
  -- What waits for the user, as JSON. NULL if nothing does.
  waiting TEXT,
  -- How many wait for something or someone else.
  others  INTEGER NOT NULL DEFAULT 0,
  -- Why the last look couldn't read everything.
  error   TEXT
) STRICT, WITHOUT ROWID;
