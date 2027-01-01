-- Compatible with schema 36
CREATE TABLE inventory (
  id INTEGER PRIMARY KEY CHECK(id=1),
  owner TEXT NOT NULL,
  attempted INTEGER NOT NULL,
  checked INTEGER,
  snapshot TEXT,
  failed INTEGER NOT NULL DEFAULT 0
) STRICT;
