-- Times are seconds since 1970, in UTC.
CREATE TABLE subjects (
  id      INTEGER PRIMARY KEY,
  repo_id INTEGER NOT NULL,
  repo    TEXT NOT NULL,
  private INTEGER NOT NULL,
  type    TEXT NOT NULL,
  ref     TEXT NOT NULL,
  UNIQUE (repo_id, type, ref)
) STRICT;

CREATE TABLE threads (
  id             INTEGER PRIMARY KEY,
  source         TEXT NOT NULL,
  key            TEXT NOT NULL,
  subject_id     INTEGER REFERENCES subjects (id),
  first_saved_at INTEGER NOT NULL,
  UNIQUE (source, key)
) STRICT;

CREATE TABLE checks (
  id           INTEGER PRIMARY KEY,
  kind         TEXT NOT NULL,
  started_at   INTEGER NOT NULL,
  finished_at  INTEGER,
  result       TEXT NOT NULL DEFAULT 'running',
  new_arrivals INTEGER NOT NULL DEFAULT 0,
  read         INTEGER,
  counted      INTEGER,
  overlaps     INTEGER,
  removed      INTEGER,
  error        TEXT
) STRICT;

CREATE INDEX checks_by_result ON checks (result, finished_at);

CREATE TABLE arrivals (
  id         INTEGER PRIMARY KEY,
  source     TEXT NOT NULL,
  thread_key TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  reason     TEXT NOT NULL,
  latest_url TEXT NOT NULL,
  saved_at   INTEGER NOT NULL,
  check_id   INTEGER REFERENCES checks (id),
  payload    TEXT NOT NULL,
  outcome    TEXT,
  UNIQUE (source, thread_key, updated_at, reason, latest_url)
) STRICT;

CREATE INDEX arrivals_by_check ON arrivals (check_id);

-- What the last complete full read found, in the source's order:
-- [[thread key, updated_at], ...]. One row, because D1 counts rows written.
CREATE TABLE lists (
  source   TEXT PRIMARY KEY,
  check_id INTEGER NOT NULL REFERENCES checks (id),
  entries  TEXT NOT NULL
) STRICT;
