-- A shadow runs in its own throwaway git worktree. Its location is kept on the
-- shadow's row while the checkout exists, so one left behind by a restart or a
-- failed removal is removed at the next boot. NULL: no checkout, or removed.
ALTER TABLE step_shadow_runs ADD COLUMN checkout_json TEXT;
