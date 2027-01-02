-- Compatible with schema 38
-- Existing incidents and reports from an older Worker stay human-only.
ALTER TABLE provider_work ADD COLUMN agent_until INTEGER;
ALTER TABLE provider_work ADD COLUMN shared INTEGER NOT NULL DEFAULT 0;
ALTER TABLE provider_work ADD COLUMN agent TEXT;
ALTER TABLE provider_work ADD COLUMN session TEXT;
ALTER TABLE provider_work ADD COLUMN activity INTEGER;
ALTER TABLE provider_work ADD COLUMN note TEXT;
ALTER TABLE provider_work ADD COLUMN outcome TEXT CHECK(outcome IN ('investigated','escalated'));
CREATE INDEX available_incidents ON provider_work(due,item)
    WHERE state='open' AND agent_until IS NOT NULL AND outcome IS NULL;
