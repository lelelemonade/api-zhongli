-- Optional JSON per translation link (e.g. note_zh for why this EN/JA pairs with the DE headword).

ALTER TABLE word_links ADD COLUMN metadata TEXT NOT NULL DEFAULT '{}';