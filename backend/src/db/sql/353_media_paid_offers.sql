-- KT-2758: a generation its source could not serve and no configured fallback took.
-- A person chooses another source, with its price, or declines.
CREATE TABLE IF NOT EXISTS media_paid_offers (
    -- The job, or the batch, that is waiting.
    owner_id TEXT PRIMARY KEY,
    -- Drawn anew each time the question is asked, so an answer read on an old screen
    -- never accepts a newer one.
    offer_id TEXT NOT NULL UNIQUE,
    options_json TEXT NOT NULL,
    -- Who to call back once the generation is made after all.
    wake_agent_json TEXT,
    -- The connection a person chose; empty when they declined; NULL until then.
    answer TEXT,
    created_at TEXT NOT NULL,
    answered_at TEXT
);
