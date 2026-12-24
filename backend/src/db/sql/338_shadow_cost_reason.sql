-- KT-1937. Historical rows carry no explanation for a missing price.
ALTER TABLE step_shadow_runs ADD COLUMN cost_unknown_reason TEXT;
