-- Compatible with schema 25
-- Milliseconds. Existing repositories do not count toward the initial indexing rate.
ALTER TABLE feeds ADD COLUMN first_reconciled INTEGER;

-- One row per UTC hour. Only cron and queue work contributes to these counters.
CREATE TABLE sync_usage (
  hour INTEGER PRIMARY KEY,
  latest INTEGER NOT NULL,
  first INTEGER NOT NULL,
  last_batch INTEGER,
  last_scheduled INTEGER,
  scheduled INTEGER NOT NULL,
  batches INTEGER NOT NULL,
  rows_read INTEGER NOT NULL,
  rows_written INTEGER NOT NULL,
  unavailable INTEGER NOT NULL,
  observed INTEGER,
  remaining INTEGER,
  quota INTEGER,
  resets INTEGER
) STRICT;
