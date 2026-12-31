-- How many events GitHub sent, by the hour they arrived in. Their contents aren't kept.
CREATE TABLE events (
  hour       INTEGER NOT NULL,
  name       TEXT NOT NULL,
  arrived    INTEGER NOT NULL,
  -- How many of them guichet didn't understand.
  unreadable INTEGER NOT NULL,
  PRIMARY KEY (hour, name)
) STRICT, WITHOUT ROWID;

-- When GitHub last said that something changed on a public pull request, for about an hour. It
-- is compared with the copy only when someone asks. So it doesn't matter whether there was a
-- copy, or which commit it had, when the event arrived.
CREATE TABLE rings (
  -- In small letters.
  repo    TEXT NOT NULL,
  -- `#` and the number of the pull request, or the name of a commit.
  what    TEXT NOT NULL,
  -- In milliseconds.
  rung_at INTEGER NOT NULL,
  PRIMARY KEY (repo, what)
) STRICT, WITHOUT ROWID;
