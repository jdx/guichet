-- Compatible with schema 31
-- Count signals since the last check so a concurrent lookup cannot clear a new one.
ALTER TABLE deploys ADD COLUMN check_active INTEGER NOT NULL DEFAULT 0;
-- The site can fail before we know which repositories to check.
ALTER TABLE app_login ADD COLUMN site_error TEXT;
