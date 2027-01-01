-- Compatible with schema 32
ALTER TABLE claims ADD COLUMN active_at INTEGER;
ALTER TABLE claims ADD COLUMN waiting TEXT;
ALTER TABLE claims ADD COLUMN handed_to TEXT;
ALTER TABLE claims ADD COLUMN previous_claim INTEGER;
CREATE UNIQUE INDEX claim_successor ON claims(previous_claim) WHERE previous_claim IS NOT NULL;
