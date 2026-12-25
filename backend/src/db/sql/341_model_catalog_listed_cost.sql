-- KT-1679: whether the source's own listing says a model is free or paid. Kept
-- apart from cost_hint, which is the owner's choice and wins.
ALTER TABLE model_catalog_entries ADD COLUMN listed_cost TEXT;
-- Whether the last read gave every model of the target: only then does a missing
-- name prove anything.
ALTER TABLE model_catalog_refresh_log ADD COLUMN whole_list INTEGER NOT NULL DEFAULT 0;
