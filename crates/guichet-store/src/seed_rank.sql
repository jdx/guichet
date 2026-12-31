-- Within one catalog listing, start the most recently active repositories first.
ALTER TABLE feed_repositories ADD COLUMN seed_rank INTEGER;
DROP INDEX feed_seed;
CREATE INDEX feed_seed ON feed_repositories(seed_at, seed_rank, repo) WHERE seed_at IS NOT NULL;
