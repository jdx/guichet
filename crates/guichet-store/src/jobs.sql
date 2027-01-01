-- Compatible with schema 32
CREATE TABLE job_samples (
  repository INTEGER NOT NULL, job INTEGER NOT NULL, finished INTEGER NOT NULL,
  sample TEXT NOT NULL, PRIMARY KEY(repository,job)
) STRICT;
CREATE INDEX job_age ON job_samples(finished);
