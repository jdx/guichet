-- Compatible with schema 42
CREATE TABLE approval_keys (
    owner TEXT PRIMARY KEY,
    credential TEXT NOT NULL,
    counter INTEGER NOT NULL
) STRICT;

-- A second start invalidates the previous prompt for this owner and origin.
CREATE TABLE approval_prompts (
    owner TEXT PRIMARY KEY,
    id TEXT NOT NULL,
    expires INTEGER NOT NULL,
    ceremony TEXT NOT NULL
) STRICT;
