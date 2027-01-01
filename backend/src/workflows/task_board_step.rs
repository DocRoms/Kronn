//! Executor for `StepType::TaskBoard` (KT-1030).
//!
//! A board is the set of planning tasks sharing one tag, in three columns
//! (`todo`, `in_progress`, `done`). Every operation runs against Kronn's own
//! database and returns the whole board as rows a Page can publish, so the
//! board needs nothing installed beyond Kronn: no shell, no HTTP, no token.

use std::collections::HashMap;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::db::task_boards::{self, BoardTask};
use crate::models::{
    CreatePlanningTaskRequest, LinkPlanningDiscussionRequest, PlanningActor, PlanningActorKind,
    PlanningTaskStatus, RunStatus, StepResult, TaskBoardConfig, TaskBoardOperation,
    UpdatePlanningTaskRequest, WorkflowStep,
};
use crate::AppState;

use super::steps::StepOutcome;
use super::template::TemplateContext;

pub const COLUMNS: [&str; 3] = ["todo", "in_progress", "done"];
const DEFAULT_DONE_LIMIT: u32 = 15;
const MAX_DONE_LIMIT: u32 = 100;
const TITLE_MAX: usize = 240;
/// Refused beyond, never cut: a description is the user's text.
const DESCRIPTION_MAX: usize = 20_000;
const MAX_EXTRA_TAGS: usize = 20;

/// The end-of-column marker: a row a Page binds to for "move to the end of".
pub fn column_marker(column: &str) -> String {
    format!("__col_{column}__")
}

/// A config with its templates rendered for this run.
#[derive(Debug, Clone, Default)]
pub struct BoardInput {
    pub tag: String,
    pub operation: TaskBoardOperation,
    pub task: String,
    pub before: String,
    pub column: String,
    pub title: String,
    pub description: String,
    pub tags: String,
    pub done_limit: u32,
    /// The run's project: where `add` creates its task and `discuss` its room.
    pub project_id: Option<String>,
    /// The projects whose tasks the board reads and changes; empty = the
    /// personal list (project-less tasks only). See [`board_projects`].
    pub project_ids: Vec<String>,
}

fn render(context: &TemplateContext, template: &str) -> Result<String> {
    if template.trim().is_empty() {
        return Ok(String::new());
    }
    Ok(context.render_strict(template)?.trim().to_string())
}

fn render_input(config: &TaskBoardConfig, context: &TemplateContext) -> Result<BoardInput> {
    let tag = render(context, &config.tag)?;
    validate_tag(&tag)?;
    Ok(BoardInput {
        tag,
        operation: config.operation,
        task: render(context, &config.task)?,
        before: render(context, &config.before)?,
        column: render(context, &config.column)?,
        title: render(context, &config.title)?,
        // Line breaks of a description are its content: only trimmed at the ends.
        description: render(context, &config.description)?,
        tags: render(context, &config.tags)?,
        done_limit: config
            .done_limit
            .unwrap_or(DEFAULT_DONE_LIMIT)
            .clamp(1, MAX_DONE_LIMIT),
        project_id: None,
        project_ids: vec![],
    })
}

pub(crate) fn validate_tag(tag: &str) -> Result<()> {
    if tag.is_empty() || tag.chars().count() > 80 || tag.contains(',') {
        bail!("A task board needs one tag of 1-80 characters, without a comma");
    }
    Ok(())
}

fn column_of(status: &str) -> &'static str {
    match status {
        "in_progress" => "in_progress",
        "done" => "done",
        _ => "todo",
    }
}

fn status_for(column: &str) -> PlanningTaskStatus {
    match column {
        "in_progress" => PlanningTaskStatus::InProgress,
        "done" => PlanningTaskStatus::Done,
        _ => PlanningTaskStatus::Todo,
    }
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn checked_description(description: &str) -> Result<String> {
    if description.chars().count() > DESCRIPTION_MAX {
        bail!("A description holds at most {DESCRIPTION_MAX} characters");
    }
    Ok(description.to_string())
}

/// A tag as the board stores it: lower case, dashes for spaces.
fn normalize_tag(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// Open tasks in board order: tasks the stored order does not know yet (added
/// elsewhere) first, newest first, then the stored order.
fn open_in_order<'a>(tasks: &'a [BoardTask], order: &[String]) -> Vec<&'a BoardTask> {
    let position: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect();
    let open = tasks.iter().filter(|task| task.status != "done");
    let (mut known, mut fresh): (Vec<_>, Vec<_>) =
        open.partition(|task| position.contains_key(task.id.as_str()));
    fresh.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    known.sort_by_key(|task| position[task.id.as_str()]);
    fresh.extend(known);
    fresh
}

/// Store `ids` as the board's order. Several scopes share one tag (each project,
/// the personal list): the open cards this scope does not see keep their
/// stored order after its own.
fn save_order(conn: &Connection, tag: &str, visible: &[BoardTask], ids: &[String]) -> Result<()> {
    let seen: std::collections::HashSet<&str> =
        visible.iter().map(|task| task.id.as_str()).collect();
    let open_elsewhere: std::collections::HashSet<String> = task_boards::open_task_ids(conn, tag)?
        .into_iter()
        .filter(|id| !seen.contains(id.as_str()))
        .collect();
    let mut all = ids.to_vec();
    all.extend(
        task_boards::get_order(conn, tag)?
            .into_iter()
            .filter(|id| open_elsewhere.contains(id)),
    );
    task_boards::set_order(conn, tag, &all)
}

/// A board row. Its tags leave the board tag out: a Page shows them as chips,
/// and every card carries it. An agent update that copies them keeps the task
/// on its board all the same (`db::planning::update_task`).
fn row(task: &BoardTask, tag: &str) -> Value {
    let mut row = json!({
        "id": task.id,
        "ref": task.reference,
        "title": task.title,
        "column": column_of(&task.status),
        "priority": task.priority,
        "tags": task.tags.iter().filter(|t| !t.eq_ignore_ascii_case(tag)).collect::<Vec<_>>(),
        // Whole: the edit card is pre-filled from it, so a cut would be written back.
        "description": task.description,
        "created_at": task.created_at,
        "updated_at": task.updated_at,
    });
    if let Some(discussion) = &task.discussion_id {
        row["discussion_id"] = json!(discussion);
    }
    row
}

/// The personal board as Page rows: project-less tasks only.
pub fn board_rows(conn: &Connection, tag: &str, done_limit: u32) -> Result<Vec<Value>> {
    board_rows_in_projects(conn, tag, done_limit, &[])
}

