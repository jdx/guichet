-- What the checks remember from one run to the next, and whose turn it is. One
-- row. `busy_until` is set while a check runs, so one that is still set afterwards
-- was cut off.
CREATE TABLE catcher (
  id         INTEGER PRIMARY KEY CHECK (id = 1),
  memory     TEXT,
  busy_until INTEGER,
  next_at    INTEGER NOT NULL
) STRICT;

INSERT INTO catcher (id, next_at) VALUES (1, 0);
