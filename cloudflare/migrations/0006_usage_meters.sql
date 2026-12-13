-- App-tracked third-party usage (Azure Translator F0 characters, etc.).
-- period is UTC calendar key: YYYY-MM for monthly meters, YYYY-MM-DD for daily.
CREATE TABLE usage_meters (
  meter TEXT NOT NULL,
  period TEXT NOT NULL,
  value INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (meter, period)
);
