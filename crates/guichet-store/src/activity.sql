-- Like workflow_results, signed events only contribute to known public repositories.
CREATE TABLE activity_pulls (
  repo TEXT NOT NULL REFERENCES feed_repositories(repo) ON DELETE CASCADE,
  number INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  title TEXT NOT NULL,
  closed INTEGER, -- NULL when conflicting summaries share the newest timestamp
  comments INTEGER,
  PRIMARY KEY (repo,number)
) STRICT, WITHOUT ROWID;
CREATE INDEX activity_recent ON activity_pulls(updated,repo,number);
CREATE INDEX activity_owner ON activity_pulls(substr(repo,1,instr(repo,'/')-1),updated,repo,number);

-- A comment can arrive before the first summary for this pull request.
CREATE TABLE activity_comments (
  repo TEXT NOT NULL REFERENCES feed_repositories(repo) ON DELETE CASCADE,
  number INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  reviewed INTEGER NOT NULL,
  PRIMARY KEY (repo,number)
) STRICT, WITHOUT ROWID;
-- Written reviews survive quiet weeks until the repository leaves the catalog.
CREATE INDEX activity_comments_recent ON activity_comments(updated) WHERE reviewed=0;
