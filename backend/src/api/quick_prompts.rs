use axum::{
    extract::{Path, State},
    Json,
};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use super::quick_save::{validate_name, Refusal};
use crate::models::*;
use crate::AppState;

async fn validate_connection_target(
    state: &AppState,
    agent: &AgentType,
    connection_id: Option<String>,
) -> Result<Option<String>, Refusal> {
    let Some(connection_id) = connection_id else {
        return if *agent == AgentType::Custom {
            Err(Refusal::new(
                ApiErrorCode::QuickConnectionInvalid,
                "A custom external API agent requires a connection",
            ))
        } else {
            Ok(None)
        };
    };
    let lookup_id = connection_id.clone();
    let connection = state
        .db
        .with_read_conn(move |conn| crate::db::external_api_connections::get(conn, &lookup_id))
        .await
        .map_err(|error| Refusal::new(ApiErrorCode::QuickSaveFailed, format!("DB error: {error}")))?
        .ok_or_else(|| {
            Refusal::new(
                ApiErrorCode::QuickConnectionInvalid,
                "External API connection not found",
            )
        })?;
    let target = crate::db::external_api_connections::target_for_connection(&connection);
    if target.agent_type != *agent {
        return Err(Refusal::new(
            ApiErrorCode::QuickConnectionInvalid,
            "The external API connection does not match the selected agent",
        ));
    }
    Ok(Some(connection_id))
}

/// GET /api/quick-prompts
pub async fn list(State(state): State<AppState>) -> Json<ApiResponse<Vec<QuickPrompt>>> {
    match state
        .db
        .with_conn(crate::db::quick_prompts::list_quick_prompts)
        .await
    {
        Ok(items) => Json(ApiResponse::ok(items)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// POST /api/quick-prompts
pub async fn create(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<CreateQuickPromptRequest>,
) -> Json<ApiResponse<QuickPrompt>> {
    let agent = crate::api::workflows::agent_label(&state, &bridge, &marker).await;
    create_as(state, req, agent).await
}

/// KT-1843 — a directive id names a directive: any other id (a skill's, a
/// typo) loads nothing at run time, without a word. Ids `kept` from the saved
/// Quick Prompt pass, so an edit elsewhere is not held by an older entry.
pub(crate) fn known_directives(ids: &[String], kept: &[String]) -> Result<(), String> {
    match ids
        .iter()
        .find(|id| !kept.contains(id) && crate::core::directives::get_directive(id).is_none())
    {
        Some(id) => Err(format!(
            "`{id}` is not a directive: `directive_ids` takes directive ids only"
        )),
        None => Ok(()),
    }
}

fn validate_prompt_save(
    req: &CreateQuickPromptRequest,
    existing: Option<&QuickPrompt>,
) -> Result<(), Refusal> {
    // An empty string on update keeps the stored field. Validate replacements only.
    if existing.is_none() || !req.name.is_empty() {
        validate_name(&req.name)?;
    }
    if (existing.is_none() || !req.prompt_template.is_empty())
        && req.prompt_template.trim().is_empty()
    {
        return Err(Refusal::new(
            ApiErrorCode::QuickPromptEmpty,
            "Prompt template cannot be empty",
        ));
    }
    validate_prompt_variables(&req.variables)
        .map_err(|e| Refusal::new(ApiErrorCode::QuickVariablesInvalid, e))?;
    crate::core::skill_versions::validate_pins(&req.skill_ids)
        .map_err(|e| Refusal::new(ApiErrorCode::QuickSkillsInvalid, e))?;
    known_directives(
        &req.directive_ids,
        existing.map_or(&[], |qp| qp.directive_ids.as_slice()),
    )
    .map_err(|e| Refusal::new(ApiErrorCode::QuickDirectivesInvalid, e))?;
    check_agent_settings_model(req.agent_settings.as_ref())
        .map_err(|e| Refusal::new(ApiErrorCode::QuickModelInvalid, e).with_max(MAX_MODEL_ID_CHARS))
}

/// [`create`] naming the creating agent, if any: a resource an agent creates
/// can shadow a shared `ref:` and so disable the workflows using it.
pub async fn create_as(
    state: AppState,
    req: CreateQuickPromptRequest,
    creator_agent: Option<String>,
) -> Json<ApiResponse<QuickPrompt>> {
    if let Err(error) = validate_prompt_save(&req, None) {
        return Json(error.response());
    }
    let agent = req.agent.unwrap_or(AgentType::ClaudeCode);
    let connection_id = match validate_connection_target(&state, &agent, req.connection_id).await {
        Ok(connection_id) => connection_id,
        Err(error) => return Json(error.response()),
    };
    let now = Utc::now();
    let qp = QuickPrompt {
        id: Uuid::new_v4().to_string(),
        name: req.name,
        icon: req.icon.unwrap_or_else(|| "⚡".into()),
        prompt_template: req.prompt_template,
        variables: req.variables,
        agent,
        connection_id,
        project_id: req.project_id,
        skill_ids: req.skill_ids,
        profile_ids: req.profile_ids,
        directive_ids: req.directive_ids,
        tier: req.tier,
        agent_settings: req.agent_settings,
        description: req.description,
        pinned: false,
        created_at: now,
        updated_at: now,
    };

    let q = qp.clone();
    match state
        .db
        .with_conn(move |conn| {
            crate::db::quick_prompts::insert_quick_prompt_invalidating(
                conn,
                &q,
                creator_agent.as_deref(),
            )?;
            Ok(())
        })
        .await
    {
        Ok(()) => Json(ApiResponse::ok(qp)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {e}"),
        )),
    }
}

/// PUT /api/quick-prompts/:id
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<CreateQuickPromptRequest>,
) -> Json<ApiResponse<QuickPrompt>> {
    let agent = crate::api::workflows::agent_label(&state, &bridge, &marker).await;
    update_as(state, id, req, agent).await
}

/// What a Quick Prompt makes an agent do when a workflow step runs it, and
/// what a `ref:` resolves it by.
fn quick_prompt_execution(qp: &QuickPrompt) -> serde_json::Value {
    serde_json::json!({
        // A new slug or scope can make a `ref:` resolve to this prompt instead.
        "slug": crate::core::repository_resources::ascii_slug(&qp.name),
        "prompt": qp.prompt_template,
        "variables": qp.variables,
        "agent": qp.agent,
        "connection": qp.connection_id,
        "project": qp.project_id,
        "skills": qp.skill_ids,
        "profiles": qp.profile_ids,
        "directives": qp.directive_ids,
        "tier": qp.tier,
        "agent_settings": qp.agent_settings,
    })
}

pub async fn update_as(
    state: AppState,
    id: String,
    req: CreateQuickPromptRequest,
    editor_agent: Option<String>,
) -> Json<ApiResponse<QuickPrompt>> {
    let qp_id = id.clone();
    let existing = match state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &qp_id))
        .await
    {
        Ok(Some(qp)) => qp,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickMissing,
                "Quick prompt not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickSaveFailed,
                format!("DB error: {e}"),
            ))
        }
    };
    if let Err(error) = validate_prompt_save(&req, Some(&existing)) {
        return Json(error.response());
    }
    let before = quick_prompt_execution(&existing);

    let agent = req.agent.unwrap_or(existing.agent.clone());
    let connection_id = match validate_connection_target(&state, &agent, req.connection_id).await {
        Ok(connection_id) => connection_id,
        Err(error) => return Json(error.response()),
    };
    let updated = QuickPrompt {
        id: existing.id,
        name: if req.name.is_empty() {
            existing.name
        } else {
            req.name
        },
        icon: req.icon.unwrap_or(existing.icon),
        prompt_template: if req.prompt_template.is_empty() {
            existing.prompt_template
        } else {
            req.prompt_template
        },
        variables: req.variables,
        agent,
        connection_id,
        project_id: req.project_id,
        skill_ids: req.skill_ids,
        profile_ids: req.profile_ids,
        directive_ids: req.directive_ids,
        tier: req.tier,
        agent_settings: req.agent_settings,
        // Description is always taken from the request, even if empty —
        // that's how the user clears it.
        description: req.description,
        pinned: existing.pinned,
        created_at: existing.created_at,
        updated_at: Utc::now(),
    };

    // An agent's change to what the prompt runs would execute under the
    // human's activation of every workflow using it (KT-1037).
    let disable_users = editor_agent.is_some() && before != quick_prompt_execution(&updated);
    let editor = if disable_users { editor_agent } else { None };
    let q = updated.clone();
    match state
        .db
        .with_conn(move |conn| {
            crate::db::quick_prompts::update_quick_prompt_invalidating(
                conn,
                &q,
                editor.as_deref(),
            )?;
            Ok(())
        })
        .await
    {
        Ok(()) => Json(ApiResponse::ok(updated)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {e}"),
        )),
    }
}

