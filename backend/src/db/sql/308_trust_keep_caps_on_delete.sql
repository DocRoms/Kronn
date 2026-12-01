-- KT-2103: deleting a room or a run never lifts what it capped. Before the row
-- goes, the rooms it capped receive the cap as a level that only confines.

-- The cap a room puts on the rooms it delegated to, as a rank (standard 0,
-- trusted 1, full 2): its own level when it grants, else the lowest of a
-- confining level and its delegating rooms. A room one step further up is not
-- followed (a trigger cannot recurse): its branch is held to Standard.
CREATE VIEW IF NOT EXISTS trust_room_delegation_cap AS
SELECT room, MIN(rank) AS rank FROM (
    SELECT scope_id AS room,
           CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END AS rank
      FROM trust_settings
     WHERE scope = 'room'
    UNION ALL
    SELECT t.sub_discussion_id AS room,
           CASE
               WHEN p.grants = 1
                   THEN CASE p.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END
               WHEN EXISTS (
                   SELECT 1 FROM task_executions g
                    WHERE g.sub_discussion_id = t.parent_discussion_id
                      AND g.parent_discussion_id IS NOT NULL
                      AND g.parent_discussion_id != t.parent_discussion_id
               ) THEN 0
               ELSE CASE p.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END
           END AS rank
      FROM task_executions t
      LEFT JOIN trust_settings p ON p.scope = 'room' AND p.scope_id = t.parent_discussion_id
     WHERE t.sub_discussion_id IS NOT NULL
       AND t.parent_discussion_id IS NOT NULL
       AND t.parent_discussion_id != t.sub_discussion_id
       AND NOT EXISTS (
           SELECT 1 FROM trust_settings o
            WHERE o.scope = 'room' AND o.scope_id = t.sub_discussion_id AND o.grants = 1
       )
)
WHERE rank IS NOT NULL
GROUP BY room;

-- The rooms a deleted room delegated to keep its cap: a confining level is
-- lowered to it, a room without a level gets it as a confining one.
CREATE TRIGGER IF NOT EXISTS trust_keep_room_caps BEFORE DELETE ON discussions
WHEN EXISTS (SELECT 1 FROM trust_room_delegation_cap WHERE room = OLD.id)
 AND EXISTS (SELECT 1 FROM task_executions WHERE parent_discussion_id = OLD.id)
BEGIN
    UPDATE trust_settings
       SET level = CASE min(
                       CASE level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END,
                       (SELECT rank FROM trust_room_delegation_cap WHERE room = OLD.id))
                   WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END
     WHERE scope = 'room' AND grants = 0
       AND scope_id IN (
           SELECT sub_discussion_id FROM task_executions
            WHERE parent_discussion_id = OLD.id
              AND sub_discussion_id IS NOT NULL AND sub_discussion_id != OLD.id
       );
    INSERT OR IGNORE INTO trust_settings (scope, scope_id, level, set_by, set_at, grants)
    SELECT DISTINCT 'room', t.sub_discussion_id,
           CASE c.rank WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END,
           'Kronn (room ' || OLD.id || ' was deleted)',
           strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 0
      FROM task_executions t
      JOIN trust_room_delegation_cap c ON c.room = OLD.id
     WHERE t.parent_discussion_id = OLD.id
       AND t.sub_discussion_id IS NOT NULL AND t.sub_discussion_id != OLD.id;
END;

-- The rooms of a deleted run keep its workflow's levels: the workflow's own
-- and each agent's, as confining levels (a room's granting level decided
-- before them and is kept).
CREATE TRIGGER IF NOT EXISTS trust_keep_run_caps BEFORE DELETE ON workflow_runs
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
                       (SELECT CASE w.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                          FROM trust_agent_levels w
                         WHERE w.scope = 'workflow' AND w.scope_id = OLD.workflow_id
                           AND w.agent = trust_agent_levels.agent))
                   WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END
     WHERE scope = 'room' AND grants = 0
       AND scope_id IN (SELECT id FROM discussions WHERE workflow_run_id = OLD.id)
       AND NOT EXISTS (SELECT 1 FROM trust_settings s
                        WHERE s.scope = 'room' AND s.scope_id = trust_agent_levels.scope_id
                          AND s.grants = 1)
       AND agent IN (SELECT agent FROM trust_agent_levels
                      WHERE scope = 'workflow' AND scope_id = OLD.workflow_id);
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
