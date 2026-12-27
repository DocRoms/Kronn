use axum::extract::{Path, State};
use axum::Json;
use std::collections::HashMap;

use crate::core::launch_context::LaunchContext;
use crate::db::discussion_actions::{
    ActionCompletion, ClaimLaunchOutcome, DiscussionAction, DiscussionActionKind,
    DiscussionActionState, LaunchDiscussionActionRequest,
};
use crate::models::{ApiErrorCode, ApiResponse, RunQuickApiRequest, RunQuickExecRequest};
use crate::AppState;

pub async fn list_for_discussion(
    State(state): State<AppState>,
    Path(discussion_id): Path<String>,
) -> Json<ApiResponse<Vec<crate::db::discussion_actions::DiscussionAction>>> {
    let result = state
        .db
        .with_conn(move |conn| {
            crate::db::discussion_actions::list_for_discussion(
                crate::db::kronn_action_engine::Reconcile::Projected,
                conn,
                &discussion_id,
            )
        })
        .await;
    match result {
        Ok(actions) => Json(ApiResponse::ok(actions)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionActionRead,
            format!("DB error: {error}"),
        )),
    }
}

pub async fn get(
    State(state): State<AppState>,
    Path(action_id): Path<String>,
) -> Json<ApiResponse<crate::db::discussion_actions::DiscussionAction>> {
    let result = state
        .db
        .with_conn(move |conn| {
            crate::db::discussion_actions::get(
                crate::db::kronn_action_engine::Reconcile::Persisted,
                conn,
                &action_id,
            )
        })
        .await;
    match result {
        Ok(Some(action)) => Json(ApiResponse::ok(action)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionActionMissing,
            "Action not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionActionRead,
            format!("DB error: {error}"),
        )),
    }
}

pub async fn cancel(
    State(state): State<AppState>,
    Path(action_id): Path<String>,
) -> Json<ApiResponse<crate::db::discussion_actions::DiscussionAction>> {
    let result = state
        .db
        .with_conn(move |conn| crate::db::discussion_actions::cancel(conn, &action_id))
        .await;
    match result {
        Ok(Some(action)) => Json(ApiResponse::ok(action)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionActionMissing,
            "Action not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionActionCancel,
            format!("DB error: {error}"),
        )),
    }
}

pub async fn launch(
    State(state): State<AppState>,
    Path(action_id): Path<String>,
    Json(request): Json<LaunchDiscussionActionRequest>,
) -> Json<ApiResponse<DiscussionAction>> {
    let step_agents = request.step_agents.unwrap_or_default();
    if !step_agents.is_empty() {
        if let Err(error) = precheck_step_agents(&state, &action_id, &step_agents).await {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionActionAgents,
                error,
            ));
        }
    }
    let claim_id = action_id.clone();
    let supplied = request.variables;
    let claimed = state
        .db
        .with_conn(move |conn| {
            crate::db::discussion_actions::claim_launch(conn, &claim_id, &supplied)
        })
        .await;
    let (action, variables) = match claimed {
        Ok(Some(ClaimLaunchOutcome::Existing(action))) => {
            return Json(ApiResponse::ok(action));
        }
        Ok(Some(ClaimLaunchOutcome::Claimed { action, variables })) => (action, variables),
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionActionMissing,
                "Action not found",
            ))
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionActionLaunch,
                format!("Preflight failed: {error}"),
            ))
        }
    };

    let action_for_run = action.clone();
    tokio::spawn(async move {
        execute_claimed_action(state, action_for_run, variables, step_agents).await;
    });
    Json(ApiResponse::ok(action))
}

/// KT-1025 — agent choices only fit a workflow action; checked before the
/// claim so a refusal leaves the card on its offer.
async fn precheck_step_agents(
    state: &AppState,
    action_id: &str,
    step_agents: &crate::models::StepAgents,
) -> Result<(), String> {
    let lookup_id = action_id.to_string();
    let action = state
        .db
        .with_conn(move |conn| {
            crate::db::discussion_actions::get(
                crate::db::kronn_action_engine::Reconcile::Persisted,
                conn,
                &lookup_id,
            )
        })
        .await
        .map_err(|error| format!("DB error: {error}"))?
        .ok_or_else(|| "Action not found".to_string())?;
    if action.kind != DiscussionActionKind::Workflow {
        return Err("`step_agents` applies only to a workflow action".into());
    }
    crate::api::workflows::precheck_step_agents(state, &action.target_id, step_agents).await
}

async fn persist_completion(state: &AppState, action_id: String, completion: ActionCompletion) {
    let logged_action_id = action_id.clone();
    if let Err(error) = state
        .db
        .with_conn(move |conn| {
            crate::db::discussion_actions::complete(conn, &action_id, completion)
        })
        .await
    {
        tracing::error!(action_id = %logged_action_id, error = %error, "discussion action completion failed");
    }
}

