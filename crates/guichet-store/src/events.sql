-- How many events GitHub sent, by the hour they arrived in. Their contents aren't kept.
CREATE TABLE events (
  hour       INTEGER NOT NULL,
  name       TEXT NOT NULL,
  arrived    INTEGER NOT NULL,
  -- How many of them guichet didn't understand.
  unreadable INTEGER NOT NULL,
  PRIMARY KEY (hour, name)
) STRICT, WITHOUT ROWID;

-- The same table as before, with `head` and `rung_at`. They have to come before `copy`, or
-- reading them would mean reading all of it. The copies are read again when someone asks.
DROP TABLE copies;
CREATE TABLE copies (
  -- As it was asked for, in small letters.
  repo       TEXT NOT NULL,
  number     INTEGER NOT NULL,
  -- When the last read began, in milliseconds, also if it failed. Nothing older is saved.
  read_at    INTEGER,
  -- Until then, nobody else reads it.
  busy_until INTEGER NOT NULL DEFAULT 0,
  -- The newest commit in the last copy.
  head       TEXT,
  -- When GitHub last said that something changed there, in milliseconds.
  rung_at    INTEGER,
  -- Why the last read failed.
  error      TEXT,
  -- What was read, as JSON. It is long, so it comes last.
  copy       TEXT,
  PRIMARY KEY (repo, number)
) STRICT;
