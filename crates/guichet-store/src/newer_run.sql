-- Compatible with schema 46
-- A newer run or attempt that hasn't ended, as of the check at `newer_seen`. An older Worker
-- doesn't change these, so they only count while `checked` is the same.
ALTER TABLE workflow_results ADD COLUMN newer_run INTEGER;
ALTER TABLE workflow_results ADD COLUMN newer_attempt INTEGER;
ALTER TABLE workflow_results ADD COLUMN newer_status TEXT;
ALTER TABLE workflow_results ADD COLUMN newer_seen INTEGER;
-- When a run after the failure last ended. A check that began before that may not know it.
ALTER TABLE workflow_results ADD COLUMN newer_ended INTEGER;
