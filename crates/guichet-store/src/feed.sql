-- Membership comes from a complete listing of the app's installations.
CREATE TABLE feed_catalog (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  checked INTEGER,
  dirty INTEGER
) STRICT;
INSERT INTO feed_catalog(singleton) VALUES(1);

CREATE TABLE feed_repositories (
  repo TEXT PRIMARY KEY,
  github_id INTEGER NOT NULL,
  seed_at INTEGER
) STRICT, WITHOUT ROWID;

CREATE INDEX feed_seed ON feed_repositories(seed_at) WHERE seed_at IS NOT NULL;

-- A webhook can arrive before the first installation listing.
CREATE TABLE feed_wakes (
  repo TEXT NOT NULL,
  kind TEXT NOT NULL,
  dirty INTEGER NOT NULL,
  PRIMARY KEY(repo,kind)
) STRICT, WITHOUT ROWID;

-- One resumable scan per public repository and kind. Times are milliseconds.
CREATE TABLE feeds (
  repo TEXT NOT NULL,
  kind TEXT NOT NULL,
  attempted INTEGER NOT NULL DEFAULT 0,
  checked INTEGER,
  reconciled INTEGER,
  started INTEGER,
  cursor TEXT,
  total INTEGER,
  dirty INTEGER,
  failed INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (repo, kind),
  FOREIGN KEY (repo) REFERENCES feed_repositories(repo) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE TABLE feed_entries (
  repo TEXT NOT NULL,
  kind TEXT NOT NULL,
  number INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  closed INTEGER NOT NULL,
  title TEXT NOT NULL,
  seen INTEGER,
  PRIMARY KEY (repo, kind, number),
  FOREIGN KEY (repo, kind) REFERENCES feeds(repo, kind) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE INDEX feed_order ON feed_entries(repo, updated, number, kind);
CREATE INDEX feed_open ON feed_entries(repo, updated, number, kind) WHERE closed = 0;
