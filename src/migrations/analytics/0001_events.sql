-- Same columns as the DuckDB `events` table the Elixir app wrote.
CREATE TABLE events (
  occurred_at_us INTEGER NOT NULL,
  event_name TEXT NOT NULL,
  path TEXT,
  referrer TEXT,
  referrer_host TEXT,
  session_id TEXT,
  country TEXT,
  props TEXT
);
CREATE INDEX events_name_time ON events (event_name, occurred_at_us);
CREATE INDEX events_name_path ON events (event_name, path);

-- One row once the one-time DuckDB import has been verified and committed
-- (see import.rs). Its presence is what stops the import running again.
CREATE TABLE duckdb_import (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  imported_at TEXT NOT NULL,
  source TEXT NOT NULL,
  rows INTEGER NOT NULL,
  report TEXT NOT NULL
);
