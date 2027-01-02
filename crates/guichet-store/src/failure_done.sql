-- Compatible with schema 46
-- It belongs to one attempt, so the next failure is listed whichever Worker saves it.
-- An older Worker goes on listing what is done.
ALTER TABLE provider_work ADD COLUMN done_at INTEGER;

DROP VIEW main_failures;
CREATE VIEW main_failures AS
SELECT w.*, p.item,p.agent,p.note,p.outcome,p.agent_until,p.activity,p.done_at,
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
