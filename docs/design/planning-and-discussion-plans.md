# Planning and discussion plans

Status: **implemented for 0.9.1** (2026-07-25).

The domain schema, compact HTTP/MCP contract, discussion panel, global backlog,
human-gated proposal cards and delta-only prompt notifications are implemented.
`[src: file: backend/src/db/sql/081_planning_tasks.sql:1-99#planning_tasks]`
`[src: file: backend/src/api/planning.rs#get_discussion_plan]` `[src: file: backend/src/api/planning.rs#decide_proposal_item]`
`[src: file: backend/scripts/disc-introspection-mcp.py:327-651#plan_get]`
`[src: file: frontend/src/pages/PlanningPage.tsx#withDiscussion]`
`[src: file: frontend/src/components/DiscussionPlanPanel.tsx:787-1000#plan-panel-list]` `[src: file: backend/src/api/discussions/streaming.rs:4563-4594#planning_change_count]`

This document is the implementation brief for a future Planning workspace and
the smaller discussion-plan panel that exposes the same task data inside a
conversation. It records the product decisions made during the feature
definition interview. It follows the 0.9.0 release as the 0.9.1 implementation
cycle.
`[src: user: 2026-07-24: Planification feature-definition interview and release roadmap renumbering]`

## Product model

### One task entity

There is one first-class `Task` entity. An idea is a task in the `Idea` status,
not a separate object. A task can be global and initially belong to no project
or discussion. It can later link to zero, one or many projects and discussions.
A cross-project task can carry project-specific subtasks. `[src: user: 2026-07-24: questions 1-5]`

Initial statuses:

- `Idea`
- `Todo`
- `InProgress`
- `Blocked`
- `Done`
- `Archived`

The storage model must allow future statuses such as `Abandoned`; the first UI
only exposes the initial set. Archiving is the default removal action and hard
deletion remains secondary. `[src: user: 2026-07-24: status and archive decisions]`

