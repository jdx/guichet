-- For the page, to find the few threads that aren't about a subject.
CREATE INDEX threads_unrecognized ON threads (source, key) WHERE subject_id IS NULL;
