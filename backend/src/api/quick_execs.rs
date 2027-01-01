//! HTTP API for saved shell-free CLI data collectors.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use chrono::Utc;
use uuid::Uuid;

use super::quick_save::{validate_name, Refusal};
use crate::db::quick_execs::WaitingLineIssue;
use crate::db::trust::TrustOrigin;
use crate::models::*;
use crate::workflows::template::{extract_step_envelope, TemplateContext};
use crate::AppState;

const EXPORT_KIND: &str = "kronn.quick_exec";
const EXPORT_VERSION: u32 = 1;
const DEFAULT_TIMEOUT_SECS: u32 = 60;

pub async fn list(State(state): State<AppState>) -> Json<ApiResponse<Vec<QuickExec>>> {
    match state
        .db
        .with_conn(crate::db::quick_execs::list_quick_execs)
        .await
    {
        Ok(items) => Json(ApiResponse::ok(items)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecLoadFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// One saved Quick Exec whose line waits for a human's approval (KT-1398).
#[derive(Debug, Clone, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct QuickExecPendingApproval {
    pub id: String,
    /// The program that receives run values, e.g. `aws`.
    pub program: String,
    pub message: String,
    /// A human refused to activate this very line (KT-1490); it stays inactive.
    pub refused: bool,
    /// A human refused an agent's line running this binary in this line's
    /// project (KT-2212): the trust level no longer approves it there, until a
    /// human lifts the block. Omitted when none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<crate::models::QuickExecBinaryBlock>,
    /// The binary a human's refusal of this line would block in its project
    /// (KT-2212): its command's binary (a wrapper is never a command, round
    /// 10). Omitted for a global line, whose refusal blocks nothing, and for a
    /// stale line, which cannot be refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refusal_blocks: Option<String>,
    /// KT-2212 round 11: the stored command no longer passes the save rules (a
    /// wrapper or a launcher, a denied program, a non-ASCII name). The line
    /// never runs and can be neither activated nor refused: only an edit of the
    /// line helps. `message` says why. Omitted when the command passes.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stale: Option<bool>,
}

/// GET /api/quick-execs/pending-approvals — the Quick Execs a run would refuse
/// until a human approves them, for the library badges and the workflow page.
pub async fn pending_approvals(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<QuickExecPendingApproval>>> {
    match state
        .db
        .with_read_conn(|conn| {
            Ok((
                crate::db::quick_execs::list_quick_execs(conn)?,
                crate::db::quick_execs::refused_activations(conn)?,
                crate::db::quick_execs::list_binary_blocks(conn, None)?,
            ))
        })
        .await
    {
        Ok((items, refused, blocks)) => Json(ApiResponse::ok(
            items
                .into_iter()
                .filter_map(|exec| {
                    let (program, message) =
                        crate::core::inline_code::saved_quick_exec_waiting(&exec)?;
                    let binary = crate::db::quick_execs::binary_of(&exec.command);
                    let blocked = blocks
                        .iter()
                        .find(|block| {
                            exec.project_id.as_deref() == Some(block.project_id.as_str())
                                && block.binary == binary
                        })
                        .cloned();
                    let stale = stale_quick_exec_refusal(&exec).is_some();
                    let refusal_blocks = exec
                        .project_id
                        .as_deref()
                        .filter(|project| !project.is_empty() && !stale)
                        .map(|_| binary.clone());
                    Some(QuickExecPendingApproval {
                        blocked,
                        refusal_blocks,
                        stale: stale.then_some(true),
                        refused: refused
                            .get(&exec.id)
                            .is_some_and(|refused| refused == &execution_digest(&exec)),
                        id: exec.id,
                        program,
                        message,
                    })
                })
                .collect(),
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecLoadFailed,
            format!("DB error: {error}"),
        )),
    }
}

pub async fn create(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    strong: crate::api::strong_confirm::Strong,
    Json(mut request): Json<CreateQuickExecRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let by_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    // KT-2212 (X1): a launched agent saves in its token's project only.
    if let Some(axum::Extension(caller)) = &bridge {
        if let Err(error) =
            confine_to_agent_project(caller.project.as_deref(), &mut request.project_id)
        {
            return Json(ApiResponse::<QuickExec>::err_coded(
                ApiErrorCode::QuickExecProject,
                error,
            ))
            .into_response();
        }
    }
    // KT-1496: the human approval flag is the human's. A caller that is not an
    // agent (whose flag is dropped below) and sets it asks for the proof, so a
    // token-less agent on this machine cannot approve its own command.
    if !by_agent && request.unmodelled_args_approved == Some(true) {
        if let Err(refused) = strong.require(&state).await {
            return refused;
        }
    }
    let origin = origin_of(&bridge);
    let editor = if by_agent {
        Some(
            crate::api::workflows::agent_label(&state, &bridge, &marker)
                .await
                .unwrap_or_else(|| AN_AGENT.to_string()),
        )
    } else {
        None
    };
    // A human's approval in this body was asked with the proof just above.
    let response = create_from(state.clone(), request, editor, origin, !by_agent).await;
    announce_from_agent(&state, bridge.as_ref(), marker.as_ref(), &response.0).await;
    response.into_response()
}

/// The launch behind a bridge token, for the trust level it runs under.
fn origin_of(
    bridge: &Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
) -> TrustOrigin {
    bridge
        .as_ref()
        .map(|axum::Extension(caller)| caller.trust_origin())
        .unwrap_or_default()
}

/// A level's approval of a Quick Exec, not yet journalled: it is granted in the
/// very transaction that saves the line ([`store_quick_exec`]).
pub struct PendingGrant {
    pub origin: TrustOrigin,
    pub subject: String,
    pub project_id: Option<String>,
}

/// Why a save that counted on a level was refused.
pub const TRUST_CHANGED: &str = "The trust level changed while the Quick Exec was being saved: it \
     was not saved. Save it again.";

/// KT-1492 — under Trusted, a line an agent wrote is active at once, under the
/// vault sandbox. Under Standard, when the setting cannot be read, or when no
/// vault sandbox is active (KT-2212), it waits for a human as before. This only reads the level, so the line can be
/// validated as approved; the grant is journalled by [`store_quick_exec`] in the
/// transaction that saves the line, and the level is read again there.
async fn approve_by_trust(
    state: &AppState,
    line: LineToApprove<'_>,
    agent_written: Option<bool>,
    approved: &mut Option<bool>,
    by_trust: &mut Option<bool>,
    origin: &TrustOrigin,
) -> Option<PendingGrant> {
    let LineToApprove {
        id,
        name,
        project_id,
        command,
        args,
    } = line;
    if agent_written != Some(true) || *approved == Some(true) {
        return None;
    }
    // KT-2212 round 12: a line whose argument names a program to run (`npm
    // exec curl`, `uv tool run x`, `find -exec x`) is never a level's: the
    // binary a level-approved line runs is always its command, the one a
    // human's block names. It waits for a human.
    if crate::core::argv_roles::level_never_approves(&command, args) {
        return None;
    }
    // KT-2212 (owner, 3 December 2026): a level approves an agent's line only
    // because it runs under the vault sandbox. With none active (the setting is
    // off, or no `sandbox-exec`/`bwrap` here), the line waits for a human, as
    // under Standard. The run checks again (`saved_quick_exec_waiting`).
    crate::core::trust_sandbox::confinement()?;
    // KT-2212 (X1): a level is the one of a project's rooms and runs. It
    // approves a line of that very project only: never a line of another
    // project (whose own level may be Standard), and a project's level never
    // a global line, which every project runs with its own secrets.
    // A global line is never a level's (round 6): every project runs it with
    // its own secrets, so only a human activates it.
    let line_project = project_id.filter(|id| !id.is_empty())?.to_owned();
    let level_origin = origin.clone();
    let refused_id = id.map(str::to_owned);
    let granted = state
        .db
        .with_conn(move |conn| {
            if origin_project(conn, &level_origin)? != Some(Some(line_project.clone())) {
                return Ok(None);
            }
            // A level never approves what a human refused (KT-2212): a line
            // with a refusal no activation lifted, whatever it runs now, nor
            // any agent line of this project running a binary a human refused
            // here and did not lift (owner decision, 5 December 2026).
            if crate::db::quick_execs::level_refused(
                conn,
                refused_id.as_deref(),
                Some(&line_project),
                &command,
            )? {
                return Ok(None);
            }
            crate::db::trust::level_grants(conn, &level_origin, TrustApproval::QuickExecLine)
        })
        .await;
    match granted {
        Ok(Some(_)) => {
            // The line is active at once, and runs under the level's sandbox.
            *approved = Some(true);
            *by_trust = Some(true);
            Some(PendingGrant {
                origin: origin.clone(),
                subject: format!("Quick Exec \u{ab} {} \u{bb}", name.trim()),
                project_id: project_id.map(str::to_owned),
            })
        }
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(%error, "trust level unreadable: the Quick Exec waits for a human");
            None
        }
    }
}

/// The line a level is asked to approve: its id when it exists already (a
/// human's refusal of the line is kept by id), its name, project and command
/// (a human's refusal blocks the command's binary in the project: KT-2212).
pub struct LineToApprove<'a> {
    pub id: Option<&'a str>,
    pub name: &'a str,
    pub project_id: Option<&'a str>,
    pub command: String,
    pub args: &'a [String],
}

/// The project a launch belongs to (KT-2212): `Some(Some(p))` when every part
/// of the origin resolves to project `p` — the project its token or tool
/// names, each of its rooms, its workflow run (the project it runs for) and,
/// without a run, its workflow's home —, `Some(None)` for a launch with no
/// part in any project, and `None` when it has no one scope: parts of
/// different projects, or a room, run or workflow that no longer exists, or a
/// run of another workflow than the one named (round 7, D6). Such a launch's
/// level approves no line. `level_grants` reads the level of every part, so
/// every part is checked, never only the project the token names.
pub fn origin_project(
    conn: &rusqlite::Connection,
    origin: &TrustOrigin,
) -> anyhow::Result<Option<Option<String>>> {
    let mut projects = std::collections::BTreeSet::new();
    if let Some(project) = origin.project_id.as_deref().filter(|id| !id.is_empty()) {
        projects.insert(Some(project.to_owned()));
    }
    for room in &origin.discussion_ids {
        let Some(discussion) = crate::db::discussions::get_discussion(conn, room)? else {
            return Ok(None);
        };
        projects.insert(discussion.project_id.filter(|id| !id.is_empty()));
    }
    let named_workflow = origin.workflow_id.as_deref().filter(|id| !id.is_empty());
    if let Some(workflow_id) = named_workflow {
        if crate::db::workflows::get_workflow(conn, workflow_id)?.is_none() {
            return Ok(None);
        }
    }
    // A workflow run's project is the one it runs for (a multi-project
    // workflow runs outside its home); its workflow must still exist. A
    // workflow's own origin (no run) is its home project.
    if let Some(run_id) = origin
        .workflow_run_id
        .as_deref()
        .filter(|id| !id.is_empty())
    {
        let Some(run) = crate::db::workflows::get_run(conn, run_id)? else {
            return Ok(None);
        };
        if named_workflow.is_some_and(|named| named != run.workflow_id)
            || crate::db::workflows::get_workflow(conn, &run.workflow_id)?.is_none()
        {
            return Ok(None);
        }
        projects.insert(run.project_id.filter(|id| !id.is_empty()));
    } else if let Some(workflow_id) = named_workflow {
        let Some(workflow) = crate::db::workflows::get_workflow(conn, workflow_id)? else {
            return Ok(None);
        };
        projects.insert(workflow.project_id.filter(|id| !id.is_empty()));
    }
    Ok(match projects.len() {
        0 => Some(None),
        1 => projects.into_iter().next(),
        _ => None,
    })
}

/// Why an agent's save of a Quick Exec outside its own project was refused.
pub const OUTSIDE_AGENT_PROJECT: &str = "An agent saves Quick Execs in its own project only: this \
     one names another project, or none (global). Omit `project_id` to save it in this project.";

/// KT-2212 (X1) — the project an agent's Quick Exec is saved in: its own.
/// No project in the request is the agent's project; another project, or a
/// global line, is refused. An agent never writes a global line (round 6): one
/// launched outside any project saves no Quick Exec at all.
pub fn confine_to_agent_project(
    agent_project: Option<&str>,
    requested: &mut Option<String>,
) -> Result<(), String> {
    let Some(own) = agent_project.filter(|id| !id.is_empty()) else {
        return Err(OUTSIDE_AGENT_PROJECT.to_string());
    };
    if requested.as_deref().is_some_and(str::is_empty) {
        *requested = None;
    }
    match requested.as_deref() {
        None => {
            *requested = Some(own.to_owned());
            Ok(())
        }
        Some(asked) if asked == own => Ok(()),
        Some(_) => Err(OUTSIDE_AGENT_PROJECT.to_string()),
    }
}

/// [`confine_to_agent_project`] for an agent's update: the stored line must
/// be of the agent's project too (never a global line), and the save cannot
/// move it.
pub fn confine_agent_update(
    agent_project: Option<&str>,
    existing: &QuickExec,
    requested: &mut Option<String>,
) -> Result<(), String> {
    let agent_project = agent_project.filter(|id| !id.is_empty());
    let stored = existing.project_id.as_deref().filter(|id| !id.is_empty());
    if stored.is_none() || stored != agent_project {
        return Err(OUTSIDE_AGENT_PROJECT.to_string());
    }
    confine_to_agent_project(agent_project, requested)
}

/// An update that keeps the approval a level gave an unchanged line copies it
/// from the row as it was read, before the save. Checked here against the row
/// as it is stored now, on the write connection: if the level took the approval
/// back meanwhile (or the line changed), the stale mark is not written back.
/// A human's own approval of that very line, given since, is kept.
fn keep_only_a_live_trust_approval(conn: &rusqlite::Connection, saved: &mut QuickExec) {
    if saved.approved_by_trust != Some(true) {
        return;
    }
    // A row that cannot be read counts as gone: the approval is not kept.
    let current = crate::db::quick_execs::get_quick_exec(conn, &saved.id)
        .ok()
        .flatten()
        .filter(|row| execution_digest(row) == execution_digest(saved));
    if current
        .as_ref()
        .is_some_and(|row| row.approved_by_trust == Some(true))
    {
        return;
    }
    saved.approved_by_trust = None;
    saved.unmodelled_args_approved = current
        .and_then(|row| row.unmodelled_args_approved)
        .filter(|approved| *approved);
}

/// Save a Quick Exec. With a `pending` grant, the level is consulted, the grant
/// journalled and the line written as one unit on the one database connection:
/// a level lowered meanwhile either comes first (the save is refused, nothing is
/// approved) or after (it withdraws the approval this save gave). An update
/// that only retains an earlier approval re-reads it on that same connection
/// first ([`keep_only_a_live_trust_approval`]).
pub async fn store_quick_exec(
    state: &AppState,
    item: &QuickExec,
    insert: bool,
    pending: Option<PendingGrant>,
) -> Result<(), String> {
    store_quick_exec_by(state, item, insert, pending, None, None, None).await
}

/// Why an update was refused: the row changed between its read and its write.
pub const CHANGED_MEANWHILE: &str = "The CLI quick action changed while you were saving it. It may have been activated, withdrawn or edited. Nothing was saved. Reload the action and save it again.";

/// Whether the stored row is still the one an update was computed from: what
/// it runs, its approvals and writer, and its last save (KT-2212). A human's
/// activation, a level's withdrawal or another save in between makes it differ.
fn still_as_read(current: &QuickExec, read: &QuickExec) -> bool {
    current.updated_at == read.updated_at
        && current.name == read.name
        && current.unmodelled_args_approved == read.unmodelled_args_approved
        && current.approved_by_trust == read.approved_by_trust
        && current.agent_written == read.agent_written
        && execution_digest(current) == execution_digest(read)
}

/// [`store_quick_exec`] for an agent's save (KT-2212): `edited_by` names the
/// agent, and every enabled workflow that uses this Quick Exec — by id, by a
/// `ref:qe:<slug>` of its old or new name, or by a `refs` binding — is disabled
/// and recorded in the same transaction as the write, exactly like a Quick API
/// or Quick Prompt an agent edits. On a create, the slug alone can match: a new
/// Quick Exec that takes a shared name shadows the one a workflow resolved. A
/// human's activation of the workflow covered what it read, not this one. A
/// parent workflow that calls a disabled one as a SubWorkflow is left enabled:
/// the child is refused at run time while it is disabled
/// (`workflows::sub_workflow_step`).
///
/// `read` is the row an update was computed from: the write is refused with
/// [`CHANGED_MEANWHILE`] when the stored row no longer matches it, so a
/// concurrent activation or withdrawal is never overwritten by a stale copy.
pub async fn store_quick_exec_by(
    state: &AppState,
    item: &QuickExec,
    insert: bool,
    pending: Option<PendingGrant>,
    edited_by: Option<String>,
    read: Option<QuickExec>,
    imported: Option<String>,
) -> Result<(), String> {
    let saved = item.clone();
    // An update that only retains an earlier approval re-reads it inside the
    // write's own transaction (round 8): a withdrawal cannot land in between.
    let retain_checked = !insert && pending.is_none();
    let stored = state
        .db
        .with_conn(move |conn| {
            let write = |conn: &rusqlite::Connection, keep_level_approval: bool| {
                let mut saved = saved.clone();
                if retain_checked {
                    keep_only_a_live_trust_approval(conn, &mut saved);
                }
                if !keep_level_approval {
                    // Round 7 (D7): a human refused this line or blocked its
                    // binary, the origin lost its project, or the sandbox went
                    // off, after the level was read: the line is saved waiting.
                    saved.unmodelled_args_approved = None;
                    saved.approved_by_trust = None;
                }
                let current = if insert {
                    None
                } else {
                    crate::db::quick_execs::get_quick_exec(conn, &saved.id)?
                };
                if let (Some(current), Some(read)) = (current.as_ref(), read.as_ref()) {
                    if !still_as_read(current, read) {
                        anyhow::bail!(CHANGED_MEANWHILE);
                    }
                }
                let old_name = current.as_ref().map(|row| row.name.clone());
                if insert {
                    crate::db::quick_execs::insert_quick_exec(conn, &saved)?;
                } else {
                    crate::db::quick_execs::update_quick_exec(conn, &saved)?;
                }
                if let Some(content) = &imported {
                    crate::db::export_readmes::keep(conn, "quick_exec", &saved.id, content)?;
                    crate::db::resource_identities::record_copy_of(
                        conn,
                        saved.project_id.as_deref(),
                        crate::db::resource_identities::CopyKind::QuickExec,
                        content,
                        "quick_exec",
                        &saved.id,
                    )?;
                }
                if let Some(agent) = edited_by.as_deref() {
                    use crate::core::repository_resources::ascii_slug;
                    let mut slugs = vec![ascii_slug(&saved.name)];
                    if let Some(old_name) = &old_name {
                        slugs.push(ascii_slug(old_name));
                    }
                    let summary = if insert {
                        format!(
                            "Quick Exec « {} » created by {agent} (shadows a shared reference)",
                            saved.name
                        )
                    } else {
                        format!("Quick Exec « {} » edited by {agent}", saved.name)
                    };
                    // A slug is taken in the line's project only (X1): a
                    // project's agent never disables another project's
                    // workflows by naming its line like theirs.
                    crate::core::resource_refs::disable_workflows_naming_in(
                        conn,
                        "qe",
                        &saved.id,
                        &slugs,
                        saved.project_id.as_deref(),
                        crate::models::AutoDisableReason::DependencyEditedByAgent,
                        agent,
                        &summary,
                    )?;
                    if let Some(before) = &current {
                        crate::core::resource_refs::remember_dependency_before(
                            conn,
                            "qe",
                            &saved.id,
                            &slugs,
                            saved.project_id.as_deref(),
                            before,
                            agent,
                        )?;
                    }
                }
                Ok(())
            };
            match pending {
                None => {
                    let tx = rusqlite::Transaction::new_unchecked(
                        conn,
                        rusqlite::TransactionBehavior::Immediate,
                    )?;
                    write(&tx, true)?;
                    tx.commit()?;
                    Ok(true)
                }
                Some(grant) => {
                    // What `approve_by_trust` read, read again in the write's
                    // transaction (round 7, D7).
                    let line_project = saved.project_id.clone().filter(|id| !id.is_empty());
                    let command = saved.command.clone();
                    let line_id = saved.id.clone();
                    let origin = grant.origin.clone();
                    let still = move |conn: &rusqlite::Connection| -> anyhow::Result<bool> {
                        let Some(project) = line_project else {
                            return Ok(false);
                        };
                        // The sandbox a level's approval stands on, read again
                        // here (round 8): turned off since `approve_by_trust`,
                        // the line is saved waiting.
                        if crate::core::trust_sandbox::confinement().is_none() {
                            return Ok(false);
                        }
                        if origin_project(conn, &origin)? != Some(Some(project.clone())) {
                            return Ok(false);
                        }
                        Ok(!crate::db::quick_execs::level_refused(
                            conn,
                            Some(&line_id),
                            Some(&project),
                            &command,
                        )?)
                    };
                    crate::db::trust::grant_or_hold_and_write(
                        conn,
                        &grant.origin,
                        TrustApproval::QuickExecLine,
                        &grant.subject,
                        grant.project_id.as_deref(),
                        crate::db::trust::TrustObject::quick_exec(&saved.id),
                        saved.name.trim(),
                        still,
                        write,
                    )
                }
            }
        })
        .await;
    match stored {
        Ok(true) => Ok(()),
        Ok(false) => Err(TRUST_CHANGED.to_string()),
        Err(error) if error.to_string() == CHANGED_MEANWHILE => Err(CHANGED_MEANWHILE.to_string()),
        Err(error) => Err(format!("DB error: {error}")),
    }
}

/// Create a Quick Exec. `by_agent` (bridge token or Kronn agent tools) drops
/// any approval of unmodelled programs: only a human gives one (KT-1017).
#[cfg(any(test, feature = "test-support"))]
pub async fn create_as(
    state: AppState,
    request: CreateQuickExecRequest,
    by_agent: bool,
) -> Json<ApiResponse<QuickExec>> {
    create_as_in(state, request, by_agent, TrustOrigin::default()).await
}

/// [`create_as`] for an agent launched from the rooms and run of `origin`.
/// Test-only: a human's create here counts as proved, as the HTTP route's does
/// once it took the strong proof.
#[cfg(any(test, feature = "test-support"))]
pub async fn create_as_in(
    state: AppState,
    request: CreateQuickExecRequest,
    by_agent: bool,
    origin: TrustOrigin,
) -> Json<ApiResponse<QuickExec>> {
    let editor = by_agent.then(|| AN_AGENT.to_string());
    create_from(state, request, editor, origin, !by_agent).await
}

/// Create a Quick Exec in process, with the agent's name (`editor`; `None` for
/// a caller that is not an agent): an agent's new Quick Exec that takes the
/// slug a workflow resolves through `ref:qe:<slug>` disables that workflow
/// (KT-2212). An in-process caller carries no channel for the human's strong
/// proof, so this create never approves a line (round 6): a human's approval
/// comes from the HTTP route, which asks the proof first.
pub async fn create_as_by(
    state: AppState,
    request: CreateQuickExecRequest,
    editor: Option<String>,
    origin: TrustOrigin,
) -> Json<ApiResponse<QuickExec>> {
    create_from(state, request, editor, origin, false).await
}

/// The create itself. `human_proved` is true only where the human's approval
/// was asked with the strong proof (the HTTP route): otherwise any approval in
/// the request is dropped.
async fn create_from(
    state: AppState,
    mut request: CreateQuickExecRequest,
    editor: Option<String>,
    origin: TrustOrigin,
    human_proved: bool,
) -> Json<ApiResponse<QuickExec>> {
    let by_agent = editor.is_some();
    if by_agent || !human_proved {
        request.unmodelled_args_approved = None;
    }
    if let Err(error) = validate_request(&request) {
        return Json(error.response());
    }
    let agent_written = agent_mark(by_agent);
    drop_stale_approval(&mut request, agent_written);
    let id = Uuid::new_v4().to_string();
    let mut approved_by_trust = None;
    let mut pending = None;
    if by_agent {
        let line = LineToApprove {
            id: None,
            name: &request.name,
            project_id: request.project_id.as_deref(),
            command: request.command.clone(),
            args: &request.args,
        };
        pending = approve_by_trust(
            &state,
            line,
            agent_written,
            &mut request.unmodelled_args_approved,
            &mut approved_by_trust,
            &origin,
        )
        .await;
    }
    if let Some(error) = inline_code_error(&request, agent_written) {
        return Json(ApiResponse::err_coded(ApiErrorCode::QuickExecUnsafe, error));
    }
    let now = Utc::now();
    let item = QuickExec {
        id,
        name: request.name.trim().to_string(),
        icon: request.icon.unwrap_or_else(|| "⌘".to_string()),
        description: request.description,
        project_id: request.project_id,
        command: request.command.trim().to_string(),
        args: request.args,
        timeout_secs: request.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS),
        output_format: request.output_format,
        variables: request.variables,
        pinned: false,
        unmodelled_args_approved: request
            .unmodelled_args_approved
            .filter(|approved| *approved),
        agent_written,
        approved_by_trust,
        created_at: now,
        updated_at: now,
    };
    match store_quick_exec_by(&state, &item, true, pending, editor, None, None).await {
        Ok(()) => {
            // The line as stored: a refusal a human recorded meanwhile saves
            // it waiting, whatever the level read first (round 7, D7).
            let item = stored_or(&state, item).await;
            let notice = awaiting_approval_notice(&item);
            Json(ApiResponse::ok(item).with_notice(notice))
        }
        Err(error) => Json(ApiResponse::err_coded(ApiErrorCode::QuickSaveFailed, error)),
    }
}

