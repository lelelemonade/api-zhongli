-- Replace boolean `fixed` with integer enrichment `version`.
-- Existing: fixed=1 → version=1, fixed=0 → version=0.
-- Application TARGET (currently 2) re-enriches any row with version < TARGET.

ALTER TABLE words ADD COLUMN version INTEGER NOT NULL DEFAULT 0;

UPDATE words SET version = CASE WHEN COALESCE(fixed, 0) != 0 THEN 1 ELSE 0 END;

ALTER TABLE words DROP COLUMN fixed;
