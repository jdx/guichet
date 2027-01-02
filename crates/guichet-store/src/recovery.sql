-- Older Workers would offer obsolete investigations and show duplicate incidents.
ALTER TABLE provider_work ADD COLUMN recovery INTEGER;
ALTER TABLE provider_work ADD COLUMN validation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE provider_work ADD COLUMN recovery_ref TEXT;
ALTER TABLE provider_work ADD COLUMN recovery_attempt INTEGER;
ALTER TABLE provider_work ADD COLUMN recovery_checked INTEGER;
ALTER TABLE provider_work ADD COLUMN verified_until INTEGER;
CREATE INDEX recovery_run ON provider_work(recovery) WHERE recovery IS NOT NULL;

-- The reserved provider cannot be named in WORK_PROVIDERS. Run IDs are
-- global, but bind the reservation to the installation repository ID too.
CREATE VIEW main_failures AS
SELECT w.*, p.item,p.agent,p.note,p.outcome,p.agent_until,p.activity,
       -- In-flight validation is revocable by a completion event. Only a
       -- confirmed handoff is eligible for background verification.
       CASE WHEN p.recovery_checked IS NOT NULL THEN p.recovery END AS recovery,
       p.recovery_ref,p.recovery_attempt,p.verified_until,
       CASE WHEN p.outcome='escalated' THEN 0
            ELSE max(coalesce(w.retry_until,0),coalesce(p.verified_until,0),
                     CASE WHEN p.agent IS NOT NULL AND p.outcome IS NULL
                          THEN p.agent_until ELSE 0 END) END AS quiet_until
FROM workflow_results w JOIN feed_repositories f USING(repo)
LEFT JOIN items i ON i.provider_key=json_array('@main',f.github_id||'/'||w.run||'/'||w.attempt)
LEFT JOIN provider_work p ON p.item=i.id
WHERE w.failed=1;

-- Only populated inside a workflow result transaction. Identify displaced
-- attempts after applying the existing run ordering and legacy trigger rules.
CREATE TABLE replacing_failures(item INTEGER PRIMARY KEY) STRICT;
