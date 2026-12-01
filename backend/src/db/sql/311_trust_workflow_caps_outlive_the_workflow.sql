-- KT-2103: deleting a workflow deletes its runs by cascade once the workflows
-- row is gone, so the cap its runs' rooms keep is read from its trust rows
-- alone, which outlive it until its own delete trigger. Every row a deletion
-- lowers now names that deletion; a row it leaves keeps its writer.

DROP TRIGGER IF EXISTS trust_keep_room_caps;
DROP TRIGGER IF EXISTS trust_keep_run_caps;
DROP VIEW IF EXISTS trust_workflow_agent_cap;

-- The cap a workflow puts on `agent` in its runs, as a rank: the lowest of its
-- row for the agent (any origin) and its level unless a human row grants. A
-- workflow without trust rows puts none (rank 2), so it is simply absent.
CREATE VIEW trust_workflow_agent_cap AS
SELECT w.workflow AS workflow, ag.agent AS agent,
       min(
           coalesce((SELECT CASE a.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                       FROM trust_agent_levels a
                      WHERE a.scope = 'workflow' AND a.scope_id = w.workflow
                        AND a.agent = ag.agent), 2),
           CASE WHEN EXISTS (SELECT 1 FROM trust_agent_levels a
                              WHERE a.scope = 'workflow' AND a.scope_id = w.workflow
                                AND a.agent = ag.agent AND a.grants = 1
                                AND a.origin != 'migration')
                THEN 2
                ELSE coalesce((SELECT CASE s.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                                 FROM trust_settings s
                                WHERE s.scope = 'workflow' AND s.scope_id = w.workflow), 2)
           END
       ) AS rank
  FROM (SELECT scope_id AS workflow FROM trust_settings WHERE scope = 'workflow'
        UNION SELECT scope_id FROM trust_agent_levels WHERE scope = 'workflow') w
 CROSS JOIN (SELECT DISTINCT agent FROM trust_agent_levels
              WHERE agent != '__switch_migration__') ag;

-- As in 310, and a row lowered here names the deleted room.
CREATE TRIGGER trust_keep_room_caps BEFORE DELETE ON discussions
WHEN EXISTS (SELECT 1 FROM task_executions
              WHERE parent_discussion_id = OLD.id
                AND sub_discussion_id IS NOT NULL AND sub_discussion_id != OLD.id)
BEGIN
    UPDATE trust_settings
       SET level = CASE (SELECT rank FROM trust_room_agent_delegation_cap
                          WHERE room = OLD.id AND agent = '')
                   WHEN 1 THEN 'trusted' ELSE 'standard' END,
           set_by = 'Kronn (room ' || OLD.id || ' was deleted)',
           set_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
     WHERE scope = 'room' AND grants = 0
       AND scope_id IN (
           SELECT sub_discussion_id FROM task_executions
            WHERE parent_discussion_id = OLD.id
              AND sub_discussion_id IS NOT NULL AND sub_discussion_id != OLD.id
       )
       AND CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
           > (SELECT rank FROM trust_room_agent_delegation_cap
               WHERE room = OLD.id AND agent = '');
    INSERT OR IGNORE INTO trust_settings (scope, scope_id, level, set_by, set_at, grants)
    SELECT DISTINCT 'room', t.sub_discussion_id,
           CASE c.rank WHEN 1 THEN 'trusted' ELSE 'standard' END,
           'Kronn (room ' || OLD.id || ' was deleted)',
           strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 0
      FROM task_executions t
      JOIN trust_room_agent_delegation_cap c ON c.room = OLD.id AND c.agent = ''
     WHERE t.parent_discussion_id = OLD.id
       AND t.sub_discussion_id IS NOT NULL AND t.sub_discussion_id != OLD.id
       AND c.rank < 2;
    UPDATE trust_agent_levels
       SET level = CASE min(
                       CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END,
                       (SELECT rank FROM trust_room_agent_delegation_cap c
                         WHERE c.room = OLD.id AND c.agent = trust_agent_levels.agent))
                   WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END,
           grants = 0,
           set_by = 'Kronn (room ' || OLD.id || ' was deleted)',
           set_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
     WHERE scope = 'room' AND (grants = 0 OR origin = 'migration')
       AND scope_id IN (
           SELECT sub_discussion_id FROM task_executions
            WHERE parent_discussion_id = OLD.id
              AND sub_discussion_id IS NOT NULL AND sub_discussion_id != OLD.id
       )
       AND NOT EXISTS (SELECT 1 FROM trust_settings s
                        WHERE s.scope = 'room' AND s.scope_id = trust_agent_levels.scope_id
                          AND s.grants = 1)
       AND (SELECT rank FROM trust_room_agent_delegation_cap c
             WHERE c.room = OLD.id AND c.agent = trust_agent_levels.agent) < 2
       AND (grants = 1
            OR CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
               > (SELECT rank FROM trust_room_agent_delegation_cap c
                   WHERE c.room = OLD.id AND c.agent = trust_agent_levels.agent));
    INSERT OR IGNORE INTO trust_agent_levels
           (scope, scope_id, agent, level, origin, set_by, set_at, grants)
    SELECT DISTINCT 'room', t.sub_discussion_id, c.agent,
           CASE c.rank WHEN 1 THEN 'trusted' ELSE 'standard' END, 'human',
           'Kronn (room ' || OLD.id || ' was deleted)',
           strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 0
      FROM task_executions t
      JOIN trust_room_agent_delegation_cap c ON c.room = OLD.id AND c.agent != ''
      JOIN trust_room_agent_delegation_cap own ON own.room = OLD.id AND own.agent = ''
     WHERE t.parent_discussion_id = OLD.id
       AND t.sub_discussion_id IS NOT NULL AND t.sub_discussion_id != OLD.id
       AND c.rank < own.rank
       AND NOT EXISTS (SELECT 1 FROM trust_settings s
                        WHERE s.scope = 'room' AND s.scope_id = t.sub_discussion_id
                          AND s.grants = 1);
