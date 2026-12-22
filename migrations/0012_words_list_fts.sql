-- Faster empty-q list: WHERE language+learned ORDER BY nulls-last frequency.
CREATE INDEX words_lang_learned_freq_list ON words (
  language,
  learned,
  (frequency_rank IS NULL),
  frequency_rank,
  lemma_search,
  id
);

-- Full-text index for non-empty list search (replaces LIKE/EXISTS scan).
CREATE VIRTUAL TABLE words_fts USING fts5(
  word_id UNINDEXED,
  language UNINDEXED,
  text,
  tokenize = 'unicode61 remove_diacritics 2'
);

-- Initial backfill: lemma + forms + stripped JSON gloss blobs.
INSERT INTO words_fts (word_id, language, text)
SELECT
  w.id,
  w.language,
  trim(
    w.lemma_search || ' ' ||
    replace(replace(replace(coalesce(w.explanations_zh, ''), '[', ' '), ']', ' '), '"', ' ') || ' ' ||
    coalesce((
      SELECT group_concat(f.surface_search, ' ')
      FROM word_forms f
      WHERE f.word_id = w.id
    ), '') || ' ' ||
    coalesce((
      SELECT group_concat(
        replace(replace(replace(s.glosses_zh, '[', ' '), ']', ' '), '"', ' '),
        ' '
      )
      FROM word_senses s
      WHERE s.word_id = w.id
    ), '')
  )
FROM words w;
