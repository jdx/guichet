-- The status after the last complete full read, for the page. One row.
CREATE TABLE reports (
  id       INTEGER PRIMARY KEY CHECK (id = 1),
  check_id INTEGER NOT NULL REFERENCES checks (id),
  report   TEXT NOT NULL
) STRICT;
