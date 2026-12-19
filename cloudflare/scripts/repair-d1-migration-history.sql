-- One-time repair: remote D1 already has schema from 0002–0008, but
-- d1_migrations only recorded 0001. Insert the missing names so
-- `wrangler d1 migrations apply` can run 0009+ without replaying DDL.
--
--   cd cloudflare
--   npx wrangler d1 execute zhongli-languages --remote --file=scripts/repair-d1-migration-history.sql
--   npx wrangler d1 migrations apply zhongli-languages --remote

INSERT INTO d1_migrations (name)
SELECT '0002_frequency_rank.sql'
WHERE NOT EXISTS (SELECT 1 FROM d1_migrations WHERE name = '0002_frequency_rank.sql');

INSERT INTO d1_migrations (name)
SELECT '0003_translation_cache.sql'
WHERE NOT EXISTS (SELECT 1 FROM d1_migrations WHERE name = '0003_translation_cache.sql');

INSERT INTO d1_migrations (name)
SELECT '0004_word_fixed.sql'
WHERE NOT EXISTS (SELECT 1 FROM d1_migrations WHERE name = '0004_word_fixed.sql');

INSERT INTO d1_migrations (name)
SELECT '0005_adverb_pos.sql'
WHERE NOT EXISTS (SELECT 1 FROM d1_migrations WHERE name = '0005_adverb_pos.sql');

INSERT INTO d1_migrations (name)
SELECT '0006_usage_meters.sql'
WHERE NOT EXISTS (SELECT 1 FROM d1_migrations WHERE name = '0006_usage_meters.sql');

INSERT INTO d1_migrations (name)
SELECT '0007_word_link_metadata.sql'
WHERE NOT EXISTS (SELECT 1 FROM d1_migrations WHERE name = '0007_word_link_metadata.sql');

INSERT INTO d1_migrations (name)
SELECT '0008_word_senses_forms.sql'
WHERE NOT EXISTS (SELECT 1 FROM d1_migrations WHERE name = '0008_word_senses_forms.sql');