END;

-- As in 310, and a row written or lowered here names the deletion: the
-- workflow's when its delete cascaded here (its row is already gone).
CREATE TRIGGER trust_keep_run_caps BEFORE DELETE ON workflow_runs
WHEN EXISTS (SELECT 1 FROM discussions WHERE workflow_run_id = OLD.id)
BEGIN
    UPDATE trust_settings
       SET level = (SELECT w.level FROM trust_settings w
                     WHERE w.scope = 'workflow' AND w.scope_id = OLD.workflow_id),
           set_by = CASE WHEN EXISTS (SELECT 1 FROM workflows WHERE id = OLD.workflow_id)
                         THEN 'Kronn (run ' || OLD.id || ' was deleted)'
                         ELSE 'Kronn (workflow ' || OLD.workflow_id || ' was deleted)' END,
           set_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
     WHERE scope = 'room' AND grants = 0
       AND scope_id IN (SELECT id FROM discussions WHERE workflow_run_id = OLD.id)
       AND CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
           > (SELECT CASE w.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                FROM trust_settings w
               WHERE w.scope = 'workflow' AND w.scope_id = OLD.workflow_id);
    INSERT OR IGNORE INTO trust_settings (scope, scope_id, level, set_by, set_at, grants)
    SELECT 'room', d.id, w.level,
           CASE WHEN EXISTS (SELECT 1 FROM workflows WHERE id = OLD.workflow_id)
                THEN 'Kronn (run ' || OLD.id || ' was deleted)'
                ELSE 'Kronn (workflow ' || OLD.workflow_id || ' was deleted)' END,
           strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 0
      FROM discussions d
      JOIN trust_settings w ON w.scope = 'workflow' AND w.scope_id = OLD.workflow_id
     WHERE d.workflow_run_id = OLD.id;
    UPDATE trust_agent_levels
       SET level = CASE min(
                       CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END,
                       (SELECT rank FROM trust_workflow_agent_cap c
                         WHERE c.workflow = OLD.workflow_id AND c.agent = trust_agent_levels.agent))
                   WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END,
           grants = 0,
           set_by = CASE WHEN EXISTS (SELECT 1 FROM workflows WHERE id = OLD.workflow_id)
                         THEN 'Kronn (run ' || OLD.id || ' was deleted)'
                         ELSE 'Kronn (workflow ' || OLD.workflow_id || ' was deleted)' END,
           set_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
     WHERE scope = 'room' AND (grants = 0 OR origin = 'migration')
       AND scope_id IN (SELECT id FROM discussions WHERE workflow_run_id = OLD.id)
       AND NOT EXISTS (SELECT 1 FROM trust_settings s
                        WHERE s.scope = 'room' AND s.scope_id = trust_agent_levels.scope_id
                          AND s.grants = 1)
       AND (SELECT rank FROM trust_workflow_agent_cap c
             WHERE c.workflow = OLD.workflow_id AND c.agent = trust_agent_levels.agent) < 2
       AND (grants = 1
            OR CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
               > (SELECT rank FROM trust_workflow_agent_cap c
                   WHERE c.workflow = OLD.workflow_id AND c.agent = trust_agent_levels.agent));
    INSERT OR IGNORE INTO trust_agent_levels
           (scope, scope_id, agent, level, origin, set_by, set_at, grants)
    SELECT 'room', d.id, w.agent, w.level, w.origin,
           CASE WHEN EXISTS (SELECT 1 FROM workflows WHERE id = OLD.workflow_id)
                THEN 'Kronn (run ' || OLD.id || ' was deleted)'
                ELSE 'Kronn (workflow ' || OLD.workflow_id || ' was deleted)' END,
           strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 0
      FROM discussions d
      JOIN trust_agent_levels w ON w.scope = 'workflow' AND w.scope_id = OLD.workflow_id
     WHERE d.workflow_run_id = OLD.id
       AND NOT EXISTS (SELECT 1 FROM trust_settings s
                        WHERE s.scope = 'room' AND s.scope_id = d.id AND s.grants = 1);
END;
