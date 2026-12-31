-- The user's own pull requests that they don't want to see as stuck, until another person writes
-- there. This is apart from `pulls`, whose rows are gone while a pull request is a draft.
CREATE TABLE hidden_pulls (
  repo_id   INTEGER NOT NULL,
  number    INTEGER NOT NULL,
  hidden_at INTEGER NOT NULL,
  PRIMARY KEY (repo_id, number)
) STRICT;