async fn execute_claimed_action(
    state: AppState,
    action: DiscussionAction,
    variables: HashMap<String, String>,
    step_agents: crate::models::StepAgents,
) {
    // One deterministic context for every kind: a GLOBAL target launched from
    // this project-scoped discussion still resolves that project's
    // environment/worktree and this discussion's retention override, exactly
    // like a human triggering it directly from the project would.
    let mut launch =
        LaunchContext::from_discussion(action.discussion_id.clone(), action.project_id.clone());
    launch.step_agents = step_agents;
    match action.kind {
        DiscussionActionKind::QuickPrompt => {
            let response = crate::api::mcp_remote::qp_run(
                State(state.clone()),
                None,
                Json(crate::api::mcp_remote::McpQpRunRequest {
                    session_credential: None,
                    qp_id: action.target_id.clone(),
                    vars: variables,
                    agent: None,
                    project_id: action.project_id.clone(),
                    title: Some(action.target_name.clone()),
                    workspace_mode: None,
                    fallback_project_id: None,
                    base_branch: None,
                    launch: Some(launch.clone()),
                }),
            )
            .await
            .0;
            match response.data {
                Some(result) if response.success => {
                    let deep_link = format!("discussion:{}", result.disc_id);
                    // The discussion exists; the answer does not yet. The
                    // launch follows the agent's turn from here.
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: DiscussionActionState::Running,
                            shared_run_id: None,
                            result_discussion_id: Some(result.disc_id),
                            deep_link: Some(deep_link),
                            diagnostic: None,
                        },
                    )
                    .await;
                }
                _ => {
                    // An agents refusal is stored coded: the card words it (KT-2323).
                    let coded = crate::workflows::run_preflight::coded_quick_prompt_refusal(
                        response.error_code.as_deref(),
                        &response.error_params,
                    );
                    let diagnostic = coded
                        .or(response.error)
                        .unwrap_or_else(|| "Quick Prompt launch failed".into());
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: DiscussionActionState::PreflightFailed,
                            shared_run_id: None,
                            result_discussion_id: None,
                            deep_link: None,
                            diagnostic: Some(diagnostic),
                        },
                    )
                    .await;
                }
            }
        }
        DiscussionActionKind::QuickApi => {
            let response = crate::api::quick_apis::run_qa(
                State(state.clone()),
                Path(action.target_id.clone()),
                None,
                None,
                Json(RunQuickApiRequest {
                    variables,
                    workflow_run_id: None,
                    agent: None,
                    launch: Some(launch.clone()),
                    caller: None,
                }),
            )
            .await
            .0;
            match response.data {
                Some(result) if response.success => {
                    let deep_link = format!("automation:quick_api:{}", result.run_id);
                    let diagnostic = result.error.clone();
                    let preflight_failed = diagnostic
                        .as_deref()
                        .is_some_and(|error| error.starts_with("preflight_failed:"));
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: if result.success {
                                DiscussionActionState::Succeeded
                            } else if preflight_failed {
                                DiscussionActionState::PreflightFailed
                            } else {
                                DiscussionActionState::Failed
                            },
                            shared_run_id: Some(result.run_id),
                            result_discussion_id: None,
                            deep_link: Some(deep_link),
                            diagnostic,
                        },
                    )
                    .await;
                }
                _ => {
                    let diagnostic = response
                        .error
                        .unwrap_or_else(|| "Quick API launch failed".into());
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: DiscussionActionState::Failed,
                            shared_run_id: None,
                            result_discussion_id: None,
                            deep_link: None,
                            diagnostic: Some(diagnostic),
                        },
                    )
                    .await;
                }
            }
        }
        DiscussionActionKind::QuickExec => {
            let response = crate::api::quick_execs::run(
                State(state.clone()),
                Path(action.target_id.clone()),
                None,
                Json(RunQuickExecRequest {
                    variables,
                    launch: Some(launch.clone()),
                }),
            )
            .await
            .0;
            match response.data {
                Some(result) if response.success => {
                    let deep_link = format!("automation:quick_exec:{}", result.run_id);
                    let diagnostic = result.error.clone();
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: if result.success {
                                DiscussionActionState::Succeeded
                            } else {
                                DiscussionActionState::Failed
                            },
                            shared_run_id: Some(result.run_id),
                            result_discussion_id: None,
                            deep_link: Some(deep_link),
                            diagnostic,
                        },
                    )
                    .await;
                }
                _ => {
                    let diagnostic = response
                        .error
                        .unwrap_or_else(|| "Quick Exec launch failed".into());
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: DiscussionActionState::Failed,
                            shared_run_id: None,
                            result_discussion_id: None,
                            deep_link: None,
                            diagnostic: Some(diagnostic),
                        },
                    )
                    .await;
                }
            }
        }
        DiscussionActionKind::Workflow => {
            // An agents refusal stays coded: the card words it (KT-2323).
            match crate::api::workflows::start_manual_run_coded(
                &state,
                &action.target_id,
                variables,
                launch.clone(),
            )
            .await
            {
                Ok(run) => {
                    let deep_link = format!("automation:workflow:{}", run.id);
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: DiscussionActionState::Running,
                            shared_run_id: Some(run.id),
                            result_discussion_id: None,
                            deep_link: Some(deep_link),
                            diagnostic: None,
                        },
                    )
                    .await;
                }
                Err(diagnostic) => {
                    persist_completion(
                        &state,
                        action.id,
                        ActionCompletion {
                            state: DiscussionActionState::PreflightFailed,
                            shared_run_id: None,
                            result_discussion_id: None,
                            deep_link: None,
                            diagnostic: Some(diagnostic),
                        },
                    )
                    .await;
                }
            }
        }
        // Storage-only sentinel: a preflight_failed row created for a fence
        // Kronn could never parse. `claim_launch` only claims a `Proposed`
        // row and these never leave `preflight_failed`, so this is
        // unreachable in practice; fail closed defensively instead of
        // panicking if that invariant is ever broken.
        DiscussionActionKind::Invalid => {
            persist_completion(
                &state,
                action.id,
                ActionCompletion {
                    state: DiscussionActionState::Failed,
                    shared_run_id: None,
                    result_discussion_id: None,
                    deep_link: None,
                    diagnostic: Some(
                        "Cette proposition n’a jamais été valide et ne peut pas être lancée."
                            .into(),
                    ),
                },
            )
            .await;
        }
    }
}