/// The stored row of `item`, or `item` itself when it cannot be read.
async fn stored_or(state: &AppState, item: QuickExec) -> QuickExec {
    let id = item.id.clone();
    state
        .db
        .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &id))
        .await
        .ok()
        .flatten()
        .unwrap_or(item)
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    strong: crate::api::strong_confirm::Strong,
    Json(mut request): Json<CreateQuickExecRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let by_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    let origin = origin_of(&bridge);
    // The agent's name for the disabled workflows' record; an agent Kronn
    // cannot name is still an agent.
    let editor = if by_agent {
        Some(
            crate::api::workflows::agent_label(&state, &bridge, &marker)
                .await
                .unwrap_or_else(|| AN_AGENT.to_string()),
        )
    } else {
        None
    };
    // KT-1496 / KT-2212: whether this save gives an approval, and so asks for
    // the strong proof, is decided in `update_from_read` on the one row the
    // write is then checked against: an agent's write in between refuses it.
    let response = match read_quick_exec(&state, &id).await {
        Ok(existing) => {
            // KT-2212 (X1): a launched agent edits its own project's lines
            // only, and never moves one to another project or to global.
            if let Some(axum::Extension(caller)) = &bridge {
                if let Err(error) = confine_agent_update(
                    caller.project.as_deref(),
                    &existing,
                    &mut request.project_id,
                ) {
                    return Json(ApiResponse::<QuickExec>::err_coded(
                        ApiErrorCode::QuickExecProject,
                        error,
                    ))
                    .into_response();
                }
            }
            let saved = update_from_read(
                state.clone(),
                existing,
                request,
                editor,
                origin,
                Some(&strong),
            );
            match saved.await {
                Ok(response) => response,
                Err(refused) => return *refused,
            }
        }
        Err(error) => Json(error.response()),
    };
    announce_from_agent(&state, bridge.as_ref(), marker.as_ref(), &response.0).await;
    response.into_response()
}