/// The board as Page rows, as `projects` see it (empty = the personal list):
/// open cards in order, the latest done ones, then one end marker per column.
pub(crate) fn board_rows_in_projects(
    conn: &Connection,
    tag: &str,
    done_limit: u32,
    projects: &[String],
) -> Result<Vec<Value>> {
    let tasks = task_boards::load_tasks_in_projects(conn, tag, Some(projects))?;
    let order = task_boards::get_order(conn, tag)?;
    let mut done: Vec<&BoardTask> = tasks.iter().filter(|t| t.status == "done").collect();
    done.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    done.truncate(done_limit as usize);
    let mut rows: Vec<Value> = open_in_order(&tasks, &order)
        .into_iter()
        .chain(done)
        .map(|task| row(task, tag))
        .collect();
    rows.extend(
        COLUMNS
            .iter()
            .map(|column| json!({"id": column_marker(column), "column": column, "sentinel": true})),
    );
    Ok(rows)
}

fn actor(workflow_id: &str) -> PlanningActor {
    PlanningActor {
        kind: PlanningActorKind::Backend,
        id: Some(format!("workflow:{workflow_id}")),
        session_id: None,
        source_message_id: None,
        token_declared: false,
    }
}

/// The board task `reference` names; refuses any task without the board tag or
/// outside `projects`.
fn board_task(
    conn: &Connection,
    tag: &str,
    reference: &str,
    projects: &[String],
) -> Result<BoardTask> {
    if reference.is_empty() {
        bail!("No task given");
    }
    let id = crate::db::planning::lookup_task_id(conn, reference)?
        .ok_or_else(|| anyhow!("Task {reference} not found"))?;
    task_boards::load_tasks_in_projects(conn, tag, Some(projects))?
        .into_iter()
        .find(|task| task.id == id)
        .ok_or_else(|| {
            anyhow!("Task {reference} is not on the board (tag `{tag}` missing, or outside its projects)")
        })
}

fn update(
    conn: &Connection,
    task_id: &str,
    actor: &PlanningActor,
    change: impl FnOnce(&mut UpdatePlanningTaskRequest),
) -> Result<()> {
    let mut request = UpdatePlanningTaskRequest {
        pinned: None,
        title: None,
        description: None,
        status: None,
        priority: None,
        parent_id: None,
        blocked_reason: None,
        rank: None,
        project_ids: None,
        tags: None,
        add_tags: None,
        remove_tags: None,
        add_definition_of_done: None,
        definition_of_done: None,
        links: None,
        actor: actor.clone(),
    };
    change(&mut request);
    crate::db::planning::update_task(conn, task_id, &request)?;
    Ok(())
}

fn put_first(conn: &Connection, tag: &str, task_id: &str, projects: &[String]) -> Result<()> {
    let tasks = task_boards::load_tasks_in_projects(conn, tag, Some(projects))?;
    let order = task_boards::get_order(conn, tag)?;
    let mut ids = vec![task_id.to_string()];
    ids.extend(
        open_in_order(&tasks, &order)
            .into_iter()
            .map(|task| task.id.clone())
            .filter(|id| id != task_id),
    );
    save_order(conn, tag, &tasks, &ids)
}

/// Apply every operation but `discuss`, in one transaction. Returns what the
/// operation touched, for the step's output.
pub fn apply(conn: &Connection, input: &BoardInput, workflow_id: &str) -> Result<Value> {
    let tx = conn.unchecked_transaction()?;
    let actor = actor(workflow_id);
    let tag = input.tag.as_str();
    let touched = match input.operation {
        TaskBoardOperation::Read => json!(null),
        TaskBoardOperation::Add => {
            let title = truncate(&input.title, TITLE_MAX);
            if title.trim().is_empty() {
                bail!("A task needs a title");
            }
            let mut tags = vec![tag.to_string()];
            for extra in input.tags.split(',').map(normalize_tag) {
                if !extra.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(&extra)) {
                    tags.push(truncate(&extra, 80));
                }
            }
            tags.truncate(MAX_EXTRA_TAGS + 1);
            let created = crate::db::planning::create_task(
                &tx,
                &CreatePlanningTaskRequest {
                    title,
                    discussion_id: None,
                    idempotency_key: None,
                    description: checked_description(&input.description)?,
                    status: PlanningTaskStatus::Todo,
                    priority: Default::default(),
                    parent_id: None,
                    project_ids: input.project_id.iter().cloned().collect(),
                    tags,
                    definition_of_done: vec![],
                    links: vec![],
                    actor: actor.clone(),
                },
            )?;
            put_first(&tx, tag, &created.summary.id, &input.project_ids)?;
            json!({"id": created.summary.id, "ref": created.summary.reference, "column": "todo"})
        }
        TaskBoardOperation::Toggle => {
            let task = board_task(&tx, tag, &input.task, &input.project_ids)?;
            let reopen = task.status == "done";
            let status = if reopen {
                PlanningTaskStatus::Todo
            } else {
                PlanningTaskStatus::Done
            };
            update(&tx, &task.id, &actor, |r| r.status = Some(status))?;
            if reopen {
                // A reopened task comes back on top, where one looks for it.
                put_first(&tx, tag, &task.id, &input.project_ids)?;
            }
            json!({"id": task.id, "ref": task.reference, "column": if reopen { "todo" } else { "done" }})
        }
        TaskBoardOperation::Move => {
            let task = board_task(&tx, tag, &input.task, &input.project_ids)?;
            let current = column_of(&task.status);
            let target = COLUMNS
                .iter()
                .copied()
                .find(|column| *column == input.column || column_marker(column) == input.column)
                .or_else(|| {
                    COLUMNS
                        .iter()
                        .copied()
                        .find(|column| column_marker(column) == input.before)
                })
                .unwrap_or(current);
            if target != current {
                update(&tx, &task.id, &actor, |r| {
                    r.status = Some(status_for(target))
                })?;
            }
            if target != "done" {
                let tasks =
                    task_boards::load_tasks_in_projects(&tx, tag, Some(&input.project_ids))?;
                let order = task_boards::get_order(&tx, tag)?;
                let mut list: Vec<&BoardTask> = open_in_order(&tasks, &order)
                    .into_iter()
                    .filter(|t| t.id != task.id)
                    .collect();
                let moved = tasks
                    .iter()
                    .find(|t| t.id == task.id)
                    .context("Moved task disappeared")?;
                let position = list
                    .iter()
                    .position(|t| t.id == input.before && column_of(&t.status) == target)
                    .unwrap_or_else(|| {
                        // The end of the target column: right after its last card.
                        list.iter()
                            .rposition(|t| column_of(&t.status) == target)
                            .map_or(list.len(), |last| last + 1)
                    });
                list.insert(position, moved);
                let ids: Vec<String> = list.iter().map(|t| t.id.clone()).collect();
                save_order(&tx, tag, &tasks, &ids)?;
            }
            json!({"id": task.id, "ref": task.reference, "column": target})
        }
        TaskBoardOperation::Edit => {
            let task = board_task(&tx, tag, &input.task, &input.project_ids)?;
            // Only what the reader changed is written: an untouched field keeps
            // its stored bytes, whatever the card or the template did to it.
            let title = input.title.trim();
            let title = (!title.is_empty() && title != task.title.trim())
                .then(|| truncate(title, TITLE_MAX));
            let description = (input.description.trim() != task.description.trim())
                .then(|| checked_description(&input.description))
                .transpose()?;
            if title.is_some() || description.is_some() {
                update(&tx, &task.id, &actor, |r| {
                    r.title = title;
                    r.description = description;
                })?;
            }
            json!({"id": task.id, "ref": task.reference})
        }
        TaskBoardOperation::Discuss => bail!("`discuss` creates a discussion: use execute"),
    };
    tx.commit()?;
    Ok(touched)
}

