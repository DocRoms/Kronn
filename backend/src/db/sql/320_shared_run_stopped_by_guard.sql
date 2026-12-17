-- A workflow run stopped on purpose (an `on_result` Guard rule, a run guard)
-- ends `StoppedByGuard`. Its shared row said `timeout`, so a run card attached
-- to a discussion read "timed out" for a gate that had done its job.
-- `shared_runs.status` gains 'stopped_by_guard'; rows already written keep
-- `timeout`, which they cannot be told apart from.
--
-- SQLite cannot ALTER a CHECK constraint, so the table is rebuilt. Migrations
-- run in a transaction with foreign keys on, where `PRAGMA foreign_keys=OFF`
-- does nothing: dropping the old table fires the `ON DELETE SET NULL` of the
-- rows that point at it. Those links are kept aside and put back.
CREATE TEMP TABLE shared_run_links_320 AS
    SELECT 'discussion_actions' AS child, id, shared_run_id
      FROM discussion_actions WHERE shared_run_id IS NOT NULL
    UNION ALL
    SELECT 'live_page_action_launches', id, shared_run_id
      FROM live_page_action_launches WHERE shared_run_id IS NOT NULL;

CREATE TABLE shared_runs_next (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('quick_prompt','quick_api','quick_exec','workflow','media')),
    source_id TEXT NOT NULL,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    discussion_id TEXT REFERENCES discussions(id) ON DELETE SET NULL,
    status TEXT NOT NULL CHECK (status IN ('preflight_failed','queued','running','success','failed','cancelled','timeout','stopped_by_guard')),
    started_at TEXT,
    finished_at TEXT,
    duration_ms INTEGER,
    result_json TEXT,
    diagnostic TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    exec_details_json TEXT
);

INSERT INTO shared_runs_next
    SELECT id, kind, source_id, project_id, discussion_id, status, started_at,
           finished_at, duration_ms, result_json, diagnostic, created_at,
           updated_at, exec_details_json
    FROM shared_runs;

DROP TABLE shared_runs;
ALTER TABLE shared_runs_next RENAME TO shared_runs;

CREATE INDEX IF NOT EXISTS idx_shared_runs_discussion ON shared_runs(discussion_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_shared_runs_source ON shared_runs(kind, source_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_shared_runs_project ON shared_runs(project_id, created_at DESC);

UPDATE discussion_actions
   SET shared_run_id = (SELECT shared_run_id FROM shared_run_links_320 l
                         WHERE l.child = 'discussion_actions' AND l.id = discussion_actions.id)
 WHERE id IN (SELECT id FROM shared_run_links_320 WHERE child = 'discussion_actions'
                AND shared_run_id IN (SELECT id FROM shared_runs));

UPDATE live_page_action_launches
   SET shared_run_id = (SELECT shared_run_id FROM shared_run_links_320 l
                         WHERE l.child = 'live_page_action_launches' AND l.id = live_page_action_launches.id)
 WHERE id IN (SELECT id FROM shared_run_links_320 WHERE child = 'live_page_action_launches'
                AND shared_run_id IN (SELECT id FROM shared_runs));

DROP TABLE shared_run_links_320;