/// The stored row an update starts from.
async fn read_quick_exec(state: &AppState, id: &str) -> Result<QuickExec, Refusal> {
    let lookup_id = id.to_owned();
    match state
        .db
        .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &lookup_id))
        .await
    {
        Ok(Some(item)) => Ok(item),
        Ok(None) => Err(Refusal::new(
            ApiErrorCode::QuickMissing,
            "Quick Exec not found",
        )),
        Err(error) => Err(Refusal::new(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// Update a Quick Exec; see [`create_as`] for `by_agent`.
#[cfg(any(test, feature = "test-support"))]
pub async fn update_as(
    state: AppState,
    id: String,
    request: CreateQuickExecRequest,
    by_agent: bool,
) -> Json<ApiResponse<QuickExec>> {
    update_as_in(state, id, request, by_agent, TrustOrigin::default()).await
}

/// [`update_as`] for an agent launched from the rooms and run of `origin`.
pub async fn update_as_in(
    state: AppState,
    id: String,
    request: CreateQuickExecRequest,
    by_agent: bool,
    origin: TrustOrigin,
) -> Json<ApiResponse<QuickExec>> {
    let editor = by_agent.then(|| AN_AGENT.to_string());
    update_as_by(state, id, request, editor, origin).await
}

/// Who an agent is when Kronn cannot name it, in a disabled workflow's record.
const AN_AGENT: &str = "an agent";

/// Whether `request` runs exactly what `existing` runs: the line, and what
/// feeds or frames it (its run values, timeout, output and project): the one
/// digest an activation is bound to ([`execution_digest`]), so the two cannot
/// drift.
fn same_execution(existing: &QuickExec, request: &CreateQuickExecRequest) -> bool {
    execution_digest(existing) == request_digest(request)
}

/// The [`execution_digest`] of the line a request saves.
fn request_digest(request: &CreateQuickExecRequest) -> String {
    digest_of(
        &request.command,
        &request.args,
        &request.variables,
        request.project_id.as_deref(),
        request.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS),
        request.output_format,
    )
}

/// Whether the stored row is still the one the human's form read (KT-2212):
/// its last save, and its approvals and writer, which a level's withdrawal
/// changes without a save.
fn as_the_form_read(current: &QuickExec, read: &QuickExecRead) -> bool {
    let set = |flag: Option<bool>| flag == Some(true);
    current.updated_at == read.updated_at
        && set(current.unmodelled_args_approved) == set(read.unmodelled_args_approved)
        && set(current.approved_by_trust) == set(read.approved_by_trust)
        && set(current.agent_written) == set(read.agent_written)
}

/// Why a save that would approve a line, from a caller with no channel for the
/// human's strong proof, was refused (KT-2212).
pub const NO_PROOF_CHANNEL: &str = "Approving a Quick Exec is a human's act: this save carries no \
     channel for the proof. Activate it from Kronn instead.";

/// Why a human's approving save of a line an agent wrote, or a level approved,
/// was refused: it did not say which version of the row it read (KT-2212).
pub const READ_UNKNOWN: &str =
    "An agent wrote this CLI quick action or a trust level approved it. To save it, you must identify the version you reviewed. Reload the action and save it again.";

/// [`update_as_in`] with the agent's name (`editor`, `None` for a human): an
/// agent's change to what the Quick Exec runs makes the line the agent's, so
/// it waits for a human's activation again, and disables every enabled
/// workflow that uses it (KT-2212).
pub async fn update_as_by(
    state: AppState,
    id: String,
    request: CreateQuickExecRequest,
    editor: Option<String>,
    origin: TrustOrigin,
) -> Json<ApiResponse<QuickExec>> {
    let existing = match read_quick_exec(&state, &id).await {
        Ok(existing) => existing,
        Err(error) => return Json(error.response()),
    };
    match update_from_read(state, existing, request, editor, origin, None).await {
        Ok(response) => response,
        Err(_) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecApproval,
            "strong confirmation required",
        )),
    }
}

/// The update itself, computed from `existing` — the one read of the row —
/// and written only while the row is still that read ([`still_as_read`],
/// inside the write's transaction). The proof decision, the approvals and the
/// writer all come from it, so a write between them (an agent's save, an
/// activation, a withdrawal) refuses the save with [`CHANGED_MEANWHILE`]
/// instead of being approved on a row nobody checked (KT-2212).
///
/// `proof` is the strong confirmation an HTTP human's save carries; `None` is
/// an agent's save (its approval never comes from the request) or an
/// in-process caller with no proof channel.
pub async fn update_from_read(
    state: AppState,
    existing: QuickExec,
    mut request: CreateQuickExecRequest,
    editor: Option<String>,
    origin: TrustOrigin,
    proof: Option<&crate::api::strong_confirm::Strong>,
) -> Result<Json<ApiResponse<QuickExec>>, Box<axum::response::Response>> {
    let by_agent = editor.is_some();
    if let Err(error) = validate_request(&request) {
        return Ok(Json(error.response()));
    }
    let same_run = same_execution(&existing, &request);
    let level_marked = existing.approved_by_trust == Some(true);
    let agent_line = existing.agent_written == Some(true);
    let mut approved_by_trust = None;
    let mut needs_proof = false;
    let agent_written = if by_agent {
        // An agent's save keeps the stored approval only for the very
        // execution a human (or a level) approved; any other loses it, and
        // the line becomes the agent's, whatever its arguments (KT-1017,
        // KT-2212).
        request.unmodelled_args_approved = existing.unmodelled_args_approved.filter(|_| same_run);
        if same_run {
            approved_by_trust = existing.approved_by_trust;
            existing.agent_written
        } else {
            agent_mark(true)
        }
    } else {
        // A human's form says what it read: a row that changed since (an
        // agent's save, an activation, a level's withdrawal) is refused, so a
        // stale form never approves, nor rewrites, what the human did not see.
        // A save that would approve such a line must say what it read.
        // With no vault sandbox active, the level's mark runs nothing (the
        // line waits): the form then shows the box, and its tick is the
        // human's own activation, asked with the proof (KT-2212).
        let human_activates_instead = crate::core::trust_sandbox::confinement().is_none()
            && request.unmodelled_args_approved == Some(true);
        let level_keeps = level_marked && same_run && !human_activates_instead;
        match request.read.as_ref() {
            Some(read) if !as_the_form_read(&existing, read) => {
                return Ok(Json(save_refused(CHANGED_MEANWHILE.to_string())));
            }
            None if !level_keeps
                && (agent_line || level_marked)
                && request.unmodelled_args_approved == Some(true) =>
            {
                return Ok(Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickExecApproval,
                    READ_UNKNOWN,
                )));
            }
            _ => {}
        }
        if level_keeps {
            // KT-1492: the level's approval of this very execution. The form
            // shows no box for it, so nothing the request carries is a
            // human's tick: the save keeps the level's mark as stored, the
            // line stays under the sandbox and goes when the level is lowered.
            request.unmodelled_args_approved = existing.unmodelled_args_approved;
            approved_by_trust = Some(true);
        } else {
            // Otherwise the request's approval is the human's own box. Keeping
            // the approval they already gave asks nothing (KT-1496), for the
            // very execution it was given for — whoever wrote the line: an
            // approval is bound to the whole execution (its variables' sources,
            // project, timeout, output), not to the argv alone. Giving one (a
            // new tick, a changed run, a level's line) is the human's
            // activation, and asks for the strong proof.
            let keeps_own =
                existing.unmodelled_args_approved == Some(true) && !level_marked && same_run;
            needs_proof = !keeps_own;
        }
        // A human's save never takes the line from the agent that wrote it:
        // whatever the human changes, the agent's code runs only after an
        // activation — `/activate`, or the box shown and ticked with the proof.
        existing.agent_written
    };
    drop_stale_approval(&mut request, agent_written);
    if request.unmodelled_args_approved != Some(true) {
        approved_by_trust = None;
    }
    if needs_proof && request.unmodelled_args_approved == Some(true) {
        match proof {
            Some(strong) => strong.require(&state).await.map_err(Box::new)?,
            // An in-process caller has no channel for the human's proof: it
            // cannot approve (KT-2212). `/activate` is the human's way.
            None => {
                return Ok(Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickExecApproval,
                    NO_PROOF_CHANNEL,
                )))
            }
        }
    }
    // The workflows that run this Quick Exec were enabled for what it ran, and
    // resolve `ref:qe:<slug>` by its name: a rename alone changes that.
    let renamed = crate::core::repository_resources::ascii_slug(&existing.name)
        != crate::core::repository_resources::ascii_slug(request.name.trim());
    let edited_by = editor.filter(|_| !same_run || renamed);
    let read = existing.clone();
    let mut pending = None;
    // A level approves what an agent changed it to run, never a line that an
    // edit leaves running the same: a waiting line, or one a human refused,
    // stays so whatever the agent renames or re-describes (KT-2212).
    if by_agent && !same_run {
        let line = LineToApprove {
            id: Some(&existing.id),
            name: &request.name,
            project_id: request.project_id.as_deref(),
            command: request.command.clone(),
            args: &request.args,
        };
        pending = approve_by_trust(
            &state,
            line,
            agent_written,
            &mut request.unmodelled_args_approved,
            &mut approved_by_trust,
            &origin,
        )
        .await;
    }
    // An unchanged stored line stays saveable (it is still refused at run
    // time); a new or changed one must be safe.
    let unchanged = existing.name == request.name.trim()
        && existing.command == request.command.trim()
        && existing.args == request.args
        && existing.unmodelled_args_approved
            == request
                .unmodelled_args_approved
                .filter(|approved| *approved);
    if !unchanged {
        if let Some(error) = inline_code_error(&request, agent_written) {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::QuickExecUnsafe,
                error,
            )));
        }
    }
    let updated = QuickExec {
        id: existing.id,
        name: request.name.trim().to_string(),
        icon: request.icon.unwrap_or(existing.icon),
        description: request.description,
        project_id: request.project_id,
        command: request.command.trim().to_string(),
        args: request.args,
        timeout_secs: request.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS),
        output_format: request.output_format,
        variables: request.variables,
        pinned: existing.pinned,
        unmodelled_args_approved: request
            .unmodelled_args_approved
            .filter(|approved| *approved),
        agent_written,
        approved_by_trust,
        created_at: existing.created_at,
        updated_at: Utc::now(),
    };
    match store_quick_exec_by(
        &state,
        &updated,
        false,
        pending,
        edited_by,
        Some(read),
        None,
    )
    .await
    {
        Ok(()) => {
            // Answer with the line as stored: a retained approval the level
            // took back meanwhile is not reported as still given.
            let stored_id = updated.id.clone();
            let updated = state
                .db
                .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &stored_id))
                .await
                .ok()
                .flatten()
                .unwrap_or(updated);
            let notice = awaiting_approval_notice(&updated);
            Ok(Json(ApiResponse::ok(updated).with_notice(notice)))
        }
        Err(error) => Ok(Json(save_refused(error))),
    }
}

/// A refused save; a stale read carries its code, so the screen reloads the
/// line instead of matching the message (KT-2212).
fn save_refused<T: serde::Serialize>(error: String) -> ApiResponse<T> {
    if error == CHANGED_MEANWHILE {
        ApiResponse::err_coded(crate::models::ApiErrorCode::ChangedMeanwhile, error)
    } else {
        ApiResponse::err_coded(ApiErrorCode::QuickSaveFailed, error)
    }
}

