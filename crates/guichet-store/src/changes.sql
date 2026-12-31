-- The last account submitted for a PR. Names can be reused after a transfer.
CREATE TABLE change_reports (
  node TEXT PRIMARY KEY,
  submitted TEXT NOT NULL,
  submission TEXT NOT NULL
) STRICT, WITHOUT ROWID;
