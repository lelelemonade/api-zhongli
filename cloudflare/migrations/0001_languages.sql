-- Languages vocabulary: lemmas + translation links (no definitions/audio blobs).

CREATE TABLE words (
  id TEXT PRIMARY KEY NOT NULL,
  language TEXT NOT NULL CHECK (language IN ('de', 'en', 'ja')),
  lemma TEXT NOT NULL,
  lemma_search TEXT NOT NULL,
  pos TEXT NOT NULL DEFAULT 'other' CHECK (pos IN ('verb', 'noun', 'adjective', 'other')),
  learned INTEGER NOT NULL DEFAULT 0 CHECK (learned IN (0, 1)),
  explanations_zh TEXT NOT NULL DEFAULT '[]',
  metadata TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX words_lang_lemma_pos ON words (language, lemma_search, pos);
CREATE INDEX words_lang_learned ON words (language, learned);
CREATE INDEX words_lemma_search ON words (lemma_search);

CREATE TABLE word_links (
  id TEXT PRIMARY KEY NOT NULL,
  from_word_id TEXT NOT NULL REFERENCES words(id) ON DELETE CASCADE,
  to_word_id TEXT NOT NULL REFERENCES words(id) ON DELETE CASCADE,
  relation TEXT NOT NULL DEFAULT 'translation',
  created_at INTEGER NOT NULL,
  UNIQUE (from_word_id, to_word_id, relation)
);

CREATE INDEX word_links_from ON word_links (from_word_id);
CREATE INDEX word_links_to ON word_links (to_word_id);
