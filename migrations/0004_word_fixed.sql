-- Mark words that have been reviewed / approved via admin audit.
ALTER TABLE words ADD COLUMN fixed INTEGER NOT NULL DEFAULT 0 CHECK (fixed IN (0, 1));
