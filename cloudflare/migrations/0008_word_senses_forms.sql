-- Structured senses (glosses + examples) and searchable alternate forms.

CREATE TABLE word_senses (
  id TEXT PRIMARY KEY NOT NULL,
  word_id TEXT NOT NULL REFERENCES words(id) ON DELETE CASCADE,
  glosses_zh TEXT NOT NULL DEFAULT '[]',
  notes TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX word_senses_word ON word_senses (word_id, sort_order);

CREATE TABLE word_sense_examples (
  id TEXT PRIMARY KEY NOT NULL,
  sense_id TEXT NOT NULL REFERENCES word_senses(id) ON DELETE CASCADE,
  sentence TEXT NOT NULL,
  translation_zh TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);

CREATE INDEX word_sense_examples_sense ON word_sense_examples (sense_id, sort_order);

CREATE TABLE word_forms (
  id TEXT PRIMARY KEY NOT NULL,
  word_id TEXT NOT NULL REFERENCES words(id) ON DELETE CASCADE,
  surface TEXT NOT NULL,
  surface_search TEXT NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  UNIQUE (word_id, surface_search, label)
);

CREATE INDEX word_forms_search ON word_forms (surface_search);
CREATE INDEX word_forms_word ON word_forms (word_id, sort_order);

-- One sense per existing word that already has Chinese glosses.
INSERT INTO word_senses (id, word_id, glosses_zh, notes, sort_order, created_at, updated_at)
SELECT
  's_mig_' || id,
  id,
  explanations_zh,
  '',
  0,
  created_at,
  updated_at
FROM words
WHERE explanations_zh IS NOT NULL
  AND explanations_zh != ''
  AND explanations_zh != '[]';

-- Seed Partizip II as a searchable form when present in metadata.
INSERT OR IGNORE INTO word_forms (id, word_id, surface, surface_search, label, sort_order, created_at)
SELECT
  'f_mig_pp_' || id,
  id,
  json_extract(metadata, '$.participle_ii'),
  lower(replace(trim(json_extract(metadata, '$.participle_ii')), '/', '')),
  'Partizip II',
  0,
  created_at
FROM words
WHERE language = 'de'
  AND json_extract(metadata, '$.participle_ii') IS NOT NULL
  AND trim(json_extract(metadata, '$.participle_ii')) != '';

-- Seed noun plural as a searchable form when present.
INSERT OR IGNORE INTO word_forms (id, word_id, surface, surface_search, label, sort_order, created_at)
SELECT
  'f_mig_pl_' || id,
  id,
  json_extract(metadata, '$.plural'),
  lower(replace(trim(json_extract(metadata, '$.plural')), '/', '')),
  'Plural',
  1,
  created_at
FROM words
WHERE language = 'de'
  AND json_extract(metadata, '$.plural') IS NOT NULL
  AND trim(json_extract(metadata, '$.plural')) != '';