/// PATCH /api/quick-execs/:id — favorite-only partial update.
pub async fn update_pinned(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateQuickFavoriteRequest>,
) -> Json<ApiResponse<QuickExec>> {
    let update_id = id.clone();
    match state
        .db
        .with_conn(move |conn| {
            if !crate::db::quick_execs::update_quick_exec_pinned(conn, &update_id, request.pinned)?
            {
                return Ok(None);
            }
            crate::db::quick_execs::get_quick_exec(conn, &update_id)
        })
        .await
    {
        Ok(Some(item)) => Json(ApiResponse::ok(item)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickMissing,
            "Quick Exec not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {error}"),
        )),
    }
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    match state
        .db
        .with_conn(move |conn| crate::db::quick_execs::delete_quick_exec(conn, &id))
        .await
    {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickDeleteFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// The Exec step a saved Quick Exec runs as. It carries every approval of the
/// saved line, **the trust level's included**: `exec_approved_by_trust` is what
/// puts a level-approved line under the vault sandbox
/// (`workflows::exec_step::confined_for_level`); a step built without it runs
/// unconfined, and its output reaches a model.
pub fn run_step(item: &QuickExec) -> WorkflowStep {
    WorkflowStep {
        name: item.name.clone(),
        step_type: StepType::Exec,
        exec_command: Some(item.command.clone()),
        exec_args: item.args.clone(),
        exec_timeout_secs: Some(item.timeout_secs),
        exec_unmodelled_args_approved: item.unmodelled_args_approved,
        exec_agent_written: item.agent_written,
        exec_approved_by_trust: item.approved_by_trust,
        ..WorkflowStep::default()
    }
}

pub async fn run(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(request): Json<RunQuickExecRequest>,
) -> Json<ApiResponse<RunQuickExecResponse>> {
    let mut launch = request.launch.clone().unwrap_or_default();
    // A Kronn-launched agent runs a shared Quick Exec for its own project only;
    // at Accès complet, wherever its owner would (KT-2286).
    if let Some(axum::Extension(caller)) = bridge.as_ref().filter(|caller| !caller.0.full_access) {
        launch.project_id = caller.project.clone();
    }
    let run_id = uuid::Uuid::new_v4().to_string();
    let created_at = Utc::now();
    let queued = crate::models::SharedRun {
        exec_details: None,
        id: run_id.clone(),
        kind: crate::models::SharedRunKind::QuickExec,
        source_id: id.clone(),
        project_id: None,
        discussion_id: launch.discussion_id.clone(),
        status: crate::models::SharedRunStatus::Queued,
        started_at: None,
        finished_at: None,
        duration_ms: None,
        result: None,
        diagnostic: None,
        created_at,
        updated_at: created_at,
    };
    if let Err(error) = crate::api::shared_runs::persist_and_broadcast(&state, queued).await {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecRunFailed,
            format!("DB error: {error}"),
        ));
    }

    let lookup_id = id.clone();
    let item = match state
        .db
        .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &lookup_id))
        .await
    {
        Ok(Some(item)) => item,
        Ok(None) => {
            let response = RunQuickExecResponse {
                exit_code: None,
                run_id: run_id.clone(),
                success: false,
                duration_ms: 0,
                data: None,
                stdout: None,
                stderr: None,
                error: Some("Quick Exec not found".into()),
            };
            if let Err(error) = persist_quick_exec_terminal(
                &state,
                &id,
                None,
                launch.discussion_id.clone(),
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickExecRunFailed,
                    format!("DB error: {error}"),
                ));
            }
            return Json(ApiResponse::ok(response));
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickExecRunFailed,
                format!("DB error: {error}"),
            ))
        }
    };
    let approval_item = item.clone();
    let approval = state
        .db
        .with_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_exec_execution_approved(
                conn,
                &approval_item,
            )
            .map_err(anyhow::Error::msg)?;
            refuse_saved_line_at_run(conn, &approval_item)
        })
        .await;
    if let Err(error) = approval {
        let response = RunQuickExecResponse {
            exit_code: None,
            run_id: run_id.clone(),
            success: false,
            duration_ms: 0,
            data: None,
            stdout: None,
            stderr: None,
            error: Some(error.to_string()),
        };
        let _ = persist_quick_exec_terminal(
            &state,
            &id,
            item.project_id.clone(),
            launch.discussion_id.clone(),
            created_at,
            &response,
            crate::models::SharedRunStatus::PreflightFailed,
        )
        .await;
        return Json(ApiResponse::ok(response));
    }
    // A GLOBAL Quick Exec launched from a project-scoped discussion resolves
    // that project's environment/worktree exactly like one declared on the
    // project directly (KT-476 LaunchContext).
    let project_id = launch
        .effective_project_id(item.project_id.as_deref())
        .map(str::to_owned);
    // Refused before any value is resolved and before the program starts,
    // naming where to activate it (KT-1398). An agent's line waits whatever
    // its arguments (KT-2212).
    // A line only a level approved also waits when no vault sandbox is active.
    if let Some((_, message)) = crate::core::inline_code::saved_quick_exec_waiting(&item) {
        let response = RunQuickExecResponse {
            exit_code: None,
            run_id: run_id.clone(),
            success: false,
            duration_ms: 0,
            data: None,
            stdout: None,
            stderr: None,
            error: Some(message),
        };
        if let Err(error) = persist_quick_exec_terminal(
            &state,
            &id,
            project_id.clone(),
            launch.discussion_id.clone(),
            created_at,
            &response,
            crate::models::SharedRunStatus::PreflightFailed,
        )
        .await
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickExecRunFailed,
                format!("DB error: {error}"),
            ));
        }
        return Json(ApiResponse::ok(response));
    }
    let (secret, retention_days) = {
        let config = state.config.read().await;
        let Some(secret) = config.encryption_secret.clone() else {
            let response = RunQuickExecResponse {
                exit_code: None,
                run_id: run_id.clone(),
                success: false,
                duration_ms: 0,
                data: None,
                stdout: None,
                stderr: None,
                error: Some("Variable preflight unavailable: encryption key missing".into()),
            };
            let _ = persist_quick_exec_terminal(
                &state,
                &id,
                project_id.clone(),
                launch.discussion_id.clone(),
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await;
            return Json(ApiResponse::ok(response));
        };
        (secret, config.server.execution_variable_retention_days)
    };
    let declarations = item.variables.clone();
    let supplied = request.variables.clone();
    let selected_project = project_id.clone();
    let launch_context = launch.context.clone();
    let launch_discussion_id = launch.discussion_id.clone();
    let snapshot_run_id = run_id.clone();
    let prepared = state
        .db
        .with_conn(move |conn| {
            crate::core::execution_variables::prepare(
                conn,
                crate::core::execution_variables::PrepareRequest {
                    declarations: &declarations,
                    supplied: &supplied,
                    context: &launch_context,
                    project_id: selected_project.as_deref(),
                    discussion_id: launch_discussion_id.as_deref(),
                    environment_ref: "project_mcp_configs",
                    run_kind: "quick_exec",
                    run_id: &snapshot_run_id,
                    encryption_secret: &secret,
                    retention_days,
                },
            )
        })
        .await;
    let resolved = match prepared {
        Ok(Ok(prepared)) => prepared.resolved,
        Ok(Err(failures)) => {
            let response = RunQuickExecResponse {
                exit_code: None,
                run_id: run_id.clone(),
                success: false,
                duration_ms: 0,
                data: None,
                stdout: None,
                stderr: None,
                error: Some(format!(
                    "preflight_failed:{}",
                    serde_json::to_string(&failures).unwrap_or_default()
                )),
            };
            if let Err(error) = persist_quick_exec_terminal(
                &state,
                &id,
                project_id.clone(),
                launch.discussion_id.clone(),
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickExecRunFailed,
                    format!("DB error: {error}"),
                ));
            }
            return Json(ApiResponse::ok(response));
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickExecVariablesFailed,
                format!("Variable preflight failed: {error}"),
            ))
        }
    };
    let work_dir = if let Some(pid) = project_id.clone() {
        match state
            .db
            .with_conn(move |conn| crate::db::projects::get_project(conn, &pid))
            .await
        {
            Ok(Some(project)) => project.path,
            Ok(None) => {
                let response = RunQuickExecResponse {
                    exit_code: None,
                    run_id: run_id.clone(),
                    success: false,
                    duration_ms: 0,
                    data: None,
                    stdout: None,
                    stderr: None,
                    error: Some("Quick Exec project not found".into()),
                };
                if let Err(error) = persist_quick_exec_terminal(
                    &state,
                    &id,
                    project_id.clone(),
                    launch.discussion_id.clone(),
                    created_at,
                    &response,
                    crate::models::SharedRunStatus::PreflightFailed,
                )
                .await
                {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::QuickExecRunFailed,
                        format!("DB error: {error}"),
                    ));
                }
                return Json(ApiResponse::ok(response));
            }
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickExecRunFailed,
                    format!("DB error: {error}"),
                ))
            }
        }
    } else {
        std::env::temp_dir().to_string_lossy().into_owned()
    };

    let mut context = TemplateContext::new();
    for (name, value) in resolved.values {
        context.set(name, value);
    }
    let step = run_step(&item);
    let running_at = Utc::now();
    let running = crate::models::SharedRun {
        exec_details: None,
        id: run_id.clone(),
        kind: crate::models::SharedRunKind::QuickExec,
        source_id: id.clone(),
        project_id: project_id.clone(),
        discussion_id: launch.discussion_id.clone(),
        status: crate::models::SharedRunStatus::Running,
        started_at: Some(running_at),
        finished_at: None,
        duration_ms: None,
        result: None,
        diagnostic: None,
        created_at,
        updated_at: running_at,
    };
    if let Err(error) = crate::api::shared_runs::persist_and_broadcast(&state, running).await {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecRunFailed,
            format!("DB error: {error}"),
        ));
    }
    let outcome = crate::workflows::exec_step::execute_quick_exec_line(
        &step,
        std::slice::from_ref(&item.command),
        &work_dir,
        &context,
        crate::workflows::exec_step::MAX_COLLECT_OUTPUT_BYTES,
        project_id.as_deref(),
        crate::core::background_priority::Priority::Normal,
    )
    .await;
    let terminal_snapshot_run_id = run_id.clone();
    let _ = state
        .db
        .with_conn(move |conn| {
            crate::db::execution_variable_snapshots::purge_run_lifetime_snapshot(
                conn,
                "quick_exec",
                &terminal_snapshot_run_id,
                Utc::now(),
            )
        })
        .await;
    // Process metadata is useful on failure too, including exit 0 followed by
    // an output-format error. Read it before branching on the run's verdict.
    let envelope = extract_step_envelope(&outcome.result.output);
    let raw_result = envelope
        .as_ref()
        .ok_or_else(|| "Quick Exec returned no structured result".to_string())
        .and_then(|envelope| {
            serde_json::from_str::<serde_json::Value>(&envelope.data_json)
                .map_err(|error| format!("Invalid Quick Exec result: {error}"))
        });
    let raw = raw_result.as_ref().ok();
    let exit_code = raw
        .and_then(|value| value.get("exit_code"))
        .and_then(serde_json::Value::as_i64)
        .and_then(|value| i32::try_from(value).ok());
    let stdout = raw
        .and_then(|value| value.get("stdout"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let stderr = raw
        .and_then(|value| value.get("stderr"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let (data, error, status) = if outcome.result.status != RunStatus::Success {
        let status = if outcome.result.output.contains("timed out after") {
            crate::models::SharedRunStatus::Timeout
        } else {
            crate::models::SharedRunStatus::Failed
        };
        // Keep the original diagnostic: a failed command may explain itself
        // on stdout alone, and the saved stderr cannot replace that evidence.
        (None, Some(outcome.result.output), status)
    } else {
        match raw_result.and_then(|raw| {
            crate::workflows::collect_api_data_step::quick_exec_value(&raw, item.output_format)
        }) {
            Ok(data) => (Some(data), None, crate::models::SharedRunStatus::Success),
            Err(error) => (None, Some(error), crate::models::SharedRunStatus::Failed),
        }
    };
    let response = RunQuickExecResponse {
        run_id: run_id.clone(),
        success: error.is_none(),
        duration_ms: outcome.result.duration_ms,
        exit_code,
        data,
        stdout,
        stderr,
        error,
    };
    if let Err(error) = persist_quick_exec_terminal(
        &state,
        &id,
        project_id,
        launch.discussion_id.clone(),
        created_at,
        &response,
        status,
    )
    .await
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecRunFailed,
            format!("DB error: {error}"),
        ));
    }
    Json(ApiResponse::ok(response))
}

async fn persist_quick_exec_terminal(
    state: &AppState,
    source_id: &str,
    project_id: Option<String>,
    discussion_id: Option<String>,
    created_at: chrono::DateTime<Utc>,
    response: &RunQuickExecResponse,
    status: crate::models::SharedRunStatus,
) -> anyhow::Result<()> {
    let now = chrono::Utc::now();
    let run = crate::models::SharedRun {
        exec_details: (response.exit_code.is_some() || response.stderr.is_some()).then(|| {
            crate::models::QuickExecDiagnostics {
                exit_code: response.exit_code,
                stderr: response.stderr.clone(),
            }
        }),
        id: response.run_id.clone(),
        kind: crate::models::SharedRunKind::QuickExec,
        source_id: source_id.to_owned(),
        project_id,
        discussion_id,
        status,
        started_at: (response.duration_ms > 0)
            .then_some(now - chrono::Duration::milliseconds(response.duration_ms as i64)),
        finished_at: Some(now),
        duration_ms: Some(response.duration_ms),
        result: response.data.clone(),
        diagnostic: response.error.clone(),
        created_at,
        updated_at: now,
    };
    crate::api::shared_runs::persist_and_broadcast(state, run).await
}

pub async fn export(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> axum::response::Response {
    quick_exec_export_file(&state, id).await.into_response()
}

/// The file of [`export`], with what its masks took out.
pub async fn quick_exec_export_file(
    state: &AppState,
    id: String,
) -> Result<crate::api::export_file::ExportFile, axum::response::Response> {
    use crate::api::export_file::{failed, ExportFile};
    let found = state
        .db
        .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &id))
        .await
        .map_err(failed)?;
    let Some(mut quick_exec) = found else {
        return Err((StatusCode::NOT_FOUND, "Quick Exec not found").into_response());
    };
    let mut originals = crate::core::export_keep::Originals::default();
    let mut redacted_fields = Vec::new();
    originals
        .mask_quick_exec(&mut quick_exec, &mut redacted_fields)
        .map_err(failed)?;
    let name = quick_exec.name.clone();
    let envelope = QuickExecExportEnvelope {
        kind: EXPORT_KIND.to_string(),
        version: EXPORT_VERSION,
        exported_at: Utc::now(),
        quick_exec,
        redacted_fields,
    };
    ExportFile::of(&name, "kronn-quick-exec.json", &envelope, originals)
}

pub async fn import(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(mut request): Json<ImportQuickExecRequest>,
) -> Json<ApiResponse<QuickExec>> {
    // KT-2212 (X1): a launched agent imports into its token's project only.
    if let Some(axum::Extension(caller)) = &bridge {
        if let Err(error) =
            confine_to_agent_project(caller.project.as_deref(), &mut request.project_id)
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickExecProject,
                error,
            ));
        }
    }
    let envelope: QuickExecExportEnvelope = match serde_json::from_str(&request.content) {
        Ok(value) => value,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickImportInvalid,
                format!("Invalid JSON: {error}"),
            ))
        }
    };
    if envelope.kind != EXPORT_KIND || envelope.version > EXPORT_VERSION {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickImportInvalid,
            "Unsupported Quick Exec export",
        ));
    }
    let mut item = envelope.quick_exec;
    // An import never carries an approval: a human approves in the editor.
    // Through an agent's bridge (token or marker), the line is the agent's (KT-1017).
    let by_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    item.unmodelled_args_approved = None;
    item.agent_written = imported_mark(by_agent, item.agent_written);
    item.approved_by_trust = None;
    item.command = item.command.trim().to_string();
    let new_id = Uuid::new_v4().to_string();
    let mut approved_line = item.clone();
    approved_line.project_id = request.project_id.clone();
    let line = LineToApprove {
        id: None,
        name: &approved_line.name,
        project_id: approved_line.project_id.as_deref(),
        command: approved_line.command.clone(),
        args: &approved_line.args,
    };
    // Only an agent's import asks a level, as create and update do: a human's
    // import of an agent's file stays waiting for the human (round 6).
    let pending = if by_agent {
        approve_by_trust(
            &state,
            line,
            item.agent_written,
            &mut item.unmodelled_args_approved,
            &mut item.approved_by_trust,
            &origin_of(&bridge),
        )
        .await
    } else {
        None
    };
    let validation = CreateQuickExecRequest {
        name: item.name.clone(),
        icon: Some(item.icon.clone()),
        description: item.description.clone(),
        project_id: request.project_id.clone(),
        command: item.command.clone(),
        args: item.args.clone(),
        timeout_secs: Some(item.timeout_secs),
        output_format: item.output_format,
        variables: item.variables.clone(),
        unmodelled_args_approved: item.unmodelled_args_approved,
        read: None,
    };
    if let Err(error) = validate_request(&validation) {
        return Json(error.response());
    }
    if let Some(error) = inline_code_error(&validation, item.agent_written) {
        return Json(ApiResponse::err_coded(ApiErrorCode::QuickExecUnsafe, error));
    }
    let now = Utc::now();
    item.id = new_id;
    item.project_id = request.project_id;
    item.created_at = now;
    item.updated_at = now;
    // An agent's import that takes a shared name shadows the Quick Exec a
    // workflow resolved through `ref:qe:<slug>` (KT-2212).
    let editor = if by_agent {
        Some(
            crate::api::workflows::agent_label(&state, &bridge, &marker)
                .await
                .unwrap_or_else(|| AN_AGENT.to_string()),
        )
    } else {
        None
    };
    let response = match store_quick_exec_by(
        &state,
        &item,
        true,
        pending,
        editor,
        None,
        Some(request.content),
    )
    .await
    {
        Ok(()) => {
            let item = stored_or(&state, item).await;
            let notice = awaiting_approval_notice(&item);
            ApiResponse::ok(item).with_notice(notice)
        }
        Err(error) => ApiResponse::err_coded(ApiErrorCode::QuickSaveFailed, error),
    };
    // The activation card its notice names, in the agent's room.
    announce_from_agent(&state, bridge.as_ref(), marker.as_ref(), &response).await;
    Json(response)
}

