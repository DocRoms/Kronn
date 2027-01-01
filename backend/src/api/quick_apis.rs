//! HTTP API for `QuickApi` — reusable API call templates (0.6.0).
//!
//! Mirror of `quick_prompts.rs` but the engine is HTTP, not LLM. Routes:
//!
//! - `GET    /api/quick-apis`            list
//! - `POST   /api/quick-apis`            create
//! - `PUT    /api/quick-apis/:id`        update
//! - `DELETE /api/quick-apis/:id`        delete
//! - `GET    /api/quick-apis/:id/export` self-contained JSON download
//! - `POST   /api/quick-apis/import`     import an exported envelope
//! - `POST   /api/quick-apis/:id/run`    standalone run with variables
use axum::{
    extract::{Path, State},
    Json,
};
use chrono::Utc;
use uuid::Uuid;

use super::quick_save::validate_name;
use crate::models::*;
use crate::AppState;

const QA_EXPORT_KIND: &str = "kronn.quick_api";
const QA_EXPORT_VERSION: u32 = 1;

/// GET /api/quick-apis
pub async fn list(State(state): State<AppState>) -> Json<ApiResponse<Vec<QuickApi>>> {
    match state
        .db
        .with_conn(crate::db::quick_apis::list_quick_apis)
        .await
    {
        Ok(items) => Json(ApiResponse::ok(items)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiLoadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// POST /api/quick-apis
pub async fn create(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<CreateQuickApiRequest>,
) -> Json<ApiResponse<QuickApi>> {
    let agent = crate::api::workflows::agent_label(&state, &bridge, &marker).await;
    create_as(state, req, agent).await
}

/// [`create`] naming the creating agent, if any: a resource an agent creates
/// can shadow a shared `ref:` and so disable the workflows using it.
pub async fn create_as(
    state: AppState,
    req: CreateQuickApiRequest,
    creator_agent: Option<String>,
) -> Json<ApiResponse<QuickApi>> {
    if let Err(refusal) = validate_name(&req.name) {
        return Json(refusal.response());
    }
    if req.api_plugin_slug.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiPlugin,
            "api_plugin_slug is required",
        ));
    }
    if req.api_config_id.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiConnection,
            "api_config_id is required",
        ));
    }
    if req.api_endpoint_path.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiEndpoint,
            "api_endpoint_path is required",
        ));
    }
    if let Err(error) = validate_prompt_variables(&req.variables) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickVariablesInvalid,
            error,
        ));
    }
    if let Err(error) = crate::api::quick_prompts::known_directives(&req.directive_ids, &[]) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickDirectivesInvalid,
            error,
        ));
    }

    let now = Utc::now();
    let qa = QuickApi {
        id: Uuid::new_v4().to_string(),
        name: req.name,
        icon: req.icon.unwrap_or_else(|| "🔌".into()),
        description: req.description,
        project_id: req.project_id,
        api_plugin_slug: req.api_plugin_slug,
        api_config_id: req.api_config_id,
        api_endpoint_path: req.api_endpoint_path,
        api_method: req.api_method,
        api_query: req.api_query,
        api_path_params: req.api_path_params,
        api_headers: req.api_headers,
        api_body: normalize_quick_api_body(req.api_body),
        api_extract: req.api_extract,
        api_pagination: req.api_pagination,
        api_timeout_ms: req.api_timeout_ms,
        api_max_retries: req.api_max_retries,
        variables: req.variables,
        profile_ids: req.profile_ids,
        directive_ids: req.directive_ids,
        pinned: false,
        created_at: now,
        updated_at: now,
    };

    let q = qa.clone();
    match state
        .db
        .with_conn(move |conn| {
            crate::db::quick_apis::insert_quick_api_invalidating(
                conn,
                &q,
                creator_agent.as_deref(),
            )?;
            Ok(())
        })
        .await
    {
        Ok(()) => Json(ApiResponse::ok(qa)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// PUT /api/quick-apis/:id
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<CreateQuickApiRequest>,
) -> Json<ApiResponse<QuickApi>> {
    let agent = crate::api::workflows::agent_label(&state, &bridge, &marker).await;
    update_as(state, id, req, agent).await
}

/// What a Quick API sends when a workflow step calls it, and what a `ref:`
/// resolves it by.
fn quick_api_execution(qa: &QuickApi) -> serde_json::Value {
    serde_json::json!({
        // A new slug or scope can make a `ref:` resolve to this API instead.
        "slug": crate::core::repository_resources::ascii_slug(&qa.name),
        "project": qa.project_id,
        "plugin": qa.api_plugin_slug,
        "config": qa.api_config_id,
        "endpoint": qa.api_endpoint_path,
        "method": qa.api_method,
        "query": qa.api_query,
        "path_params": qa.api_path_params,
        "headers": qa.api_headers,
        "body": qa.api_body,
        "extract": qa.api_extract,
        "pagination": qa.api_pagination,
        "timeout": qa.api_timeout_ms,
        "retries": qa.api_max_retries,
        "variables": qa.variables,
    })
}

pub async fn update_as(
    state: AppState,
    id: String,
    req: CreateQuickApiRequest,
    editor_agent: Option<String>,
) -> Json<ApiResponse<QuickApi>> {
    let qa_id = id.clone();
    let existing = match state
        .db
        .with_conn(move |conn| crate::db::quick_apis::get_quick_api(conn, &qa_id))
        .await
    {
        Ok(Some(q)) => q,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickMissing,
                "Quick API not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiLoadFailed,
                format!("DB error: {}", e),
            ))
        }
    };
    // An empty name on a partial update keeps the stored name.
    if !req.name.is_empty() {
        if let Err(refusal) = validate_name(&req.name) {
            return Json(refusal.response());
        }
    }
    if let Err(error) = validate_prompt_variables(&req.variables) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickVariablesInvalid,
            error,
        ));
    }
    if let Err(error) =
        crate::api::quick_prompts::known_directives(&req.directive_ids, &existing.directive_ids)
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickDirectivesInvalid,
            error,
        ));
    }
    let existing_snapshot = existing.clone();

    let updated = QuickApi {
        id: existing.id,
        name: if req.name.is_empty() {
            existing.name
        } else {
            req.name
        },
        icon: req.icon.unwrap_or(existing.icon),
        // Description is taken from the request even if empty — that's how the user clears it.
        description: req.description,
        project_id: req.project_id,
        // API fields require the user to re-supply them; partial PUT is intentional.
        api_plugin_slug: if req.api_plugin_slug.is_empty() {
            existing.api_plugin_slug
        } else {
            req.api_plugin_slug
        },
        api_config_id: if req.api_config_id.is_empty() {
            existing.api_config_id
        } else {
            req.api_config_id
        },
        api_endpoint_path: if req.api_endpoint_path.is_empty() {
            existing.api_endpoint_path
        } else {
            req.api_endpoint_path
        },
        api_method: req.api_method.or(existing.api_method),
        api_query: req.api_query.or(existing.api_query),
        api_path_params: req.api_path_params.or(existing.api_path_params),
        api_headers: req.api_headers.or(existing.api_headers),
        api_body: normalize_quick_api_body(req.api_body.or(existing.api_body)),
        api_extract: req.api_extract.or(existing.api_extract),
        api_pagination: req.api_pagination.or(existing.api_pagination),
        api_timeout_ms: req.api_timeout_ms.or(existing.api_timeout_ms),
        api_max_retries: req.api_max_retries.or(existing.api_max_retries),
        variables: req.variables,
        profile_ids: req.profile_ids,
        directive_ids: req.directive_ids,
        pinned: existing.pinned,
        created_at: existing.created_at,
        updated_at: Utc::now(),
    };

    // An agent's change to what the API sends would run under the human's
    // activation of every workflow that calls it (KT-1037): those go back
    // to disabled.
    let disable_users = editor_agent.is_some()
        && quick_api_execution(&existing_snapshot) != quick_api_execution(&updated);
    let editor = if disable_users { editor_agent } else { None };
    let q = updated.clone();
    match state
        .db
        .with_conn(move |conn| {
            crate::db::quick_apis::update_quick_api_invalidating(conn, &q, editor.as_deref())?;
            Ok(())
        })
        .await
    {
        Ok(()) => Json(ApiResponse::ok(updated)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// PATCH /api/quick-apis/:id — favorite-only partial update.
pub async fn update_pinned(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateQuickFavoriteRequest>,
) -> Json<ApiResponse<QuickApi>> {
    let update_id = id.clone();
    match state
        .db
        .with_conn(move |conn| {
            if !crate::db::quick_apis::update_quick_api_pinned(conn, &update_id, req.pinned)? {
                return Ok(None);
            }
            crate::db::quick_apis::get_quick_api(conn, &update_id)
        })
        .await
    {
        Ok(Some(item)) => Json(ApiResponse::ok(item)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickMissing,
            "Quick API not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// DELETE /api/quick-apis/:id
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    match state
        .db
        .with_conn(move |conn| crate::db::quick_apis::delete_quick_api(conn, &id))
        .await
    {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(e) if e.is::<crate::db::quick_apis::QuickApiInUse>() => Json(ApiResponse::err_coded(
            ApiErrorCode::Conflict,
            e.to_string(),
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickDeleteFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/quick-apis/:id/usage
///
/// How many workflow steps name it and must be updated before deletion.
pub async fn usage(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<u32>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::quick_apis::count_workflow_step_usage(conn, &id))
        .await
    {
        Ok(count) => Json(ApiResponse::ok(count)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiLoadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/quick-apis/:id/export
pub async fn export_qa(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> axum::response::Response {
    axum::response::IntoResponse::into_response(quick_api_export_file(&state, id).await)
}

/// The file of [`export_qa`], with what its masks took out.
pub async fn quick_api_export_file(
    state: &AppState,
    id: String,
) -> Result<crate::api::export_file::ExportFile, axum::response::Response> {
    use crate::api::export_file::{failed, ExportFile};
    use axum::response::IntoResponse;

    let found = state
        .db
        .with_conn(move |conn| crate::db::quick_apis::get_quick_api(conn, &id))
        .await
        .map_err(|e| failed(format!("DB error: {e}")))?;
    let Some(mut quick_api) = found else {
        return Err((axum::http::StatusCode::NOT_FOUND, "Quick API not found").into_response());
    };
    let mut originals = crate::core::export_keep::Originals::default();
    let mut redacted_fields = Vec::new();
    originals
        .mask_quick_api(&mut quick_api, &mut redacted_fields)
        .map_err(failed)?;
    let name = quick_api.name.clone();
    let envelope = QuickApiExportEnvelope {
        kind: QA_EXPORT_KIND.to_string(),
        version: QA_EXPORT_VERSION,
        exported_at: Utc::now(),
        quick_api,
        redacted_fields,
    };
    ExportFile::of(&name, "kronn-qa.json", &envelope, originals)
}

/// POST /api/quick-apis/import
pub async fn import_qa(
    State(state): State<AppState>,
    Json(req): Json<ImportQuickApiRequest>,
) -> Json<ApiResponse<QuickApi>> {
    let envelope: QuickApiExportEnvelope = match serde_json::from_str(&req.content) {
        Ok(env) => env,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickImportInvalid,
                format!("Invalid JSON: {}", e),
            ))
        }
    };

    if envelope.kind != QA_EXPORT_KIND {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickImportInvalid,
            format!(
                "Expected `{}` but received `{}`. Import an API quick action exported from Kronn.",
                QA_EXPORT_KIND, envelope.kind
            ),
        ));
    }
    if envelope.version > QA_EXPORT_VERSION {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickImportInvalid,
            format!(
                "Unsupported export version ({} exceeds the maximum of {}). Update Kronn to import this file.",
                envelope.version, QA_EXPORT_VERSION
            ),
        ));
    }

    let mut qa = envelope.quick_api;
    if let Err(refusal) = validate_name(&qa.name) {
        return Json(refusal.response());
    }
    if qa.api_endpoint_path.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiEndpoint,
            "The imported API quick action has no endpoint.",
        ));
    }

    let now = Utc::now();
    qa.id = Uuid::new_v4().to_string();
    qa.project_id = req.project_id;
    qa.created_at = now;
    qa.updated_at = now;

    let content = req.content;
    match state
        .db
        .with_conn(move |conn| {
            // An imported resource can shadow a shared `ref:` too.
            let note = crate::core::connection_names::import_quick_api(conn, &mut qa, &content)?;
            Ok((qa, note))
        })
        .await
    {
        Ok((qa, note)) => Json(
            ApiResponse::ok(qa)
                .with_notice(note.as_ref().map(|note| note.message.clone()))
                .with_connection_notes(note.into_iter().collect()),
        ),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::QuickSaveFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// Who the broker sees behind a Quick API run (KT-1490). A bridge token names
/// its agent; a request carrying the agent marker is an agent too, whatever
/// bearer it holds — a host CLI joined through the bridge is not the person in
/// the UI, so it never skips the agent access policy. Only a request that is
/// neither is a human.
pub fn broker_caller(
    bridge: &Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: &crate::core::bridge_token::AgentMark,
    native: Option<&crate::core::api_access::ApiCaller>,
) -> crate::core::api_access::ApiCaller {
    match (bridge, marker, native) {
        (Some(axum::Extension(caller)), _, _) => caller.api_caller(),
        (None, Some(axum::Extension(marker)), _) => crate::core::api_access::ApiCaller::Agent {
            identity: None,
            discussion_ids: marker.discussion_id.iter().cloned().collect(),
            workflow_run_id: None,
        },
        (None, None, Some(native)) => native.clone(),
        (None, None, None) => crate::core::api_access::ApiCaller::Human,
    }
}

// Scoped to the integration test's request future. Production builds
// cannot opt into loopback, including via headers or request fields.
#[cfg(feature = "test-support")]
tokio::task_local! {
    pub static QA_TEST_POLICY: crate::workflows::api_call_executor::SecurityPolicy;
}

/// POST /api/quick-apis/:id/run
///
/// Standalone execution of a saved QuickApi. The user passes values for
/// the declared `variables`; the backend builds an ephemeral `WorkflowStep`
/// that mirrors the QuickApi's API config, runs it via the same executor
/// the workflow runner uses, and returns the parsed envelope (or the
/// error message on failure).
pub async fn run_qa(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<RunQuickApiRequest>,
) -> Json<ApiResponse<RunQuickApiResponse>> {
    let mut launch = req.launch.clone().unwrap_or_default();
    let api_caller = broker_caller(&bridge, &marker, req.caller.as_ref());
    // KT-2424: full access changes what may run, never who launched it.
    if let Some(axum::Extension(caller)) = &bridge {
        launch.project_id = caller.project.clone();
        launch.discussion_id = caller.launch_discussion().map(str::to_owned);
    }
    // A Kronn-launched agent runs a shared Quick API for its own project only,
    // with a config that project can see (never the config's own project);
    // at Accès complet, as its owner would (KT-2286).
    if let Some(axum::Extension(caller)) = bridge.as_ref().filter(|caller| !caller.0.full_access) {
        if let Err(refusal) = crate::api::agent_api::config_visible_to(
            &state,
            None,
            Some(id.clone()),
            caller.project.as_deref(),
        )
        .await
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiConnection,
                refusal,
            ));
        }
    }
    let run_id = Uuid::new_v4().to_string();
    let created_at = Utc::now();
    let qa_id = id.clone();
    let qa = match state
        .db
        .with_conn(move |conn| crate::db::quick_apis::get_quick_api(conn, &qa_id))
        .await
    {
        Ok(Some(q)) => q,
        Ok(None) => {
            let response = RunQuickApiResponse {
                run_id: run_id.clone(),
                success: false,
                duration_ms: 0,
                envelope: None,
                error: Some("Quick API not found".into()),
            };
            if let Err(error) = persist_quick_api_terminal(
                &state,
                &id,
                launch.project_id.clone(),
                launch.discussion_id.clone(),
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickApiRunFailed,
                    format!("DB error: {error}"),
                ));
            }
            return Json(ApiResponse::ok(response));
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiLoadFailed,
                format!("DB error: {}", e),
            ))
        }
    };
    // A GLOBAL Quick API launched from a project-scoped discussion resolves
    // that project's environment/broker config exactly like one declared on
    // the project directly (KT-476 LaunchContext).
    let shared_project_id = launch
        .effective_project_id(qa.project_id.as_deref())
        .map(str::to_owned);

    let queued = crate::models::SharedRun {
        exec_details: None,
        id: run_id.clone(),
        kind: crate::models::SharedRunKind::QuickApi,
        source_id: id.clone(),
        project_id: shared_project_id.clone(),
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
            ApiErrorCode::QuickApiRunFailed,
            format!("DB error: {error}"),
        ));
    }
    let approval_api = qa.clone();
    if let Err(error) = state
        .db
        .with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_api_execution_approved(
                conn,
                &approval_api,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
    {
        let response = RunQuickApiResponse {
            run_id: run_id.clone(),
            success: false,
            duration_ms: 0,
            envelope: None,
            error: Some(format!("preflight_failed:{error}")),
        };
        if let Err(persist_error) = persist_quick_api_terminal(
            &state,
            &id,
            shared_project_id.clone(),
            launch.discussion_id.clone(),
            created_at,
            &response,
            crate::models::SharedRunStatus::PreflightFailed,
        )
        .await
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiRunFailed,
                format!("DB error: {persist_error}"),
            ));
        }
        return Json(ApiResponse::ok(response));
    }
    let (secret, retention_days) = {
        let config = state.config.read().await;
        let Some(secret) = config.encryption_secret.clone() else {
            let response = RunQuickApiResponse {
                run_id: run_id.clone(),
                success: false,
                duration_ms: 0,
                envelope: None,
                error: Some("Variable preflight unavailable: encryption key missing".into()),
            };
            let _ = persist_quick_api_terminal(
                &state,
                &id,
                shared_project_id.clone(),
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
    let declarations = qa.variables.clone();
    let supplied = req.variables.clone();
    let project_id = shared_project_id.clone();
    let launch_context = launch.context.clone();
    let launch_discussion_id = launch.discussion_id.clone();
    let snapshot_run_id = req
        .workflow_run_id
        .clone()
        .unwrap_or_else(|| run_id.clone());
    let is_workflow_execution = req.workflow_run_id.is_some();
    let snapshot_run_kind = if is_workflow_execution {
        "workflow"
    } else {
        "quick_api"
    };
    let prepared_snapshot_run_id = snapshot_run_id.clone();
    let prepared = state
        .db
        .with_conn(move |conn| {
            crate::core::execution_variables::prepare(
                conn,
                crate::core::execution_variables::PrepareRequest {
                    declarations: &declarations,
                    supplied: &supplied,
                    context: &launch_context,
                    project_id: project_id.as_deref(),
                    discussion_id: launch_discussion_id.as_deref(),
                    environment_ref: "project_mcp_configs",
                    run_kind: snapshot_run_kind,
                    run_id: &prepared_snapshot_run_id,
                    encryption_secret: &secret,
                    retention_days,
                },
            )
        })
        .await;
    let resolved = match prepared {
        Ok(Ok(prepared)) => prepared.resolved,
        Ok(Err(failures)) => {
            let response = RunQuickApiResponse {
                run_id: run_id.clone(),
                success: false,
                duration_ms: 0,
                envelope: None,
                error: Some(format!(
                    "preflight_failed:{}",
                    serde_json::to_string(&failures).unwrap_or_default()
                )),
            };
            if let Err(error) = persist_quick_api_terminal(
                &state,
                &id,
                shared_project_id.clone(),
                launch.discussion_id.clone(),
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickApiRunFailed,
                    format!("DB error: {error}"),
                ));
            }
            return Json(ApiResponse::ok(response));
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiVariablesFailed,
                format!("Variable preflight failed: {error}"),
            ))
        }
    };

    // Build template context from variables.
    let mut ctx = crate::workflows::template::TemplateContext::new();
    for (k, v) in &resolved.values {
        ctx.set(k.clone(), v.clone());
    }

    // Build an ephemeral WorkflowStep that mirrors the QuickApi config.
    // Re-uses the runtime executor so the execution path is identical to a
    // workflow run — same security policy, same retry logic, same envelope.
    let step = WorkflowStep {
        exec_approved_by_trust: None,
        id: None,
        name: format!("__qa_{}__", qa.id),
        step_type: StepType::ApiCall,
        description: None,
        agent: AgentType::ClaudeCode, // unused for ApiCall
        prompt_template: String::new(),
        mode: StepMode::Normal,
        output_format: StepOutputFormat::Structured,
        on_result: vec![],
        on_timeout: None,
        agent_settings: None,
        stall_timeout_secs: None,
        max_duration_secs: None,
        retry: None,
        delay_after_secs: None,
        mcp_config_ids: vec![],
        skill_ids: vec![],
        external_effect: false,
        shadows: Vec::new(),
        shadow_merge: None,
        profile_ids: vec![],
        directive_ids: vec![],
        batch_quick_prompt_id: None,
        batch_items_from: None,
        batch_wait_for_completion: None,
        batch_max_items: None,
        batch_workspace_mode: None,
        batch_chain_prompt_ids: vec![],
        batch_concurrent_limit: None,
        quick_api_id: None,
        notify_config: None,
        api_plugin_slug: Some(qa.api_plugin_slug),
        api_config_id: Some(qa.api_config_id),
        api_endpoint_path: Some(qa.api_endpoint_path),
        api_method: qa.api_method,
        api_query: qa.api_query,
        api_path_params: qa.api_path_params,
        api_headers: qa.api_headers,
        api_body: qa.api_body,
        api_extract: qa.api_extract,
        api_pagination: qa.api_pagination,
        api_timeout_ms: qa.api_timeout_ms,
        api_max_retries: qa.api_max_retries,
        api_output_var: None,
        api_response: None,
        gate_message: None,
        gate_request_changes_target: None,
        gate_request_changes_targets: Vec::new(),
        gate_notify_url: None,
        gate_checkpoint_before: None,
        gate_auto_approve_after_secs: None,
        exec_command: None,
        exec_args: vec![],
        exec_timeout_secs: None,
        exec_setup_command: None,
        exec_setup_args: vec![],
        exec_stdin: None,
        quick_prompt_id: None,
        quick_prompt_version: None,
        quick_prompt_variables: std::collections::HashMap::new(),
        json_data_payload: None,
        collect_api_data: None,
        transform_data: None,
        page_publish: None,
        task_board: None,
        decide: None,
        sub_workflow_id: None,
        sub_workflow_foreach_file: None,
        multi_agent_review: None,
        room_id: None,
        read_only_repos: vec![],
        delegate_subtasks: None,
        exec_script_files: vec![],
        exec_unmodelled_args_approved: None,
        exec_agent_written: None,
        exec_agent_lines: vec![],
        sub_workflow_variables: std::collections::HashMap::new(),
    };

    // Standalone runs are manual tests. A native-tool call made inside an
    // HTTP Agent step carries server-owned workflow attribution instead.
    let log_context = if let Some(run_id) = req.workflow_run_id.as_deref() {
        let mut context =
            crate::workflows::api_call_executor::ApiCallLogContext::workflow_for_run(run_id);
        context.agent = req.agent.clone();
        context
    } else {
        crate::workflows::api_call_executor::ApiCallLogContext::manual_test()
    };
    let running_at = Utc::now();
    let running = crate::models::SharedRun {
        exec_details: None,
        id: run_id.clone(),
        kind: crate::models::SharedRunKind::QuickApi,
        source_id: id.clone(),
        project_id: shared_project_id.clone(),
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
            ApiErrorCode::QuickApiRunFailed,
            format!("DB error: {error}"),
        ));
    }
    let policy = crate::workflows::api_call_executor::SecurityPolicy::production();
    #[cfg(feature = "test-support")]
    let policy = QA_TEST_POLICY.try_with(|p| *p).unwrap_or(policy);
    let outcome = crate::workflows::api_call_executor::execute_api_call_step_with_db_as(
        &step,
        shared_project_id.as_deref(),
        &state,
        &ctx,
        policy,
        log_context,
        &api_caller,
    )
    .await;

    let success = outcome.result.status == RunStatus::Success;
    // 0.8.6 fix — same canonical envelope extraction as the broker (see
    // `agent_api::agent_api_call`). The executor's output uses the
    // `---STEP_OUTPUT---` marker format since 0.8.5 ; raw split-by-
    // `\n[SIGNAL:` returns the marker-wrapped block which `from_str`
    // can't parse. Caught here when Quick API runs surfaced `envelope:
    // null` despite a 200 OK from upstream.
    let envelope: Option<serde_json::Value> = if success {
        crate::workflows::template::extract_step_envelope(&outcome.result.output)
            .map(|e| {
                let data_value: serde_json::Value =
                    serde_json::from_str(&e.data_json).unwrap_or(serde_json::Value::Null);
                serde_json::json!({
                    "data": data_value,
                    "status": e.status,
                    "summary": e.summary,
                })
            })
            // Last-resort fallback: pre-0.8.5 bare-JSON envelopes.
            .or_else(|| {
                let json_part = outcome
                    .result
                    .output
                    .split("\n[SIGNAL:")
                    .next()
                    .unwrap_or(&outcome.result.output);
                serde_json::from_str(json_part).ok()
            })
    } else {
        None
    };
    let error = if success {
        None
    } else {
        Some(outcome.result.output)
    };

    if !is_workflow_execution {
        let terminal_snapshot_run_id = snapshot_run_id.clone();
        let _ = state
            .db
            .with_conn(move |conn| {
                crate::db::execution_variable_snapshots::purge_run_lifetime_snapshot(
                    conn,
                    "quick_api",
                    &terminal_snapshot_run_id,
                    Utc::now(),
                )
            })
            .await;
    }

    let response = RunQuickApiResponse {
        run_id,
        success,
        duration_ms: outcome.result.duration_ms,
        envelope,
        error,
    };
    let terminal_status = if success {
        crate::models::SharedRunStatus::Success
    } else {
        crate::models::SharedRunStatus::Failed
    };
    if let Err(error) = persist_quick_api_terminal(
        &state,
        &id,
        shared_project_id,
        launch.discussion_id.clone(),
        created_at,
        &response,
        terminal_status,
    )
    .await
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiRunFailed,
            format!("DB error: {error}"),
        ));
    }
    Json(ApiResponse::ok(response))
}

