-- The user's open pull requests that aren't drafts. A row is gone once GitHub's search
-- doesn't find its pull request anymore.
CREATE TABLE pulls (
  repo       TEXT NOT NULL,
  number     INTEGER NOT NULL,
  title      TEXT NOT NULL,
  -- When something last changed there, according to GitHub.
  updated_at INTEGER NOT NULL,
  -- When to look at it again.
  due_at     INTEGER NOT NULL,
  -- What the last look that worked found, as JSON.
  facts      TEXT,
  -- Why the last look failed.
  error      TEXT,
  PRIMARY KEY (repo, number)
) STRICT;

-- The last search for them. One row.
CREATE TABLE pull_search (
  id       INTEGER PRIMARY KEY CHECK (id = 1),
  -- When to search again.
  next_at  INTEGER NOT NULL,
  -- The last one that worked.
  found_at INTEGER,
  -- GitHub said that it couldn't list everything.
  partial  INTEGER NOT NULL DEFAULT 0,
  error    TEXT
) STRICT;

INSERT INTO pull_search (id, next_at) VALUES (1, 0);

-- Which review bots review in which repository.
CREATE TABLE reviewers (
  repo_id INTEGER NOT NULL,
  name    TEXT NOT NULL,
  seen_at INTEGER NOT NULL,
  PRIMARY KEY (repo_id, name)
) STRICT;