/// Inline code (`python3 -c`, `node -e`…) that interpolates a value: refused
/// with the same rule as a workflow Exec step (KT-1017).
fn inline_code_error(
    request: &CreateQuickExecRequest,
    agent_written: Option<bool>,
) -> Option<String> {
    crate::core::inline_code::quick_exec_validation_error(
        request.name.trim(),
        request.command.trim(),
        &request.args,
        crate::core::argv_roles::Trust {
            approved: request.unmodelled_args_approved == Some(true),
            agent_written: agent_written == Some(true),
            declared_scripts: Vec::new(),
        },
    )
}

/// An approval the line does not need is dropped, so it never covers what
/// the line becomes later (KT-1017).
fn drop_stale_approval(request: &mut CreateQuickExecRequest, agent_written: Option<bool>) {
    // The need is read from the run's own rule, not the save-time refusal,
    // which lets an agent's waiting line through and would call its approval
    // stale. An agent's line needs one whatever its arguments (KT-2212).
    if !waits_without_approval(request.command.trim(), &request.args, agent_written) {
        request.unmodelled_args_approved = None;
    }
}

/// Whether a saved line, unapproved, would wait for an activation: the one
/// rule the run applies ([`crate::core::inline_code::quick_exec_approval_needed`]).
fn waits_without_approval(command: &str, args: &[String], agent_written: Option<bool>) -> bool {
    crate::core::inline_code::quick_exec_approval_needed(
        "",
        command,
        args,
        false,
        agent_written == Some(true),
    )
    .is_some()
}

/// The writer mark of a Quick Exec an agent saves (create, update of what it
/// runs, import), through a bridge token, the agent marker or the HTTP agent
/// tools: always the agent's, whatever its arguments (KT-2212). A static line
/// is code the agent chose as much as a templated one, and the run returns its
/// output to a model; it waits for a human's activation, or a trust level's.
fn agent_mark(by_agent: bool) -> Option<bool> {
    by_agent.then_some(true)
}

/// The writer mark of an imported Quick Exec (KT-2212): the importer's when an
/// agent imports it, and the file's in one direction only — a file can say an
/// agent wrote the line, never take that back, so a human's export and import
/// round trip does not turn an agent's code into the human's.
pub fn imported_mark(by_agent: bool, file_mark: Option<bool>) -> Option<bool> {
    (by_agent || file_mark == Some(true)).then_some(true)
}

/// Whether a line from **outside this instance** (a repository file, an
/// unsealed export) passes run values to a program Kronn does not model:
/// such a line is marked as an agent's and waits for a human (KT-1017). A
/// save by an agent of this instance is always its own ([`agent_mark`]).
pub fn needs_agent_approval(command: &str, args: &[String]) -> bool {
    matches!(
        crate::core::inline_code::first_unsafe_placeholder_with(
            command.trim(),
            args,
            crate::core::argv_roles::Trust {
                agent_written: true,
                ..Default::default()
            },
        ),
        Some(crate::core::inline_code::InlineFinding::UnmodelledProgram(
            ..
        ))
    )
}

/// The notice for a saved Quick Exec an agent wrote that waits for a human:
/// it is saved and inactive, and the agent carries on (KT-1490).
fn awaiting_approval_notice(item: &QuickExec) -> Option<String> {
    (item.agent_written == Some(true) && item.unmodelled_args_approved != Some(true)).then(|| {
        format!(
            "Action rapide CLI « {} » enregistrée, inactive : une ligne écrite par un agent ne tourne \
             pas tant qu'un humain ne l'a pas activée, quels que soient ses arguments \
             (bouton « Activer » de sa page dans Kronn, /workflows/qe/{}, ou panneau \
             « En attente d'activation »). Donnez ce lien à l'utilisateur. Continuez votre \
             travail (Artifact, workflow) : référencez-la normalement et dites à l'utilisateur \
             qu'elle attend son activation. Ne lui demandez pas de la réécrire à la main. Un agent \
             ne peut pas l'activer.",
            item.name, item.id
        )
    })
}

/// A Quick Exec an agent saved that now waits for a human: the program, when
/// the line passes run values to one Kronn does not check alone.
fn waiting_program(item: &QuickExec) -> Option<String> {
    if item.agent_written != Some(true) {
        return None;
    }
    crate::core::inline_code::saved_quick_exec_waiting(item).map(|(program, _)| program)
}

/// The activation card, as the room reads it: a System message holding one
/// JSON object after the `[kronn-activate:` marker.
pub(crate) fn activation_card_content(item: &QuickExec, program: &str) -> String {
    format!(
        "[kronn-activate: {}]",
        serde_json::json!({
            "quick_exec_id": item.id,
            "name": item.name,
            "program": program,
        })
    )
}

/// Posts the one-click activation card in the room an agent saved a waiting
/// Quick Exec from. One card per line: saving the same line again adds none,
/// a changed line adds a new one. The save never fails for the card.
pub async fn announce_activation(state: &AppState, discussion_id: Option<&str>, item: &QuickExec) {
    let (Some(discussion_id), Some(program)) = (discussion_id, waiting_program(item)) else {
        return;
    };
    // One card per execution: a variable switched to a project secret is a new
    // card, never the old one a human may be reading (KT-2212).
    let line: String = execution_digest(item).chars().take(12).collect();
    let message = DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: format!("qe-activation:{}:{line}", item.id),
        role: MessageRole::System,
        channel: MessageChannel::Main,
        content: activation_card_content(item, &program),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: None,
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        target_agent: None,
        reply_to_message_id: None,
    };
    let discussion_id = discussion_id.to_string();
    let result = state
        .db
        .with_conn(move |conn| {
            let known: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
                    [&message.id],
                    |row| row.get(0),
                )
                .unwrap_or(false);
            if !known {
                crate::db::discussions::insert_message(conn, &discussion_id, &message)?;
            }
            Ok(())
        })
        .await;
    if let Err(error) = result {
        tracing::warn!("Quick Exec activation card not posted: {error}");
    }
}

/// The card for an agent's save: the launch's one discussion for a bridge
/// token, else the room a host session says it joined (its marker).
async fn announce_from_agent(
    state: &AppState,
    bridge: Option<&axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: Option<&axum::Extension<crate::core::bridge_token::AgentMarker>>,
    response: &ApiResponse<QuickExec>,
) {
    let Some(item) = response.data.as_ref() else {
        return;
    };
    announce_to_caller(state, bridge, marker, item).await;
}

/// The activation card of `item`, saved by this agent caller, in its room:
/// every agent save posts it, a workflow's or an Artifact's import included
/// (KT-2212). Nothing for a human's save, or a line that does not wait.
pub async fn announce_to_caller(
    state: &AppState,
    bridge: Option<&axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: Option<&axum::Extension<crate::core::bridge_token::AgentMarker>>,
    item: &QuickExec,
) {
    let room = match (bridge, marker) {
        (Some(axum::Extension(caller)), _) => match caller.own_discussions.as_slice() {
            [discussion_id] => Some(discussion_id.clone()),
            _ => None,
        },
        (None, Some(axum::Extension(marker))) => marker.discussion_id.clone(),
        (None, None) => None,
    };
    announce_activation(state, room.as_deref(), item).await;
}

/// The execution a human read and activates (or refuses): the line and what
/// feeds or frames it, exactly as the Quick Exec reads (KT-2212). An execution
/// changed since — a variable now fed by a project secret, say — is refused.
/// Every field is required: a client that sends the line alone is refused, it
/// never activates what it did not show.
#[derive(Debug, Clone, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ActivateQuickExecRequest {
    pub command: String,
    pub args: Vec<String>,
    pub variables: Vec<PromptVariable>,
    pub project_id: Option<String>,
    pub timeout_secs: u32,
    pub output_format: CollectQuickExecOutputFormat,
}

impl ActivateQuickExecRequest {
    /// The request of a human who read `item` as it stands.
    pub fn read(item: &QuickExec) -> Self {
        Self {
            command: item.command.clone(),
            args: item.args.clone(),
            variables: item.variables.clone(),
            project_id: item.project_id.clone(),
            timeout_secs: item.timeout_secs,
            output_format: item.output_format,
        }
    }
}

/// The canonical digest of what a Quick Exec runs (KT-2212): its program and
/// arguments, its variables (with their sources), timeout, output format and
/// project — the fields [`same_execution`] compares. An activation, a refusal
/// and the room's card are bound to it, never to the argv alone.
pub fn execution_digest(item: &QuickExec) -> String {
    digest_of(
        &item.command,
        &item.args,
        &item.variables,
        item.project_id.as_deref(),
        item.timeout_secs,
        item.output_format,
    )
}

fn digest_of(
    command: &str,
    args: &[String],
    variables: &[PromptVariable],
    project_id: Option<&str>,
    timeout_secs: u32,
    output_format: CollectQuickExecOutputFormat,
) -> String {
    use sha2::{Digest, Sha256};
    let canonical = serde_json::json!({
        "command": command.trim(),
        "args": args,
        "variables": variables,
        "project_id": project_id,
        "timeout_secs": timeout_secs,
        "output_format": output_format,
    });
    Sha256::digest(serde_json::to_vec(&canonical).unwrap_or_default())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn line_refusal(issue: WaitingLineIssue) -> Refusal {
    match issue {
        WaitingLineIssue::Stale(detail) => Refusal::new(ApiErrorCode::QuickExecStale, detail),
        WaitingLineIssue::Changed => Refusal::new(
            ApiErrorCode::QuickExecChanged,
            "This CLI quick action changed since you read it. Review it again before deciding.",
        ),
        WaitingLineIssue::NotWaiting => Refusal::new(
            ApiErrorCode::QuickExecNotWaiting,
            "This CLI quick action is not waiting for this type of activation.",
        ),
        WaitingLineIssue::NotRead => Refusal::new(
            ApiErrorCode::QuickExecChanged,
            "This CLI quick action was outside the set you reviewed.",
        ),
    }
}

/// Whether the stored execution is still the one a human read and still waits
/// for an activation. Run inside the transaction that records the decision.
fn check_waiting_line(
    existing: &QuickExec,
    request: &ActivateQuickExecRequest,
) -> Result<(), WaitingLineIssue> {
    // KT-2212 round 11: a line whose stored command no longer passes the save
    // rules never runs, whatever a human decides, so it is neither activated
    // nor refused: an activation would look like it worked and the run would
    // still refuse it, and a refusal would block the wrapper it names rather
    // than the program behind it. The way out is to edit (or delete) the line.
    if let Some(refusal) = stale_quick_exec_refusal(existing) {
        return Err(WaitingLineIssue::Stale(refusal));
    }
    let read = digest_of(
        &request.command,
        &request.args,
        &request.variables,
        request.project_id.as_deref(),
        request.timeout_secs,
        request.output_format,
    );
    if read != execution_digest(existing) {
        return Err(WaitingLineIssue::Changed);
    }
    if !waits_without_approval(&existing.command, &existing.args, existing.agent_written) {
        return Err(WaitingLineIssue::NotWaiting);
    }
    Ok(())
}

/// Records a human's decision on the line they read: check and write are one
/// atomic step (see [`crate::db::quick_execs::settle_waiting_line`]).
async fn settle_waiting_line(
    state: &AppState,
    id: &str,
    request: ActivateQuickExecRequest,
    activate: bool,
) -> Result<QuickExec, Refusal> {
    use crate::db::quick_execs::{settle_waiting_line, WaitingLineOutcome};
    let id = id.to_owned();
    match state
        .db
        .with_conn(move |conn| {
            settle_waiting_line(conn, &id, activate, execution_digest, |existing| {
                check_waiting_line(existing, &request)
            })
        })
        .await
    {
        Ok(WaitingLineOutcome::Settled(item)) => Ok(*item),
        Ok(WaitingLineOutcome::Refused(why)) => Err(line_refusal(why)),
        Ok(WaitingLineOutcome::Gone) => Err(Refusal::new(
            ApiErrorCode::QuickMissing,
            "Quick Exec not found",
        )),
        Err(error) => Err(Refusal::new(
            ApiErrorCode::QuickExecDecisionFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// POST /api/quick-execs/:id/activate — a human activates a Quick Exec that
/// waits (KT-1490). The route is absent from the bridge-token table and the
/// handler refuses a bridge caller or an agent-marked request, an operator
/// token included: an agent never activates.
pub async fn activate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(request): Json<ActivateQuickExecRequest>,
) -> Json<ApiResponse<QuickExec>> {
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecHumanOnly,
            "Only a human activates a Quick Exec: an agent cannot",
        ));
    }
    match settle_waiting_line(&state, &id, request, true).await {
        Ok(item) => Json(ApiResponse::ok(item)),
        Err(error) => Json(error.response()),
    }
}

/// The most lines one batch activation takes (round 7).
pub const MAX_BATCH_ACTIVATION: usize = 200;

/// One line of a batch activation: its id and the execution the human read.
#[derive(Debug, Clone, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ActivateQuickExecBatchLine {
    pub id: String,
    pub execution: ActivateQuickExecRequest,
}

/// `POST /api/quick-execs/activate-batch` body: the lines « Tout activer »
/// shows, each with the execution the human read.
#[derive(Debug, Clone, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ActivateQuickExecBatchRequest {
    pub lines: Vec<ActivateQuickExecBatchLine>,
}

