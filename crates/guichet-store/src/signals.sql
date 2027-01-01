-- Compatible with schema 32
CREATE TABLE run_signals (
    repo TEXT NOT NULL, run INTEGER NOT NULL, head TEXT NOT NULL,
    attempt INTEGER NOT NULL, phase INTEGER NOT NULL, seen INTEGER NOT NULL,
    PRIMARY KEY(repo,run)
) STRICT, WITHOUT ROWID;
CREATE INDEX recent_signals ON run_signals(seen);
CREATE INDEX recent_rings ON rings(rung_at);