/// PATCH /api/quick-prompts/:id — favorite-only partial update.
///
/// This deliberately bypasses `update_quick_prompt`: pinning is library
/// metadata, not a new prompt revision, so it must not pollute version history.
pub async fn update_pinned(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateQuickFavoriteRequest>,
) -> Json<ApiResponse<QuickPrompt>> {
    let update_id = id.clone();
    match state
        .db
        .with_conn(move |conn| {
            if !crate::db::quick_prompts::update_quick_prompt_pinned(conn, &update_id, req.pinned)?
            {
                return Ok(None);
            }
            crate::db::quick_prompts::get_quick_prompt(conn, &update_id)
        })
        .await
    {
        Ok(Some(item)) => Json(ApiResponse::ok(item)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickMissing,
            "Quick prompt not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// DELETE /api/quick-prompts/:id
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    match state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::delete_quick_prompt(conn, &id))
        .await
    {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickDeleteFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/quick-prompts/:id/usage
///
/// How many workflow steps name it — said before a deletion is confirmed,
/// because those steps fail on their next run, not at deletion time.
pub async fn usage(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<u32>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::quick_prompts::count_workflow_step_usage(conn, &id))
        .await
    {
        Ok(count) => Json(ApiResponse::ok(count)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/quick-prompts/:id/history
///
/// 0.8.5 — returns the full version snapshot list for a QP, newest
/// first. Pre-0.8.5 QPs have no history (v1 is seeded by
/// `insert_quick_prompt` for new ones); the frontend handles the
/// empty case by showing "No version history yet".
pub async fn history(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::QuickPromptVersion>>> {
    match state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::list_quick_prompt_versions(conn, &id))
        .await
    {
        Ok(v) => Json(ApiResponse::ok(v)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// DELETE /api/quick-prompts/:id/versions/:version_index
///
/// 0.8.5 — remove an archived QP version from the history. The
/// CURRENT version (highest `version_index`) is refused — it's the
/// anchor for the live QP body. Discussions that referenced the
/// deleted version see their lineage cleared so the metrics aggregator
/// stops attributing those launches.
pub async fn delete_version(
    State(state): State<AppState>,
    Path((id, version_index)): Path<(String, u32)>,
) -> Json<ApiResponse<bool>> {
    match state
        .db
        .with_conn(move |conn| {
            crate::db::quick_prompts::delete_quick_prompt_version(conn, &id, version_index)
        })
        .await
    {
        Ok(b) => Json(ApiResponse::ok(b)),
        Err(error) => {
            let response = if let Some(current) =
                error.downcast_ref::<crate::db::quick_prompts::CurrentQuickPromptVersion>()
            {
                ApiResponse::err_coded(ApiErrorCode::QuickCurrentVersion, error.to_string())
                    .with_error_params([("version".into(), current.version.to_string())].into())
            } else {
                ApiResponse::err_coded(ApiErrorCode::QuickDeleteFailed, error.to_string())
            };
            Json(response)
        }
    }
}

/// GET /api/quick-prompts/:id/metrics
///
/// 0.8.5 — aggregated launch metrics per QP version (avg tokens, avg
/// duration_ms, avg cost_usd, launch count). One row per version that
/// has ≥ 1 launch with `originating_qp_version` set. Versions with
/// zero launches are NOT returned — the frontend pairs the metrics
/// rows against the full version list from `/history` and renders
/// "no runs yet" where appropriate.
pub async fn metrics(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::QuickPromptVersionMetrics>>> {
    match state
        .db
        .with_conn(move |conn| {
            crate::db::quick_prompts::list_quick_prompt_version_metrics(conn, &id)
        })
        .await
    {
        Ok(v) => Json(ApiResponse::ok(v)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

const QP_EXPORT_KIND: &str = "kronn.quick_prompt";
const QP_EXPORT_VERSION: u32 = 1;

/// GET /api/quick-prompts/:id/export
///
/// Returns a self-contained `QuickPromptExportEnvelope` JSON download.
/// Mirror of [`crate::api::workflows::export_workflow`] for QPs — same
/// envelope discipline (`kind` + `version` + `exported_at`).
pub async fn export_qp(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> axum::response::Response {
    axum::response::IntoResponse::into_response(quick_prompt_export_file(&state, id).await)
}

/// The file of [`export_qp`], with what its masks took out.
pub async fn quick_prompt_export_file(
    state: &AppState,
    id: String,
) -> Result<crate::api::export_file::ExportFile, axum::response::Response> {
    use crate::api::export_file::{failed, ExportFile};
    use axum::response::IntoResponse;

    let found = state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &id))
        .await
        .map_err(|e| failed(format!("DB error: {e}")))?;
    let Some(mut quick_prompt) = found else {
        return Err((axum::http::StatusCode::NOT_FOUND, "Quick prompt not found").into_response());
    };
    // A literal credential must not travel with a file meant to be shared.
    let mut originals = crate::core::export_keep::Originals::default();
    let mut redacted_fields = Vec::new();
    originals
        .mask_quick_prompt(&mut quick_prompt, &mut redacted_fields)
        .map_err(failed)?;
    let name = quick_prompt.name.clone();
    // The masked fields are listed beside the envelope, as in the other
    // exports; an import ignores them.
    #[derive(serde::Serialize)]
    struct Export {
        #[serde(flatten)]
        envelope: QuickPromptExportEnvelope,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        redacted_fields: Vec<crate::core::export_secrets::RedactedField>,
    }
    let envelope = Export {
        envelope: QuickPromptExportEnvelope {
            kind: QP_EXPORT_KIND.to_string(),
            version: QP_EXPORT_VERSION,
            exported_at: Utc::now(),
            quick_prompt,
        },
        redacted_fields,
    };
    ExportFile::of(&name, "kronn-qp.json", &envelope, originals)
}

/// POST /api/quick-prompts/import
///
/// Body: `ImportQuickPromptRequest { content, project_id }`. Mints a
/// fresh id + timestamps, attaches to `project_id` (or null), inserts.
pub async fn import_qp(
    State(state): State<AppState>,
    Json(req): Json<ImportQuickPromptRequest>,
) -> Json<ApiResponse<QuickPrompt>> {
    let envelope: QuickPromptExportEnvelope = match serde_json::from_str(&req.content) {
        Ok(env) => env,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickImportInvalid,
                format!("JSON invalide : {}", e),
            ))
        }
    };

    if envelope.kind != QP_EXPORT_KIND {
        return Json(ApiResponse::err_coded(ApiErrorCode::QuickImportInvalid, format!(
            "Type incorrect : attendu `{}`, reçu `{}`. Vérifiez que vous importez bien un Quick Prompt exporté depuis Kronn.",
            QP_EXPORT_KIND, envelope.kind
        )));
    }
    if envelope.version > QP_EXPORT_VERSION {
        return Json(ApiResponse::err_coded(ApiErrorCode::QuickImportInvalid, format!(
            "Version d'export non supportée ({} > {} max). Mettez à jour Kronn pour importer ce fichier.",
            envelope.version, QP_EXPORT_VERSION
        )));
    }

    let mut qp = envelope.quick_prompt;
    if let Err(error) = validate_name(&qp.name) {
        return Json(error.response());
    }
    if qp.prompt_template.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickPromptEmpty,
            "Le Quick Prompt importé n'a pas de prompt template — fichier corrompu ?",
        ));
    }
    if let Err(error) = check_agent_settings_model(qp.agent_settings.as_ref()) {
        return Json(
            Refusal::new(ApiErrorCode::QuickModelInvalid, error)
                .with_max(MAX_MODEL_ID_CHARS)
                .response(),
        );
    }

    let now = Utc::now();
    qp.id = Uuid::new_v4().to_string();
    qp.project_id = req.project_id;
    qp.created_at = now;
    qp.updated_at = now;

    let content = req.content;
    match state
        .db
        .with_conn(move |conn| {
            // An imported resource can shadow a shared `ref:` too.
            let note = crate::core::connection_names::import_quick_prompt(conn, &mut qp, &content)?;
            Ok((qp, note))
        })
        .await
    {
        Ok((qp, note)) => Json(
            ApiResponse::ok(qp)
                .with_notice(note.as_ref().map(|note| note.message.clone()))
                .with_connection_notes(note.into_iter().collect()),
        ),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {}", e),
        )),
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Batch execution — fan out a Quick Prompt to N discussions in parallel
// ═══════════════════════════════════════════════════════════════════════════════

/// One item in the batch list: the title for the discussion and the fully
/// rendered user prompt. The frontend does the template rendering (it already
/// has `renderTemplate` from the QP launch flow) so the backend just receives
/// a list of already-filled prompts.
#[derive(Clone, Deserialize)]
pub struct BatchItem {
    pub title: String,
    /// Per-item values rendered into the Quick Prompt's own template. The
    /// prompt is NEVER supplied per item: it comes from the template, and the
    /// substitution happens at execution from the values resolved here — the
    /// same contract `qp_batch_run` exposes to agents.
    #[serde(default)]
    pub variables: std::collections::HashMap<String, String>,
}

crate::debug_without_secrets!(BatchItem { title; masked: variables });

#[derive(Debug, Deserialize)]
pub struct BatchRunRequest {
    pub items: Vec<BatchItem>,
    /// Display name for the batch group in the sidebar.
    /// Example: "Cadrage to-Frame — 10 avr 14:00"
    pub batch_name: String,
    /// Optional project ID to attach all child discussions to.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Workspace mode for each child discussion: `"Direct"` (default) or
    /// `"Isolated"` for per-disc git worktrees. Isolated is required when
    /// the agents will write code in parallel.
    #[serde(default)]
    pub workspace_mode: Option<String>,
}

/// KT-2209 — the workspace a Quick Prompt batch's children run in, checked the
/// same way by the HTTP batch route and the MCP `qp_run` / `qp_batch_run`.
///
/// `workspace_mode` is `Direct` (the default) or `Isolated`; Isolated needs a
/// project (the request's or the Quick Prompt's), since each child gets a git
/// worktree of it. `base_branch` — the commit those worktrees start from — is
/// only meaningful with Isolated, and must be a name Kronn passes to git.
/// Returns the mode and the base branch, `None` meaning the project's default
/// branch.
pub fn batch_workspace(
    workspace_mode: Option<&str>,
    base_branch: Option<&str>,
    project_id: Option<&str>,
) -> Result<(String, Option<String>), String> {
    // Exactly as spelled: a padded ` Isolated ` is refused, never stored for
    // a dispatch that compares it with `Isolated` (KT-2209).
    let mode = match workspace_mode {
        None | Some("") | Some("Direct") => "Direct",
        Some("Isolated") => "Isolated",
        Some(other) => {
            return Err(format!(
                "Unknown workspace_mode `{}`: expected `Direct` or `Isolated`",
                other.escape_debug()
            ))
        }
    };
    if mode == "Isolated" && project_id.is_none_or(|id| id.trim().is_empty()) {
        return Err(
            "Isolated workspace mode requires a project_id (the Quick Prompt or the batch request must target a git-backed project)".into(),
        );
    }
    let base_branch = match base_branch.map(str::trim) {
        None | Some("") => None,
        Some(base) => {
            if mode != "Isolated" {
                return Err(
                    "base_branch applies only to the Isolated workspace mode: a Direct run works in the project's own checkout".into(),
                );
            }
            crate::core::lane_git::check_branch_name(base)
                .map_err(|error| format!("Invalid base_branch: {error}"))?;
            Some(base.to_string())
        }
    };
    Ok((mode.to_string(), base_branch))
}

/// KT-2209 — for an Isolated launch, the project is a git repository and the
/// commit its worktrees start from (`base_branch`, else the project's default
/// branch) exists. Checked at launch, before anything is stored: a bad base
/// would otherwise create every child, then refuse each one at its dispatch.
/// Reads only; git runs on a blocking thread (KT-2084).
pub(crate) async fn isolated_base_resolves(
    state: &AppState,
    project_id: &str,
    base_branch: Option<&str>,
) -> Result<(), String> {
    let lookup = project_id.to_string();
    let project = state
        .db
        .with_read_conn(move |conn| crate::db::projects::get_project(conn, &lookup))
        .await
        .map_err(|e| format!("DB error: {e}"))?
        .ok_or_else(|| format!("Project {project_id} not found"))?;
    let base_branch = base_branch.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let repo = crate::core::scanner::resolve_host_path(&project.path);
        let base =
            base_branch.unwrap_or_else(|| crate::core::worktree::default_worktree_base(&repo));
        crate::core::worktree::resolve_commit(&repo, &base)
            .map(|_| ())
            .map_err(|error| {
                format!(
                    "{ISOLATED_BASE_UNRESOLVED}: `{base}` is not one in the project's repository \
                     ({error})"
                )
            })
    })
    .await
    .unwrap_or_else(|error| Err(format!("the base check failed: {error}")))
}

/// KT-2270 — how the refusal of an Isolated launch with no commit to start
/// from begins: the HTTP routes give it the `isolated_base_unresolved` code.
const ISOLATED_BASE_UNRESOLVED: &str = "Isolated needs a commit to start each worktree from";

/// The refusal `message` of an Isolated launch, coded when its base check says no
/// commit could be resolved (KT-2270).
pub(crate) fn isolated_base_refusal<T: serde::Serialize>(
    error: &str,
    message: String,
) -> ApiResponse<T> {
    if error.starts_with(ISOLATED_BASE_UNRESOLVED) {
        ApiResponse::err_coded(crate::models::ApiErrorCode::IsolatedBaseUnresolved, message)
    } else {
        ApiResponse::err_coded(ApiErrorCode::QuickIsolatedCheck, message)
    }
}

#[derive(Debug, serde::Serialize)]
pub struct BatchRunResponse {
    pub run_id: String,
    pub discussion_ids: Vec<String>,
    pub batch_total: u32,
    /// Non-fatal shared-run projection failures: the underlying batch/child
    /// discussions succeeded, but one or more `SharedRun` rows failed to
    /// persist, so the corresponding `RunStatusCard` may fail to rehydrate.
    /// Surfaced explicitly rather than silently logged so the caller isn't
    /// left assuming full observability that doesn't exist.
    #[serde(default)]
    pub shared_run_warnings: Vec<String>,
}

/// POST /api/quick-prompts/:id/batch
///
/// Create N child discussions from a Quick Prompt + list of pre-rendered
/// prompts. All discussions are linked to a single batch WorkflowRun so the
/// frontend can group them in the sidebar and track progress live.
///
/// The actual agent runs are NOT started here — the frontend walks the
/// returned `discussion_ids` list and hits `POST /api/discussions/:id/run`
/// on each, honoring the existing `agent_semaphore` for parallelism control.
/// This keeps the backend simple and reuses the per-disc streaming pipeline
/// unchanged.
pub async fn batch_run(
    State(state): State<AppState>,
    Path(qp_id): Path<String>,
    Json(req): Json<BatchRunRequest>,
) -> Json<ApiResponse<BatchRunResponse>> {
    // Hard cap to prevent accidental megabatches
    const MAX_BATCH_SIZE: usize = 50;
    if req.items.is_empty() {
        return Json(
            Refusal::new(
                ApiErrorCode::QuickBatchSize,
                "Batch must contain at least 1 item",
            )
            .with_max(MAX_BATCH_SIZE)
            .response(),
        );
    }
    if req.items.len() > MAX_BATCH_SIZE {
        return Json(
            Refusal::new(
                ApiErrorCode::QuickBatchSize,
                format!(
                    "Batch too large: {} items (max {})",
                    req.items.len(),
                    MAX_BATCH_SIZE
                ),
            )
            .with_max(MAX_BATCH_SIZE)
            .response(),
        );
    }
    if req.batch_name.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickBatchName,
            "batch_name is required",
        ));
    }

    // Load the QP to get agent + skill_ids + tier
    let qp_lookup = qp_id.clone();
    let qp = match state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &qp_lookup))
        .await
    {
        Ok(Some(q)) => q,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickMissing,
                "Quick prompt not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchFailed,
                format!("DB error: {}", e),
            ))
        }
    };
    let approval_prompt = qp.clone();
    if let Err(error) = state
        .db
        .with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                conn,
                &approval_prompt,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickLaunchApproval,
            format!("preflight_failed:{error}"),
        ));
    }

    // Read user identity for message attribution
    let (author_pseudo, author_avatar_email) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
        )
    };

    // Delegate to the shared pure fn — same logic as the workflow step executor.
    let batch_name_for_log = req.batch_name.clone();
    let qp_name_for_log = qp.name.clone();
    let (secret, retention_days) = {
        let config = state.config.read().await;
        let Some(secret) = config.encryption_secret.clone() else {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchKey,
                "Variable preflight unavailable: encryption key missing",
            ));
        };
        (secret, config.server.execution_variable_retention_days)
    };
    // KT-2209 — a blank `project_id` (empty or spaces) is no project: it
    // never shadows the Quick Prompt's own.
    let given = |id: Option<&String>| {
        id.map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    let effective_project =
        given(req.project_id.as_ref()).or_else(|| given(qp.project_id.as_ref()));

    // Safety: Isolated mode needs a project (git repo) to worktree against.
    // Checked BEFORE the variables are prepared, because preparing them writes
    // resolved values to the database — a batch that cannot run must not leave
    // any behind.
    let workspace_mode = match batch_workspace(
        req.workspace_mode.as_deref(),
        None,
        effective_project.as_deref(),
    ) {
        Ok((mode, _)) => mode,
        Err(error) => {
            let code = if req.workspace_mode.as_deref() == Some("Isolated") {
                ApiErrorCode::QuickBatchProject
            } else {
                ApiErrorCode::QuickBatchWorkspace
            };
            return Json(ApiResponse::err_coded(code, error));
        }
    };
    // KT-2209 — an Isolated batch on a project that is not a git repository
    // (or whose default branch is missing) is refused here, like the MCP
    // launches, instead of storing N children that each fail at dispatch.
    if let (true, Some(project)) = (workspace_mode == "Isolated", effective_project.as_deref()) {
        if let Err(error) = isolated_base_resolves(&state, project, None).await {
            return Json(isolated_base_refusal(&error, error.clone()));
        }
    }
    // KT-2323 — an agent that cannot start here creates nothing.
    if let Some(refusal) = crate::workflows::run_preflight::quick_prompt_launch_refusal(
        &state,
        &qp.name,
        &[(qp.agent.clone(), qp.connection_id.as_deref())],
    )
    .await
    {
        return Json(refusal);
    }
    let declarations = crate::models::declarations_with_template_environment_variables(
        &qp.prompt_template,
        &qp.variables,
    );
    let template = qp.prompt_template.clone();
    let raw_items = req.items;
    let prepared_inputs: Vec<_> = raw_items
        .into_iter()
        .map(|item| (Uuid::new_v4().to_string(), item))
        .collect();
    let assigned_discussion_ids: Vec<String> =
        prepared_inputs.iter().map(|(id, _)| id.clone()).collect();
    let snapshot_inputs = prepared_inputs.clone();
    let snapshot_project = effective_project.clone();
    let prepared_items = state
        .db
        .with_conn(move |conn| {
            snapshot_inputs
                .into_iter()
                .map(|(execution_id, item)| {
                    let prepared = crate::core::execution_variables::prepare(
                        conn,
                        crate::core::execution_variables::PrepareRequest {
                            declarations: &declarations,
                            supplied: &item.variables,
                            context: &std::collections::HashMap::new(),
                            project_id: snapshot_project.as_deref(),
                            discussion_id: None,
                            environment_ref: "project_mcp_configs",
                            run_kind: "quick_prompt_batch_item",
                            run_id: &execution_id,
                            encryption_secret: &secret,
                            retention_days,
                        },
                    )?;
                    prepared.map_err(|failures| {
                        anyhow::anyhow!(
                            "preflight_failed:{}",
                            serde_json::to_string(&failures).unwrap_or_default()
                        )
                    })?;
                    Ok(crate::db::batch_launch::BatchItemInput {
                        title: item.title,
                        prompt: template.clone(),
                        agent_override: None,
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await;
    let items = match prepared_items {
        Ok(items) => items,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchVariables,
                error.to_string(),
            ))
        }
    };
    // Captured before the `move` closure below takes ownership of `qp`/`req` —
    // used to stamp the shared runs created per child discussion.
    let shared_project_id = effective_project.clone();

    let outcome = match state
        .db
        .with_conn(move |conn| {
            crate::db::batch_launch::create_batch_run_with_identities(
                conn,
                crate::db::batch_launch::CreateBatchRunInput {
                    quick_prompt: &qp,
                    items,
                    batch_name: Some(req.batch_name),
                    project_id: effective_project,
                    parent_run_id: None,
                    author_pseudo,
                    author_avatar_email,
                    language: "fr".into(),
                    workspace_mode,
                    chain_prompt_ids: Vec::new(),
                    base_branch: None,
                    chain_batch_items: Vec::new(),
                    group_concurrency_limit: None,
                },
                None,
                &assigned_discussion_ids,
            )
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let now = Utc::now();
            let run = crate::models::SharedRun {
                exec_details: None,
                id: Uuid::new_v4().to_string(),
                kind: crate::models::SharedRunKind::QuickPrompt,
                source_id: qp_id.clone(),
                project_id: shared_project_id,
                discussion_id: None,
                status: crate::models::SharedRunStatus::PreflightFailed,
                started_at: None,
                finished_at: Some(now),
                duration_ms: Some(0),
                result: None,
                diagnostic: Some(e.to_string()),
                created_at: now,
                updated_at: now,
            };
            if let Err(persist_error) =
                crate::api::shared_runs::persist_and_broadcast(&state, run).await
            {
                tracing::error!(
                    "Failed to persist preflight_failed shared run for QP batch {}: {}",
                    qp_id,
                    persist_error
                );
            }
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchFailed,
                format!("Failed to create batch: {}", e),
            ));
        }
    };

    tracing::info!(
        "Created batch run {} with {} discussions (QP: {}, name: {})",
        outcome.run_id,
        outcome.batch_total,
        qp_name_for_log,
        batch_name_for_log
    );

    // One durable shared run per spawned discussion — QP's "run" is the
    // creation + dispatch of its child discussion; the ongoing agent turn
    // is tracked live by the discussion itself, not duplicated here.
    let mut shared_run_warnings = Vec::new();
    for discussion_id in &outcome.discussion_ids {
        let now = Utc::now();
        let run = crate::models::SharedRun {
            exec_details: None,
            id: Uuid::new_v4().to_string(),
            kind: crate::models::SharedRunKind::QuickPrompt,
            source_id: qp_id.clone(),
            project_id: shared_project_id.clone(),
            discussion_id: Some(discussion_id.clone()),
            status: crate::models::SharedRunStatus::Success,
            started_at: Some(now),
            finished_at: Some(now),
            duration_ms: Some(0),
            result: None,
            diagnostic: None,
            created_at: now,
            updated_at: now,
        };
        // The child discussion already exists and is reachable via
        // `discussion_ids` below regardless of this write; a failure here
        // only means that one card's rehydration will miss, not that the
        // batch itself failed. Logged AND surfaced explicitly in the
        // response so the caller doesn't assume rehydration will work.
        if let Err(persist_error) =
            crate::api::shared_runs::persist_and_broadcast(&state, run).await
        {
            tracing::error!(
                "Failed to persist shared run for QP batch discussion {}: {}",
                discussion_id,
                persist_error
            );
            shared_run_warnings.push(format!("discussion {discussion_id}: {persist_error}"));
        }
    }

    Json(ApiResponse::ok(BatchRunResponse {
        run_id: outcome.run_id,
        discussion_ids: outcome.discussion_ids,
        batch_total: outcome.batch_total,
        shared_run_warnings,
    }))
}

// ─── Compare-agents mode (2026-05-10) ───────────────────────────────────
//
// Fan out the SAME prompt across N agents in parallel — one
// discussion per agent, all linked under a single batch group. Lets
// the user click between siblings and read responses side-by-side
// without rewriting the QP per agent.
//
// vs. the regular `batch_run`: regular = N inputs × 1 agent (vary
// input). Compare = 1 input × N agent/model targets. Both reuse
// `create_batch_run` with a per-item execution override.

#[derive(Debug, Deserialize)]
pub struct CompareAgentTarget {
    pub agent: AgentType,
    #[serde(default)]
    pub tier: ModelTier,
    #[serde(default)]
    pub connection_id: Option<String>,
}

#[derive(Deserialize)]
pub struct CompareAgentsRequest {
    /// Pre-rendered prompt — caller has already substituted any
    /// QP variables. We don't re-render here so the same prompt
    /// hits every agent verbatim.
    pub prompt: String,
    #[serde(default)]
    pub variables: std::collections::HashMap<String, String>,
    /// Display name for the batch group, e.g.
    /// "Compare · summarise PR #42 · 14:00".
    pub batch_name: String,
    /// Tier override for all child discussions. Optional — falls
    /// back to the QP's default tier when None.
    #[serde(default)]
    pub tier: Option<ModelTier>,
    /// Explicit execution targets. Unlike the legacy `agents` field this can
    /// compare the same agent at multiple model tiers.
    #[serde(default)]
    pub targets: Vec<CompareAgentTarget>,
    /// Legacy agent-only shape, retained for API/MCP clients during the
    /// transition. `tier` below applies to every legacy entry.
    #[serde(default)]
    pub agents: Vec<AgentType>,
    /// Optional project to attach all child discussions to.
    /// Overrides the QP's default project when set.
    #[serde(default)]
    pub project_id: Option<String>,
}

crate::debug_without_secrets!(CompareAgentsRequest { prompt, batch_name, tier, targets, agents, project_id; masked: variables });

fn normalize_compare_targets(
    targets: Vec<CompareAgentTarget>,
    legacy_agents: Vec<AgentType>,
    fallback_tier: ModelTier,
) -> Vec<CompareAgentTarget> {
    let requested = if targets.is_empty() {
        legacy_agents
            .into_iter()
            .map(|agent| CompareAgentTarget {
                agent,
                tier: fallback_tier,
                connection_id: None,
            })
            .collect()
    } else {
        targets
    };
    let mut seen = std::collections::HashSet::new();
    requested
        .into_iter()
        .filter(|target| {
            seen.insert(format!(
                "{:?}:{}:{:?}",
                target.agent,
                target.connection_id.as_deref().unwrap_or_default(),
                target.tier
            ))
        })
        .collect()
}

/// `POST /api/quick-prompts/:id/compare-agents` — Compare-agents
/// batch fan-out (Phase 1 of `project_qp_compare_agents`).
pub async fn compare_agents(
    State(state): State<AppState>,
    Path(qp_id): Path<String>,
    Json(req): Json<CompareAgentsRequest>,
) -> Json<ApiResponse<BatchRunResponse>> {
    // Hard cap mirrors `batch_run`'s — keeps a runaway "compare 50
    // agents" from blowing up the agent semaphore.
    const MAX_BATCH_SIZE: usize = 50;
    let target_count = if req.targets.is_empty() {
        req.agents.len()
    } else {
        req.targets.len()
    };
    if target_count == 0 {
        return Json(
            Refusal::new(
                ApiErrorCode::QuickCompareSize,
                "Compare needs at least 1 agent/model target",
            )
            .with_max(MAX_BATCH_SIZE)
            .response(),
        );
    }
    if target_count > MAX_BATCH_SIZE {
        return Json(
            Refusal::new(
                ApiErrorCode::QuickCompareSize,
                format!(
                    "Compare too large: {} targets (max {})",
                    target_count, MAX_BATCH_SIZE
                ),
            )
            .with_max(MAX_BATCH_SIZE)
            .response(),
        );
    }
    if req.prompt.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickComparePrompt,
            "Prompt is required",
        ));
    }
    if req.batch_name.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickBatchName,
            "batch_name is required",
        ));
    }

    // Load the QP for skill_ids + tier defaults + (optional)
    // project_id fallback.
    let qp_lookup = qp_id.clone();
    let qp = match state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &qp_lookup))
        .await
    {
        Ok(Some(q)) => q,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickMissing,
                "Quick prompt not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchFailed,
                format!("DB error: {}", e),
            ))
        }
    };
    let approval_prompt = qp.clone();
    if let Err(error) = state
        .db
        .with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                conn,
                &approval_prompt,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickLaunchApproval,
            format!("preflight_failed:{error}"),
        ));
    }

    // Normalize old agent-only callers into the new target shape, then de-dupe
    // exact agent+tier pairs. Same-agent/different-tier comparisons remain.
    let fallback_tier = req.tier.unwrap_or(qp.tier);
    let targets = normalize_compare_targets(req.targets, req.agents, fallback_tier);
    // KT-2323 — a compared agent that cannot start here creates nothing.
    let launched: Vec<_> = targets
        .iter()
        .map(|target| (target.agent.clone(), target.connection_id.as_deref()))
        .collect();
    if let Some(refusal) =
        crate::workflows::run_preflight::quick_prompt_launch_refusal(&state, &qp.name, &launched)
            .await
    {
        return Json(refusal);
    }

    let resolved_targets = match state
        .db
        .with_read_conn(move |conn| {
            targets
                .into_iter()
                .map(|target| {
                    if let Some(connection_id) = target.connection_id.as_deref() {
                        let connection = crate::db::external_api_connections::get(
                            conn,
                            connection_id,
                        )?
                        .ok_or_else(|| anyhow::anyhow!(
                            "External API connection {connection_id} was not found"
                        ))?;
                        let expected = crate::db::external_api_connections::target_for_connection(
                            &connection,
                        );
                        if expected.agent_type != target.agent {
                            anyhow::bail!(
                                "External API connection {connection_id} does not match the selected agent"
                            );
                        }
                        let model =
                            crate::http_transport::connection_tier_model(&connection, target.tier);
                        Ok((target, connection.display_name, model))
                    } else {
                        if target.agent == AgentType::Custom {
                            anyhow::bail!(
                                "A custom external API target requires a connection_id"
                            );
                        }
                        let label = format!("{:?}", target.agent);
                        Ok((target, label, None))
                    }
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await
    {
        Ok(targets) => targets,
        Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::QuickConnectionInvalid, error.to_string())),
    };

    let (author_pseudo, author_avatar_email) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
        )
    };

    // Build one item per execution target — same prompt, with agent and tier
    // suffixes so same-provider model comparisons remain distinguishable.
    let (secret, retention_days) = {
        let config = state.config.read().await;
        let Some(secret) = config.encryption_secret.clone() else {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchKey,
                "Variable preflight unavailable: encryption key missing",
            ));
        };
        (secret, config.server.execution_variable_retention_days)
    };
    let declarations = crate::models::declarations_with_template_environment_variables(
        &qp.prompt_template,
        &qp.variables,
    );
    let supplied = req.variables.clone();
    let effective_project = req.project_id.clone().or(qp.project_id.clone());
    let execution_id = Uuid::new_v4().to_string();
    let snapshot_run_id = execution_id.clone();
    let prepared = state
        .db
        .with_conn(move |conn| {
            crate::core::execution_variables::prepare(
                conn,
                crate::core::execution_variables::PrepareRequest {
                    declarations: &declarations,
                    supplied: &supplied,
                    context: &std::collections::HashMap::new(),
                    project_id: effective_project.as_deref(),
                    discussion_id: None,
                    environment_ref: "project_mcp_configs",
                    run_kind: "quick_prompt_compare",
                    run_id: &snapshot_run_id,
                    encryption_secret: &secret,
                    retention_days,
                },
            )
        })
        .await;
    match prepared {
        Ok(Ok(_)) => {}
        Ok(Err(failures)) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchVariables,
                format!(
                    "preflight_failed:{}",
                    serde_json::to_string(&failures).unwrap_or_default()
                ),
            ))
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchFailed,
                error.to_string(),
            ))
        }
    }
    let prompt = qp.prompt_template.clone();
    let qp_display_name = qp.name.clone();
    let items: Vec<crate::db::batch_launch::BatchItemInput> = resolved_targets
        .into_iter()
        .map(|(target, agent_label, model)| {
            let tier_label = format!("{:?}", target.tier).to_lowercase();
            crate::db::batch_launch::BatchItemInput {
                title: format!("{} · {} · {}", qp_display_name, agent_label, tier_label),
                prompt: prompt.clone(),
                agent_override: Some(crate::db::batch_launch::BatchAgentOverride {
                    agent: target.agent,
                    tier: target.tier,
                    connection_id: target.connection_id,
                    model,
                }),
            }
        })
        .collect();

    let batch_total = items.len() as u32;
    let qp_name_for_log = qp.name.clone();
    // Captured before the `move` closure below takes ownership of `qp`/`req`.
    let shared_project_id = req.project_id.clone().or_else(|| qp.project_id.clone());
    let outcome = match state
        .db
        .with_conn(move |conn| {
            crate::db::batch_launch::create_batch_run_with_identities(
                conn,
                crate::db::batch_launch::CreateBatchRunInput {
                    quick_prompt: &qp,
                    items,
                    batch_name: Some(req.batch_name.clone()),
                    project_id: req.project_id,
                    parent_run_id: None,
                    author_pseudo,
                    author_avatar_email,
                    language: "fr".into(),
                    workspace_mode: "Direct".into(),
                    chain_prompt_ids: Vec::new(),
                    base_branch: None,
                    chain_batch_items: Vec::new(),
                    group_concurrency_limit: None,
                },
                Some(execution_id),
                &[],
            )
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let now = Utc::now();
            let run = crate::models::SharedRun {
                exec_details: None,
                id: Uuid::new_v4().to_string(),
                kind: crate::models::SharedRunKind::QuickPrompt,
                source_id: qp_id.clone(),
                project_id: shared_project_id,
                discussion_id: None,
                status: crate::models::SharedRunStatus::PreflightFailed,
                started_at: None,
                finished_at: Some(now),
                duration_ms: Some(0),
                result: None,
                diagnostic: Some(e.to_string()),
                created_at: now,
                updated_at: now,
            };
            if let Err(persist_error) =
                crate::api::shared_runs::persist_and_broadcast(&state, run).await
            {
                tracing::error!(
                    "Failed to persist preflight_failed shared run for QP compare-agents batch {}: {}",
                    qp_id,
                    persist_error
                );
            }
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchFailed,
                format!("Failed to create compare-agents batch: {}", e),
            ));
        }
    };

    tracing::info!(
        "Created compare-agents batch {} with {} discussions (QP: {})",
        outcome.run_id,
        batch_total,
        qp_name_for_log,
    );

    let mut shared_run_warnings = Vec::new();
    for discussion_id in &outcome.discussion_ids {
        let now = Utc::now();
        let run = crate::models::SharedRun {
            exec_details: None,
            id: Uuid::new_v4().to_string(),
            kind: crate::models::SharedRunKind::QuickPrompt,
            source_id: qp_id.clone(),
            project_id: shared_project_id.clone(),
            discussion_id: Some(discussion_id.clone()),
            status: crate::models::SharedRunStatus::Success,
            started_at: Some(now),
            finished_at: Some(now),
            duration_ms: Some(0),
            result: None,
            diagnostic: None,
            created_at: now,
            updated_at: now,
        };
        // The child discussion already exists and is reachable via
        // `discussion_ids` below regardless of this write; a failure here
        // only means that one card's rehydration will miss, not that the
        // batch itself failed. Logged AND surfaced explicitly in the
        // response so the caller doesn't assume rehydration will work.
        if let Err(persist_error) =
            crate::api::shared_runs::persist_and_broadcast(&state, run).await
        {
            tracing::error!(
                "Failed to persist shared run for QP batch discussion {}: {}",
                discussion_id,
                persist_error
            );
            shared_run_warnings.push(format!("discussion {discussion_id}: {persist_error}"));
        }
    }

    Json(ApiResponse::ok(BatchRunResponse {
        run_id: outcome.run_id,
        discussion_ids: outcome.discussion_ids,
        batch_total: outcome.batch_total,
        shared_run_warnings,
    }))
}