/// The first message of a task's discussion, in Kronn's language.
fn discussion_prompt(language: &str, task: &BoardTask) -> String {
    let intro = match language {
        "fr" => "Tâche de ma todo",
        "es" => "Tarea de mi lista",
        "zh" => "我的待办任务",
        _ => "Task from my todo list",
    };
    let mut prompt = format!("{intro} : **{}** ({}).", task.title, task.reference);
    if language != "fr" {
        prompt = prompt.replacen(" :", ":", 1);
    }
    if !task.description.trim().is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(task.description.trim());
    }
    prompt
}

/// Create a discussion about the task and link it; a task keeps one.
async fn discuss(
    state: &AppState,
    step: &WorkflowStep,
    input: &BoardInput,
    workflow_id: &str,
) -> Result<Value> {
    let (tag, reference, project_ids) = (
        input.tag.clone(),
        input.task.clone(),
        input.project_ids.clone(),
    );
    let task = state
        .db
        .with_conn(move |conn| board_task(conn, &tag, &reference, &project_ids))
        .await?;
    if let Some(existing) = &task.discussion_id {
        return Ok(
            json!({"id": task.id, "ref": task.reference, "discussion_id": existing, "existing": true}),
        );
    }
    let language = state.config.read().await.language.clone();
    let request = crate::models::CreateDiscussionRequest {
        project_id: input.project_id.clone(),
        title: truncate(&task.title, 120),
        agent: step.agent.clone(),
        connection_id: None,
        language: language.clone(),
        initial_prompt: discussion_prompt(&language, &task),
        initial_targets: vec![],
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        workspace_mode: None,
        base_branch: None,
        review_head: None,
        review_base: None,
        tier: Default::default(),
        model: None,
        originating_qp_id: None,
        launch_variables: HashMap::new(),
        no_agent: false,
        assistant: None,
    };
    let create = crate::core::uplink::required::<crate::core::uplink_state::DiscussionCreate>()?;
    let created = (create.0)(state.clone(), request).await;
    let discussion = match (created.success, created.data) {
        (true, Some(discussion)) => discussion,
        _ => bail!(
            "Discussion refused: {}",
            created.error.unwrap_or_else(|| "unknown error".into())
        ),
    };
    let (task_id, discussion_id, actor) =
        (task.id.clone(), discussion.id.clone(), actor(workflow_id));
    state
        .db
        .with_conn(move |conn| {
            crate::db::planning::link_discussion(
                conn,
                &task_id,
                &LinkPlanningDiscussionRequest {
                    discussion_id,
                    placement: Default::default(),
                    is_primary: false,
                    position: None,
                    actor,
                },
            )
        })
        .await
        .with_context(|| format!("Discussion {} created but not linked", discussion.id))?;
    Ok(
        json!({"id": task.id, "ref": task.reference, "discussion_id": discussion.id, "existing": false}),
    )
}