KT-2243 — a task has no hard delete at all: the task detail's « … » menu ends
with Archive, which sets the `archived` status through the ordinary update
route after a confirmation. The `updated` event that archives a task records
its `previous_status`, and « Restore » (the archived task's status step) puts
that status back, or `todo` when an older archive recorded none. Subtasks,
blockers, events and discussion links are untouched. A task with a
non-terminal execution is never archived: the update is refused in the
transaction that would write the status, and the tech-debt sweep leaves such a
task as it is. `[src: user: 2026-12-05: KT-2243 option A, archive instead of delete]`
`[src: file: backend/src/db/planning.rs#live_execution_of_task]`

Initial priorities:

- `Critical`
- `High`
- `Normal` (default)
- `Low`

The global backlog is ranked. Dragging a task across a priority boundary changes
its priority; dragging it within a band changes its rank without changing the
priority. Deadlines are out of scope for the first version. `[src: user: 2026-07-24: priority/backlog decisions]`

### Hierarchy, progress, and definition of done

The database supports arbitrary parent depth, but the initial UI shows only
tasks and subtasks. Subtasks initially inherit their parent's priority but may
diverge. A diverged subtask appears in its own priority band with a parent
breadcrumb. Parent progress is shown as completed subtasks over total
subtasks. `[src: user: 2026-07-24: hierarchy decisions]`

Task details contain:

- title;
- Markdown description;
- a separate Definition of Done checklist, where every item has a sentence;
- repeatable links shaped as `{ label, url }`;
- free-form tags;
- a blocked reason when applicable.

Comments and notes are not part of the first version. Completing every subtask
proposes completion of the parent; it does not complete it automatically.
`Blocked` dependencies use a minimal directed `blocked_by` relation, can cross
projects, expose backlinks, and reject cycles. Finishing all blockers proposes
an unblock action instead of changing status automatically. Dependencies do not
recalculate priorities. `[src: user: 2026-07-24: task-detail and dependency decisions]`

DoD item identifiers remain stable when the checklist is edited. A dedicated
per-item completion endpoint/tool updates one checkbox atomically, so two agents
checking different items do not overwrite one another. Archived and completed
blockers are both treated as satisfied while their relations remain visible for
traceability. Rank writes rebalance the affected active priority band in the
same transaction, preserving a deterministic order after repeated midpoint
inserts.

## Discussion integration

Every discussion can link several tasks and has at most one primary objective.
The same task may be the primary objective of several discussions. Relations
also carry a per-discussion placement:

- `Active`: included in current plan progress;
- `Later`: visible but excluded from current plan progress.

The same task can be active in one discussion and later in another. The
discussion-plan order is independent from global priority. Task status remains
global and therefore stays synchronized everywhere. A primary objective is
necessarily active; moving it to `Later` clears its primary flag.
`[src: user: 2026-07-24: discussion relation decisions]`

The discussion header gets a button such as `Plan · 7/12 +4`. It opens a side
panel using the same interaction pattern as the Git file panel. The panel shows
a vertical timeline: recent completed work, a collapsed “See N completed”
section for the middle, current work, then upcoming work. The linked primary
objective stays visible but collapsible. A small `+` provides quick creation.
Manual additions happen in this panel; no persistent “Add to plan” control is
added to every message. While open, the panel refreshes its compact plan and
selected detail in the background so human and agent edits appear without a
manual close/reopen cycle. `[src: user: 2026-07-24: discussion-panel decisions]`

The view switch offers **Focus / In progress / All**. In progress selects the
`in_progress` task status across both Active and Later relations, including
tasks with unresolved dependencies; Focus retains its compact actionable
projection. The status view reuses the searchable, virtualised full-plan list.
The selected view is saved per discussion in session storage. A small spinner
on in-progress rows reflects Planning status only, not a worker heartbeat; it
stops animating when reduced motion is requested. Background plan refreshes
update membership and indicators without resetting the selected view.
`[src: file: frontend/src/components/DiscussionPlanPanel.tsx:951-981#plan-view-switch]` `[src: file: frontend/src/components/DiscussionPlanPanel.tsx#current]` `[src: file: frontend/src/components/DiscussionPlanPanel.tsx#filteredAllRelations]`
`[src: file: frontend/src/lib/orch-panel-state.ts#readPlanOrchestrationState]` `[src: file: frontend/src/components/DiscussionPlanPanel.tsx:148-154#writePlanOrchestrationState]`
`[src: file: frontend/src/components/DiscussionPlanPanel.tsx#renderProgress]` `[src: file: frontend/src/components/DiscussionPlanPanel.css:161-178#plan-task-progress]` `[src: file: frontend/src/components/DiscussionPlanPanel.tsx#applyPlan]`

Agents may instead emit structured proposals that the UI renders as existing
action-like cards. Initial actions are:

- add one or more tasks;
- change a status;
- validate completion;
- unblock;
- open the discussion plan.

Mutation proposals are durable: valid fences from Agent messages are ingested
with their source message, and `create_many` becomes one independently
reviewable item per task. The discussion plan panel acts as a validation inbox.
Each item can be accepted or rejected (with an optional reason), partial
decisions survive reloads, and the header shows the remaining item count.
Acceptance is idempotent across retries and clients; the planning mutation,
attributed event, item state and compact System receipt are committed as one
unit. `open` remains local navigation and never enters the inbox. Agents can
read pending proposals through compact/full MCP reads but cannot accept or
reject them: that decision stays human-only.

When intent is unambiguous an agent may update a task directly through MCP. When
it is ambiguous it should propose an action and leave the click as the human
gate. Agent task edits appear as compact grouped discussion events, including
the acting agent identity. `[src: user: 2026-07-24: agent-action decisions]`

## Global Planning workspace

The first global view is a simple prioritized backlog. It supports:

- search;
- status, project, priority and tag filters;
- with-discussion / without-discussion filtering;
- completed items hidden by default behind a collapsible section;
- direct links to every associated discussion.

Quick creation asks only for title and priority. It defaults to `Idea` in the
global workspace and `Todo` inside a discussion. Full editing opens in a side
panel. Cards stay compact and hide empty metadata; useful visible fields are
title, status, progress, projects, linked discussions, tags and blocked state.
A local, no-token similarity search can suggest possible duplicates. Stable
human references use a format such as `KT-142`. `[src: user: 2026-07-24: global backlog decisions]`

## Agent and MCP contract

Task data is not injected into every agent prompt. Agents receive a compact
Planning capability pointer from the first turn, but no task body. It includes
the exact discussion id for MCP clients, so an explicit `plan_get` or
`task_create` does not depend on the bridge's runtime binding. When linked
Planning state changes, agents also receive a compact change notification and
then pull only the required details. This prevents unrelated agents from paying
for unused task content while ensuring “create the discussion plan” works on a
new room. `[src: file: backend/src/api/disc_prompts.rs:506-553#planning_notice]`
`[src: file: backend/src/api/discussions/streaming.rs:4563-4594#planning_change_count]`

The intended read surface is:

- `plan_get(discussion_id)` — compact discussion plan plus linked tasks;
- `task_list(filters, cursor)` — compact paginated summaries;
- `task_get(task_id)` — one full task;
- `task_changes(discussion_id, since)` — deltas only.

Writes are separate tools with narrow schemas. Lists are compact by default and
full content is returned only for an explicitly requested task.
`task_update_dod(task_id, dod_id, completed)` is the preferred narrow write for
checkbox progress. Delta timestamps are compared numerically as RFC3339
instants, independent of `Z`/offset spelling and fractional precision. `[src: file: backend/src/db/planning.rs#task_changes]` Agents are
taught this contract in the same prompt/instruction layer that advertises the
discussion-history tools `disc_meta`, `disc_get_message` and `disc_summarize`:
the delayed history notice also lists the Planning reads and says how to write (a direct `task_create`, or a `kronn-plan-action` proposal). `[src: file: backend/src/api/disc_prompts.rs:584-614#introspection_notice]`

`task_update(add_tags, remove_tags)` changes only the tags it names, on what the
writing transaction reads: two writers never erase each other's tag (KT-799).
Prefer it to `tags`.

`task_update(add_definition_of_done)` appends criteria in the same way: the
others keep their id, order and check (KT-2746).

`task_update(tags)` replaces a task's tags, with one exception (KT-2210): when
the writer is not a human, the tag of each task board the open task is a card
of (the board's stored order lists it) stays, because a board row leaves that
tag out and an update built from a row would otherwise take the task off its
board. The answer names what it kept in `kept_board_tags`, and both
`task_update` receipts (MCP and native) add a note saying the task leaves the
board when it is done, or when a human removes the tag. The 50-tag cap counts
the kept tags. `[src: file: backend/src/db/planning.rs#keep_board_tags]`

Runtime parity is capability-based:

- Claude Code, Codex, OpenCode, Gemini CLI, Kiro and Copilot CLI call the
  `kronn-internal` MCP tools. The injected explicit discussion id remains valid
  even when the bridge reports `no disc bound` or `rejoin_required`.
- Ollama, LiteLLM and NVIDIA call a compact native catalogue through the same Rust
  Planning handlers. Kronn enforces the current discussion scope server-side,
  records the concrete agent and source user message, hashes retry keys into a
  bounded discussion-scoped identity, and returns compact mutation receipts.
- Vibe runs without MCP to avoid its stdio hang. It therefore emits a durable
  `kronn-plan-action` proposal for human validation instead of pretending that
  a direct task write succeeded.
  `[src: file: backend/src/api/agent_tools.rs:2411-2665#plan_get]` `[src: file: backend/src/api/agent_tools.rs:2722-2788#task_create]` `[src: file: backend/src/api/agent_tools.rs#actor]`
  `[src: file: backend/src/api/agent_tools.rs#unwrap_api_compact_task]`
  `[src: file: backend/src/api/disc_prompts.rs#agent_has_native_planning]`

The first release is local-only. Actor/audit metadata must still distinguish
the human from an agent and record which agent changed a task. Assignment fields
may be reserved in storage but remain absent from the initial UI. *(0.15.1,
KT-154: assignment shipped — see "Assignees" below.)* A later
delegation flow can create a prefilled discussion from a structured task and
offer both “Create only” and “Create and run”. `[src: user: 2026-07-24: local-first and delegation decisions]`

## Assignees

A task carries any number of assignees (an owner and a reviewer, for example)
in `planning_task_assignees`. An assignee is the typed message-target identity
(KT-116): `kind` (`discussion_agent` | `agent` | `cli`), `agent_type`, and for a
CLI the exact `discussion_sessions` id, so two CLIs of the same provider are two
assignees. The role is optional (`owner` | `reviewer`).

- **Execution worker, derived.** The worker of the task's latest non-terminal
  TaskExecution (agent type, tier, status) is projected at read time with
  `source: "execution"`; it is never stored, so it disappears with the
  execution. When the same identity is also assigned by hand the two fold into
  one row.
- **Writes.** `POST`/`DELETE /api/planning/tasks/{id}/assignees` (UI and MCP
  `task_assign`, with `unassign: true` to remove). An agent moving a task to `in_progress` is
  assigned as `owner` unless the task already has a non-reviewer assignee.
- **Taking a task (KT-2695).** `POST /api/planning/tasks/{id}/take` checks that
  nobody has the task, assigns the caller and starts it under one write lock: of
  two callers, one is refused with the name of the other. When the task has a
  ticket, Kronn then reads who has it in the tracker. Another person there gives
  the task back, only if nothing changed since; a tracker that cannot be reached
  leaves the task taken in Kronn and says that it is not confirmed. GitHub
  and GitLab add an assignee instead of replacing one; a GitLab plan that allows
  one assignee only decides alone which stays. Jira can only replace: if a person
  took the ticket between Kronn's reading and its writing, Kronn gives it back when
  Jira's history proves it, and otherwise says the assignment is to be checked.
  Jira may already have notified that person.
- **Its ticket in the project's tracker (KT-2695).**
  `POST /api/planning/tasks/{id}/ticket` creates it where the project profile's
  `[tracker]` says: GitHub and GitLab through the CLI the user signed in, Jira
  through the project's API connection and its access rules. An agent that Kronn
  launched needs Full access for the first two. Linear has no API connection
  yet, and is refused with that reason. A marker in the ticket's text finds it
  when the answer to its creation was lost: that state is `uncertain`, and Kronn
  never creates a second ticket by itself. The address of a ticket also names
  its task in every planning call.
- **Reads.** `PlanningTaskSummary.assignees` is part of every task projection
  (plan, list, detail); the plan row shows the pastilles and a quick menu.

## Suggested implementation slices

1. **Schema and domain — implemented** — tasks, parent links, ranked priorities, DoD items,
   task links, tags, blockers, discussion relations, actor metadata and event
   log.
2. **Read/write API and MCP — implemented** — compact reads first, explicit writes, cycle and
   authorization guards.
3. **Discussion panel — implemented** — primary objective, active/later timeline, progress,
   creation and agent action cards.
4. **Global workspace — implemented** — prioritized backlog, reorder, filters and task detail
   panel.
5. **Agent behavior — implemented** — instructions, change notifications, grouped activity
   events and source-message provenance.
6. **Project workspace — implemented** — project cards expose their linked
   tasks, quick creation/completion and direct navigation to each task's global
   Planning detail without duplicating task state.
   `[src: file: frontend/src/components/ProjectCard.tsx:2558-2591#ProjectTasksPanel]` `[src: file: frontend/src/components/ProjectTasksPanel.tsx#createTask]`
   `[src: file: frontend/src/components/ProjectTasksPanel.tsx:167-176#onOpenPlanning]` `[src: file: frontend/src/routes/ProjectsRoute.tsx:70-77#toPlanningTask]`
7. **Deferred delegation** — task-to-discussion briefing and agent launch only
   after the task workflow is proven manually.

## Acceptance anchors

- A task created without a project or discussion is immediately visible in the
  global backlog.
- One task can be linked to multiple projects/discussions while having a single
  global status.
- A task linked to a project discussion is discoverable through that project
  and displays the project badge without a duplicate explicit relation.
- A discussion plan can order active and later work independently from global
  priority.
- Every agent change identifies its actor and is visible without rereading the
  transcript.
- `plan_get` is sufficient for an agent to understand a discussion's active
  objective without fetching the entire task database.
- Dependency cycles are rejected and cross-project blockers remain navigable.
- No plan content is injected when nothing relevant changed.
