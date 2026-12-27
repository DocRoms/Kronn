-- KT-2698. Previously launched work stays unattributed. The CLI seat survives resume.
ALTER TABLE workflow_runs ADD COLUMN launch_cli_session_id INTEGER
    REFERENCES discussion_sessions(id) ON DELETE SET NULL;
CREATE INDEX idx_workflow_runs_cli_launch ON workflow_runs(launch_cli_session_id, status)
    WHERE launch_cli_session_id IS NOT NULL;
ALTER TABLE media_jobs ADD COLUMN launch_cli_session_id INTEGER
    REFERENCES discussion_sessions(id) ON DELETE SET NULL;
CREATE INDEX idx_media_jobs_cli_launch ON media_jobs(launch_cli_session_id, status)
    WHERE launch_cli_session_id IS NOT NULL;
ALTER TABLE agent_dispatch_jobs ADD COLUMN launch_cli_session_id INTEGER
    REFERENCES discussion_sessions(id) ON DELETE SET NULL;
CREATE INDEX idx_agent_dispatch_jobs_cli_launch ON agent_dispatch_jobs(launch_cli_session_id, status)
    WHERE launch_cli_session_id IS NOT NULL;
