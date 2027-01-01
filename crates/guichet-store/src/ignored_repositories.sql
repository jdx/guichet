-- Compatible with schema 30
CREATE TABLE ignored_repositories (
  repo_id INTEGER PRIMARY KEY,
  repo TEXT NOT NULL
) STRICT;

-- Only for the list of who waits, including its coverage counts.
CREATE VIEW quiet_repositories AS
SELECT repo_id FROM archived UNION ALL SELECT repo_id FROM ignored_repositories;

CREATE VIEW moved_to_quiet AS
SELECT subject_id FROM moved_to_archive
UNION ALL
SELECT old.subject_id FROM items old JOIN items here ON here.id=old.moved_to
JOIN subjects s ON s.id=here.subject_id JOIN ignored_repositories r ON r.repo_id=s.repo_id
WHERE old.moved_to IS NOT NULL AND old.subject_id IS NOT NULL;
