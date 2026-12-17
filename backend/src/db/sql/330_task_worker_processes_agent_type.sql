-- KT-2118 — the agent a worker launch ran, in its stored form. A stop reads it
-- to tell an HTTP worker (no agent process) from a CLI one: a reassignment
-- rewrites the room's agent before the replaced dispatch is stopped. NULL on a
-- launch recorded before this column: only CLI launches were recorded then.
ALTER TABLE task_worker_processes ADD COLUMN agent_type TEXT;
