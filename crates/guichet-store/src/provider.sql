-- Compatible with schema 37
-- Standalone work shares the item ID space without a fictitious GitHub subject.
ALTER TABLE items ADD COLUMN provider_key TEXT;
CREATE UNIQUE INDEX provider_item ON items(provider_key) WHERE provider_key IS NOT NULL;

CREATE TABLE provider_work (
    item INTEGER PRIMARY KEY REFERENCES items(id),
    provider TEXT NOT NULL,
    external_id TEXT NOT NULL,
    resource TEXT NOT NULL,
    kind TEXT NOT NULL,
    due INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('open','resolved','cancelled')),
    title TEXT NOT NULL,
    updated INTEGER NOT NULL
) STRICT;

CREATE INDEX due_incidents ON provider_work(due, item) WHERE state = 'open';

CREATE TABLE provider_history (
    event INTEGER PRIMARY KEY,
    item INTEGER NOT NULL REFERENCES provider_work(item),
    seq INTEGER NOT NULL,
    state TEXT NOT NULL,
    title TEXT NOT NULL,
    received INTEGER NOT NULL,
    UNIQUE(item, seq)
) STRICT;
