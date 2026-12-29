-- A piece of work. Each subject and each unrecognized thread has one.
CREATE TABLE items (
  id         INTEGER PRIMARY KEY,
  subject_id INTEGER UNIQUE REFERENCES subjects (id),
  thread_id  INTEGER UNIQUE REFERENCES threads (id),
  created_at INTEGER NOT NULL,
  -- Where the issue is now, if it was moved.
  moved_to   INTEGER REFERENCES items (id),
  CHECK (subject_id IS NULL OR thread_id IS NULL)
) STRICT;

-- To find an item by its link.
CREATE INDEX subjects_by_link ON subjects (ref, lower(repo));

-- Who worked on an item, and when. A claim without an end is still held.
CREATE TABLE claims (
  id         INTEGER PRIMARY KEY,
  item_id    INTEGER NOT NULL REFERENCES items (id),
  agent      TEXT NOT NULL,
  session    TEXT NOT NULL,
  started_at INTEGER NOT NULL,
  ended_at   INTEGER
) STRICT;

CREATE UNIQUE INDEX one_claim_per_item ON claims (item_id) WHERE ended_at IS NULL;

-- What was saved before there were items.
INSERT INTO items (subject_id, created_at)
SELECT subject_id, min(first_saved_at) FROM threads
WHERE subject_id IS NOT NULL GROUP BY subject_id;

INSERT INTO items (thread_id, created_at)
SELECT id, first_saved_at FROM threads WHERE subject_id IS NULL;
