ALTER TABLE feed_entries ADD COLUMN comments INTEGER;
CREATE INDEX feed_recent ON feed_entries(updated,repo,number,kind);
CREATE INDEX feed_owner ON feed_entries(substr(repo,1,instr(repo,'/')-1),updated,repo,number,kind);
