-- What a launch opened lends nothing above that launch's own level:
-- a room an agent creates, a Quick Prompt run or a workflow run it starts or
-- resumes, an audit it launches, is held to the level in force for the rooms
-- and run of the agent that opened it. Read by `db::trust::effective`; it only
-- ever lowers a level. A `held` lender holds to Standard: the opener named no
-- room or run (`lender_id` empty), or the lender was deleted (its id).
CREATE TABLE IF NOT EXISTS trust_lenders (
    opened_kind TEXT NOT NULL CHECK (opened_kind IN ('room', 'run', 'audit')),
    opened_id   TEXT NOT NULL,
    lender_kind TEXT NOT NULL CHECK (lender_kind IN ('room', 'run', 'held')),
    lender_id   TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (opened_kind, opened_id, lender_kind, lender_id)
) WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS idx_trust_lenders_lender
    ON trust_lenders(lender_kind, lender_id);

-- A deleted lender holds what it lent to Standard instead of freeing it: the
-- rooms it delegated tasks to (their task rows go with it) and what it opened.
CREATE TRIGGER IF NOT EXISTS trust_lenders_room_deleted
BEFORE DELETE ON discussions
BEGIN
    INSERT OR IGNORE INTO trust_lenders
        (opened_kind, opened_id, lender_kind, lender_id, recorded_at)
    SELECT 'room', sub_discussion_id, 'held', OLD.id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
      FROM task_executions
     WHERE parent_discussion_id = OLD.id
       AND sub_discussion_id IS NOT NULL
       AND sub_discussion_id <> OLD.id;
    INSERT OR IGNORE INTO trust_lenders
        (opened_kind, opened_id, lender_kind, lender_id, recorded_at)
    SELECT opened_kind, opened_id, 'held', OLD.id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
      FROM trust_lenders
     WHERE lender_kind = 'room' AND lender_id = OLD.id;
    DELETE FROM trust_lenders WHERE opened_kind = 'room' AND opened_id = OLD.id;
END;

-- The same for a run: its rooms, the runs it started, and what it opened.
CREATE TRIGGER IF NOT EXISTS trust_lenders_run_deleted
BEFORE DELETE ON workflow_runs
BEGIN
    INSERT OR IGNORE INTO trust_lenders
        (opened_kind, opened_id, lender_kind, lender_id, recorded_at)
    SELECT 'room', id, 'held', OLD.id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
      FROM discussions
     WHERE workflow_run_id = OLD.id;
    INSERT OR IGNORE INTO trust_lenders
        (opened_kind, opened_id, lender_kind, lender_id, recorded_at)
    SELECT 'run', id, 'held', OLD.id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
      FROM workflow_runs
     WHERE (parent_run_id = OLD.id OR triggered_by_run_id = OLD.id)
       AND id <> OLD.id;
    INSERT OR IGNORE INTO trust_lenders
        (opened_kind, opened_id, lender_kind, lender_id, recorded_at)
    SELECT opened_kind, opened_id, 'held', OLD.id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
      FROM trust_lenders
     WHERE lender_kind = 'run' AND lender_id = OLD.id;
    DELETE FROM trust_lenders WHERE opened_kind = 'run' AND opened_id = OLD.id;
END;

-- A grant a run's step got is judged again by that run's lenders (withdraw).
ALTER TABLE trust_audit_log ADD COLUMN workflow_run_id TEXT;
