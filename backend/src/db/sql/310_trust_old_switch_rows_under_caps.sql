-- KT-2103: a row the old switch wrote never outlasts a cap. When a principal,
-- a middle room, a run or a workflow is deleted, every row above the cap it
-- handed on is lowered, the old switch's that grant included. An old-switch
-- row the cap reaches only confines from then on (grants 0): human rows are
-- read under it, so the cap holds for them too. Its origin is kept.

DROP TRIGGER IF EXISTS trust_keep_room_caps;
DROP TRIGGER IF EXISTS trust_keep_run_caps;
DROP VIEW IF EXISTS trust_room_agent_delegation_cap;

-- The cap `room` puts on the rooms it delegated to for `agent`, as a rank
-- (standard 0, trusted 1, full 2 = no cap): the lower of what the walk of every
-- row and the walk of human rows read (an old-switch row that grants stops the
-- first, not the second). Agent '' reads the rooms' levels alone. A room one
-- step further up is not followed (a trigger cannot recurse): its branch is
-- held to Standard.
CREATE VIEW trust_room_agent_delegation_cap AS
SELECT d.id AS room, ag.agent AS agent,
       min(
           coalesce((SELECT CASE a.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                       FROM trust_agent_levels a
                      WHERE a.scope = 'room' AND a.scope_id = d.id AND a.agent = ag.agent), 2),
           CASE WHEN EXISTS (SELECT 1 FROM trust_agent_levels a
                              WHERE a.scope = 'room' AND a.scope_id = d.id
                                AND a.agent = ag.agent AND a.grants = 1
                                AND a.origin != 'migration')
                THEN 2
                ELSE coalesce((SELECT CASE s.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                                 FROM trust_settings s
                                WHERE s.scope = 'room' AND s.scope_id = d.id), 2)
           END,
           CASE WHEN EXISTS (SELECT 1 FROM trust_agent_levels a
                              WHERE a.scope = 'room' AND a.scope_id = d.id
                                AND a.agent = ag.agent AND a.grants = 1
                                AND a.origin != 'migration')
                  OR EXISTS (SELECT 1 FROM trust_settings s
                              WHERE s.scope = 'room' AND s.scope_id = d.id AND s.grants = 1)
                THEN 2
                ELSE coalesce((
                    SELECT MIN(min(
                        CASE
                            WHEN qa.grants = 1
                                THEN CASE qa.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                            WHEN qs.grants = 1
                                THEN min(coalesce(CASE qa.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2),
                                         CASE qs.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END)
                            WHEN g.parent_discussion_id IS NOT NULL THEN 0
                            ELSE min(coalesce(CASE qa.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2),
                                     coalesce(CASE qs.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2))
                        END,
                        CASE
                            WHEN qh.grants = 1
                                THEN CASE qh.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                            WHEN qs.grants = 1
                                THEN min(coalesce(CASE qh.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2),
                                         CASE qs.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END)
                            WHEN g.parent_discussion_id IS NOT NULL THEN 0
                            ELSE min(coalesce(CASE qh.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2),
                                     coalesce(CASE qs.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2))
                        END))
                      FROM task_executions t
                      LEFT JOIN trust_agent_levels qa
                             ON qa.scope = 'room' AND qa.scope_id = t.parent_discussion_id
                            AND qa.agent = ag.agent
                      LEFT JOIN trust_agent_levels qh
                             ON qh.scope = 'room' AND qh.scope_id = t.parent_discussion_id
                            AND qh.agent = ag.agent
                            AND (qh.origin != 'migration' OR qh.grants = 0)
                      LEFT JOIN trust_settings qs
                             ON qs.scope = 'room' AND qs.scope_id = t.parent_discussion_id
                      LEFT JOIN (SELECT DISTINCT sub_discussion_id, parent_discussion_id
                                   FROM task_executions
                                  WHERE sub_discussion_id IS NOT NULL
                                    AND sub_discussion_id != parent_discussion_id
                                  GROUP BY sub_discussion_id) g
                             ON g.sub_discussion_id = t.parent_discussion_id
                     WHERE t.sub_discussion_id = d.id AND t.parent_discussion_id != d.id), 2)
           END
       ) AS rank
  FROM discussions d
 CROSS JOIN (SELECT '' AS agent
             UNION SELECT DISTINCT agent FROM trust_agent_levels
                    WHERE agent != '__switch_migration__') ag;

