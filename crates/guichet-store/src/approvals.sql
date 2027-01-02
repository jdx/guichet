-- Compatible with schema 42
CREATE TABLE provider_approvals (
    provider TEXT NOT NULL,
    id TEXT NOT NULL,
    request TEXT, -- NULL reserves a withdrawn ID before delivery
    expires INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','approved','denied','cancelled','superseded')),
    updated INTEGER NOT NULL,
    receipt TEXT,
    CHECK(request IS NOT NULL OR state IN ('cancelled','superseded')),
    PRIMARY KEY(provider,id)
) STRICT;
CREATE INDEX approvals_pending ON provider_approvals(expires,provider,id) WHERE state='pending';
CREATE INDEX approvals_recent ON provider_approvals(updated DESC,provider,id)
    WHERE request IS NOT NULL AND state!='pending';