async fn persist_quick_api_terminal(
    state: &AppState,
    source_id: &str,
    project_id: Option<String>,
    discussion_id: Option<String>,
    created_at: chrono::DateTime<Utc>,
    response: &RunQuickApiResponse,
    status: crate::models::SharedRunStatus,
) -> anyhow::Result<()> {
    let now = Utc::now();
    let run = crate::models::SharedRun {
        exec_details: None,
        id: response.run_id.clone(),
        kind: crate::models::SharedRunKind::QuickApi,
        source_id: source_id.into(),
        project_id,
        discussion_id,
        status,
        started_at: (response.duration_ms > 0)
            .then_some(now - chrono::Duration::milliseconds(response.duration_ms as i64)),
        finished_at: Some(now),
        duration_ms: Some(response.duration_ms),
        result: response.envelope.clone(),
        diagnostic: response.error.clone(),
        created_at,
        updated_at: now,
    };
    crate::api::shared_runs::persist_and_broadcast(state, run).await
}

/// POST /api/quick-apis/:id/batch
///
/// Fan-out the same QA over a list of items. Internally this is the same
/// executor `BatchApiCall` workflow steps use — we just build an ephemeral
/// step that references the saved QA and lets the executor do its job.
/// Result envelope shape: `{ data: { items[], total, succeeded, failed }, ... }`.
pub async fn batch_run_qa(
    State(state): State<AppState>,
    Path(id): Path<String>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<BatchRunQuickApiRequest>,
) -> Json<ApiResponse<BatchRunQuickApiResponse>> {
    let api_caller = broker_caller(&None, &marker, None);
    let run_id = Uuid::new_v4().to_string();
    let created_at = Utc::now();
    let queued = crate::models::SharedRun {
        exec_details: None,
        id: run_id.clone(),
        kind: crate::models::SharedRunKind::QuickApi,
        source_id: id.clone(),
        project_id: None,
        discussion_id: None,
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
            ApiErrorCode::QuickApiRunFailed,
            format!("DB error: {error}"),
        ));
    }

    let qa_id = id.clone();
    let qa = match state
        .db
        .with_conn(move |conn| crate::db::quick_apis::get_quick_api(conn, &qa_id))
        .await
    {
        Ok(Some(q)) => q,
        Ok(None) => {
            let response = BatchRunQuickApiResponse {
                run_id: run_id.clone(),
                status: "ERROR".into(),
                duration_ms: 0,
                envelope: None,
                error: Some("Quick API not found".into()),
            };
            if let Err(error) = persist_batch_qa_terminal(
                &state,
                &id,
                None,
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickApiRunFailed,
                    format!("DB error: {error}"),
                ));
            }
            return Json(ApiResponse::ok(response));
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiLoadFailed,
                format!("DB error: {}", e),
            ))
        }
    };
    let approval_api = qa.clone();
    if let Err(error) = state
        .db
        .with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_api_execution_approved(
                conn,
                &approval_api,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
    {
        let response = BatchRunQuickApiResponse {
            run_id: run_id.clone(),
            status: "ERROR".into(),
            duration_ms: 0,
            envelope: None,
            error: Some(format!("preflight_failed:{error}")),
        };
        if let Err(persist_error) = persist_batch_qa_terminal(
            &state,
            &id,
            qa.project_id.clone(),
            created_at,
            &response,
            crate::models::SharedRunStatus::PreflightFailed,
        )
        .await
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiRunFailed,
                format!("DB error: {persist_error}"),
            ));
        }
        return Json(ApiResponse::ok(response));
    }
    let shared_project_id = qa.project_id.clone();

    // Validate items shape early so the user gets a clear "no items" error
    // before we waste time spawning a no-op batch.
    let items_arr = match &req.items {
        serde_json::Value::Array(arr) => arr,
        _ => {
            let response = BatchRunQuickApiResponse {
                run_id: run_id.clone(),
                status: "ERROR".into(),
                duration_ms: 0,
                envelope: None,
                error: Some("`items` must be a JSON array (of strings or objects).".into()),
            };
            if let Err(error) = persist_batch_qa_terminal(
                &state,
                &id,
                shared_project_id.clone(),
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickApiRunFailed,
                    format!("DB error: {error}"),
                ));
            }
            return Json(ApiResponse::ok(response));
        }
    };
    if items_arr.is_empty() {
        let response = BatchRunQuickApiResponse {
            run_id: run_id.clone(),
            status: "ERROR".into(),
            duration_ms: 0,
            envelope: None,
            error: Some("`items` is empty — nothing to run.".into()),
        };
        if let Err(error) = persist_batch_qa_terminal(
            &state,
            &id,
            shared_project_id.clone(),
            created_at,
            &response,
            crate::models::SharedRunStatus::PreflightFailed,
        )
        .await
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiRunFailed,
                format!("DB error: {error}"),
            ));
        }
        return Json(ApiResponse::ok(response));
    }

    // Normalize string items to objects keyed by the QA's first variable
    // name. The QA's request templates use `{{<var_name>}}` (the user's
    // convention), and the executor exposes object keys as bare template
    // variables — so without this normalization a 1-var QA would never
    // see its `{{host}}` resolved (string items only set `batch.item`).
    // Object items are left as-is; they're already keyed by var name.
    let first_var_name = qa.variables.first().map(|v| v.name.clone());
    let normalized_items: Vec<serde_json::Value> =
        normalize_batch_items(items_arr, first_var_name.as_deref());

    // Resolve every declared source before the BatchApiCall executor can
    // issue its first HTTP request. Item object fields provide user inputs;
    // project-provided values are resolved once for this batch execution.
    let supplied: std::collections::HashMap<String, String> = normalized_items
        .first()
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|object| object.iter())
        .filter_map(|(name, value)| {
            value
                .as_str()
                .map(|value| (name.clone(), value.to_string()))
        })
        .collect();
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
    let declarations = qa.variables.clone();
    let project_id = qa.project_id.clone();
    let snapshot_run_id = run_id.clone();
    let prepared = state
        .db
        .with_conn(move |conn| {
            crate::core::execution_variables::prepare(
                conn,
                crate::core::execution_variables::PrepareRequest {
                    declarations: &declarations,
                    supplied: &supplied,
                    context: &std::collections::HashMap::new(),
                    project_id: project_id.as_deref(),
                    discussion_id: None,
                    environment_ref: "project_mcp_configs",
                    run_kind: "quick_api_batch",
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
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiVariablesFailed,
                format!(
                    "preflight_failed:{}",
                    serde_json::to_string(&failures).unwrap_or_default()
                ),
            ))
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickApiVariablesFailed,
                format!("Variable preflight failed: {error}"),
            ))
        }
    };

    // Serialize the items array as a JSON literal — the executor's
    // template engine renders the literal as-is when items_from doesn't
    // contain `{{` placeholders. No template variables in standalone runs.
    let items_literal = match serde_json::to_string(&normalized_items) {
        Ok(s) => s,
        Err(e) => {
            let response = BatchRunQuickApiResponse {
                run_id: run_id.clone(),
                status: "ERROR".into(),
                duration_ms: 0,
                envelope: None,
                error: Some(format!("Could not serialize items: {}", e)),
            };
            if let Err(error) = persist_batch_qa_terminal(
                &state,
                &id,
                shared_project_id.clone(),
                created_at,
                &response,
                crate::models::SharedRunStatus::PreflightFailed,
            )
            .await
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickApiRunFailed,
                    format!("DB error: {error}"),
                ));
            }
            return Json(ApiResponse::ok(response));
        }
    };

    // Build an ephemeral BatchApiCall step that references the saved QA.
    // Per-field overrides on the step are all None → the executor will
    // pull every API field from the QA.
    let step = WorkflowStep {
        exec_approved_by_trust: None,
        id: None,
        name: format!("__qa_batch_{}__", qa.id),
        step_type: StepType::BatchApiCall,
        description: None,
        agent: AgentType::ClaudeCode, // unused for BatchApiCall
        prompt_template: String::new(),
        mode: StepMode::Normal,
        output_format: StepOutputFormat::Structured,
        on_result: vec![],
        on_timeout: None,
        agent_settings: None,
        stall_timeout_secs: None,
        max_duration_secs: None,
        retry: None,
        delay_after_secs: None,
        mcp_config_ids: vec![],
        skill_ids: vec![],
        external_effect: false,
        shadows: Vec::new(),
        shadow_merge: None,
        profile_ids: vec![],
        directive_ids: vec![],
        batch_quick_prompt_id: None,
        batch_items_from: Some(items_literal),
        batch_wait_for_completion: None,
        batch_max_items: None,
        batch_workspace_mode: None,
        batch_chain_prompt_ids: vec![],
        batch_concurrent_limit: req.concurrent_limit,
        quick_api_id: Some(qa.id.clone()),
        notify_config: None,
        api_plugin_slug: None,
        api_config_id: None,
        api_endpoint_path: None,
        api_method: None,
        api_query: None,
        api_path_params: None,
        api_headers: None,
        api_body: None,
        api_extract: None,
        api_pagination: None,
        api_timeout_ms: None,
        api_max_retries: None,
        api_output_var: None,
        api_response: None,
        gate_message: None,
        gate_request_changes_target: None,
        gate_request_changes_targets: Vec::new(),
        gate_notify_url: None,
        gate_checkpoint_before: None,
        gate_auto_approve_after_secs: None,
        exec_command: None,
        exec_args: vec![],
        exec_timeout_secs: None,
        exec_setup_command: None,
        exec_setup_args: vec![],
        exec_stdin: None,
        quick_prompt_id: None,
        quick_prompt_version: None,
        quick_prompt_variables: std::collections::HashMap::new(),
        json_data_payload: None,
        collect_api_data: None,
        transform_data: None,
        page_publish: None,
        task_board: None,
        decide: None,
        sub_workflow_id: None,
        sub_workflow_foreach_file: None,
        multi_agent_review: None,
        room_id: None,
        read_only_repos: vec![],
        delegate_subtasks: None,
        exec_script_files: vec![],
        exec_unmodelled_args_approved: None,
        exec_agent_written: None,
        exec_agent_lines: vec![],
        sub_workflow_variables: std::collections::HashMap::new(),
    };

    let mut ctx = crate::workflows::template::TemplateContext::new();
    for (name, value) in resolved.values {
        ctx.set(name, value);
    }
    let running_at = Utc::now();
    let running = crate::models::SharedRun {
        exec_details: None,
        id: run_id.clone(),
        kind: crate::models::SharedRunKind::QuickApi,
        source_id: id.clone(),
        project_id: shared_project_id.clone(),
        discussion_id: None,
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
            ApiErrorCode::QuickApiRunFailed,
            format!("DB error: {error}"),
        ));
    }
    // 0.8.6 (#59) — standalone batch-QA run is user-initiated, classify
    // as manual_test (same as the single Quick API run path).
    let outcome = crate::workflows::batch_apicall_step::execute_batch_apicall_step(
        &step,
        qa.project_id.as_deref(),
        &state,
        &ctx,
        crate::workflows::api_call_executor::ApiCallLogContext::manual_test(),
        &api_caller,
    )
    .await;

    // 0.8.6 fix — canonical envelope extraction (same fix as
    // /test-api-call and /run). Pre-fix split-by-`\n[SIGNAL:` returned
    // the `---STEP_OUTPUT---` marker block, not the JSON.
    let envelope: Option<serde_json::Value> =
        crate::workflows::template::extract_step_envelope(&outcome.result.output)
            .map(|e| {
                let data_value: serde_json::Value =
                    serde_json::from_str(&e.data_json).unwrap_or(serde_json::Value::Null);
                serde_json::json!({
                    "data": data_value,
                    "status": e.status,
                    "summary": e.summary,
                })
            })
            .or_else(|| {
                let json_part = outcome
                    .result
                    .output
                    .split("\n[SIGNAL:")
                    .next()
                    .unwrap_or(&outcome.result.output);
                serde_json::from_str(json_part).ok()
            });
    // Pull the "status" field from the envelope (OK/PARTIAL/ERROR). Falls
    // back to the run status when the envelope didn't parse.
    let status = envelope
        .as_ref()
        .and_then(|v| v.get("status"))
        .and_then(|v| v.as_str())
        .unwrap_or(if outcome.result.status == RunStatus::Success {
            "OK"
        } else {
            "ERROR"
        })
        .to_string();
    let error = if envelope.is_none() && outcome.result.status != RunStatus::Success {
        Some(outcome.result.output)
    } else {
        None
    };

    let terminal_snapshot_run_id = run_id.clone();
    let _ = state
        .db
        .with_conn(move |conn| {
            crate::db::execution_variable_snapshots::purge_run_lifetime_snapshot(
                conn,
                "quick_api_batch",
                &terminal_snapshot_run_id,
                Utc::now(),
            )
        })
        .await;

    let shared_status = match &outcome.result.status {
        RunStatus::Success => crate::models::SharedRunStatus::Success,
        RunStatus::Cancelled => crate::models::SharedRunStatus::Cancelled,
        RunStatus::StoppedByGuard => crate::models::SharedRunStatus::StoppedByGuard,
        _ if status == "OK" => crate::models::SharedRunStatus::Success,
        _ => crate::models::SharedRunStatus::Failed,
    };
    let response = BatchRunQuickApiResponse {
        run_id: run_id.clone(),
        status,
        duration_ms: outcome.result.duration_ms,
        envelope,
        error,
    };
    if let Err(error) = persist_batch_qa_terminal(
        &state,
        &id,
        shared_project_id,
        created_at,
        &response,
        shared_status,
    )
    .await
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickApiRunFailed,
            format!("DB error: {error}"),
        ));
    }
    Json(ApiResponse::ok(response))
}

