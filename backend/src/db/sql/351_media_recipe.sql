-- KT-2727: what a generation runs with (model, seed, settings), fixed when it
-- is accepted. NULL for a job queued before this column existed.
ALTER TABLE media_jobs ADD COLUMN recipe_json TEXT;
