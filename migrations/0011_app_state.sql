-- Small key/value store for Worker runtime state (e.g. word-fix cron cursor).
CREATE TABLE app_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
