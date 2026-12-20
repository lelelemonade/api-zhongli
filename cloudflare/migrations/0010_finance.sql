-- Passkey-gated personal finance (bank statements + transactions).
CREATE TABLE finance_statements (
  id TEXT PRIMARY KEY NOT NULL,
  r2_key TEXT NOT NULL,
  filename TEXT NOT NULL,
  content_sha256 TEXT NOT NULL UNIQUE,
  account_iban TEXT,
  account_number TEXT,
  period_start TEXT,
  period_end TEXT,
  opening_balance_cents INTEGER,
  closing_balance_cents INTEGER,
  currency TEXT NOT NULL DEFAULT 'EUR',
  raw_meta TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX finance_statements_period_idx
  ON finance_statements (period_start, period_end);

CREATE TABLE finance_transactions (
  id TEXT PRIMARY KEY NOT NULL,
  statement_id TEXT NOT NULL REFERENCES finance_statements(id) ON DELETE CASCADE,
  booking_date TEXT,
  value_date TEXT,
  amount_cents INTEGER NOT NULL,
  currency TEXT NOT NULL DEFAULT 'EUR',
  payee TEXT,
  description TEXT,
  reference TEXT,
  balance_after_cents INTEGER,
  category TEXT NOT NULL DEFAULT 'Other',
  is_subscription INTEGER NOT NULL DEFAULT 0,
  raw TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX finance_transactions_statement_idx
  ON finance_transactions (statement_id);

CREATE INDEX finance_transactions_booking_idx
  ON finance_transactions (booking_date);

CREATE INDEX finance_transactions_category_idx
  ON finance_transactions (category);

CREATE INDEX finance_transactions_subscription_idx
  ON finance_transactions (is_subscription);
