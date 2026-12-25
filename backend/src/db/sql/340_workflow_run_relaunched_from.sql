-- KT-2088: the finished run a human or an agent relaunched as this one.
ALTER TABLE workflow_runs ADD COLUMN relaunched_from_run_id TEXT;
CREATE INDEX IF NOT EXISTS idx_workflow_runs_relaunched_from
    ON workflow_runs(relaunched_from_run_id)
    WHERE relaunched_from_run_id IS NOT NULL;
