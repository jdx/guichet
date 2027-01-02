-- Compatible with schema 46
-- What the charts of the CI queues show, as JSON. Worked out every half hour.
CREATE TABLE queue_charts (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  made INTEGER NOT NULL,
  charts TEXT NOT NULL,
  -- How many kinds of runners have none, because there are too many.
  uncharted INTEGER NOT NULL
) STRICT;
-- Jobs that had to wait for an approval or for another run. GitHub's time of creation is before
-- that, so it doesn't tell how long they waited for a runner.
CREATE TABLE held_jobs (
  repository INTEGER NOT NULL,
  job INTEGER NOT NULL,
  held INTEGER NOT NULL,
  -- When it began to wait for a runner, if that is known.
  queued INTEGER,
  PRIMARY KEY(repository,job)
) STRICT, WITHOUT ROWID;
