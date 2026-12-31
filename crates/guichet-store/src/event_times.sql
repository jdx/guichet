-- Milliseconds since the epoch. Existing hourly counts cannot tell us exact times.
ALTER TABLE events ADD COLUMN last_delivery INTEGER;

-- One sample for the whole installation. Keep no payloads or repository names.
ALTER TABLE feed_catalog ADD COLUMN delivered INTEGER;
ALTER TABLE feed_catalog ADD COLUMN refreshed INTEGER;
