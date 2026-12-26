-- KT-2687. The existing CLI pin also addresses notices. Keep the leader
-- separate from the worker and never advance the worker clock on handover.
ALTER TABLE task_executions ADD COLUMN lead_agent_type TEXT;
ALTER TABLE task_executions ADD COLUMN lead_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE task_executions ADD COLUMN lead_lease_until INTEGER;

-- Preserve a recorded CLI leader. Unpinned legacy executions keep room
-- authority until their first explicit handover.
UPDATE task_executions SET
    lead_agent_type = (SELECT agent_type FROM discussion_sessions WHERE id = principal_cli_session_id),
    lead_generation = 1,
    lead_lease_until = unixepoch() + 3600
WHERE principal_cli_session_id IS NOT NULL AND status NOT IN ('Done', 'Failed', 'Cancelled')
    AND EXISTS (SELECT 1 FROM discussion_sessions s WHERE s.id = principal_cli_session_id
                AND s.disc_id = task_executions.parent_discussion_id);
