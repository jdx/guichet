-- What the independent check found the last time. One row.
CREATE TABLE comparison (
  id      INTEGER PRIMARY KEY CHECK (id = 1),
  at      INTEGER NOT NULL,
  missing INTEGER NOT NULL,
  late    INTEGER NOT NULL,
  unread  INTEGER NOT NULL
) STRICT;
