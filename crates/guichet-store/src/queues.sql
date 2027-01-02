-- Compatible with schema 46
-- Jobs of public repositories that haven't ended. Events keep them current, and a regular
-- check finds what the events missed.
CREATE TABLE queued_jobs (
  repository INTEGER NOT NULL,
  job INTEGER NOT NULL,
  run INTEGER NOT NULL,
  attempt INTEGER NOT NULL,
  -- 0 waits for another job or run, 1 waits for a runner, 2 runs.
  state INTEGER NOT NULL,
  created INTEGER NOT NULL,
  started INTEGER,
  -- When an event or a check last showed it, in milliseconds.
  seen INTEGER NOT NULL,
  -- The workflow, name, branch and labels, as JSON.
  details TEXT NOT NULL,
  PRIMARY KEY(repository,job)
) STRICT, WITHOUT ROWID;
-- The repositories that had a job in the last week. Only these are checked.
CREATE TABLE queue_checks (
  repository INTEGER PRIMARY KEY,
  added INTEGER NOT NULL,
  -- When it last had a job, to the day.
  active INTEGER NOT NULL,
  attempted INTEGER,
  -- The last check that could read everything.
  checked INTEGER,
  error TEXT,
  -- Runs without jobs yet, because another run has to end first, as JSON.
  held TEXT NOT NULL DEFAULT '[]'
) STRICT;
INSERT INTO queue_checks(repository,added,active)
  SELECT repository,CAST(unixepoch() AS INTEGER),max(finished) FROM job_samples GROUP BY repository;
-- How long jobs usually wait for each kind of runner, as JSON.
CREATE TABLE queue_usual (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  made INTEGER NOT NULL,
  waits TEXT NOT NULL
) STRICT;