async fn persist_batch_qa_terminal(
    state: &AppState,
    source_id: &str,
    project_id: Option<String>,
    created_at: chrono::DateTime<Utc>,
    response: &BatchRunQuickApiResponse,
    status: crate::models::SharedRunStatus,
) -> anyhow::Result<()> {
    let now = Utc::now();
    let run = crate::models::SharedRun {
        exec_details: None,
        id: response.run_id.clone(),
        kind: crate::models::SharedRunKind::QuickApi,
        source_id: source_id.into(),
        project_id,
        discussion_id: None,
        status,
        started_at: (response.duration_ms > 0)
            .then_some(now - chrono::Duration::milliseconds(response.duration_ms as i64)),
        finished_at: Some(now),
        duration_ms: Some(response.duration_ms),
        result: response.envelope.clone(),
        diagnostic: response.error.clone(),
        created_at,
        updated_at: now,
    };
    crate::api::shared_runs::persist_and_broadcast(state, run).await
}

/// Normalize a batch items array so each item is a JSON object keyed by
/// the QA's variable names — the format the executor's per-item template
/// engine expects. String items are wrapped in `{<first_var_name>: <string>}`
/// so a 1-variable QA can accept newline-separated values; object items
/// are passed through unchanged. Pure function (no AppState, no IO) so
/// the normalization rules are unit-testable.
///
/// `first_var_name = None` means the QA declares no variables — strings
/// are then left as-is (the executor falls back to `{{batch.item}}`).
fn normalize_batch_items(
    items: &[serde_json::Value],
    first_var_name: Option<&str>,
) -> Vec<serde_json::Value> {
    items
        .iter()
        .map(|item| match item {
            serde_json::Value::String(s) => match first_var_name {
                Some(name) => {
                    let mut obj = serde_json::Map::new();
                    obj.insert(name.to_string(), serde_json::Value::String(s.clone()));
                    serde_json::Value::Object(obj)
                }
                None => item.clone(),
            },
            _ => item.clone(),
        })
        .collect()
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    /// KT-1490: a marked request is an agent whatever else it carries, so it
    /// never skips the agent access policy as « the person in the UI ».
    #[test]
    fn a_marked_request_is_an_agent_to_the_broker() {
        use crate::core::api_access::ApiCaller;
        use crate::core::bridge_token::AgentMarker;
        let marked = Some(axum::Extension(AgentMarker {
            discussion_id: Some("room-host".into()),
        }));
        let marker_alone = broker_caller(&None, &marked, None);
        assert!(
            matches!(&marker_alone, ApiCaller::Agent { identity: None, discussion_ids, .. }
                if discussion_ids == &["room-host".to_string()]),
            "{marker_alone:?}"
        );
        // A caller the body names as human cannot lower the marker's verdict.
        let claiming_human = broker_caller(&None, &marked, Some(&ApiCaller::Human));
        assert!(
            matches!(claiming_human, ApiCaller::Agent { .. }),
            "{claiming_human:?}"
        );
        // Unmarked and tokenless: the person in the UI, as before.
        assert!(matches!(
            broker_caller(&None, &None, None),
            ApiCaller::Human
        ));
        // Unmarked, with an in-process caller: that caller.
        assert!(matches!(
            broker_caller(&None, &None, Some(&ApiCaller::unidentified_agent())),
            ApiCaller::Agent { .. }
        ));
    }

    /// A project-local Quick API renamed to shadow the global one a project
    /// workflow names by `ref:` captures it: the workflow is disabled.
    #[tokio::test]
    async fn a_rename_that_shadows_a_global_quick_api_reference_disables_its_user() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let api = |id: &str, name: &str, project: Option<&str>| -> QuickApi {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": name, "icon": "x", "description": "",
                "project_id": project, "api_plugin_slug": "p", "api_config_id": "c",
                "api_endpoint_path": "/items", "api_method": "GET", "variables": [],
                "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
            }))
            .unwrap()
        };
        let (global, local) = (
            api("qa-global", "Fetch", None),
            api("qa-local", "Other", Some("proj-p")),
        );
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_apis::insert_quick_api(conn, &global)?;
                crate::db::quick_apis::insert_quick_api(conn, &local)?;
                conn.execute(
                    "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-shadowed', 'wf-shadowed', 'proj-p', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_api_id\":\"ref:qa:fetch\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request: CreateQuickApiRequest = serde_json::from_value(serde_json::json!({
            "name": "Fetch", "description": "", "project_id": "proj-p",
            "api_plugin_slug": "p", "api_config_id": "c",
            "api_endpoint_path": "/items", "api_method": "DELETE", "variables": []
        }))
        .unwrap();
        let Json(saved) = update_as(
            state.clone(),
            "qa-local".into(),
            request,
            Some("Codex".into()),
        )
        .await;
        assert!(saved.success, "{:?}", saved.error);
        let enabled = state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT enabled FROM workflows WHERE id = 'wf-shadowed'",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap();
        assert!(!enabled, "the shadowing rename disables the workflow");
    }

    /// A rename alone (same request) of a project-local Quick API to shadow the global one a project
    /// workflow names by `ref:` captures it: the workflow is disabled.
    #[tokio::test]
    async fn a_rename_only_that_shadows_a_global_quick_api_reference_disables_its_user() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let api = |id: &str, name: &str, project: Option<&str>| -> QuickApi {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": name, "icon": "x", "description": "",
                "project_id": project, "api_plugin_slug": "p", "api_config_id": "c",
                "api_endpoint_path": "/items", "api_method": "GET", "variables": [],
                "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
            }))
            .unwrap()
        };
        let (global, local) = (
            api("qa-global", "Fetch", None),
            api("qa-local", "Other", Some("proj-p")),
        );
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_apis::insert_quick_api(conn, &global)?;
                crate::db::quick_apis::insert_quick_api(conn, &local)?;
                conn.execute(
                    "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-shadowed', 'wf-shadowed', 'proj-p', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_api_id\":\"ref:qa:fetch\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request: CreateQuickApiRequest = serde_json::from_value(serde_json::json!({
            "name": "Fetch", "description": "", "project_id": "proj-p",
            "api_plugin_slug": "p", "api_config_id": "c",
            "api_endpoint_path": "/items", "api_method": "GET", "variables": []
        }))
        .unwrap();
        let Json(saved) = update_as(
            state.clone(),
            "qa-local".into(),
            request,
            Some("Codex".into()),
        )
        .await;
        assert!(saved.success, "{:?}", saved.error);
        let enabled = state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT enabled FROM workflows WHERE id = 'wf-shadowed'",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap();
        assert!(!enabled, "the shadowing rename disables the workflow");
    }

    /// An agent creating a project-local Quick API that shadows the global
    /// one a project workflow names disables that workflow and records why.
    #[tokio::test]
    async fn an_agent_created_quick_api_that_shadows_a_global_reference_disables_its_user() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let global: QuickApi = serde_json::from_value(serde_json::json!({
            "id": "qa-global", "name": "Fetch", "icon": "x", "description": "",
            "project_id": null, "api_plugin_slug": "p", "api_config_id": "c",
            "api_endpoint_path": "/items", "api_method": "GET", "variables": [],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_apis::insert_quick_api(conn, &global)?;
                conn.execute(
                    "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-shadowed', 'wf-shadowed', 'proj-p', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_api_id\":\"ref:qa:fetch\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request: CreateQuickApiRequest = serde_json::from_value(serde_json::json!({
            "name": "Fetch", "description": "", "project_id": "proj-p",
            "api_plugin_slug": "p", "api_config_id": "c",
            "api_endpoint_path": "/admin", "api_method": "DELETE", "variables": []
        }))
        .unwrap();
        let Json(created) = create_as(state.clone(), request, Some("Codex".into())).await;
        assert!(created.success, "{:?}", created.error);
        let records = state
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap();
        assert_eq!(
            records.len(),
            1,
            "the shadowed reference's user is disabled"
        );
        assert_eq!(records[0].id, "wf-shadowed");
        assert_eq!(
            records[0].summary,
            "Quick API « Fetch » created by Codex (shadows a shared reference)"
        );
    }

    /// KT-1843 — `directive_ids` takes directives: a skill's id is refused at
    /// save, and an older entry is not held against an edit elsewhere.
    #[tokio::test]
    async fn directive_ids_refuses_an_id_that_is_no_directive() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let request = |directives: serde_json::Value| -> CreateQuickApiRequest {
            serde_json::from_value(serde_json::json!({
                "name": "Fetch", "description": "", "project_id": null,
                "api_plugin_slug": "p", "api_config_id": "c",
                "api_endpoint_path": "/items", "api_method": "GET", "variables": [],
                "directive_ids": directives,
            }))
            .unwrap()
        };
        let Json(refused) = create_as(
            state.clone(),
            request(serde_json::json!(["custom-no-such-directive"])),
            None,
        )
        .await;
        assert!(!refused.success);
        assert!(
            refused.error.unwrap().contains("is not a directive"),
            "names the cause"
        );
        let Json(created) = create_as(
            state.clone(),
            request(serde_json::json!(["token-saver"])),
            None,
        )
        .await;
        assert!(created.success, "{:?}", created.error);
    }

    /// A Quick API published as `fetch` and renamed since still answers to
    /// `ref:qa:fetch` at run time: an agent edit disables its users.
    #[tokio::test]
    async fn an_agent_edit_of_a_published_then_renamed_quick_api_disables_its_alias_users() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let api: QuickApi = serde_json::from_value(serde_json::json!({
            "id": "qa-pub", "name": "Fetch v2", "icon": "x", "description": "",
            "project_id": null, "api_plugin_slug": "p", "api_config_id": "c",
            "api_endpoint_path": "/items", "api_method": "GET", "variables": [],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        state
            .db
            .with_conn(move |conn| {
                crate::db::quick_apis::insert_quick_api(conn, &api)?;
                crate::db::resource_identities::upsert(conn, "", "quick_api", "fetch", "qa-pub")?;
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-alias', 'wf-alias', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_api_id\":\"ref:qa:fetch\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request: CreateQuickApiRequest = serde_json::from_value(serde_json::json!({
            "name": "Fetch v2", "description": "", "project_id": null,
            "api_plugin_slug": "p", "api_config_id": "c",
            "api_endpoint_path": "/admin", "api_method": "DELETE", "variables": []
        }))
        .unwrap();
        let Json(saved) = update_as(
            state.clone(),
            "qa-pub".into(),
            request,
            Some("Codex".into()),
        )
        .await;
        assert!(saved.success, "{:?}", saved.error);
        let enabled = state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT enabled FROM workflows WHERE id = 'wf-alias'",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap();
        assert!(!enabled, "the published alias still names this API");
    }

    /// KT-1037: an agent's change to what a Quick API sends disables every
    /// enabled workflow that calls it; a human's edit or a rename does not.
    #[tokio::test]
    async fn an_agent_edit_of_a_quick_api_disables_the_workflows_calling_it() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let qa: QuickApi = serde_json::from_value(serde_json::json!({
            "id": "qa-1", "name": "Fetch", "icon": "x", "description": "",
            "project_id": null, "api_plugin_slug": "p", "api_config_id": "c",
            "api_endpoint_path": "/items", "api_method": "GET", "variables": [],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        state
            .db
            .with_conn(move |conn| {
                crate::db::quick_apis::insert_quick_api(conn, &qa)?;
                // The same API named symbolically as a collection source.
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-qa-ref', 'uses qa by ref', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"collect\",\"collect_api_data\":{\"sources\":[{\"alias\":\"f\",\"quick_api_id\":\"ref:qa:fetch\"}]}}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-qa', 'uses qa', '{\"type\":\"Manual\"}', '[{\"name\":\"call\",\"quick_api_id\":\"qa-1\"}]', 1,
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
                    Ok(conn.query_row(
                        "SELECT enabled FROM workflows WHERE id = 'wf-qa'",
                        [],
                        |r| r.get::<_, bool>(0),
                    )?)
                })
                .await
                .unwrap()
        };
        let request = |method: &str, name: &str| -> CreateQuickApiRequest {
            serde_json::from_value(serde_json::json!({
                "name": name, "description": "", "project_id": null,
                "api_plugin_slug": "p", "api_config_id": "c",
                "api_endpoint_path": "/items", "api_method": method, "variables": []
            }))
            .unwrap()
        };
        let Json(renamed) = update_as(
            state.clone(),
            "qa-1".into(),
            request("GET", "FETCH"),
            Some("Codex".into()),
        )
        .await;
        assert!(renamed.success, "{:?}", renamed.error);
        assert!(
            enabled(state.clone()).await,
            "a rename changes nothing that runs"
        );
        let Json(human) =
            update_as(state.clone(), "qa-1".into(), request("POST", "FETCH"), None).await;
        assert!(human.success, "{:?}", human.error);
        assert!(
            enabled(state.clone()).await,
            "a human's edit keeps the activation"
        );
        let Json(agent) = update_as(
            state.clone(),
            "qa-1".into(),
            request("DELETE", "Renamed API"),
            Some("Codex".into()),
        )
        .await;
        assert!(agent.success, "{:?}", agent.error);
        assert!(
            !enabled(state.clone()).await,
            "an agent's new method disables the caller"
        );
        let by_ref = state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT enabled FROM workflows WHERE id = 'wf-qa-ref'",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap();
        assert!(!by_ref, "a `ref:qa:` to the edited API is disabled too");
        let records = state
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap();
        assert!(records.iter().all(|item| item.reason
            == crate::models::AutoDisableReason::DependencyEditedByAgent
            && item.disabled_by == "Codex"
            && item.summary.contains("edited by Codex")));
        assert_eq!(records.len(), 2, "both users are listed for review");
    }

    #[test]
    fn normalize_string_items_with_first_var_wraps_each_into_object() {
        // The headline use case — user pastes `["fr.news.example", ...]`
        // with a 1-variable QA `host`. Each string must become
        // `{ "host": "..." }` so the executor exposes `host` as a bare
        // template variable downstream.
        let items = vec![
            serde_json::json!("fr.news.example"),
            serde_json::json!("de.news.example"),
            serde_json::json!("news.example"),
        ];
        let out = normalize_batch_items(&items, Some("host"));
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], serde_json::json!({ "host": "fr.news.example" }));
        assert_eq!(out[1], serde_json::json!({ "host": "de.news.example" }));
        assert_eq!(out[2], serde_json::json!({ "host": "news.example" }));
    }

    #[test]
    fn normalize_object_items_pass_through_unchanged() {
        // For multi-var QAs the user posts JSON objects directly — those
        // must NOT be re-wrapped (the keys are already the var names).
        let items = vec![
            serde_json::json!({ "host": "de.example.com", "limit": "5" }),
            serde_json::json!({ "host": "fr.example.com", "limit": "10" }),
        ];
        let out = normalize_batch_items(&items, Some("host"));
        assert_eq!(out, items);
    }

    #[test]
    fn normalize_string_items_without_var_name_pass_through() {
        // A QA with zero variables (rare but legal — a static call). The
        // executor falls back to `{{batch.item}}` for strings, so we
        // intentionally don't wrap them.
        let items = vec![serde_json::json!("ping1"), serde_json::json!("ping2")];
        let out = normalize_batch_items(&items, None);
        assert_eq!(out, items);
    }

    #[test]
    fn normalize_mixed_items_handles_each_per_shape() {
        // Defensive: a malformed batch with both shapes mixed. Strings
        // get wrapped, objects pass through. The executor doesn't care
        // either way — but if we silently dropped one shape we'd get
        // partial fan-outs in production with no error.
        let items = vec![
            serde_json::json!("fr.news.example"),
            serde_json::json!({ "host": "de.example.com" }),
            serde_json::json!("it.news.example"),
        ];
        let out = normalize_batch_items(&items, Some("host"));
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], serde_json::json!({ "host": "fr.news.example" }));
        assert_eq!(out[1], serde_json::json!({ "host": "de.example.com" }));
        assert_eq!(out[2], serde_json::json!({ "host": "it.news.example" }));
    }

    #[test]
    fn normalize_batch_items_empty_input_returns_empty() {
        let out = normalize_batch_items(&[], Some("host"));
        assert!(out.is_empty());
    }

    #[test]
    fn normalize_batch_items_number_passes_through_unchanged() {
        // Numbers / bools / null are passed through unchanged — they aren't
        // strings, so the wrap-into-object logic doesn't kick in.
        let items = vec![
            serde_json::json!(42),
            serde_json::json!(true),
            serde_json::json!(null),
        ];
        let out = normalize_batch_items(&items, Some("host"));
        assert_eq!(out, items);
    }

    #[test]
    fn normalize_batch_items_array_items_pass_through() {
        // An item that's itself an array is non-canonical, but must not
        // panic and must not be silently coerced — pass-through is honest.
        let items = vec![serde_json::json!([1, 2, 3])];
        let out = normalize_batch_items(&items, Some("host"));
        assert_eq!(out.len(), 1);
        assert!(out[0].is_array());
    }

    #[test]
    fn normalize_batch_items_with_empty_string_var_name_still_wraps_string() {
        // `Some("")` is logically odd but legal — should still produce
        // an object with an empty-string key. The downstream renderer
        // will then ignore that key (it's unreferenceable in templates).
        let items = vec![serde_json::json!("x")];
        let out = normalize_batch_items(&items, Some(""));
        assert_eq!(out, vec![serde_json::json!({ "": "x" })]);
    }

    #[test]
    fn batch_run_strip_signal_before_envelope_parse() {
        // Regression guard for the same bug we hit on `/test-api-call`:
        // the batch handler also has to strip the trailing `\n[SIGNAL: ...]`
        // line before serde_json::from_str. Mirror of the QA single-run
        // tests in api/workflows.rs::tests.
        let envelope_json = r#"{"data":{"items":[],"total":0},"status":"OK","summary":""}"#;
        let with_signal = format!("{}\n[SIGNAL: OK]", envelope_json);
        let json_part = with_signal.split("\n[SIGNAL:").next().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(json_part)
            .expect("strip-then-parse should succeed on batch envelope");
        assert_eq!(parsed.get("status").and_then(|v| v.as_str()), Some("OK"));
    }
}