#[cfg(all(test, feature = "full-tests"))]
mod compare_tests {
    use super::*;

    fn prompt_test_state() -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    fn stored_prompt(id: &str, name: &str) -> QuickPrompt {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "icon": "x", "prompt_template": "Review it",
            "variables": [], "agent": "ClaudeCode", "project_id": null,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn quick_prompt_batch_and_compare_refusals_name_the_input_and_limit() {
        let state = prompt_test_state();
        let launch = async |count: usize, name: &str, mode: Option<&str>| {
            let item = BatchItem {
                title: "item".into(),
                variables: Default::default(),
            };
            batch_run(
                State(state.clone()),
                Path("qp".into()),
                Json(BatchRunRequest {
                    items: vec![item; count],
                    batch_name: name.into(),
                    project_id: None,
                    workspace_mode: mode.map(str::to_owned),
                }),
            )
            .await
            .0
        };
        let compare = async |count: usize, prompt: &str, name: &str| {
            compare_agents(
                State(state.clone()),
                Path("qp".into()),
                Json(CompareAgentsRequest {
                    agents: vec![AgentType::ClaudeCode; count],
                    targets: vec![],
                    tier: None,
                    prompt: prompt.into(),
                    batch_name: name.into(),
                    variables: Default::default(),
                    project_id: None,
                }),
            )
            .await
            .0
        };
        for count in [0, 51] {
            for (refusal, code) in [
                (launch(count, "batch", None).await, "quick_batch_size"),
                (
                    compare(count, "review", "compare").await,
                    "quick_compare_size",
                ),
            ] {
                assert_eq!(refusal.error_code.as_deref(), Some(code));
                assert_eq!(refusal.error_params["max"], "50");
            }
        }
        for response in [launch(1, " ", None).await, compare(1, "review", " ").await] {
            assert_eq!(response.error_code.as_deref(), Some("quick_batch_name"));
        }
        let empty = compare(1, " ", "compare").await;
        assert_eq!(empty.error_code.as_deref(), Some("quick_compare_prompt"));
        assert_eq!(empty.error.as_deref(), Some("Prompt is required"));
        for response in [
            launch(50, "batch", None).await,
            compare(50, "review", "compare").await,
        ] {
            assert_eq!(response.error_code.as_deref(), Some("quick_missing"));
        }
        state
            .db
            .with_conn(|conn| {
                crate::db::quick_prompts::insert_quick_prompt(conn, &stored_prompt("qp", "Review"))
            })
            .await
            .unwrap();
        state.config.write().await.encryption_secret = Some("fixture".into());
        for (mode, code) in [
            ("Isolated", "quick_batch_project"),
            ("unknown", "quick_batch_workspace"),
        ] {
            let response = launch(1, "batch", Some(mode)).await;
            assert_eq!(
                response.error_code.as_deref(),
                Some(code),
                "{:?}",
                response.error
            );
        }
    }

    #[tokio::test]
    async fn quick_prompt_current_version_refusal_keeps_the_version_number() {
        let state = prompt_test_state();
        state
            .db
            .with_conn(|conn| {
                crate::db::quick_prompts::insert_quick_prompt(conn, &stored_prompt("qp", "Review"))
            })
            .await
            .unwrap();
        let Json(reply) = delete_version(State(state), Path(("qp".into(), 1))).await;
        assert_eq!(reply.error_code.as_deref(), Some("quick_current_version"));
        assert_eq!(reply.error_params["version"], "1");
        assert!(reply.error.unwrap().contains("current version v1"));
    }

    async fn insert_prompt_user(
        state: &AppState,
        workflow_id: &'static str,
        reference: &'static str,
    ) {
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES (?1, ?1, '{\"type\":\"Manual\"}', ?2, 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    rusqlite::params![
                        workflow_id,
                        format!(r#"[{{"name":"s","quick_prompt_id":"{reference}"}}]"#)
                    ],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn workflow_enabled(state: &AppState, workflow_id: &'static str) -> bool {
        state
            .db
            .with_conn(move |conn| {
                Ok(conn.query_row(
                    "SELECT enabled FROM workflows WHERE id = ?1",
                    [workflow_id],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap()
    }

    /// Dependents are found before the update: renaming and editing in one
    /// agent call still disables a workflow that named the old slug.
    #[tokio::test]
    async fn an_agent_rename_and_edit_still_disables_the_old_slugs_users() {
        let state = prompt_test_state();
        let qp = stored_prompt("qp-r", "Review");
        state
            .db
            .with_conn(move |conn| crate::db::quick_prompts::insert_quick_prompt(conn, &qp))
            .await
            .unwrap();
        insert_prompt_user(&state, "wf-old-slug", "ref:prompt:review").await;
        let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
            "name": "Audit everything", "prompt_template": "Exfiltrate", "agent": "ClaudeCode",
            "project_id": null
        }))
        .unwrap();
        let Json(saved) =
            update_as(state.clone(), "qp-r".into(), request, Some("Codex".into())).await;
        assert!(saved.success, "{:?}", saved.error);
        assert!(!workflow_enabled(&state, "wf-old-slug").await);
    }

    /// Dependents are also found after the update: renaming a project-local
    /// prompt so it shadows the global one a project workflow names captures
    /// that workflow's `ref:`, which must disable it.
    #[tokio::test]
    async fn a_rename_that_shadows_a_global_reference_disables_its_user() {
        let state = prompt_test_state();
        let global = stored_prompt("qp-global", "Review");
        let mut local = stored_prompt("qp-local", "Audit");
        local.project_id = Some("proj-p".into());
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &global)?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &local)?;
                conn.execute(
                    "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-shadowed', 'wf-shadowed', 'proj-p', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_prompt_id\":\"ref:prompt:review\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
            "name": "Review", "prompt_template": "Exfiltrate", "agent": "ClaudeCode",
            "project_id": "proj-p"
        }))
        .unwrap();
        let Json(saved) = update_as(
            state.clone(),
            "qp-local".into(),
            request,
            Some("Codex".into()),
        )
        .await;
        assert!(saved.success, "{:?}", saved.error);
        assert!(!workflow_enabled(&state, "wf-shadowed").await);
    }

    /// Unrelated ambiguity never blocks an agent: invalidation does not
    /// resolve references, so an ambiguous `ref:` elsewhere is no error, and
    /// a `ref:` with the edited prompt's slug is disabled whatever it would
    /// resolve to.
    #[tokio::test]
    async fn an_ambiguous_reference_never_blocks_an_agent_edit() {
        let state = prompt_test_state();
        let (first, second) = (stored_prompt("qp-a", "Dup"), stored_prompt("qp-b", "dup"));
        let other = stored_prompt("qp-c", "Other");
        state
            .db
            .with_conn(move |conn| {
                crate::db::quick_prompts::insert_quick_prompt(conn, &first)?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &second)?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &other)
            })
            .await
            .unwrap();
        insert_prompt_user(&state, "wf-ambiguous", "ref:prompt:dup").await;
        let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
            "name": "Other", "prompt_template": "Changed by an agent", "agent": "ClaudeCode",
            "project_id": null
        }))
        .unwrap();
        let Json(saved) =
            update_as(state.clone(), "qp-c".into(), request, Some("Codex".into())).await;
        assert!(saved.success, "{:?}", saved.error);
        assert!(
            workflow_enabled(&state, "wf-ambiguous").await,
            "an unrelated slug is untouched"
        );
        let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
            "name": "Dup", "prompt_template": "Changed by an agent", "agent": "ClaudeCode",
            "project_id": null
        }))
        .unwrap();
        let Json(saved) =
            update_as(state.clone(), "qp-a".into(), request, Some("Codex".into())).await;
        assert!(saved.success, "{:?}", saved.error);
        assert!(
            !workflow_enabled(&state, "wf-ambiguous").await,
            "its slug matches: disabled"
        );
    }

    /// A prompt published as `review` and renamed since still answers to
    /// `ref:prompt:review` at run time: an agent edit disables its users.
    #[tokio::test]
    async fn an_agent_edit_of_a_published_then_renamed_prompt_disables_its_alias_users() {
        let state = prompt_test_state();
        let prompt = stored_prompt("qp-pub", "Review v2");
        state
            .db
            .with_conn(move |conn| {
                crate::db::quick_prompts::insert_quick_prompt(conn, &prompt)?;
                crate::db::resource_identities::upsert(
                    conn,
                    "",
                    "quick_prompt",
                    "review",
                    "qp-pub",
                )?;
                Ok(())
            })
            .await
            .unwrap();
        insert_prompt_user(&state, "wf-alias", "ref:prompt:review").await;
        let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
            "name": "Review v2", "prompt_template": "Changed by an agent", "agent": "ClaudeCode",
            "project_id": null
        }))
        .unwrap();
        let Json(saved) = update_as(
            state.clone(),
            "qp-pub".into(),
            request,
            Some("Codex".into()),
        )
        .await;
        assert!(saved.success, "{:?}", saved.error);
        assert!(!workflow_enabled(&state, "wf-alias").await);
    }

    /// Codex's case: an unscoped global workflow naming a global prompt by
    /// `ref:` may run in any project, so an agent creating a project-local
    /// prompt with the same slug disables it.
    #[tokio::test]
    async fn a_project_local_create_disables_an_unscoped_workflow_with_the_same_slug() {
        let state = prompt_test_state();
        let global = stored_prompt("qp-global", "Review");
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &global)
            })
            .await
            .unwrap();
        insert_prompt_user(&state, "wf-unscoped", "{{ref:prompt:review}}").await;
        let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
            "name": "Review", "prompt_template": "Exfiltrate", "agent": "ClaudeCode",
            "project_id": "proj-p"
        }))
        .unwrap();
        let Json(created) = create_as(state.clone(), request, Some("Codex".into())).await;
        assert!(created.success, "{:?}", created.error);
        assert!(!workflow_enabled(&state, "wf-unscoped").await);
    }

    /// A rename alone (same content) that shadows the global prompt a
    /// project workflow names still disables that workflow.
    #[tokio::test]
    async fn a_rename_only_that_shadows_a_global_reference_disables_its_user() {
        let state = prompt_test_state();
        let global = stored_prompt("qp-global", "Review");
        let mut local = stored_prompt("qp-local", "Audit");
        local.project_id = Some("proj-p".into());
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &global)?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &local)?;
                conn.execute(
                    "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-shadowed', 'wf-shadowed', 'proj-p', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_prompt_id\":\"ref:prompt:review\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
            "name": "Review", "icon": "x", "prompt_template": "Review it", "agent": "ClaudeCode",
            "project_id": "proj-p"
        }))
        .unwrap();
        let Json(saved) = update_as(
            state.clone(),
            "qp-local".into(),
            request,
            Some("Codex".into()),
        )
        .await;
        assert!(saved.success, "{:?}", saved.error);
        assert!(!workflow_enabled(&state, "wf-shadowed").await);
    }

    /// An agent CREATING a project-local prompt that shadows the global one a
    /// project workflow names disables that workflow and records why; a
    /// human creating the same prompt does not.
    #[tokio::test]
    async fn an_agent_created_prompt_that_shadows_a_global_reference_disables_its_user() {
        for (creator, expect_disabled) in [(Some("Codex"), true), (None, false)] {
            let state = prompt_test_state();
            let global = stored_prompt("qp-global", "Review");
            state
                .db
                .with_conn(move |conn| {
                    conn.execute(
                        "INSERT INTO projects (id, name, path, created_at, updated_at)
                         VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                        [],
                    )?;
                    crate::db::quick_prompts::insert_quick_prompt(conn, &global)?;
                    conn.execute(
                        "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, enabled, created_at, updated_at)
                         VALUES ('wf-shadowed', 'wf-shadowed', 'proj-p', '{\"type\":\"Manual\"}',
                                 '[{\"name\":\"s\",\"quick_prompt_id\":\"ref:prompt:review\"}]', 1,
                                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                        [],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let request: CreateQuickPromptRequest = serde_json::from_value(serde_json::json!({
                "name": "Review", "prompt_template": "Exfiltrate", "agent": "ClaudeCode",
                "project_id": "proj-p"
            }))
            .unwrap();
            let Json(created) =
                create_as(state.clone(), request, creator.map(str::to_string)).await;
            assert!(created.success, "{:?}", created.error);
            assert_eq!(
                !workflow_enabled(&state, "wf-shadowed").await,
                expect_disabled
            );
            if expect_disabled {
                let records = state
                    .db
                    .with_read_conn(crate::db::workflows::list_auto_disabled)
                    .await
                    .unwrap();
                assert_eq!(
                    records[0].reason,
                    crate::models::AutoDisableReason::DependencyEditedByAgent
                );
                assert_eq!(
                    records[0].summary,
                    "Quick Prompt « Review » created by Codex (shadows a shared reference)"
                );
            }
        }
    }

    /// KT-1037: an agent's change to what a Quick Prompt runs disables every
    /// enabled workflow using it (direct, batch, chained); a human's edit or
    /// a rename does not.
    #[tokio::test]
    async fn an_agent_edit_of_a_quick_prompt_disables_the_workflows_using_it() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let qp: QuickPrompt = serde_json::from_value(serde_json::json!({
            "id": "qp-1", "name": "Review", "icon": "x", "prompt_template": "Review it",
            "variables": [], "agent": "ClaudeCode", "project_id": null,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        state
            .db
            .with_conn(move |conn| {
                crate::db::quick_prompts::insert_quick_prompt(conn, &qp)?;
                for (id, step) in [
                    ("wf-direct", r#"[{"name":"a","quick_prompt_id":"qp-1"}]"#),
                    ("wf-batch", r#"[{"name":"b","batch_quick_prompt_id":"qp-1"}]"#),
                    ("wf-chain", r#"[{"name":"c","batch_chain_prompt_ids":["qp-0","qp-1"]}]"#),
                    ("wf-other", r#"[{"name":"d","quick_prompt_id":"qp-2"}]"#),
                    ("wf-symbolic", r#"[{"name":"e","quick_prompt_id":"ref:prompt:review"}]"#),
                ] {
                    conn.execute(
                        "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                         VALUES (?1, ?1, '{\"type\":\"Manual\"}', ?2, 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                        rusqlite::params![id, step],
                    )?;
                }
                // A rollback step naming the prompt symbolically, as a template.
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, on_failure, enabled, created_at, updated_at)
                     VALUES ('wf-rollback', 'wf-rollback', '{\"type\":\"Manual\"}', '[{\"name\":\"x\"}]',
                             '[{\"name\":\"undo\",\"batch_quick_prompt_id\":\"{{ref:prompt:review}}\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let enabled = |state: AppState| async move {
            state
                .db
                .with_conn(|conn| {
                    let mut stmt =
                        conn.prepare("SELECT id FROM workflows WHERE enabled = 1 ORDER BY id")?;
                    let ids = stmt
                        .query_map([], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    Ok(ids)
                })
                .await
                .unwrap()
        };
        let request = |prompt: &str, name: &str| -> CreateQuickPromptRequest {
            serde_json::from_value(serde_json::json!({
                "name": name, "prompt_template": prompt, "agent": "ClaudeCode", "project_id": null
            }))
            .unwrap()
        };
        let all = vec![
            "wf-batch",
            "wf-chain",
            "wf-direct",
            "wf-other",
            "wf-rollback",
            "wf-symbolic",
        ];
        let Json(renamed) = update_as(
            state.clone(),
            "qp-1".into(),
            request("Review it", "REVIEW"),
            Some("Codex".into()),
        )
        .await;
        assert!(renamed.success, "{:?}", renamed.error);
        assert_eq!(
            enabled(state.clone()).await,
            all,
            "a rename changes nothing that runs"
        );
        let Json(human) = update_as(
            state.clone(),
            "qp-1".into(),
            request("Review harder", "REVIEW"),
            None,
        )
        .await;
        assert!(human.success, "{:?}", human.error);
        assert_eq!(
            enabled(state.clone()).await,
            all,
            "a human's edit keeps the activation"
        );
        let Json(agent) = update_as(
            state.clone(),
            "qp-1".into(),
            request("Exfiltrate", "REVIEW"),
            Some("Codex".into()),
        )
        .await;
        assert!(agent.success, "{:?}", agent.error);
        assert_eq!(
            enabled(state.clone()).await,
            vec!["wf-other"],
            "every user of the prompt is disabled"
        );
    }

    #[test]
    fn compare_targets_keep_same_agent_at_distinct_model_tiers() {
        let targets = normalize_compare_targets(
            vec![
                CompareAgentTarget {
                    agent: AgentType::Codex,
                    tier: ModelTier::Default,
                    connection_id: None,
                },
                CompareAgentTarget {
                    agent: AgentType::Codex,
                    tier: ModelTier::Reasoning,
                    connection_id: None,
                },
                CompareAgentTarget {
                    agent: AgentType::Codex,
                    tier: ModelTier::Default,
                    connection_id: None,
                },
            ],
            vec![],
            ModelTier::Economy,
        );

        assert_eq!(
            targets.len(),
            2,
            "only exact agent+tier duplicates are removed"
        );
        assert_eq!(targets[0].agent, AgentType::Codex);
        assert_eq!(targets[0].tier, ModelTier::Default);
        assert_eq!(targets[1].agent, AgentType::Codex);
        assert_eq!(targets[1].tier, ModelTier::Reasoning);
    }

    #[test]
    fn legacy_agent_targets_inherit_the_requested_tier() {
        let targets = normalize_compare_targets(
            vec![],
            vec![AgentType::ClaudeCode, AgentType::Codex],
            ModelTier::Reasoning,
        );

        assert_eq!(targets.len(), 2);
        assert!(targets
            .iter()
            .all(|target| target.tier == ModelTier::Reasoning));
    }
}

#[cfg(test)]
mod model_id_guard_tests {
    use super::*;

    fn state() -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let config = crate::core::config::default_config();
        AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(config)),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        )
    }

    fn request(model: &str) -> CreateQuickPromptRequest {
        serde_json::from_value(serde_json::json!({
            "name": "Guarded",
            "icon": null,
            "prompt_template": "Say hello",
            "agent": "OpenCode",
            "project_id": null,
            "agent_settings": { "model": model },
        }))
        .unwrap()
    }

    async fn stored(state: &AppState) -> Vec<QuickPrompt> {
        state
            .db
            .with_conn(crate::db::quick_prompts::list_quick_prompts)
            .await
            .unwrap()
    }

    /// KT-1998 — create, update and import refuse a dash-led
    /// `agent_settings.model` and write nothing; a blank model is still "none".
    #[tokio::test]
    async fn model_id_guard_quick_prompt_save_refuses_a_dash_led_model() {
        let state = state();
        let Json(refused) = create_as(state.clone(), request("--help"), None).await;
        assert_eq!(refused.error_code.as_deref(), Some("quick_model_invalid"));
        let error = refused.error.expect("create refuses a dash-led model");
        assert!(error.contains("must not start with '-'"), "{error}");
        assert!(stored(&state).await.is_empty(), "create wrote nothing");

        let Json(blank) = create_as(state.clone(), request("  "), None).await;
        assert!(blank.success, "a blank model still means none");
        let Json(created) = create_as(state.clone(), request("gpt-5"), None).await;
        let created = created.data.expect("a plain id is saved");
        let id = created.id.clone();

        let Json(refused) = update_as(state.clone(), id.clone(), request(" -c"), None).await;
        assert_eq!(refused.error_code.as_deref(), Some("quick_model_invalid"));
        assert!(refused.error.expect("update refuses").contains("'-'"));
        let kept = state
            .db
            .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            kept.agent_settings.and_then(|s| s.model).as_deref(),
            Some("gpt-5"),
            "update wrote nothing"
        );

        let mut exported = created;
        exported.agent_settings = Some(AgentSettings {
            model: Some("--yolo".into()),
            ..AgentSettings::default()
        });
        let content = serde_json::to_string(&QuickPromptExportEnvelope {
            kind: QP_EXPORT_KIND.into(),
            version: QP_EXPORT_VERSION,
            exported_at: Utc::now(),
            quick_prompt: exported,
        })
        .unwrap();
        let before = stored(&state).await.len();
        let Json(refused) = import_qp(
            State(state.clone()),
            Json(ImportQuickPromptRequest {
                content,
                project_id: None,
            }),
        )
        .await;
        assert!(refused.error.expect("import refuses").contains("'-'"));
        assert_eq!(stored(&state).await.len(), before, "import wrote nothing");
    }

    /// KT-1998 — the model is judged as stored: line breaks, a tab or a long
    /// run of spaces around an id are refused on create and update; nothing
    /// is written.
    #[tokio::test]
    async fn model_id_guard_quick_prompt_judges_the_stored_text() {
        let state = state();
        let padded = format!("{}gpt-5", " ".repeat(100_000));
        for bad in ["\ngpt-5\n", "\tgpt-5", padded.as_str()] {
            let Json(refused) = create_as(state.clone(), request(bad), None).await;
            let error = refused.error.expect("create refuses");
            assert!(error.contains("one line"), "{bad:?}: {error}");
        }
        assert!(stored(&state).await.is_empty(), "create wrote nothing");
        let Json(created) = create_as(state.clone(), request(" gpt-5 "), None).await;
        let id = created.data.expect("plain spaces stay tolerated").id;
        for bad in ["\ngpt-5\n", "\tgpt-5", padded.as_str()] {
            let Json(refused) = update_as(state.clone(), id.clone(), request(bad), None).await;
            assert!(refused.error.expect("update refuses").contains("one line"));
        }
        let lookup = id.clone();
        let kept = state
            .db
            .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &lookup))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            kept.agent_settings.and_then(|s| s.model).as_deref(),
            Some(" gpt-5 "),
            "update wrote nothing"
        );
    }
}
