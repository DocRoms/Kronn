-- KT-2210: before this fix a TaskBoard `add` of a project workflow created its
-- task without a project, and its `discuss` opened the task's room without
-- one. A project board now shows only its project's tasks, so those tasks
-- would vanish from it (and show on the personal list of the same tag
-- instead), and an Agent step of a project run could not join their rooms.
-- Each task joins the project of the workflow that created it, once, when all
-- of this holds:
-- - the task has no project of its own, is linked to no room of another
--   project (a room in the workflow's project is fine: the task already reads
--   as that project's, but its board still leaves it out), and was created by
--   `workflow:<id>` (the actor a TaskBoard step writes);
-- - that workflow has one home project, still existing, and no project scope
--   (a multi-project workflow does not say which project a task belonged to);
-- - that workflow has a top-level TaskBoard `add` step whose literal tag the
--   task carries;
-- - no run of that workflow kept in the history and running when the task was
--   created had no project or another one (that run's board was the personal
--   list, or another project's). The event does not name its run: when no
--   such run is kept, the workflow's current home project is taken;
-- - no human changed the task since, and no one changed its projects.
CREATE TEMP TABLE kt2210_board_tasks AS
SELECT DISTINCT t.id AS task_id, w.id AS workflow_id, w.project_id AS project_id
  FROM planning_task_events created
  JOIN planning_tasks t ON t.id = created.task_id
  JOIN workflows w ON w.id = substr(created.actor_id, 10)
 WHERE created.action = 'created'
   AND created.actor_id LIKE 'workflow:%'
   AND w.project_id IS NOT NULL
   AND (w.project_scope_json IS NULL OR w.project_scope_json = 'null')
   AND EXISTS (SELECT 1 FROM projects p WHERE p.id = w.project_id)
   AND NOT EXISTS (SELECT 1 FROM planning_task_projects tp WHERE tp.task_id = t.id)
   AND NOT EXISTS (SELECT 1 FROM planning_task_discussions td
                     JOIN discussions d ON d.id = td.discussion_id
                    WHERE td.task_id = t.id
                      AND d.project_id IS NOT NULL
                      AND d.project_id <> w.project_id)
   AND EXISTS (
         SELECT 1 FROM json_each(w.steps_json) step
          WHERE json_extract(step.value, '$.step_type.type') = 'TaskBoard'
            AND json_extract(step.value, '$.task_board.operation') = 'add'
            AND EXISTS (
                  SELECT 1 FROM planning_task_tags tt
                   WHERE tt.task_id = t.id
                     AND tt.tag = json_extract(step.value, '$.task_board.tag') COLLATE NOCASE))
   AND NOT EXISTS (
         SELECT 1 FROM workflow_runs r
          WHERE r.workflow_id = w.id
            AND julianday(r.started_at) <= julianday(created.created_at)
            AND (r.finished_at IS NULL
                 OR julianday(r.finished_at) >= julianday(created.created_at))
            AND (r.project_id IS NULL OR r.project_id <> w.project_id))
   AND NOT EXISTS (
         SELECT 1 FROM planning_task_events later
          WHERE later.task_id = t.id
            AND (later.actor_kind = 'human'
                 OR json_extract(later.changes_json, '$.project_ids') IS NOT NULL));

-- The rooms that workflow's board opened for those tasks (`discuss` links its
-- room as `workflow:<id>`) and that still have no project join it too. Only
-- the project changes: no worktree is made. A task's projects include the
-- projects of its rooms, so a room moves only when every task linked to it
-- moves to that same project: a task of another project, or a personal one,
-- linked to it would otherwise gain the project without a trace, and lose
-- the agents of its own project (a write needs every project of the task).
CREATE TEMP TABLE kt2210_board_rooms AS
SELECT DISTINCT td.discussion_id AS discussion_id, b.project_id AS project_id
  FROM kt2210_board_tasks b
  JOIN planning_task_discussions td ON td.task_id = b.task_id
  JOIN discussions d ON d.id = td.discussion_id AND d.project_id IS NULL
 WHERE EXISTS (
         SELECT 1 FROM planning_task_events linked
          WHERE linked.task_id = b.task_id
            AND linked.action = 'discussion_linked'
            AND linked.actor_id = 'workflow:' || b.workflow_id
            AND json_extract(linked.changes_json, '$.discussion_id') = td.discussion_id)
   AND NOT EXISTS (
         SELECT 1 FROM planning_task_discussions other
          WHERE other.discussion_id = td.discussion_id
            AND NOT EXISTS (SELECT 1 FROM kt2210_board_tasks same
                             WHERE same.task_id = other.task_id
                               AND same.project_id = b.project_id));

INSERT OR IGNORE INTO planning_task_projects (task_id, project_id)
SELECT task_id, project_id FROM kt2210_board_tasks;

UPDATE planning_tasks
   SET updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
 WHERE id IN (SELECT task_id FROM kt2210_board_tasks);

-- The task's journal says it moved, and names the rooms that moved with it:
-- a room's project decides which checkout and credentials it reaches.
INSERT INTO planning_task_events
    (id, task_id, action, actor_kind, actor_id, changes_json, created_at)
SELECT lower(hex(randomblob(16))), b.task_id, 'updated', 'system',
       'migration:313_task_board_tasks_join_their_project',
       CASE WHEN EXISTS (SELECT 1 FROM kt2210_board_rooms r
                           JOIN planning_task_discussions td
                             ON td.discussion_id = r.discussion_id
                          WHERE td.task_id = b.task_id)
            THEN json_object(
                   'project_ids', json_array(b.project_id),
                   'moved_rooms', json((SELECT json_group_array(discussion_id)
                                          FROM (SELECT r.discussion_id
                                                  FROM kt2210_board_rooms r
                                                  JOIN planning_task_discussions td
                                                    ON td.discussion_id = r.discussion_id
                                                 WHERE td.task_id = b.task_id
                                                 ORDER BY r.discussion_id))))
            ELSE json_object('project_ids', json_array(b.project_id))
       END,
       strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
  FROM kt2210_board_tasks b;

UPDATE discussions
   SET project_id = (SELECT r.project_id FROM kt2210_board_rooms r
                      WHERE r.discussion_id = discussions.id),
       updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
 WHERE id IN (SELECT discussion_id FROM kt2210_board_rooms);

DROP TABLE kt2210_board_rooms;
DROP TABLE kt2210_board_tasks;
