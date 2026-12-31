-- The login of the GitHub App for lookups. One row. `error` is set while it fails.
-- `me` is the user's name on GitHub, which only their own login can tell.
CREATE TABLE app_login (
  id           INTEGER PRIMARY KEY CHECK (id = 1),
  error        TEXT,
  failed_since INTEGER,
  me           TEXT,
  me_at        INTEGER
) STRICT;

INSERT INTO app_login (id) VALUES (1);