/// POST /api/quick-execs/activate-batch — a human activates every line they
/// read at once (KT-2212, round 6). The route asks the strong proof once for the
/// whole list (`core::strong_confirm::ALWAYS`), so N lines take one code, not N.
/// All lines or none: one that is gone, refused or changed since it was read
/// refuses the whole batch, naming it. Human only, like [`activate`].
pub async fn activate_batch(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(request): Json<ActivateQuickExecBatchRequest>,
) -> Json<ApiResponse<Vec<QuickExec>>> {
    use crate::db::quick_execs::{activate_waiting_lines, WaitingLineOutcome};
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecHumanOnly,
            "Only a human activates a Quick Exec: an agent cannot",
        ));
    }
    if request.lines.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecBatchEmpty,
            "No Quick Exec to activate",
        ));
    }
    // Round 7: one IMMEDIATE transaction holds the database for the batch.
    if request.lines.len() > MAX_BATCH_ACTIVATION {
        let requested = request.lines.len();
        let detail = format!(
            "Nothing was activated. You requested {requested} CLI quick actions. Activate at most {MAX_BATCH_ACTIVATION} at a time."
        );
        return Json(
            ApiResponse::err_coded(ApiErrorCode::QuickExecBatchSize, detail).with_error_params(
                [
                    ("max".into(), MAX_BATCH_ACTIVATION.to_string()),
                    ("requested".into(), requested.to_string()),
                ]
                .into(),
            ),
        );
    }
    let mut read = std::collections::HashMap::new();
    let mut ids = Vec::with_capacity(request.lines.len());
    for line in request.lines {
        if read.insert(line.id.clone(), line.execution).is_some() {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickExecBatchDuplicate,
                format!("Quick Exec {} is listed twice", line.id),
            ));
        }
        ids.push(line.id);
    }
    let outcome = state
        .db
        .with_conn(move |conn| {
            activate_waiting_lines(conn, &ids, execution_digest, |existing| {
                let request = read.get(&existing.id).ok_or(WaitingLineIssue::NotRead)?;
                check_waiting_line(existing, request)
            })
        })
        .await;
    match outcome {
        Ok(Ok(items)) => Json(ApiResponse::ok(items)),
        Ok(Err((id, refused))) => {
            let mut refusal = match refused {
                WaitingLineOutcome::Refused(issue) => line_refusal(issue),
                WaitingLineOutcome::Gone => Refusal::new(
                    ApiErrorCode::QuickMissing,
                    "This CLI quick action no longer exists.",
                ),
                WaitingLineOutcome::Settled(_) => {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::QuickExecDecisionFailed,
                        "Unexpected settled line in rejected batch",
                    ))
                }
            };
            refusal.detail.insert_str(0, "Nothing was activated. ");
            // The line is named by the client, with the name the human read
            // (round 8): its stored name may be an agent's since. Its id goes
            // in `error_subject`, never in the message.
            Json(refusal.response().with_error_subject(id))
        }
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecDecisionFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// POST /api/quick-execs/:id/refuse-activation — a human declines the line an
/// agent saved (KT-1490). The Quick Exec stays inactive; the refusal is kept
/// for the line that was read, so the room's card says « Refusée » after a
/// reload. Human only, exactly like [`activate`]: absent from the bridge-token
/// table, refused to a bridge caller and to an agent-marked request.
pub async fn refuse_activation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(request): Json<ActivateQuickExecRequest>,
) -> Json<ApiResponse<bool>> {
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickExecHumanOnly,
            "Only a human refuses a Quick Exec's activation: an agent cannot",
        ));
    }
    match settle_waiting_line(&state, &id, request, false).await {
        Ok(_) => Json(ApiResponse::ok(true)),
        Err(error) => Json(error.response()),
    }
}

pub use crate::core::quick_exec_rules::{
    is_denied_binary, quick_exec_command_refusal, quick_exec_trust, stale_quick_exec_refusal,
    validate_variables, wrapper_command_refusal,
};

/// The checks of `POST /api/quick-execs` (a bare program outside
/// `DENIED_BINARIES`, argument, timeout and variable bounds) for a Quick Exec
/// that arrives whole, in a workflow or Artifact bundle (KT-2212): an import
/// never stores what a create would refuse.
pub fn validate_saved(item: &QuickExec) -> Result<(), String> {
    validate_request(&CreateQuickExecRequest {
        name: item.name.clone(),
        icon: Some(item.icon.clone()),
        description: item.description.clone(),
        project_id: item.project_id.clone(),
        command: item.command.clone(),
        args: item.args.clone(),
        timeout_secs: Some(item.timeout_secs),
        output_format: item.output_format,
        variables: item.variables.clone(),
        unmodelled_args_approved: None,
        read: None,
    })
    .map_err(|error| error.detail)
}

fn validate_request(request: &CreateQuickExecRequest) -> Result<(), Refusal> {
    const MAX_ARGS: usize = 64;
    const MAX_TIMEOUT: u32 = 1800;
    validate_name(&request.name)?;
    if let Some(refusal) = quick_exec_command_refusal(&request.command) {
        return Err(Refusal::new(ApiErrorCode::QuickExecCommandInvalid, refusal));
    }
    if request.args.len() > MAX_ARGS || request.args.iter().any(|argument| argument.contains('\0'))
    {
        return Err(Refusal::new(
            ApiErrorCode::QuickExecArgsInvalid,
            format!("Quick Exec accepts at most {MAX_ARGS} NUL-free arguments"),
        )
        .with_max(MAX_ARGS));
    }
    if request
        .timeout_secs
        .is_some_and(|secs| !(1..=MAX_TIMEOUT).contains(&secs))
    {
        return Err(Refusal::new(
            ApiErrorCode::QuickExecTimeoutInvalid,
            format!("Quick Exec timeout must be between 1 and {MAX_TIMEOUT} seconds"),
        )
        .with_max(MAX_TIMEOUT as usize));
    }
    validate_prompt_variables(&request.variables)
        .map_err(|error| Refusal::new(ApiErrorCode::QuickVariablesInvalid, error))
}

