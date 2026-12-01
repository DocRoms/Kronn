-- KT-2103: a level row written without the raise gates can only confine. It
-- resolves to the lower of its own level and what the scope or the agent would
-- get without it. Rows written before this version were the owner's screen
-- writes: they keep granting.
ALTER TABLE trust_settings ADD COLUMN grants INTEGER NOT NULL DEFAULT 1;
ALTER TABLE trust_agent_levels ADD COLUMN grants INTEGER NOT NULL DEFAULT 1;