-- The rooms a deleted room delegated to keep its caps: its level's as a
-- confining level, each agent's as a confining row, any row above it lowered.
-- A room whose own level grants decided before the delegation and is left as
-- it is, and so is an agent's row a human gave it that grants.
CREATE TRIGGER trust_keep_room_caps BEFORE DELETE ON discussions
WHEN EXISTS (SELECT 1 FROM task_executions
              WHERE parent_discussion_id = OLD.id
                AND sub_discussion_id IS NOT NULL AND sub_discussion_id != OLD.id)
BEGIN
    UPDATE trust_settings
       SET level = CASE min(
                       CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END,
                       (SELECT rank FROM trust_room_agent_delegation_cap
                         WHERE room = OLD.id AND agent = ''))
                   WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END
     WHERE scope = 'room' AND grants = 0
       AND scope_id IN (
           SELECT sub_discussion_id FROM task_executions
            WHERE parent_discussion_id = OLD.id
              AND sub_discussion_id IS NOT NULL AND sub_discussion_id != OLD.id
       );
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
           grants = 0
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
             WHERE c.room = OLD.id AND c.agent = trust_agent_levels.agent) < 2;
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

-- The cap a workflow puts on `agent` in its runs, as a rank: the lowest of its
-- row for the agent (any origin) and its level unless a human row grants.
CREATE VIEW IF NOT EXISTS trust_workflow_agent_cap AS
SELECT w.id AS workflow, ag.agent AS agent,
       min(
           coalesce((SELECT CASE a.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                       FROM trust_agent_levels a
                      WHERE a.scope = 'workflow' AND a.scope_id = w.id AND a.agent = ag.agent), 2),
           CASE WHEN EXISTS (SELECT 1 FROM trust_agent_levels a
                              WHERE a.scope = 'workflow' AND a.scope_id = w.id
                                AND a.agent = ag.agent AND a.grants = 1
                                AND a.origin != 'migration')
                THEN 2
                ELSE coalesce((SELECT CASE s.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                                 FROM trust_settings s
                                WHERE s.scope = 'workflow' AND s.scope_id = w.id), 2)
           END
       ) AS rank
  FROM workflows w
 CROSS JOIN (SELECT DISTINCT agent FROM trust_agent_levels
              WHERE agent != '__switch_migration__') ag;

-- The rooms of a deleted run keep its workflow's levels: copied as confining
-- rows where they have none, and any agent's row above the workflow's cap
-- lowered, the old switch's included. A room whose own level grants is left.
CREATE TRIGGER trust_keep_run_caps BEFORE DELETE ON workflow_runs
WHEN EXISTS (SELECT 1 FROM discussions WHERE workflow_run_id = OLD.id)
BEGIN
    UPDATE trust_settings
       SET level = CASE min(
                       CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END,
                       (SELECT CASE w.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                          FROM trust_settings w
                         WHERE w.scope = 'workflow' AND w.scope_id = OLD.workflow_id))
                   WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END
     WHERE scope = 'room' AND grants = 0
       AND scope_id IN (SELECT id FROM discussions WHERE workflow_run_id = OLD.id)
       AND EXISTS (SELECT 1 FROM trust_settings w
                    WHERE w.scope = 'workflow' AND w.scope_id = OLD.workflow_id);
    INSERT OR IGNORE INTO trust_settings (scope, scope_id, level, set_by, set_at, grants)
    SELECT 'room', d.id, w.level, 'Kronn (run ' || OLD.id || ' was deleted)',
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
           grants = 0
     WHERE scope = 'room' AND (grants = 0 OR origin = 'migration')
       AND scope_id IN (SELECT id FROM discussions WHERE workflow_run_id = OLD.id)
       AND NOT EXISTS (SELECT 1 FROM trust_settings s
                        WHERE s.scope = 'room' AND s.scope_id = trust_agent_levels.scope_id
                          AND s.grants = 1)
       AND (SELECT rank FROM trust_workflow_agent_cap c
             WHERE c.workflow = OLD.workflow_id AND c.agent = trust_agent_levels.agent) < 2;
    INSERT OR IGNORE INTO trust_agent_levels
           (scope, scope_id, agent, level, origin, set_by, set_at, grants)
    SELECT 'room', d.id, w.agent, w.level, w.origin, 'Kronn (run ' || OLD.id || ' was deleted)',
           strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 0
      FROM discussions d
      JOIN trust_agent_levels w ON w.scope = 'workflow' AND w.scope_id = OLD.workflow_id
     WHERE d.workflow_run_id = OLD.id
       AND NOT EXISTS (SELECT 1 FROM trust_settings s
                        WHERE s.scope = 'room' AND s.scope_id = d.id AND s.grants = 1);
END;
