-- KT-2103: a worker room follows its principal's level for each agent. A
-- deleted room hands each agent's cap on to the rooms it delegated to, as 308
-- does for its own level.

-- The cap `room` puts on the rooms it delegated to for `agent`, as a rank
-- (standard 0, trusted 1, full 2 = no cap). Agent '' reads the rooms' levels
-- alone. It walks as a launch does: the agent's row, then the room's level,
-- the first that grants stops it. A room one step further up is not followed
-- (a trigger cannot recurse): its branch is held to Standard.
CREATE VIEW IF NOT EXISTS trust_room_agent_delegation_cap AS
SELECT d.id AS room, ag.agent AS agent,
       min(
           coalesce((SELECT CASE a.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                       FROM trust_agent_levels a
                      WHERE a.scope = 'room' AND a.scope_id = d.id AND a.agent = ag.agent), 2),
           CASE WHEN EXISTS (SELECT 1 FROM trust_agent_levels a
                              WHERE a.scope = 'room' AND a.scope_id = d.id
                                AND a.agent = ag.agent AND a.grants = 1)
                THEN 2
                ELSE coalesce((SELECT CASE s.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                                 FROM trust_settings s
                                WHERE s.scope = 'room' AND s.scope_id = d.id), 2)
           END,
           CASE WHEN EXISTS (SELECT 1 FROM trust_agent_levels a
                              WHERE a.scope = 'room' AND a.scope_id = d.id
                                AND a.agent = ag.agent AND a.grants = 1)
                  OR EXISTS (SELECT 1 FROM trust_settings s
                              WHERE s.scope = 'room' AND s.scope_id = d.id AND s.grants = 1)
                THEN 2
                ELSE coalesce((
                    SELECT MIN(CASE
                        WHEN qa.grants = 1
                            THEN CASE qa.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END
                        WHEN qs.grants = 1
                            THEN min(coalesce(CASE qa.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2),
                                     CASE qs.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 ELSE 0 END)
                        WHEN EXISTS (SELECT 1 FROM task_executions g
                                      WHERE g.sub_discussion_id = t.parent_discussion_id
                                        AND g.parent_discussion_id != t.parent_discussion_id)
                            THEN 0
                        ELSE min(coalesce(CASE qa.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2),
                                 coalesce(CASE qs.level WHEN 'full' THEN 2 WHEN 'trusted' THEN 1 WHEN 'standard' THEN 0 END, 2))
                    END)
                      FROM task_executions t
                      LEFT JOIN trust_agent_levels qa
                             ON qa.scope = 'room' AND qa.scope_id = t.parent_discussion_id
                            AND qa.agent = ag.agent
                      LEFT JOIN trust_settings qs
                             ON qs.scope = 'room' AND qs.scope_id = t.parent_discussion_id
                     WHERE t.sub_discussion_id = d.id AND t.parent_discussion_id != d.id), 2)
           END
       ) AS rank
  FROM discussions d
 CROSS JOIN (SELECT '' AS agent
             UNION SELECT DISTINCT agent FROM trust_agent_levels
                    WHERE agent != '__switch_migration__') ag;

DROP TRIGGER IF EXISTS trust_keep_room_caps;
DROP VIEW IF EXISTS trust_room_delegation_cap;

-- The rooms a deleted room delegated to keep its caps: its level's as a
-- confining level, each agent's (when lower) as a confining row. A room whose
-- own level grants decided before the delegation and is left as it is.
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
                   WHEN 2 THEN 'full' WHEN 1 THEN 'trusted' ELSE 'standard' END
     WHERE scope = 'room' AND grants = 0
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
