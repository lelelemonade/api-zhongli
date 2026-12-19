-- One word row per (language, lemma_search), matching API lemma dedupe.
-- Keep preference: learned → non-empty explanations_zh → oldest created_at/id.
-- Reassign senses / forms / links from discarded rows onto the keeper first.

DROP TABLE IF EXISTS _mig_0009_keepers;
DROP TABLE IF EXISTS _mig_0009_dupes;
DROP TABLE IF EXISTS _mig_0009_remapped_links;

CREATE TABLE _mig_0009_keepers (
  keeper_id TEXT PRIMARY KEY NOT NULL,
  language TEXT NOT NULL,
  lemma_search TEXT NOT NULL
);

CREATE TABLE _mig_0009_dupes (
  dupe_id TEXT PRIMARY KEY NOT NULL,
  keeper_id TEXT NOT NULL
);

INSERT INTO _mig_0009_keepers (keeper_id, language, lemma_search)
SELECT id, language, lemma_search
FROM (
  SELECT
    id,
    language,
    lemma_search,
    ROW_NUMBER() OVER (
      PARTITION BY language, lemma_search
      ORDER BY
        learned DESC,
        CASE
          WHEN explanations_zh IS NOT NULL
            AND explanations_zh != ''
            AND explanations_zh != '[]'
          THEN 1
          ELSE 0
        END DESC,
        created_at ASC,
        id ASC
    ) AS rn
  FROM words
)
WHERE rn = 1;

INSERT INTO _mig_0009_dupes (dupe_id, keeper_id)
SELECT w.id, k.keeper_id
FROM words w
JOIN _mig_0009_keepers k
  ON k.language = w.language
 AND k.lemma_search = w.lemma_search
WHERE w.id != k.keeper_id;

-- Fold useful fields from the lemma group onto the keeper.
UPDATE words
SET learned = (
  SELECT MAX(w2.learned)
  FROM words w2
  WHERE w2.language = words.language
    AND w2.lemma_search = words.lemma_search
)
WHERE id IN (SELECT keeper_id FROM _mig_0009_keepers);

UPDATE words
SET fixed = (
  SELECT MAX(w2.fixed)
  FROM words w2
  WHERE w2.language = words.language
    AND w2.lemma_search = words.lemma_search
)
WHERE id IN (SELECT keeper_id FROM _mig_0009_keepers);

UPDATE words
SET frequency_rank = (
  SELECT MIN(w2.frequency_rank)
  FROM words w2
  WHERE w2.language = words.language
    AND w2.lemma_search = words.lemma_search
    AND w2.frequency_rank IS NOT NULL
)
WHERE id IN (SELECT keeper_id FROM _mig_0009_keepers);

UPDATE words
SET explanations_zh = (
  SELECT w2.explanations_zh
  FROM words w2
  WHERE w2.language = words.language
    AND w2.lemma_search = words.lemma_search
    AND w2.explanations_zh IS NOT NULL
    AND w2.explanations_zh != ''
    AND w2.explanations_zh != '[]'
  ORDER BY w2.learned DESC, w2.created_at ASC, w2.id ASC
  LIMIT 1
)
WHERE id IN (SELECT keeper_id FROM _mig_0009_keepers)
  AND (
    explanations_zh IS NULL
    OR explanations_zh = ''
    OR explanations_zh = '[]'
  )
  AND EXISTS (
    SELECT 1
    FROM words w2
    WHERE w2.language = words.language
      AND w2.lemma_search = words.lemma_search
      AND w2.explanations_zh IS NOT NULL
      AND w2.explanations_zh != ''
      AND w2.explanations_zh != '[]'
  );

-- Move senses from duplicates onto the keeper.
UPDATE word_senses
SET word_id = (
  SELECT keeper_id FROM _mig_0009_dupes d WHERE d.dupe_id = word_senses.word_id
)
WHERE word_id IN (SELECT dupe_id FROM _mig_0009_dupes);

-- Move forms; drop ones that would collide with the keeper's existing forms.
DELETE FROM word_forms
WHERE word_id IN (SELECT dupe_id FROM _mig_0009_dupes)
  AND EXISTS (
    SELECT 1
    FROM word_forms keeper_form
    JOIN _mig_0009_dupes d ON d.dupe_id = word_forms.word_id
    WHERE keeper_form.word_id = d.keeper_id
      AND keeper_form.surface_search = word_forms.surface_search
      AND keeper_form.label = word_forms.label
  );

UPDATE word_forms
SET word_id = (
  SELECT keeper_id FROM _mig_0009_dupes d WHERE d.dupe_id = word_forms.word_id
)
WHERE word_id IN (SELECT dupe_id FROM _mig_0009_dupes);

-- Remap translation links that touch a duplicate id.
CREATE TABLE _mig_0009_remapped_links (
  id TEXT PRIMARY KEY NOT NULL,
  from_word_id TEXT NOT NULL,
  to_word_id TEXT NOT NULL,
  relation TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  metadata TEXT NOT NULL
);

INSERT INTO _mig_0009_remapped_links (
  id, from_word_id, to_word_id, relation, created_at, metadata
)
SELECT
  l.id,
  COALESCE(
    (SELECT d.keeper_id FROM _mig_0009_dupes d WHERE d.dupe_id = l.from_word_id),
    l.from_word_id
  ),
  COALESCE(
    (SELECT d.keeper_id FROM _mig_0009_dupes d WHERE d.dupe_id = l.to_word_id),
    l.to_word_id
  ),
  l.relation,
  l.created_at,
  l.metadata
FROM word_links l
WHERE l.from_word_id IN (SELECT dupe_id FROM _mig_0009_dupes)
   OR l.to_word_id IN (SELECT dupe_id FROM _mig_0009_dupes);

DELETE FROM _mig_0009_remapped_links
WHERE from_word_id = to_word_id;

DELETE FROM word_links
WHERE from_word_id IN (SELECT dupe_id FROM _mig_0009_dupes)
   OR to_word_id IN (SELECT dupe_id FROM _mig_0009_dupes);

INSERT OR IGNORE INTO word_links (
  id, from_word_id, to_word_id, relation, created_at, metadata
)
SELECT id, from_word_id, to_word_id, relation, created_at, metadata
FROM _mig_0009_remapped_links;

DELETE FROM words
WHERE id IN (SELECT dupe_id FROM _mig_0009_dupes);

DROP INDEX IF EXISTS words_lang_lemma_pos;
CREATE UNIQUE INDEX words_lang_lemma ON words (language, lemma_search);

DROP TABLE IF EXISTS _mig_0009_remapped_links;
DROP TABLE IF EXISTS _mig_0009_dupes;
DROP TABLE IF EXISTS _mig_0009_keepers;
