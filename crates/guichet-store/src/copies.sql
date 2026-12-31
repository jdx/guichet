-- Pull requests as guichet last read them on GitHub, for everyone who asks. Only public ones.
CREATE TABLE copies (
  -- As it was asked for, in small letters.
  repo       TEXT NOT NULL,
  number     INTEGER NOT NULL,
  -- When the last read began, in milliseconds, also if it failed. Nothing older is saved.
  read_at    INTEGER,
  -- Until then, nobody else reads it.
  busy_until INTEGER NOT NULL DEFAULT 0,
  -- Why the last read failed.
  error      TEXT,
  -- What was read, as JSON. It is long, so it comes last.
  copy       TEXT,
  PRIMARY KEY (repo, number)
) STRICT;
