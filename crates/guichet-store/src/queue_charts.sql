-- Compatible with schema 46
-- What the charts of the CI queues show, as JSON. Worked out every half hour.
CREATE TABLE queue_charts (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  made INTEGER NOT NULL,
  charts TEXT NOT NULL
) STRICT;