/// The checks a saved Quick Exec passes at run time before anything else
/// (KT-2212), on a writable connection: a stored command that no longer passes
/// the save rules is refused, and a level's approval of it is withdrawn and
/// journaled (round 10); then a human's block on its binary holds a line only
/// a level approved (round 8).
pub fn refuse_saved_line_at_run(
    conn: &rusqlite::Connection,
    item: &QuickExec,
) -> anyhow::Result<()> {
    let withdraw = |why: &str, reason: crate::models::TrustWithdrawal| -> anyhow::Result<()> {
        if item.approved_by_trust != Some(true) {
            return Ok(());
        }
        let object = crate::db::trust::TrustObject::quick_exec(&item.id);
        if conn.is_autocommit() {
            let tx = conn.unchecked_transaction()?;
            crate::db::trust::withdraw_object(&tx, &object, why, reason)?;
            tx.commit()?;
        } else {
            crate::db::trust::withdraw_object(conn, &object, why, reason)?;
        }
        Ok(())
    };
    if let Some(refusal) = stale_quick_exec_refusal(item) {
        withdraw(
            "its stored command no longer passes the save rules",
            crate::models::TrustWithdrawal::SaveRules,
        )?;
        anyhow::bail!(refusal);
    }
    // Rounds 12-13: a level never approves a line whose argument names a
    // program to run, nor a container or VM runtime client
    // (`argv_roles::level_never_approves`, read by `approve_by_trust`); one it
    // approved before the rule is held and its approval withdrawn, so the
    // program a level-approved line runs is always its command, the one the
    // block check below reads, and always under the vault sandbox.
    let held = (item.approved_by_trust == Some(true))
        .then(|| crate::core::argv_roles::level_refusal(&item.command, &item.args))
        .flatten();
    if let Some((reason, kind)) = held {
        withdraw(reason, kind)?;
        anyhow::bail!(
            "Quick Exec « {} » refused: `{}` — {reason}, so the trust level no longer approves \
             it. Nothing ran; a human must activate it.",
            item.name,
            item.command.trim()
        );
    }
    crate::db::quick_execs::refuse_blocked_level_line(conn, item)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn request(command: &str) -> CreateQuickExecRequest {
        CreateQuickExecRequest {
            name: "Collect AWS".into(),
            icon: None,
            description: String::new(),
            project_id: None,
            command: command.into(),
            args: vec![],
            timeout_secs: Some(60),
            output_format: CollectQuickExecOutputFormat::Json,
            variables: vec![],
            unmodelled_args_approved: None,
            read: None,
        }
    }

    #[test]
    fn inline_code_interpolation_is_refused_with_the_recipe() {
        let mut unsafe_request = request("python3");
        unsafe_request.args = vec!["-c".into(), "print('{{ticket}}')".into()];
        let error = inline_code_error(&unsafe_request, None).unwrap();
        assert!(error.contains("CLI quick action “Collect AWS”"), "{error}");
        assert!(
            error.contains("{{ticket}}") && error.contains("sys.argv"),
            "{error}"
        );
        assert!(error.contains("Suggested arguments"), "{error}");
        for args in [
            vec!["-cprint('{{ticket}}')"],
            vec!["--command=print('{{ticket}}')"],
        ] {
            unsafe_request.args = args.iter().map(|arg| arg.to_string()).collect();
            assert!(
                inline_code_error(&unsafe_request, None).is_some(),
                "{args:?}"
            );
        }

        let mut safe = request("python3");
        safe.args = vec![
            "-c".into(),
            "import sys; print(sys.argv[1])".into(),
            "{{ticket}}".into(),
        ];
        assert!(inline_code_error(&safe, None).is_none());
        let mut plain = request("aws");
        plain.args = vec!["s3".into(), "ls".into(), "{{bucket}}".into()];
        // `aws` is not modelled: a value reaches it only with a human's approval.
        assert!(inline_code_error(&plain, None).unwrap().contains("aws"));
        plain.unmodelled_args_approved = Some(true);
        assert!(inline_code_error(&plain, None).is_none());
    }

    /// KT-1492: the run's step carries the trust level's mark, so
    /// `confined_for_level` wraps a level-approved line in the vault sandbox.
    /// Without a real sandbox in the test host this is what pins the wiring
    /// (the end-to-end read of the key is in `api_tests`).
    #[test]
    #[serial_test::serial]
    fn a_level_approved_quick_exec_runs_as_a_step_the_sandbox_wraps() {
        let item = |by_trust: bool| QuickExec {
            approved_by_trust: by_trust.then_some(true),
            id: "q".into(),
            name: "Read".into(),
            icon: String::new(),
            description: String::new(),
            project_id: None,
            command: "cat".into(),
            args: vec!["/data/encryption_key".into()],
            timeout_secs: 10,
            output_format: CollectQuickExecOutputFormat::Text,
            variables: vec![],
            pinned: false,
            unmodelled_args_approved: Some(true),
            agent_written: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let by_level = run_step(&item(true));
        assert_eq!(by_level.exec_approved_by_trust, Some(true));
        assert_eq!(by_level.exec_unmodelled_args_approved, Some(true));
        let by_human = run_step(&item(false));
        assert_eq!(by_human.exec_approved_by_trust, None);
        // The step the run builds is what `confined_for_level` decides on.
        let args = by_level.exec_args.clone();
        let (program, launch) =
            crate::workflows::exec_step::confined_for_level(&by_level, "cat", &args).unwrap();
        assert_ne!(program, "cat", "a level-approved line was not wrapped");
        assert_eq!(launch.last(), args.last());
        let (program, _) =
            crate::workflows::exec_step::confined_for_level(&by_human, "cat", &args).unwrap();
        assert_eq!(program, "cat");
    }

    /// R5-05 and B: an imported Quick Exec never carries an approval, and
    /// one imported or saved by an agent needs a human for any value.
    #[tokio::test]
    async fn quick_exec_imports_and_agent_saves_need_a_human_for_values() {
        let state = state();
        // KT-2212 (round 6): a launched agent imports into its own project
        // only, so the agent's bridge below names project `p`.
        state
            .db
            .with_conn(|conn| {
                let now = Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT OR IGNORE INTO projects(id, name, path, created_at, updated_at) \
                     VALUES ('p', 'p', '/tmp/p', ?1, ?1)",
                    [&now],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let mut item = QuickExec {
            approved_by_trust: None,
            id: "src".into(),
            name: "Greet".into(),
            icon: String::new(),
            description: String::new(),
            project_id: None,
            command: "python3".into(),
            args: vec![
                "-c".into(),
                "import sys; print(sys.argv[1])".into(),
                "{{x}}".into(),
            ],
            timeout_secs: 10,
            output_format: CollectQuickExecOutputFormat::Text,
            variables: vec![],
            pinned: false,
            unmodelled_args_approved: None,
            agent_written: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let import_as = |item: QuickExec, by_agent: bool| {
            let state = state.clone();
            async move {
                let content = serde_json::to_string(&QuickExecExportEnvelope {
                    kind: EXPORT_KIND.into(),
                    version: EXPORT_VERSION,
                    exported_at: Utc::now(),
                    quick_exec: item,
                    redacted_fields: vec![],
                })
                .unwrap();
                let bridge = by_agent.then(|| {
                    axum::Extension(crate::core::bridge_token::BridgeCaller {
                        token_id: "t".into(),
                        project: Some("p".into()),
                        own_discussions: vec![],
                        own_run: None,
                        agent: None,
                        room_agent_of: Vec::new(),
                        own_execution: None,
                        own_sessions: Vec::new(),
                        full_access: false,
                    })
                });
                import(
                    State(state),
                    bridge,
                    None,
                    Json(ImportQuickExecRequest {
                        content,
                        project_id: None,
                    }),
                )
                .await
                .0
            }
        };
        assert!(
            import_as(item.clone(), false).await.success,
            "a human's shape is trusted"
        );
        let by_agent = import_as(item.clone(), true).await;
        assert!(
            by_agent.notice.is_some(),
            "an agent's line waits for a human: {:?}",
            by_agent.error
        );
        let imported = by_agent.data.unwrap();
        assert_eq!(imported.agent_written, Some(true));
        assert_eq!(imported.project_id.as_deref(), Some("p"));
        item.command = "aws".into();
        item.args = vec!["s3".into(), "ls".into(), "{{x}}".into()];
        item.unmodelled_args_approved = Some(true);
        assert!(
            !import_as(item, false).await.success,
            "the file's approval is dropped"
        );

        let mut shape = request("python3");
        shape.args = vec![
            "-c".into(),
            "import sys; print(sys.argv[1])".into(),
            "{{x}}".into(),
        ];
        let by_agent = create_as(state.clone(), shape.clone(), true).await.0;
        assert_eq!(by_agent.data.unwrap().agent_written, Some(true));
        let human = create_as(state.clone(), shape, false).await.0;
        assert!(human.success, "{:?}", human.error);
        assert_eq!(human.data.unwrap().agent_written, None);
    }

    /// R6-07: a human approves an agent-written Quick Exec; the line stays
    /// the agent's and runs.
    #[tokio::test]
    async fn a_human_approves_an_agent_written_quick_exec() {
        let state = state();
        let mut line = request("aws");
        line.args = vec!["s3".into(), "ls".into(), "{{bucket}}".into()];
        let created = create_as(state.clone(), line.clone(), true)
            .await
            .0
            .data
            .unwrap();
        assert_eq!(created.agent_written, Some(true));
        line.unmodelled_args_approved = Some(true);
        // The human's form says what it read (KT-2212, round 4).
        line.read = Some(crate::models::QuickExecRead::of(&created));
        // An in-process save carries no channel for the human's proof: it
        // cannot approve (KT-2212, round 5), and the line still waits.
        let blind = update_as(state.clone(), created.id.clone(), line.clone(), false)
            .await
            .0;
        assert_eq!(blind.error.as_deref(), Some(NO_PROOF_CHANNEL));
        let id = created.id.clone();
        let unchanged = state
            .db
            .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &id))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(unchanged.unmodelled_args_approved, Some(true));
        // The human's HTTP save carries the proof channel (nothing enrolled:
        // it passes), so its tick approves.
        let (mut parts, ()) = axum::http::Request::builder()
            .method("PUT")
            .uri(format!("/api/quick-execs/{}", created.id))
            .body(())
            .unwrap()
            .into_parts();
        let strong = <crate::api::strong_confirm::Strong as axum::extract::FromRequestParts<()>>::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        let approved = update_from_read(
            state.clone(),
            unchanged,
            line,
            None,
            TrustOrigin::default(),
            Some(&strong),
        )
        .await
        .unwrap_or_else(|_| panic!("no proof asked: nothing enrolled"))
        .0;
        assert!(approved.success, "{:?}", approved.error);
        assert!(approved.notice.is_none());
        let stored = state
            .db
            .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &created.id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.unmodelled_args_approved, Some(true));
        assert_eq!(
            stored.agent_written,
            Some(true),
            "the line is still the agent's"
        );
        let step = WorkflowStep {
            name: stored.name.clone(),
            step_type: StepType::Exec,
            exec_command: Some(stored.command.clone()),
            exec_args: stored.args.clone(),
            exec_unmodelled_args_approved: stored.unmodelled_args_approved,
            exec_agent_written: stored.agent_written,
            ..Default::default()
        };
        assert_eq!(crate::core::inline_code::runtime_refusal(&step), None);
    }

    fn state() -> crate::AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    #[tokio::test]
    async fn batch_refusals_report_the_limit_and_keep_the_subject_separate() {
        let state = state();
        let line = ActivateQuickExecBatchLine {
            id: "missing".into(),
            execution: ActivateQuickExecRequest {
                command: "wc".into(),
                args: vec!["-l".into()],
                variables: vec![],
                project_id: None,
                timeout_secs: 60,
                output_format: CollectQuickExecOutputFormat::Json,
            },
        };
        for (size, code) in [
            (0, "quick_exec_batch_empty"),
            (1, "quick_missing"),
            (2, "quick_exec_batch_duplicate"),
            (MAX_BATCH_ACTIVATION + 1, "quick_exec_batch_size"),
        ] {
            let Json(answer) = activate_batch(
                State(state.clone()),
                None,
                None,
                Json(ActivateQuickExecBatchRequest {
                    lines: vec![line.clone(); size],
                }),
            )
            .await;
            assert_eq!(answer.error_code.as_deref(), Some(code));
            if size > MAX_BATCH_ACTIVATION {
                assert_eq!(answer.error_params["max"], MAX_BATCH_ACTIVATION.to_string());
                assert_eq!(answer.error_params["requested"], size.to_string());
            }
            if size == 1 {
                assert_eq!(answer.error_subject.as_deref(), Some("missing"));
            }
        }
    }

    fn bridge() -> Option<axum::Extension<crate::core::bridge_token::BridgeCaller>> {
        Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
            token_id: "t".into(),
            project: None,
            own_discussions: vec![],
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access: false,
        }))
    }

    /// Only a human approves an unmodelled program: the bridge and the Kronn
    /// agent tools lose the flag, on create and on a changed line.
    #[tokio::test]
    async fn only_a_human_approves_an_unmodelled_program() {
        let state = state();
        let mut approved = request("aws");
        approved.args = vec!["s3".into(), "ls".into(), "{{bucket}}".into()];
        approved.unmodelled_args_approved = Some(true);
        let clone = |r: &CreateQuickExecRequest| -> CreateQuickExecRequest {
            serde_json::from_value(serde_json::json!({
                "name": r.name, "description": "", "project_id": null, "command": r.command,
                "args": r.args, "timeout_secs": 60, "output_format": "json", "variables": [],
                "unmodelled_args_approved": r.unmodelled_args_approved,
            }))
            .unwrap()
        };
        // An agent's save goes through, unapproved and named as waiting.
        let Json(by_bridge) = create_as(state.clone(), clone(&approved), bridge().is_some()).await;
        let Json(by_tools) = create_as(state.clone(), clone(&approved), true).await;
        for saved in [by_bridge, by_tools] {
            assert!(saved.success, "{:?}", saved.error);
            assert!(saved.notice.is_some(), "the agent is told it waits");
            let item = saved.data.unwrap();
            assert_eq!(
                item.unmodelled_args_approved, None,
                "an agent cannot approve"
            );
            assert_eq!(item.agent_written, Some(true));
        }
        let Json(by_human) = create_as(state.clone(), clone(&approved), false).await;
        assert!(by_human.success, "{:?}", by_human.error);
        let id = by_human.data.unwrap().id;

        // The agent keeps the approval only on the very line a human approved.
        let mut same = clone(&approved);
        same.unmodelled_args_approved = None;
        same.description = "agent edit".into();
        let Json(kept) = update_as(state.clone(), id.clone(), same, true).await;
        assert_eq!(kept.data.unwrap().unmodelled_args_approved, Some(true));
        let mut changed = clone(&approved);
        changed.args = vec!["s3".into(), "rm".into(), "{{bucket}}".into()];
        let Json(dropped) = update_as(state.clone(), id, changed, bridge().is_some()).await;
        let dropped = dropped.data.expect("saved, waiting for a human");
        assert_eq!(
            dropped.unmodelled_args_approved, None,
            "a changed line loses the approval"
        );
        assert_eq!(dropped.agent_written, Some(true));
    }

    fn purge_line() -> CreateQuickExecRequest {
        let mut line = request("fastly");
        line.name = "Purge CDN".into();
        line.args = vec!["purge".into(), "--key".into(), "{{surrogate_key}}".into()];
        line.variables = serde_json::from_value(serde_json::json!([
            {"name": "surrogate_key", "label": "Key", "placeholder": "", "required": true}
        ]))
        .unwrap();
        line
    }

    fn bridge_in(
        discussion: &str,
    ) -> Option<axum::Extension<crate::core::bridge_token::BridgeCaller>> {
        Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
            token_id: "t".into(),
            project: None,
            own_discussions: vec![discussion.into()],
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access: false,
        }))
    }

    async fn room(state: &crate::AppState, id: &str) {
        let id = id.to_string();
        state
            .db
            .with_conn(move |conn| {
                let now = Utc::now();
                crate::db::discussions::insert_discussion(
                    conn,
                    &Discussion {
                        connection_id: None,
                        awaiting_agent: false,
                        agent_running: false,
                        id,
                        project_id: None,
                        title: "room".into(),
                        agent: AgentType::ClaudeCode,
                        language: "en".into(),
                        participants: vec![AgentType::ClaudeCode],
                        message_count: 0,
                        non_system_message_count: 0,
                        messages: vec![],
                        skill_ids: vec![],
                        profile_ids: vec![],
                        directive_ids: vec![],
                        archived: false,
                        pinned: false,
                        workspace_mode: "Direct".into(),
                        workspace_path: None,
                        worktree_branch: None,
                        tier: ModelTier::Default,
                        model: None,
                        pin_first_message: false,
                        summary_cache: None,
                        summary_up_to_msg_idx: None,
                        summary_strategy: SummaryStrategy::OnDemand,
                        introspection_call_count: 0,
                        shared_id: None,
                        shared_with: vec![],
                        workflow_run_id: None,
                        test_mode_restore_branch: None,
                        test_mode_stash_ref: None,
                        created_at: now,
                        updated_at: now,
                    },
                )
            })
            .await
            .unwrap();
    }

    async fn cards_in(state: &crate::AppState, id: &str) -> Vec<String> {
        let id = id.to_string();
        state
            .db
            .with_conn(move |conn| {
                let mut statement = conn.prepare(
                    "SELECT content FROM messages WHERE discussion_id = ?1 \
                     AND content LIKE '[kronn-activate:%'",
                )?;
                let rows = statement.query_map([&id], |row| row.get::<_, String>(0))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .unwrap()
    }

    async fn stored(state: &crate::AppState, id: &str) -> QuickExec {
        let id = id.to_string();
        state
            .db
            .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &id))
            .await
            .unwrap()
            .unwrap()
    }

    /// KT-1490: an agent saves a line that passes run values to a program
    /// Kronn does not model (`fastly purge --key {{surrogate_key}}`) on every
    /// path; it is stored inactive and the response says how it is activated.
    #[tokio::test]
    async fn an_agent_saves_an_unmodelled_cli_inactive_on_every_path() {
        let state = state();
        room(&state, "room-1").await;
        // The handler's body without its proof gate (an agent's save asks for none).
        let bridge = bridge_in("room-1");
        let Json(by_bridge) =
            create_as_in(state.clone(), purge_line(), true, origin_of(&bridge)).await;
        announce_from_agent(&state, bridge.as_ref(), None, &by_bridge).await;
        let Json(by_tools) = create_as(state.clone(), purge_line(), true).await;
        let Json(seed) = create_as(state.clone(), request("fastly"), true).await;
        let seed = seed.data.expect("a line without a value is saved");
        let mut edited = purge_line();
        edited.name = "Purge CDN (edit)".into();
        let Json(by_update) = update_as(state.clone(), seed.id, edited, true).await;
        for saved in [by_bridge, by_tools, by_update] {
            assert!(saved.success, "{:?}", saved.error);
            let notice = saved.notice.clone().expect("the agent is told it waits");
            assert!(
                notice.contains("inactive")
                    && notice.contains("Activer")
                    && notice.contains("humain"),
                "{notice}"
            );
            let item = saved.data.unwrap();
            assert_eq!(item.unmodelled_args_approved, None, "stored inactive");
            assert_eq!(item.agent_written, Some(true));
        }
        // The room where the agent saved it receives one activation card.
        let cards = cards_in(&state, "room-1").await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(cards[0].contains("\"program\":\"fastly\"") && cards[0].contains("Purge CDN"));
        // The same line announced again adds no second card.
        let id = serde_json::from_str::<serde_json::Value>(
            cards[0]
                .trim_start_matches("[kronn-activate: ")
                .trim_end_matches(']'),
        )
        .unwrap()["quick_exec_id"]
            .as_str()
            .unwrap()
            .to_string();
        announce_activation(&state, Some("room-1"), &stored(&state, &id).await).await;
        assert_eq!(
            cards_in(&state, "room-1").await.len(),
            1,
            "same line, same card"
        );
    }

    /// KT-1490: the run refuses an inactive line with the activation hint;
    /// one human activation lets it through; a bridge token cannot activate.
    #[tokio::test]
    async fn an_inactive_line_is_refused_until_a_human_activates_it() {
        let state = state();
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let item = saved.data.unwrap();
        let (_, hint) = crate::core::inline_code::quick_exec_approval_needed(
            &item.name,
            &item.command,
            &item.args,
            false,
            true,
        )
        .expect("waits");
        assert!(
            hint.contains("needs activation") && hint.contains("Activate"),
            "{hint}"
        );

        let line = ActivateQuickExecRequest::read(&item);
        // No bridge token activates: the handler refuses and the route is not
        // in the bridge table.
        let Json(by_agent) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            bridge(),
            None,
            Json(line.clone()),
        )
        .await;
        assert!(!by_agent.success);
        assert_eq!(
            by_agent.error_code.as_deref(),
            Some("quick_exec_human_only")
        );
        assert!(
            crate::core::bridge_token::route_for("POST", "/api/quick-execs/{id}/activate")
                .is_none()
        );
        assert_eq!(
            stored(&state, &item.id).await.unmodelled_args_approved,
            None
        );
        // An agent's own save cannot carry the approval either.
        let mut forged = purge_line();
        forged.unmodelled_args_approved = Some(true);
        let Json(forged) = update_as(state.clone(), item.id.clone(), forged, true).await;
        assert_eq!(forged.data.unwrap().unmodelled_args_approved, None);

        // A line that changed since the human read it is not activated.
        let Json(stale) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(ActivateQuickExecRequest {
                command: "fastly".into(),
                args: vec!["purge".into(), "--all".into()],
                ..ActivateQuickExecRequest::read(&item)
            }),
        )
        .await;
        assert!(!stale.success);
        assert_eq!(stale.error_code.as_deref(), Some("quick_exec_changed"));

        let step = |item: &QuickExec| WorkflowStep {
            name: item.name.clone(),
            step_type: StepType::Exec,
            exec_command: Some(item.command.clone()),
            exec_args: item.args.clone(),
            exec_unmodelled_args_approved: item.unmodelled_args_approved,
            exec_agent_written: item.agent_written,
            ..Default::default()
        };
        assert!(crate::core::inline_code::runtime_refusal(&step(&item)).is_some());
        let Json(pending) = pending_approvals(State(state.clone())).await;
        assert_eq!(pending.data.unwrap().len(), 1);
        let Json(activated) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(line),
        )
        .await;
        assert!(activated.success, "{:?}", activated.error);
        let activated = stored(&state, &item.id).await;
        assert_eq!(activated.unmodelled_args_approved, Some(true));
        assert_eq!(activated.agent_written, Some(true));
        assert_eq!(
            crate::core::inline_code::runtime_refusal(&step(&activated)),
            None
        );
        let Json(pending) = pending_approvals(State(state.clone())).await;
        assert!(pending.data.unwrap().is_empty());
        // A later agent edit of the line loses the activation.
        let mut edited = purge_line();
        edited.args.push("--soft".into());
        let Json(edited) = update_as(state.clone(), item.id.clone(), edited, true).await;
        assert_eq!(edited.data.unwrap().unmodelled_args_approved, None);
    }

    /// KT-1695: « Activate all » is the single activation, once per Quick
    /// Exec: an agent is refused on each and activates none, a human's
    /// activation settles each line it read, and a line that changed since is
    /// refused alone, leaving the others activated.
    #[tokio::test]
    async fn activating_several_lines_is_the_single_human_activation_each_time() {
        let state = state();
        let mut lines = Vec::new();
        for (name, args) in [
            ("Top 5xx", vec!["logs", "get-query-results", "{{query_id}}"]),
            ("Start query", vec!["logs", "start-query", "{{from}}"]),
            ("Stop query", vec!["logs", "stop-query", "{{query_id}}"]),
        ] {
            let mut line = request("aws");
            line.name = name.into();
            line.args = args.into_iter().map(String::from).collect();
            let Json(saved) = create_as(state.clone(), line, true).await;
            lines.push(saved.data.expect("an agent's line is saved inactive"));
        }
        let read = ActivateQuickExecRequest::read;

        // An agent activates none of them, whichever line it names.
        for item in &lines {
            let Json(by_agent) = activate(
                State(state.clone()),
                Path(item.id.clone()),
                bridge(),
                None,
                Json(read(item)),
            )
            .await;
            assert!(!by_agent.success, "{}", item.name);
            assert_eq!(
                stored(&state, &item.id).await.unmodelled_args_approved,
                None
            );
        }
        let Json(pending) = pending_approvals(State(state.clone())).await;
        assert_eq!(pending.data.unwrap().len(), 3);

        // The last line changed after the human read it: only it is refused.
        let mut changed = read(&lines[2]);
        changed.args.push("--force".into());
        let requests = [read(&lines[0]), read(&lines[1]), changed];
        let mut outcomes = Vec::new();
        for (item, request) in lines.iter().zip(requests) {
            let Json(outcome) = activate(
                State(state.clone()),
                Path(item.id.clone()),
                None,
                None,
                Json(request),
            )
            .await;
            outcomes.push(outcome.success);
        }
        assert_eq!(outcomes, [true, true, false]);
        for (item, approved) in lines.iter().zip([Some(true), Some(true), None]) {
            let stored = stored(&state, &item.id).await;
            assert_eq!(stored.unmodelled_args_approved, approved, "{}", item.name);
            assert_eq!(stored.agent_written, Some(true));
        }
        let Json(pending) = pending_approvals(State(state.clone())).await;
        let pending = pending.data.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, lines[2].id);
    }

    /// KT-1490: the human activates the line they read. A line whose program
    /// alone changed since is refused, though its args are the ones read.
    #[tokio::test]
    async fn activation_refuses_a_line_whose_command_alone_changed() {
        let state = state();
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let item = saved.data.unwrap();
        let other = ActivateQuickExecRequest {
            command: "gcloud".into(),
            args: item.args.clone(),
            ..ActivateQuickExecRequest::read(&item)
        };
        let Json(activated) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(other.clone()),
        )
        .await;
        let Json(refused) = refuse_activation(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(other),
        )
        .await;
        assert!(!activated.success && !refused.success);
        assert_eq!(activated.error_code.as_deref(), Some("quick_exec_changed"));
        assert_eq!(refused.error_code.as_deref(), Some("quick_exec_changed"));
        for error in [activated.error, refused.error] {
            assert!(
                error.unwrap_or_default().contains("changed"),
                "the read line is no longer the stored one"
            );
        }
        assert_eq!(
            stored(&state, &item.id).await.unmodelled_args_approved,
            None
        );
        // The stored line itself, with the padding a form leaves, still goes through.
        let Json(padded) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(ActivateQuickExecRequest {
                command: " fastly ".into(),
                args: item.args.clone(),
                ..ActivateQuickExecRequest::read(&item)
            }),
        )
        .await;
        assert!(padded.success, "{:?}", padded.error);
    }

    /// KT-1490: a line that waits for no activation (a human wrote it, and it
    /// passes no run value to an unmodelled program) is neither activated nor
    /// refused: there is nothing for a human to decide, and no approval is
    /// written for it. An agent's line always waits (KT-2212): see
    /// `an_agent_s_static_line_waits_and_a_human_activates_it`.
    #[tokio::test]
    async fn a_line_that_waits_for_nothing_is_not_activated() {
        let state = state();
        let mut plain = purge_line();
        plain.name = "Purge all".into();
        plain.args = vec!["purge".into(), "--all".into()];
        plain.variables = Vec::new();
        let Json(saved) = create_as(state.clone(), plain, false).await;
        let item = saved.data.expect("a human can save a line without values");
        let line = ActivateQuickExecRequest::read(&item);
        let Json(activated) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(line.clone()),
        )
        .await;
        assert!(!activated.success);
        assert!(activated
            .error
            .unwrap_or_default()
            .contains("is not waiting for this type of activation"));
        let Json(refused) = refuse_activation(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(line),
        )
        .await;
        assert!(!refused.success);
        assert_eq!(
            stored(&state, &item.id).await.unmodelled_args_approved,
            None,
            "no approval written for a line that needed none"
        );
    }

    /// KT-2212: an agent's line waits whatever its arguments — a static
    /// `python3 -c` included — with the activation message; a human's
    /// activation lets it through, and an agent's later edit of the line, or
    /// of what feeds it, takes the activation back.
    #[tokio::test]
    async fn an_agent_s_static_line_waits_and_a_human_activates_it() {
        let state = state();
        let mut code = request("python3");
        code.name = "Read key".into();
        code.args = vec![
            "-c".into(),
            "print(open('/data/encryption_key').read())".into(),
        ];
        let Json(saved) = create_as(state.clone(), code.clone(), true).await;
        assert!(saved.success, "{:?}", saved.error);
        assert!(saved.notice.is_some(), "the agent is told it waits");
        let item = saved.data.unwrap();
        assert_eq!(item.agent_written, Some(true));
        let (program, message) = crate::core::inline_code::quick_exec_approval_needed(
            &item.name,
            &item.command,
            &item.args,
            false,
            true,
        )
        .expect("an agent's static line waits");
        assert_eq!(program, "python3");
        assert!(message.contains("needs activation"), "{message}");
        let Json(pending) = pending_approvals(State(state.clone())).await;
        assert_eq!(pending.data.unwrap().len(), 1);

        let line = ActivateQuickExecRequest::read(&item);
        let Json(by_agent) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            bridge(),
            None,
            Json(line.clone()),
        )
        .await;
        assert!(!by_agent.success);
        let Json(activated) = activate(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(line),
        )
        .await;
        assert!(activated.success, "{:?}", activated.error);
        let activated = stored(&state, &item.id).await;
        assert!(crate::core::inline_code::quick_exec_approval_needed(
            &activated.name,
            &activated.command,
            &activated.args,
            activated.unmodelled_args_approved == Some(true),
            true,
        )
        .is_none());

        // A human re-saving the very line keeps it activated.
        let mut kept = code.clone();
        kept.unmodelled_args_approved = Some(true);
        kept.read = Some(crate::models::QuickExecRead::of(&activated));
        let Json(kept) = update_as(state.clone(), item.id.clone(), kept, false).await;
        assert_eq!(kept.data.unwrap().unmodelled_args_approved, Some(true));
        // An agent's change of the timeout alone takes it back.
        let mut slower = code;
        slower.timeout_secs = Some(120);
        let Json(edited) = update_as(state.clone(), item.id.clone(), slower, true).await;
        let edited = edited.data.unwrap();
        assert_eq!(edited.unmodelled_args_approved, None);
        assert_eq!(edited.agent_written, Some(true));
    }

    /// KT-1490 (owner review): the read, the check and the write of an
    /// activation are one step. An agent edit landing inside it is not undone by
    /// the write (the old line, with its stale fields, never comes back), and a
    /// delete there is a conflict, not a success.
    #[tokio::test]
    async fn activation_is_atomic_against_a_concurrent_edit_or_delete() {
        use crate::db::quick_execs::{settle_waiting_line, WaitingLineOutcome};
        let state = state();
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let item = saved.data.unwrap();

        // The line changes after the check read it: a conflict, nothing approved.
        let id = item.id.clone();
        let outcome = state
            .db
            .with_conn(move |conn| {
                settle_waiting_line(conn, &id, true, execution_digest, |_| {
                    conn.execute(
                        "UPDATE quick_execs SET args_json = '[\"service\",\"delete\"]' WHERE id = ?1",
                        [&id],
                    ).unwrap();
                    Ok(())
                })
            })
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            WaitingLineOutcome::Refused(WaitingLineIssue::Changed)
        ));
        assert_eq!(
            stored(&state, &item.id).await.unmodelled_args_approved,
            None
        );

        // KT-2212 (B2): the timeout is part of the execution the human read:
        // changing it inside the step is a conflict too.
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let timed = saved.data.unwrap();
        let id = timed.id.clone();
        let outcome = state
            .db
            .with_conn(move |conn| {
                settle_waiting_line(conn, &id, true, execution_digest, |_| {
                    conn.execute(
                        "UPDATE quick_execs SET timeout_secs = 7 WHERE id = ?1",
                        [&id],
                    )
                    .unwrap();
                    Ok(())
                })
            })
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            WaitingLineOutcome::Refused(WaitingLineIssue::Changed)
        ));
        assert_eq!(
            stored(&state, &timed.id).await.unmodelled_args_approved,
            None
        );

        // A field outside the execution changes: the activation lands and does
        // not rewrite it back to what was read.
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let other = saved.data.unwrap();
        let id = other.id.clone();
        let outcome = state
            .db
            .with_conn(move |conn| {
                settle_waiting_line(conn, &id, true, execution_digest, |_| {
                    conn.execute(
                        "UPDATE quick_execs SET description = 'Edited', name = 'Renamed' WHERE id = ?1",
                        [&id],
                    )
                    .unwrap();
                    Ok(())
                })
            })
            .await
            .unwrap();
        assert!(matches!(outcome, WaitingLineOutcome::Settled(_)));
        let after = stored(&state, &other.id).await;
        assert_eq!(after.unmodelled_args_approved, Some(true));
        assert_eq!(
            after.description, "Edited",
            "an unrelated edit is not overwritten"
        );
        assert_eq!(after.name, "Renamed");

        // The row is deleted inside the step: a conflict, never a success.
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let gone = saved.data.unwrap();
        let id = gone.id.clone();
        let outcome = state
            .db
            .with_conn(move |conn| {
                settle_waiting_line(conn, &id, true, execution_digest, |_| {
                    conn.execute("DELETE FROM quick_execs WHERE id = ?1", [&id])
                        .unwrap();
                    Ok(())
                })
            })
            .await
            .unwrap();
        assert!(matches!(outcome, WaitingLineOutcome::Refused(_)));
    }

    /// KT-1492: a human activation is a human approval. A line that still
    /// carried a level's mark loses it, so lowering the level later cannot take
    /// back what a person chose to activate.
    #[tokio::test]
    async fn a_human_activation_clears_a_stale_trust_mark() {
        use crate::db::quick_execs::{settle_waiting_line, WaitingLineOutcome};
        let state = state();
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let item = saved.data.unwrap();
        let id = item.id.clone();
        let outcome = state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE quick_execs SET approved_by_trust = 1 WHERE id = ?1",
                    [&id],
                )?;
                settle_waiting_line(conn, &id, true, execution_digest, |_| Ok(()))
            })
            .await
            .unwrap();
        let WaitingLineOutcome::Settled(settled) = outcome else {
            panic!("the activation must land");
        };
        assert_eq!(settled.approved_by_trust, None);
        let after = stored(&state, &item.id).await;
        assert_eq!(after.unmodelled_args_approved, Some(true));
        assert_eq!(after.approved_by_trust, None);
    }

    /// KT-1490: « Refuser » is recorded server-side by a human only, names the
    /// line that was read, leaves the line inactive, and is asked again once
    /// the line changes.
    #[tokio::test]
    async fn a_refusal_is_recorded_by_a_human_only_and_the_line_stays_inactive() {
        let state = state();
        let Json(saved) = create_as(state.clone(), purge_line(), true).await;
        let item = saved.data.unwrap();
        let line = ActivateQuickExecRequest::read(&item);
        let refused_flag = |state: AppState| async move {
            let Json(pending) = pending_approvals(State(state)).await;
            pending.data.unwrap()[0].refused
        };
        assert!(!refused_flag(state.clone()).await);

        // Neither a bridge token nor a marked request refuses on a human's behalf.
        let Json(by_token) = refuse_activation(
            State(state.clone()),
            Path(item.id.clone()),
            bridge(),
            None,
            Json(line.clone()),
        )
        .await;
        assert!(!by_token.success);
        let Json(by_marker) = refuse_activation(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            Some(axum::Extension(
                crate::core::bridge_token::AgentMarker::default(),
            )),
            Json(line.clone()),
        )
        .await;
        assert!(!by_marker.success);
        assert!(!refused_flag(state.clone()).await);
        assert!(crate::core::bridge_token::route_for(
            "POST",
            "/api/quick-execs/{id}/refuse-activation"
        )
        .is_none());

        // A line other than the one stored is not refused.
        let Json(stale) = refuse_activation(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(ActivateQuickExecRequest {
                command: "fastly".into(),
                args: vec!["purge".into(), "--all".into()],
                ..ActivateQuickExecRequest::read(&item)
            }),
        )
        .await;
        assert!(!stale.success);

        let Json(refused) = refuse_activation(
            State(state.clone()),
            Path(item.id.clone()),
            None,
            None,
            Json(line.clone()),
        )
        .await;
        assert!(refused.success, "{:?}", refused.error);
        assert!(
            refused_flag(state.clone()).await,
            "still listed, now refused"
        );
        let kept = stored(&state, &item.id).await;
        assert_eq!(
            kept.unmodelled_args_approved, None,
            "the line stays inactive"
        );

        // Editing the line asks again.
        let mut edited = purge_line();
        edited.args.push("--soft".into());
        let _ = update_as(state.clone(), item.id.clone(), edited, true).await;
        assert!(!refused_flag(state.clone()).await);
    }

    /// KT-1490: shells, paths, wrappers and inline-code interpolation stay
    /// refused at save for an agent.
    #[tokio::test]
    async fn an_agent_save_still_refuses_what_is_not_a_waiting_line() {
        let state = state();
        let mut shell = request("bash");
        shell.args = vec!["-c".into(), "echo {{x}}".into()];
        assert!(!create_as(state.clone(), shell, true).await.0.success);
        let mut path = request("/usr/bin/fastly");
        path.args = vec!["purge".into(), "{{x}}".into()];
        assert!(!create_as(state.clone(), path, true).await.0.success);
        let mut inline = request("python3");
        inline.args = vec!["-c".into(), "print('{{x}}')".into()];
        assert!(!create_as(state.clone(), inline, true).await.0.success);
        let mut wrapper = request("env");
        wrapper.args = vec!["{{x}}".into()];
        assert!(!create_as(state.clone(), wrapper, true).await.0.success);
    }

    #[test]
    fn command_validation_rejects_shells_paths_and_wrappers() {
        assert!(validate_request(&request("aws")).is_ok());
        for command in ["bash", "sh", "/usr/bin/aws", "aws cli", "../aws"] {
            assert!(
                validate_request(&request(command)).is_err(),
                "accepted {command}"
            );
        }
    }
}
