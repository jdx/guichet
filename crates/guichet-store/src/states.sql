-- What guichet saw when it last looked at an issue, pull request or discussion.
CREATE TABLE states (
  subject_id    INTEGER PRIMARY KEY REFERENCES subjects (id),
  -- When to look again. Without a time, only a new notification leads to it.
  due_at        INTEGER,
  -- There was a notification since the last look.
  notified      INTEGER NOT NULL DEFAULT 0,
  etag          TEXT,
  -- Why the last look failed.
  error         TEXT,
  -- GitHub doesn't show it to guichet, it is gone, or it has too much from machines.
  hidden        INTEGER NOT NULL DEFAULT 0,
  closed        INTEGER NOT NULL DEFAULT 0,
  -- The user has written something there. NULL if guichet can't tell.
  answered      INTEGER,
  -- The last word that a person had there: who, and when.
  word_by       TEXT,
  word_at       INTEGER,
  -- It was still open at this time, so closing it answered what was written until then.
  open_at       INTEGER,
  -- It was someone else's, and nobody has answered.
  waiting       INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX states_due ON states (due_at) WHERE due_at IS NOT NULL;
CREATE INDEX states_waiting ON states (word_at) WHERE waiting;
CREATE INDEX states_unknown ON states (subject_id) WHERE hidden OR error IS NOT NULL;
CREATE INDEX threads_by_subject ON threads (subject_id);

-- Everything that was saved before is looked at once.
INSERT INTO states (subject_id, due_at)
SELECT s.id, coalesce((
  SELECT max(a.updated_at)
  FROM threads t JOIN arrivals a ON a.source = t.source AND a.thread_key = t.key
  WHERE t.subject_id = s.id
), 0)
FROM subjects s WHERE s.type IN ('Issue', 'PullRequest', 'Discussion');
