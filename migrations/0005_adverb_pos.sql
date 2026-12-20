-- Allow adverb as a first-class part of speech (German Adverb sheet import).
-- SQLite cannot ALTER a CHECK constraint in place; rebuild words with the wider set.

PRAGMA foreign_keys=OFF;

CREATE TABLE words_new (
  id TEXT PRIMARY KEY NOT NULL,
  language TEXT NOT NULL CHECK (language IN ('de', 'en', 'ja')),
  lemma TEXT NOT NULL,
  lemma_search TEXT NOT NULL,
  pos TEXT NOT NULL DEFAULT 'other' CHECK (pos IN ('verb', 'noun', 'adjective', 'adverb', 'other')),
  learned INTEGER NOT NULL DEFAULT 0 CHECK (learned IN (0, 1)),
  explanations_zh TEXT NOT NULL DEFAULT '[]',
  metadata TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  frequency_rank INTEGER,
  fixed INTEGER NOT NULL DEFAULT 0 CHECK (fixed IN (0, 1))
);

INSERT INTO words_new (
  id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata,
  created_at, updated_at, frequency_rank, fixed
)
SELECT
  id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata,
  created_at, updated_at, frequency_rank, fixed
FROM words;

DROP TABLE words;
ALTER TABLE words_new RENAME TO words;

CREATE UNIQUE INDEX words_lang_lemma_pos ON words (language, lemma_search, pos);
CREATE INDEX words_lang_learned ON words (language, learned);
CREATE INDEX words_lemma_search ON words (lemma_search);
CREATE INDEX words_lang_freq ON words (language, frequency_rank, lemma_search);

PRAGMA foreign_keys=ON;
