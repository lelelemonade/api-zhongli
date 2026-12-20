-- Rank from subtitle/corpus frequency lists (1 = most common). NULL = unknown.
ALTER TABLE words ADD COLUMN frequency_rank INTEGER;
CREATE INDEX words_lang_freq ON words (language, frequency_rank, lemma_search);