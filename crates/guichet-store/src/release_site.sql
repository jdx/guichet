-- Compatible with schema 32
-- Start with an active scan, including repositories already tracked at upgrade.
-- Each check event increments the value to invalidate concurrent lookups.
ALTER TABLE deploys ADD COLUMN check_active INTEGER NOT NULL DEFAULT 1;
-- Identical site polls share one pending check. Clear the keys after a successful look.
ALTER TABLE deploys ADD COLUMN site_signal TEXT;
-- The site can fail before we know which repositories to check.
ALTER TABLE app_login ADD COLUMN site_error TEXT;
ALTER TABLE app_login ADD COLUMN site_check INTEGER NOT NULL DEFAULT 0;
