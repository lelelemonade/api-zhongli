-- Cache Azure Translator results (keyed by sha256 of from|to|source text).
CREATE TABLE translation_cache (
  id TEXT PRIMARY KEY NOT NULL,
  source_lang TEXT NOT NULL,
  target_lang TEXT NOT NULL,
  source_text TEXT NOT NULL,
  translated_text TEXT NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE INDEX translation_cache_langs ON translation_cache (source_lang, target_lang);