/// The project a run's board acts in: the run's own project (the one the
/// bridge gives the run's agents), when the stored workflow declares a project
/// (a home project or a project scope). A workflow that declares none is the
/// personal list wherever it is launched from: a launch context gives its run
/// a project, never its board. A run without a project stays personal, even
/// when its workflow has a home project since (a run from before that).
/// The stored row, not the run's copy: a launch writes the context's project
/// into the copy's `project_id`.
pub(crate) fn board_project(
    conn: &Connection,
    workflow_id: &str,
    run_project: Option<&str>,
) -> Result<Option<String>> {
    let Some(run_project) = run_project else {
        return Ok(None);
    };
    let declares_a_project: bool = conn
        .query_row(
            "SELECT project_id IS NOT NULL
                 OR (project_scope_json IS NOT NULL AND project_scope_json <> 'null')
               FROM workflows WHERE id = ?1",
            [workflow_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    Ok(declares_a_project.then(|| run_project.to_string()))
}

/// The projects a run's board reads and changes. Without a project: none, the
/// personal list. With one: the run's project and the projects the workflow's
/// « Accès » lets it plan in, by the rule its agents' tokens follow
/// (`Reach::writes`), so the board never acts where its agents could not.
pub fn board_projects(
    conn: &Connection,
    run_id: &str,
    project_id: Option<&str>,
) -> Result<Vec<String>> {
    let Some(project_id) = project_id else {
        return Ok(Vec::new());
    };
    let reach = crate::core::bridge_token::Reach {
        bound: Some(project_id.to_string()),
        granted: crate::db::discussion_scope::run_granted_projects(conn, run_id)?,
    };
    let mut statement = conn.prepare("SELECT id FROM projects ORDER BY id")?;
    let mut projects: Vec<String> = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|id| reach.writes(id))
        .collect();
    if !projects.iter().any(|id| id == project_id) {
        projects.push(project_id.to_string());
    }
    Ok(projects)
}

/// Run a TaskBoard step. `run_project` is the run's own project
/// (`workflow_runs.project_id`); [`board_project`] decides whether the board
/// acts there or on the personal list.
pub async fn execute_task_board_step(
    step: &WorkflowStep,
    workflow_id: &str,
    run_id: &str,
    run_project: Option<&str>,
    state: &AppState,
    context: &TemplateContext,
) -> StepOutcome {
    let started = Instant::now();
    let Some(config) = step.task_board.as_ref() else {
        return fail(step, started, "TaskBoard step missing `task_board`");
    };
    let mut input = match render_input(config, context) {
        Ok(input) => input,
        Err(error) => return fail(step, started, error),
    };
    let (workflow, run, project) = (
        workflow_id.to_string(),
        run_id.to_string(),
        run_project.map(str::to_string),
    );
    match state
        .db
        .with_read_conn(move |conn| {
            let project = board_project(conn, &workflow, project.as_deref())?;
            let projects = board_projects(conn, &run, project.as_deref())?;
            Ok((project, projects))
        })
        .await
    {
        Ok((project, projects)) => {
            input.project_id = project;
            input.project_ids = projects;
        }
        Err(error) => return fail(step, started, error),
    };
    let touched = if input.operation == TaskBoardOperation::Discuss {
        discuss(state, step, &input, workflow_id).await
    } else {
        let (input, workflow_id) = (input.clone(), workflow_id.to_string());
        state
            .db
            .with_conn(move |conn| apply(conn, &input, &workflow_id))
            .await
    };
    let touched = match touched {
        Ok(touched) => touched,
        Err(error) => return fail(step, started, error),
    };
    let (tag, limit, projects) = (
        input.tag.clone(),
        input.done_limit,
        input.project_ids.clone(),
    );
    let rows = match state
        .db
        .with_read_conn(move |conn| board_rows_in_projects(conn, &tag, limit, &projects))
        .await
    {
        Ok(rows) => rows,
        Err(error) => return fail(step, started, error),
    };
    let count = |column: &str| {
        rows.iter()
            .filter(|row| row["column"] == column && row.get("sentinel").is_none())
            .count()
    };
    let counts =
        json!({"todo": count("todo"), "in_progress": count("in_progress"), "done": count("done")});
    let summary = format!(
        "Board `{}`: {} to do, {} in progress, {} done shown",
        input.tag, counts["todo"], counts["in_progress"], counts["done"]
    );
    succeed(
        step,
        started,
        json!({"tag": input.tag, "task": touched, "counts": counts, "rows": rows}),
        summary,
    )
}

fn succeed(step: &WorkflowStep, started: Instant, payload: Value, summary: String) -> StepOutcome {
    let output = super::step_output_format::format_step_output_simple(payload, "OK", &summary);
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action
        .as_ref()
        .map(|action| action.result_label());
    StepOutcome {
        result: result(step, started, RunStatus::Success, output, condition_result),
        condition_action,
    }
}

fn fail(step: &WorkflowStep, started: Instant, error: impl std::fmt::Display) -> StepOutcome {
    StepOutcome {
        result: result(step, started, RunStatus::Failed, error.to_string(), None),
        condition_action: None,
    }
}

fn result(
    step: &WorkflowStep,
    started: Instant,
    status: RunStatus,
    output: String,
    condition_result: Option<String>,
) -> StepResult {
    StepResult {
        step_name: step.name.clone(),
        status,
        output,
        tokens_used: Some(0),
        duration_ms: started.elapsed().as_millis() as u64,
        started_at: None,
        condition_result,
        envelope_detected: None,
        step_kind: None,
        step_agent: None,
        step_model: None,
        step_api_plugin_slug: None,
        step_api_endpoint_path: None,
        is_rollback: false,
        child_run_id: None,
        agent_provenance: None,
        native_tool_calls: Box::default(),
        cached_prompt_tokens: None,
        cache_write_prompt_tokens: None,
        last_activity: None,
        quota_wait: None,
        terminal_stop: None,
        output_bytes: None,
        output_truncated: None,
        output_preview: None,
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn
    }

    fn project(id: &str) -> crate::models::Project {
        let now = chrono::Utc::now();
        crate::models::Project {
            pinned: false,
            id: id.into(),
            name: id.into(),
            path: format!("/tmp/{id}"),
            repo_url: None,
            token_override: None,
            ai_config: crate::models::AiConfigStatus {
                detected: false,
                configs: vec![],
            },
            audit_status: Default::default(),
            ai_todo_count: 0,
            tech_debt_count: 0,
            needs_docs_migration: false,
            path_exists: true,
            write_access: None,
            mcp_sync_report: None,
            default_skill_ids: vec![],
            default_profile_id: None,
            briefing_notes: None,
            linked_repos: vec![],
            workspace: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn run(
        conn: &Connection,
        operation: TaskBoardOperation,
        set: impl FnOnce(&mut BoardInput),
    ) -> Result<Value> {
        let mut input = BoardInput {
            tag: "todo".into(),
            operation,
            done_limit: 15,
            ..Default::default()
        };
        set(&mut input);
        apply(conn, &input, "wf-test")
    }

    fn add(conn: &Connection, title: &str) -> String {
        run(conn, TaskBoardOperation::Add, |i| i.title = title.into()).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// `(title, column)` of the board's cards, markers left out.
    fn board(conn: &Connection) -> Vec<(String, String)> {
        board_rows(conn, "todo", 15)
            .unwrap()
            .into_iter()
            .filter(|row| row.get("sentinel").is_none())
            .map(|row| {
                (
                    row["title"].as_str().unwrap().into(),
                    row["column"].as_str().unwrap().into(),
                )
            })
            .collect()
    }

    fn titles(conn: &Connection, column: &str) -> Vec<String> {
        board(conn)
            .into_iter()
            .filter(|(_, c)| c == column)
            .map(|(t, _)| t)
            .collect()
    }

    #[test]
    fn add_puts_the_task_on_top_with_normalised_tags_and_markers_close_the_board() {
        let conn = conn();
        add(&conn, "first");
        let id = run(&conn, TaskBoardOperation::Add, |i| {
            i.title = "second".into();
            i.description = "**why**".into();
            i.tags = " Front End , todo,front end,,".into();
        })
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(titles(&conn, "todo"), vec!["second", "first"]);
        let rows = board_rows(&conn, "todo", 15).unwrap();
        let row = rows.iter().find(|r| r["id"] == id.as_str()).unwrap();
        assert_eq!(row["tags"], json!(["front-end"]));
        assert_eq!(row["description"], "**why**");
        let markers: Vec<_> = rows
            .iter()
            .filter(|r| r["sentinel"] == true)
            .map(|r| r["id"].clone())
            .collect();
        assert_eq!(
            markers,
            vec![
                json!("__col_todo__"),
                json!("__col_in_progress__"),
                json!("__col_done__")
            ]
        );
        assert!(run(&conn, TaskBoardOperation::Add, |i| i.title = "  ".into()).is_err());
    }

    #[test]
    fn move_places_a_card_before_another_or_at_the_end_of_a_column() {
        let conn = conn();
        let a = add(&conn, "a");
        let b = add(&conn, "b");
        let c = add(&conn, "c");
        assert_eq!(titles(&conn, "todo"), vec!["c", "b", "a"]);
        run(&conn, TaskBoardOperation::Move, |i| {
            i.task = a.clone();
            i.before = c.clone();
            i.column = column_marker("todo");
        })
        .unwrap();
        assert_eq!(titles(&conn, "todo"), vec!["a", "c", "b"]);
        run(&conn, TaskBoardOperation::Move, |i| {
            i.task = c.clone();
            i.before = column_marker("in_progress");
            i.column = column_marker("in_progress");
        })
        .unwrap();
        assert_eq!(titles(&conn, "in_progress"), vec!["c"]);
        assert_eq!(titles(&conn, "todo"), vec!["a", "b"]);
        run(&conn, TaskBoardOperation::Move, |i| {
            i.task = b.clone();
            i.before = c.clone();
            i.column = column_marker("in_progress");
        })
        .unwrap();
        assert_eq!(titles(&conn, "in_progress"), vec!["b", "c"]);
        run(&conn, TaskBoardOperation::Move, |i| {
            i.task = b.clone();
            i.before = column_marker("done");
            i.column = column_marker("done");
        })
        .unwrap();
        assert_eq!(titles(&conn, "done"), vec!["b"]);
        let status: String = conn
            .query_row(
                "SELECT status FROM planning_tasks WHERE id = ?1",
                [&b],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "done");
    }

    #[test]
    fn toggle_finishes_then_reopens_on_top() {
        let conn = conn();
        let a = add(&conn, "a");
        add(&conn, "b");
        run(&conn, TaskBoardOperation::Toggle, |i| i.task = a.clone()).unwrap();
        assert_eq!(titles(&conn, "done"), vec!["a"]);
        run(&conn, TaskBoardOperation::Move, |i| {
            i.task = a.clone();
            i.column = "todo".into();
        })
        .unwrap();
        run(&conn, TaskBoardOperation::Toggle, |i| i.task = a.clone()).unwrap();
        run(&conn, TaskBoardOperation::Toggle, |i| i.task = a.clone()).unwrap();
        assert_eq!(titles(&conn, "todo"), vec!["a", "b"]);
    }

    #[test]
    fn a_row_carries_what_a_card_shows() {
        let conn = conn();
        let id = run(&conn, TaskBoardOperation::Add, |i| {
            i.title = "card".into();
            i.description = "## Why".into();
            i.tags = "ux, Front".into();
        })
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let rows = board_rows(&conn, "todo", 15).unwrap();
        let row = rows.iter().find(|r| r["id"] == id.as_str()).unwrap();
        assert_eq!(row["priority"], "normal");
        assert_eq!(row["tags"], json!(["front", "ux"]));
        assert_eq!(row["description"], "## Why");
        assert!(row["ref"].as_str().unwrap().starts_with("KT-"));
        assert!(row["created_at"].as_str().is_some() && row["updated_at"].as_str().is_some());
        assert!(row.get("discussion_id").is_none());
    }

    /// A row's tags leave the board tag out (a Page shows them as chips), and
    /// an agent's update built from them keeps the task on its board; a human
    /// still takes a task off a board on purpose.
    #[test]
    fn an_update_built_from_a_row_keeps_the_board_tag() {
        let conn = conn();
        let id = run(&conn, TaskBoardOperation::Add, |i| {
            i.title = "card".into();
            i.tags = "ux".into();
        })
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let row_tags = |conn: &Connection| -> Option<Vec<String>> {
            let row = board_rows(conn, "todo", 15)
                .unwrap()
                .into_iter()
                .find(|row| row["id"] == id.as_str())?;
            Some(
                row["tags"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|tag| tag.as_str().unwrap().to_string())
                    .collect(),
            )
        };
        let tags = row_tags(&conn).expect("on the board");
        assert_eq!(tags, vec!["ux".to_string()], "no chip of the board tag");
        let agent = PlanningActor {
            kind: PlanningActorKind::Agent,
            id: Some("Codex".into()),
            ..Default::default()
        };
        let mut edited = tags.clone();
        edited.push("later".into());
        update(&conn, &id, &agent, |request| request.tags = Some(edited)).unwrap();
        assert_eq!(
            row_tags(&conn).expect("still on the board"),
            vec!["later".to_string(), "ux".to_string()]
        );
        let stored = crate::db::planning::get_task(&conn, &id).unwrap().unwrap();
        assert_eq!(stored.summary.tags, vec!["later", "todo", "ux"]);

        let human = PlanningActor {
            kind: PlanningActorKind::Human,
            ..Default::default()
        };
        update(&conn, &id, &human, |request| {
            request.tags = Some(vec!["ux".into()])
        })
        .unwrap();
        assert!(row_tags(&conn).is_none(), "a human took it off the board");
    }

    fn agent_retags(
        conn: &Connection,
        id: &str,
        tags: &[&str],
    ) -> Result<crate::models::PlanningTaskDetail> {
        crate::db::planning::update_task(
            conn,
            id,
            &UpdatePlanningTaskRequest {
                pinned: None,
                title: None,
                description: None,
                status: None,
                priority: None,
                parent_id: None,
                blocked_reason: None,
                rank: None,
                project_ids: None,
                tags: Some(tags.iter().map(|tag| tag.to_string()).collect()),
                add_tags: None,
                remove_tags: None,
                add_definition_of_done: None,
                definition_of_done: None,
                links: None,
                actor: PlanningActor {
                    kind: PlanningActorKind::Agent,
                    id: Some("Codex".into()),
                    ..Default::default()
                },
            },
        )
    }

    /// The guard keeps only the tag of a board the open task is a card of, says
    /// so in the answer, and counts it in the 50-tag cap. Any other tag, even
    /// one a board of other tasks uses, goes as asked.
    #[test]
    fn only_the_tag_of_a_board_the_task_is_a_card_of_is_kept() {
        let conn = conn();
        let card = add(&conn, "card");
        // A `bug` board exists, but `card` is not one of its cards.
        let bug_card = run(&conn, TaskBoardOperation::Add, |i| {
            i.tag = "bug".into();
            i.title = "a bug card".into();
        })
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        update(&conn, &card, &actor("wf-test"), |request| {
            request.tags = Some(vec!["todo".into(), "bug".into(), "regression".into()])
        })
        .unwrap();
        assert!(!task_boards::get_order(&conn, "bug")
            .unwrap()
            .contains(&card));

        let answer = agent_retags(&conn, &card, &["regression"]).unwrap();
        assert_eq!(answer.summary.tags, vec!["regression", "todo"]);
        assert_eq!(
            answer.kept_board_tags,
            vec!["todo"],
            "bug was removed as asked"
        );
        // Events come newest first.
        let event = &answer.events.first().unwrap().changes;
        assert_eq!(event["kept_board_tags"], json!(["todo"]));

        // Nothing kept, nothing said.
        let answer = agent_retags(&conn, &card, &["todo", "later"]).unwrap();
        assert!(answer.kept_board_tags.is_empty());
        assert!(serde_json::to_value(&answer)
            .unwrap()
            .get("kept_board_tags")
            .is_none());

        // A closed task is no card any more: its tag goes as asked.
        run(&conn, TaskBoardOperation::Toggle, |i| i.task = card.clone()).unwrap();
        let answer = agent_retags(&conn, &card, &["later"]).unwrap();
        assert_eq!(answer.summary.tags, vec!["later"]);
        assert!(answer.kept_board_tags.is_empty());

        // The cap counts the kept tag.
        let fifty: Vec<String> = (0..50).map(|n| format!("t{n}")).collect();
        let fifty: Vec<&str> = fifty.iter().map(String::as_str).collect();
        let error = agent_retags(&conn, &bug_card, &fifty).unwrap_err();
        assert!(
            error.to_string().contains("board tags kept included (bug)"),
            "{error}"
        );
    }

    #[test]
    fn scoped_board_reads_and_writes_only_allowed_projects_or_personal_tasks() {
        let conn = conn();
        crate::db::projects::insert_project(&conn, &project("p1")).unwrap();
        crate::db::projects::insert_project(&conn, &project("p2")).unwrap();
        let create = |title: &str, projects: Vec<String>| {
            crate::db::planning::create_task(
                &conn,
                &CreatePlanningTaskRequest {
                    title: title.into(),
                    discussion_id: None,
                    idempotency_key: None,
                    description: String::new(),
                    status: PlanningTaskStatus::Todo,
                    priority: Default::default(),
                    parent_id: None,
                    project_ids: projects,
                    tags: vec!["todo".into()],
                    definition_of_done: vec![],
                    links: vec![],
                    actor: Default::default(),
                },
            )
            .unwrap()
            .summary
        };
        let allowed = create("allowed", vec!["p1".into()]);
        let denied = create("denied", vec!["p2".into()]);
        let personal = create("personal", vec![]);
        assert_eq!(
            board_rows_in_projects(&conn, "todo", 15, &["p1".into()])
                .unwrap()
                .iter()
                .filter(|row| row.get("sentinel").is_none())
                .count(),
            1
        );
        assert!(board_task(&conn, "todo", &allowed.reference, &["p1".into()]).is_ok());
        assert!(board_task(&conn, "todo", &denied.reference, &["p1".into()]).is_err());
        assert!(board_task(&conn, "todo", &personal.reference, &[]).is_ok());
        assert!(board_task(&conn, "todo", &allowed.reference, &[]).is_err());
    }

    /// One tag, several scopes: a project board's writes keep the personal
    /// list's order, and the other way round. Each scope's order is first set
    /// unlike the default (newest first), so an order lost shows.
    #[test]
    fn a_scope_reorders_its_cards_without_losing_another_scope_order() {
        let conn = conn();
        crate::db::projects::insert_project(&conn, &project("p1")).unwrap();
        let in_project = |i: &mut BoardInput| {
            i.project_id = Some("p1".into());
            i.project_ids = vec!["p1".into()];
        };
        let project_titles = |conn: &Connection| -> Vec<String> {
            board_rows_in_projects(conn, "todo", 15, &["p1".into()])
                .unwrap()
                .into_iter()
                .filter(|row| row["column"] == "todo")
                .filter_map(|row| row["title"].as_str().map(str::to_string))
                .collect()
        };
        let add_in_project = |title: &str| {
            run(&conn, TaskBoardOperation::Add, |i| {
                in_project(i);
                i.title = title.into();
            })
            .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };

        // The personal list: [first, second], the default would be [second, first].
        let first = add(&conn, "first");
        let second = add(&conn, "second");
        run(&conn, TaskBoardOperation::Move, |i| {
            i.task = second.clone();
            i.column = column_marker("todo");
        })
        .unwrap();
        assert_eq!(titles(&conn, "todo"), vec!["first", "second"]);

        // The project's writes: add twice (each puts its card first), then the
        // same reorder.
        add_in_project("project first");
        let project_second = add_in_project("project second");
        assert_eq!(
            project_titles(&conn),
            vec!["project second", "project first"]
        );
        assert_eq!(titles(&conn, "todo"), vec!["first", "second"]);
        run(&conn, TaskBoardOperation::Move, |i| {
            in_project(i);
            i.task = project_second.clone();
            i.column = column_marker("todo");
        })
        .unwrap();
        assert_eq!(
            project_titles(&conn),
            vec!["project first", "project second"]
        );
        assert_eq!(
            titles(&conn, "todo"),
            vec!["first", "second"],
            "the personal order survives the project's writes"
        );

        // A personal write keeps the project's order in turn.
        add(&conn, "third");
        run(&conn, TaskBoardOperation::Toggle, |i| {
            i.task = first.clone()
        })
        .unwrap();
        assert_eq!(titles(&conn, "todo"), vec!["third", "second"]);
        assert_eq!(
            project_titles(&conn),
            vec!["project first", "project second"],
            "the project's order survives the personal writes"
        );
    }

    /// A stored workflow with one TaskBoard `add` step on `todo`.
    fn stored_workflow(conn: &Connection, id: &str, home: Option<&str>, scope: Option<Value>) {
        let workflow: crate::models::Workflow = serde_json::from_value(json!({
            "id": id, "name": id, "project_id": home, "project_scope": scope,
            "trigger": {"type": "Manual"}, "actions": [], "safety": {}, "enabled": true,
            "steps": [{"name": "board", "step_type": {"type": "TaskBoard"},
                       "task_board": {"tag": "todo", "operation": "add", "title": "{{title}}"}}],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        crate::db::workflows::insert_workflow(conn, &workflow).unwrap();
    }

    /// The board acts in the run's project only when the stored workflow
    /// declares a project; a launch context never makes a global workflow's
    /// board a project board, and a run without a project stays personal.
    #[test]
    fn a_board_acts_in_the_run_project_only_when_its_workflow_declares_one() {
        let conn = conn();
        for id in ["p1", "p2"] {
            crate::db::projects::insert_project(&conn, &project(id)).unwrap();
        }
        stored_workflow(&conn, "wf-global", None, None);
        stored_workflow(&conn, "wf-home", Some("p1"), None);
        stored_workflow(
            &conn,
            "wf-multi",
            None,
            Some(json!({"type": "Projects", "project_ids": ["p1", "p2"]})),
        );
        let place =
            |workflow: &str, run: Option<&str>| board_project(&conn, workflow, run).unwrap();
        assert_eq!(place("wf-global", Some("p1")), None);
        assert_eq!(place("wf-global", None), None);
        assert_eq!(place("wf-home", Some("p1")), Some("p1".into()));
        assert_eq!(place("wf-home", None), None, "a run without a project");
        assert_eq!(place("wf-multi", Some("p2")), Some("p2".into()));
        assert_eq!(place("wf-deleted", Some("p1")), None);
    }

    /// KT-2210 migration: a project-less task a project workflow's TaskBoard
    /// created joins that workflow's project, and nothing else moves.
    #[test]
    fn the_migration_puts_a_project_board_task_back_in_its_project() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run_through(&conn, "312_trust_audit_facts").unwrap();
        // Today's writers store `pinned` (KT-1896): add it as migration 315 does.
        crate::db::collection_favorites::migrate(&conn).unwrap();
        // Today's readers look for a task's ticket (KT-2695).
        conn.execute_batch(include_str!("../db/sql/347_planning_tickets.sql"))
            .unwrap();
        // Today's writers keep a revision (KT-2522).
        let revisions = include_str!("../db/sql/359_workflow_revisions.sql");
        conn.execute_batch(revisions.split("ALTER TABLE").next().unwrap())
            .unwrap();
        for id in ["p1", "p2"] {
            crate::db::projects::insert_project(&conn, &project(id)).unwrap();
        }
        stored_workflow(&conn, "wf-home", Some("p1"), None);
        stored_workflow(&conn, "wf-global", None, None);
        stored_workflow(
            &conn,
            "wf-multi",
            Some("p1"),
            Some(json!({"type": "Projects", "project_ids": ["p2"]})),
        );
        let add_by = |workflow: &str, title: &str, tags: &str| -> String {
            let input = BoardInput {
                tag: "todo".into(),
                operation: TaskBoardOperation::Add,
                title: title.into(),
                tags: tags.into(),
                done_limit: 15,
                ..Default::default()
            };
            apply(&conn, &input, workflow).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let board_task_id = add_by("wf-home", "from the project board", "");
        let done_task = add_by("wf-home", "done since", "");
        update(&conn, &done_task, &actor("wf-home"), |r| {
            r.status = Some(PlanningTaskStatus::Done)
        })
        .unwrap();
        let other_tag = add_by("wf-home", "other board", "");
        conn.execute(
            "DELETE FROM planning_task_tags WHERE task_id = ?1",
            [&other_tag],
        )
        .unwrap();
        let human_edited = add_by("wf-home", "edited by a human", "");
        update(
            &conn,
            &human_edited,
            &PlanningActor {
                kind: PlanningActorKind::Human,
                ..Default::default()
            },
            |r| r.title = Some("renamed".into()),
        )
        .unwrap();
        let personal = add_by("wf-global", "personal", "");
        let multi = add_by("wf-multi", "multi-project", "");
        let by_hand = crate::db::planning::create_task(
            &conn,
            &CreatePlanningTaskRequest {
                title: "by hand".into(),
                discussion_id: None,
                idempotency_key: None,
                description: String::new(),
                status: PlanningTaskStatus::Todo,
                priority: Default::default(),
                parent_id: None,
                project_ids: vec![],
                tags: vec!["todo".into()],
                definition_of_done: vec![],
                links: vec![],
                actor: Default::default(),
            },
        )
        .unwrap()
        .summary
        .id;

        // The creating run, when kept: one with the home project moves its
        // task, one without a project (a personal-list run) keeps it personal.
        let created_at = |task: &str, at: &str| {
            conn.execute(
                "UPDATE planning_task_events SET created_at = ?2
                  WHERE task_id = ?1 AND action = 'created'",
                [task, at],
            )
            .unwrap();
        };
        let kept_run = |id: &str, project: Option<&str>, from: &str, to: &str| {
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, project_id, started_at, finished_at)
                 VALUES (?1, 'wf-home', ?2, ?3, ?4)",
                rusqlite::params![id, project, from, to],
            )
            .unwrap();
        };
        let in_a_project_run = add_by("wf-home", "in a project run", "");
        created_at(&in_a_project_run, "2026-03-01T10:30:00.123456789+00:00");
        kept_run(
            "run-p1",
            Some("p1"),
            "2026-03-01T10:00:00+00:00",
            "2026-03-01T11:00:00+00:00",
        );
        let in_a_personal_run = add_by("wf-home", "in a personal run", "");
        created_at(&in_a_personal_run, "2026-02-01T10:30:00+00:00");
        kept_run(
            "run-personal",
            None,
            "2026-02-01T10:00:00.5+00:00",
            "2026-02-01T11:00:00+00:00",
        );
        // A run of the same workflow in another project (its project was
        // chosen at launch) made the task there: it does not go to p1.
        let in_another_project_run = add_by("wf-home", "in a p2 run", "");
        created_at(&in_another_project_run, "2026-04-01T10:30:00+00:00");
        kept_run(
            "run-p2",
            Some("p2"),
            "2026-04-01T10:00:00+00:00",
            "2026-04-01T11:00:00+00:00",
        );

        // Rooms: the one the board opened moves with its task; one an agent
        // linked and one of a task that stays personal do not. A task linked
        // to a room of another project is in that project (its projects
        // include its rooms'): neither moves. A task linked to a room of its
        // workflow's own project still joins it: its board reads only the
        // task's own projects. A board room that also holds a task that does
        // not move with it (another project's, or a personal one) stays: that
        // task would gain the project.
        let in_a_p2_room = add_by("wf-home", "in a p2 room", "");
        let in_a_p1_room = add_by("wf-home", "in a p1 room", "");
        let beside_a_p2_task = add_by("wf-home", "beside a p2 task", "");
        let beside_a_personal_task = add_by("wf-home", "beside a personal task", "");
        let by_hand_in = |title: &str, project_ids: Vec<String>| -> String {
            crate::db::planning::create_task(
                &conn,
                &CreatePlanningTaskRequest {
                    title: title.into(),
                    discussion_id: None,
                    idempotency_key: None,
                    description: String::new(),
                    status: PlanningTaskStatus::Todo,
                    priority: Default::default(),
                    parent_id: None,
                    project_ids,
                    tags: vec![],
                    definition_of_done: vec![],
                    links: vec![],
                    actor: Default::default(),
                },
            )
            .unwrap()
            .summary
            .id
        };
        let p2_task = by_hand_in("a p2 task", vec!["p2".into()]);
        let agent_personal_task = by_hand_in("an agent's personal task", vec![]);
        let room = |id: &str, project: Option<&str>| {
            conn.execute(
                "INSERT INTO discussions (id, project_id, title, agent, created_at, updated_at)
                 VALUES (?1, ?2, ?1, 'Codex', 'now', 'now')",
                rusqlite::params![id, project],
            )
            .unwrap();
        };
        let link = |task: &str, room: &str, by: PlanningActor| {
            crate::db::planning::link_discussion(
                &conn,
                task,
                &LinkPlanningDiscussionRequest {
                    discussion_id: room.into(),
                    placement: Default::default(),
                    is_primary: false,
                    position: None,
                    actor: by,
                },
            )
            .unwrap();
        };
        let an_agent = PlanningActor {
            kind: PlanningActorKind::Agent,
            id: Some("Codex".into()),
            ..Default::default()
        };
        for (id, project) in [
            ("room-board", None),
            ("room-agent", None),
            ("room-p2", Some("p2")),
            ("room-p1", Some("p1")),
            ("room-personal", None),
            ("room-shared-p2", None),
            ("room-shared-personal", None),
        ] {
            room(id, project);
        }
        link(&board_task_id, "room-board", actor("wf-home"));
        link(&board_task_id, "room-agent", an_agent.clone());
        link(&in_a_p2_room, "room-p2", actor("wf-home"));
        link(&in_a_p1_room, "room-p1", an_agent.clone());
        link(&personal, "room-personal", actor("wf-global"));
        link(&beside_a_p2_task, "room-shared-p2", actor("wf-home"));
        link(&p2_task, "room-shared-p2", an_agent.clone());
        link(
            &beside_a_personal_task,
            "room-shared-personal",
            actor("wf-home"),
        );
        link(&agent_personal_task, "room-shared-personal", an_agent);
        let updated_at = |id: &str| -> String {
            conn.query_row(
                "SELECT updated_at FROM planning_tasks WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        let before = updated_at(&board_task_id);

        // The upgrade creates it itself.
        conn.execute_batch("DROP TABLE planning_task_tickets;")
            .unwrap();
        crate::db::migrations::run(&conn).unwrap();

        let projects = |id: &str| {
            crate::db::planning::get_task(&conn, id)
                .unwrap()
                .unwrap()
                .summary
                .project_ids
        };
        assert_eq!(projects(&board_task_id), vec!["p1".to_string()]);
        assert_eq!(projects(&done_task), vec!["p1".to_string()]);
        assert_eq!(projects(&in_a_project_run), vec!["p1".to_string()]);
        assert_eq!(projects(&in_a_p2_room), vec!["p2".to_string()]);
        let own_projects = |id: &str| -> Vec<String> {
            let mut statement = conn
                .prepare("SELECT project_id FROM planning_task_projects WHERE task_id = ?1")
                .unwrap();
            statement
                .query_map([id], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        assert!(own_projects(&in_a_p2_room).is_empty());
        assert_eq!(own_projects(&in_a_p1_room), vec!["p1".to_string()]);
        for moved in [&beside_a_p2_task, &beside_a_personal_task] {
            assert_eq!(own_projects(moved), vec!["p1".to_string()], "{moved}");
        }
        assert_eq!(projects(&p2_task), vec!["p2".to_string()]);
        for untouched in [
            &other_tag,
            &human_edited,
            &personal,
            &multi,
            &by_hand,
            &in_a_personal_run,
            &in_another_project_run,
            &agent_personal_task,
        ] {
            assert!(projects(untouched).is_empty(), "{untouched}");
        }
        assert_ne!(
            updated_at(&board_task_id),
            before,
            "the move dates the task"
        );
        let room_project = |id: &str| -> Option<String> {
            conn.query_row(
                "SELECT project_id FROM discussions WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(room_project("room-board").as_deref(), Some("p1"));
        assert_eq!(room_project("room-agent"), None);
        assert_eq!(room_project("room-p2").as_deref(), Some("p2"));
        assert_eq!(room_project("room-p1").as_deref(), Some("p1"));
        assert_eq!(room_project("room-personal"), None);
        assert_eq!(room_project("room-shared-p2"), None);
        assert_eq!(room_project("room-shared-personal"), None);
        let room_updated_at = |id: &str| -> String {
            conn.query_row(
                "SELECT updated_at FROM discussions WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_ne!(
            room_updated_at("room-board"),
            "now",
            "the move dates the room"
        );
        assert_eq!(room_updated_at("room-shared-p2"), "now");
        let journal = |id: &str| -> Vec<Value> {
            let mut statement = conn
                .prepare(
                    "SELECT changes_json FROM planning_task_events
                      WHERE task_id = ?1 AND actor_kind = 'system'",
                )
                .unwrap();
            statement
                .query_map([id], |row| row.get::<_, String>(0))
                .unwrap()
                .map(|changes| serde_json::from_str(&changes.unwrap()).unwrap())
                .collect()
        };
        assert_eq!(
            journal(&board_task_id),
            vec![json!({"project_ids": ["p1"], "moved_rooms": ["room-board"]})],
            "the move and the room that moved with it are in the task's journal"
        );
        assert_eq!(
            journal(&beside_a_p2_task),
            vec![json!({"project_ids": ["p1"]})],
            "a room that stays is not named"
        );
        let rows = board_rows_in_projects(&conn, "todo", 15, &["p1".into()]).unwrap();
        for on_the_board in [&board_task_id, &in_a_p1_room] {
            assert!(
                rows.iter().any(|row| row["id"] == on_the_board.as_str()),
                "{on_the_board}"
            );
        }
    }

    #[test]
    fn an_edit_writes_only_what_changed_and_refuses_an_oversized_description() {
        let conn = conn();
        let long = format!("  {}\n", "🦀é".repeat(1500));
        let id = run(&conn, TaskBoardOperation::Add, |i| i.title = "a".into()).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        conn.execute(
            "UPDATE planning_tasks SET description = ?1 WHERE id = ?2",
            rusqlite::params![long, id],
        )
        .unwrap();
        run(&conn, TaskBoardOperation::Edit, |i| {
            i.task = id.clone();
            i.title = "b".into();
            i.description = long.trim().into();
        })
        .unwrap();
        let (title, stored): (String, String) = conn
            .query_row(
                "SELECT title, description FROM planning_tasks WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((title.as_str(), stored.as_bytes()), ("b", long.as_bytes()));
        let rows = board_rows(&conn, "todo", 15).unwrap();
        assert_eq!(
            rows[0]["description"].as_str().unwrap().as_bytes(),
            long.as_bytes()
        );
        let error = run(&conn, TaskBoardOperation::Edit, |i| {
            i.task = id.clone();
            i.description = "x".repeat(DESCRIPTION_MAX + 1);
        })
        .unwrap_err();
        assert!(error.to_string().contains("at most"), "{error}");
    }

    #[test]
    fn edit_keeps_the_title_when_left_empty() {
        let conn = conn();
        let a = add(&conn, "a");
        run(&conn, TaskBoardOperation::Edit, |i| {
            i.task = a.clone();
            i.description = "new".into();
        })
        .unwrap();
        let rows = board_rows(&conn, "todo", 15).unwrap();
        assert_eq!(
            (rows[0]["title"].as_str(), rows[0]["description"].as_str()),
            (Some("a"), Some("new"))
        );
    }

    #[test]
    fn a_task_without_the_board_tag_is_never_touched() {
        let conn = conn();
        let other = crate::db::planning::create_task(
            &conn,
            &CreatePlanningTaskRequest {
                title: "elsewhere".into(),
                discussion_id: None,
                idempotency_key: None,
                description: String::new(),
                status: PlanningTaskStatus::Todo,
                priority: Default::default(),
                parent_id: None,
                project_ids: vec![],
                tags: vec!["backlog".into()],
                definition_of_done: vec![],
                links: vec![],
                actor: Default::default(),
            },
        )
        .unwrap();
        for operation in [
            TaskBoardOperation::Toggle,
            TaskBoardOperation::Edit,
            TaskBoardOperation::Move,
        ] {
            let error = run(&conn, operation, |i| {
                i.task = other.summary.reference.clone();
                i.title = "hijacked".into();
                i.column = "done".into();
            })
            .unwrap_err();
            assert!(error.to_string().contains("not on the board"), "{error}");
        }
        let (title, status): (String, String) = conn
            .query_row(
                "SELECT title, status FROM planning_tasks WHERE id = ?1",
                [&other.summary.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((title.as_str(), status.as_str()), ("elsewhere", "todo"));
    }

    #[test]
    fn a_task_added_elsewhere_shows_first_and_done_ones_are_bounded() {
        let conn = conn();
        add(&conn, "a");
        crate::db::planning::create_task(
            &conn,
            &CreatePlanningTaskRequest {
                title: "from an agent".into(),
                discussion_id: None,
                idempotency_key: None,
                description: String::new(),
                status: PlanningTaskStatus::Idea,
                priority: Default::default(),
                parent_id: None,
                project_ids: vec![],
                tags: vec!["TODO".into()],
                definition_of_done: vec![],
                links: vec![],
                actor: Default::default(),
            },
        )
        .unwrap();
        assert_eq!(titles(&conn, "todo"), vec!["from an agent", "a"]);
        for n in 0..3 {
            let id = add(&conn, &format!("d{n}"));
            run(&conn, TaskBoardOperation::Toggle, |i| i.task = id.clone()).unwrap();
        }
        let done = board_rows(&conn, "todo", 2)
            .unwrap()
            .into_iter()
            .filter(|r| r["column"] == "done" && r.get("sentinel").is_none())
            .count();
        assert_eq!(done, 2);
    }
}
