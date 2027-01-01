-- Compatible with schema 31
-- A check event or the site can point to a gate even while other jobs run.
ALTER TABLE deploys ADD COLUMN check_active INTEGER NOT NULL DEFAULT 0;
-- The site can fail before we know which repositories to check.
ALTER TABLE app_login ADD COLUMN site_error TEXT;
