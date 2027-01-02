-- Compatible with schema 38
-- A provider supplies a complete snapshot on each update. One row per attempt.
CREATE TABLE builds (
    provider TEXT NOT NULL,
    id TEXT NOT NULL,
    repo TEXT NOT NULL,
    task TEXT NOT NULL,
    seq INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued','running','succeeded','failed','cancelled','infrastructure_error')),
    first_seen INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    report TEXT NOT NULL,
    PRIMARY KEY(provider,id)
) STRICT;
CREATE INDEX builds_recent ON builds(updated DESC,provider,id);
