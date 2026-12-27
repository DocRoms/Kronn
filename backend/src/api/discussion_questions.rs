use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};

use crate::db::discussion_questions::{
    self, AnswerDiscussionQuestionRequest, AnswerError, CommentDiscussionQuestionRequest,
    DeclineDiscussionQuestionRequest, DiscussionQuestion, DiscussionQuestionList,
    ReopenDiscussionQuestionRequest,
};
use crate::models::{ApiErrorCode, ApiResponse};
use crate::AppState;

type Refusal = (StatusCode, Json<ApiResponse<DiscussionQuestion>>);

/// Briefing cards and cross-agent disputes can write docs: they take the
/// project's audit lease, like every other writer of those files. A dispute
/// closed without a message decides nothing: `disputes` is then false.
async fn dispute_lease(
    state: &AppState,
    discussion_id: &str,
    question_id: &str,
    disputes: bool,
) -> Result<Option<crate::core::docs_write::DocsWriteLease>, Box<Refusal>> {
    let (discussion, question) = (discussion_id.to_string(), question_id.to_string());
    let project = state
        .db
        .with_read_conn(move |conn| {
            let dispute =
                crate::db::audit_cross::dispute_project_of_question(conn, &discussion, &question)?;
            if dispute.is_some() {
                return Ok(dispute.filter(|_| disputes));
            }
            Ok(discussion_questions::list(conn, &discussion)?
                .questions
                .into_iter()
                .find(|card| card.id == question)
                .and_then(|card| card.task_ref)
                .and_then(|task_ref| {
                    discussion_questions::briefing::parse_task_ref(&task_ref)
                        .filter(|(_, owner, _)| *owner == discussion)
                        .map(|(project, _, _)| project.to_string())
                }))
        })
        .await
        .map_err(|error| {
            Box::new((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiResponse::err_coded(
                    ApiErrorCode::QuestionRead,
                    error.to_string(),
                )),
            ))
        })?;
    let Some(project_id) = project else {
        return Ok(None);
    };
    crate::core::docs_write::DocsWriteLease::acquire(state, &project_id)
        .await
        .map(Some)
        .map_err(|error| {
            Box::new((
                StatusCode::CONFLICT,
                Json(ApiResponse::err_coded(ApiErrorCode::Conflict, error)),
            ))
        })
}

/// Launch a workflow declared by a resolved workflow-step question. The
/// question row claims its run id first; creation and spawning happen only for
/// the winning claim, so an HTTP replay observes the existing result.
async fn launch_question_resume(
    state: &AppState,
    discussion_id: &str,
    question_id: &str,
) -> Result<(), String> {
    let claim_discussion_id = discussion_id.to_string();
    let claim_question_id = question_id.to_string();
    let claim = state
        .db
        .with_conn(move |conn| {
            discussion_questions::claim_resume(conn, &claim_discussion_id, &claim_question_id)
                .map_err(anyhow::Error::from)
        })
        .await
        .map_err(|error| error.to_string())?;
    let Some(claim) = claim else {
        return Ok(());
    };

    let launch = crate::core::launch_context::LaunchContext {
        discussion_id: Some(claim.discussion_id.clone()),
        project_id: claim.project_id.clone(),
        triggered_by_run_id: Some(claim.source_run_id.clone()),
        ..Default::default()
    };
    // An agents refusal stays coded: the question card words it (KT-2323).
    let created = crate::api::workflows::create_manual_run_coded(
        state,
        &claim.workflow_id,
        claim.variables.clone(),
        std::collections::HashMap::new(),
        launch,
        claim.run_id.clone(),
        None,
    )
    .await;

    match created {
        Ok((workflow, run)) => {
            let question_id = claim.question_id.clone();
            let run_id = claim.run_id.clone();
            state
                .db
                .with_conn(move |conn| {
                    discussion_questions::finish_resume(conn, &question_id, &run_id, Ok(()))
                })
                .await
                .map_err(|error| error.to_string())?;
            crate::api::workflows::spawn_manual_run(state, workflow, run, None, true);
            Ok(())
        }
        Err(error) => {
            let question_id = claim.question_id;
            let run_id = claim.run_id;
            let persisted_error = error.clone();
            state
                .db
                .with_conn(move |conn| {
                    discussion_questions::finish_resume(
                        conn,
                        &question_id,
                        &run_id,
                        Err(&persisted_error),
                    )
                })
                .await
                .map_err(|db_error| db_error.to_string())?;
            Err(error)
        }
    }
}

async fn resume_and_reload(
    state: &AppState,
    discussion_id: &str,
    question: DiscussionQuestion,
) -> DiscussionQuestion {
    if let Err(error) = launch_question_resume(state, discussion_id, &question.id).await {
        tracing::warn!(
            discussion_id,
            question_id = %question.id,
            %error,
            "workflow question resume failed"
        );
    }
    let reload_discussion_id = discussion_id.to_string();
    let reload_question_id = question.id.clone();
    state
        .db
        .with_read_conn(move |conn| {
            Ok(discussion_questions::list(conn, &reload_discussion_id)?
                .questions
                .into_iter()
                .find(|candidate| candidate.id == reload_question_id))
        })
        .await
        .ok()
        .flatten()
        .unwrap_or(question)
}

pub async fn list(
    State(state): State<AppState>,
    Path(discussion_id): Path<String>,
) -> (StatusCode, Json<ApiResponse<DiscussionQuestionList>>) {
    let result = state
        .db
        .with_read_conn(move |conn| {
            // This endpoint is polled: checking existence must not load the transcript.
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM discussions WHERE id=?1)",
                [&discussion_id],
                |row| row.get(0),
            )?;
            if !exists {
                return Ok(None);
            }
            discussion_questions::list(conn, &discussion_id).map(Some)
        })
        .await;
    match result {
        Ok(Some(list)) => (StatusCode::OK, Json(ApiResponse::ok(list))),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Discussion not found",
            )),
        ),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::err_coded(
                ApiErrorCode::QuestionRead,
                error.to_string(),
            )),
        ),
    }
}

/// KT-2332 — what an answer means for Kronn's access requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessAnswer {
    /// Not a scope of a pending elevation card: answered like any card.
    Plain,
    /// Grants access: local or token trust, then the code when one is enrolled.
    Opens,
    /// Would grant access but cannot be recorded: refused before the code.
    Invalid(&'static str),
}

/// Reads the card on `conn`. The ceiling, audit TD, dispute, briefing and
/// workflow cards widen no host reach: only Docker and MCP access grants are checked.
fn access_answer(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    question_id: &str,
    request: &AnswerDiscussionQuestionRequest,
) -> anyhow::Result<AccessAnswer> {
    let mcp = request
        .selected_option_ids
        .iter()
        .any(|id| id == crate::db::discussion_mcp::ALLOW);
    let docker = request
        .selected_option_ids
        .iter()
        .any(|choice| crate::db::orchestration::docker_elevation_grants(choice));
    if !mcp && !docker {
        return Ok(AccessAnswer::Plain);
    }
    let Some(card) = discussion_questions::list(conn, discussion_id)?
        .questions
        .into_iter()
        .find(|card| card.id == question_id)
    else {
        return Ok(AccessAnswer::Plain);
    };
    if card.state != discussion_questions::DiscussionQuestionState::Pending
        || !(mcp && card.key.starts_with(crate::db::discussion_mcp::PREFIX)
            || docker
                && card
                    .source_message_id
                    .starts_with(crate::db::orchestration::DOCKER_ELEVATION_PREFIX))
    {
        return Ok(AccessAnswer::Plain);
    }
    Ok(match discussion_questions::answer_refusal(&card, request) {
        Some(why) => AccessAnswer::Invalid(why),
        None => AccessAnswer::Opens,
    })
}

/// POST /api/discussions/{id}/questions/{question_id}/answer. Open in the
/// route table so no bridge token reaches it, even with a code. An answer that
/// grants access needs what a destructive route needs (a local caller or the
/// operator token), then the code when one is enrolled (KT-2332).
pub async fn answer(
    State(state): State<AppState>,
    Path((discussion_id, question_id)): Path<(String, String)>,
    trust: crate::api::strong_confirm::LocalOrToken,
    strong: crate::api::strong_confirm::Strong,
    Json(request): Json<AnswerDiscussionQuestionRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let read = {
        let (discussion, question, read_request) =
            (discussion_id.clone(), question_id.clone(), request.clone());
        state
            .db
            .with_read_conn(move |conn| access_answer(conn, &discussion, &question, &read_request))
            .await
    };
    // A card that cannot be read counts as one that grants access.
    let confirmed = match read.unwrap_or(AccessAnswer::Opens) {
        AccessAnswer::Plain => false,
        AccessAnswer::Invalid(why) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiResponse::<()>::err_coded(ApiErrorCode::Validation, why)),
            )
                .into_response()
        }
        AccessAnswer::Opens => {
            if !trust.0 {
                return crate::api::strong_confirm::local_or_token_required(OPENS_ACCESS_LOCALLY);
            }
            if let Err(refused) = strong.require(&state).await {
                return refused;
            }
            true
        }
    };
    answer_confirmed(
        state,
        discussion_id,
        question_id,
        request,
        confirmed,
        trust.0,
    )
    .await
}

/// POST /api/discussions/{id}/questions/answers (#1076). Records several
/// answers at once and gives the asker one turn for all of them. A card that
/// can grant access or that Kronn acts on is refused here: it keeps the checks
/// of `answer`. Human-only: this route is on no bridge-token list.
pub async fn answer_together(
    State(state): State<AppState>,
    Path(discussion_id): Path<String>,
    Json(request): Json<discussion_questions::AnswerDiscussionQuestionsRequest>,
) -> (
    StatusCode,
    Json<ApiResponse<discussion_questions::AnsweredDiscussionQuestions>>,
) {
    let (pseudo, email) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
        )
    };
    let room = discussion_id.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            Ok(discussion_questions::answer_together(
                conn,
                &room,
                &request,
                pseudo.as_deref().unwrap_or("Human"),
                email.as_deref(),
            ))
        })
        .await;
    match result {
        Ok(Ok(mut done)) => {
            state.agent_dispatch_notify.notify_one();
            for question in &mut done.questions {
                release_held_reviews(&state, &discussion_id, question).await;
                *question = resume_and_reload(&state, &discussion_id, question.clone()).await;
            }
            (StatusCode::OK, Json(ApiResponse::ok(done)))
        }
        Ok(Err(AnswerError::Invalid(message))) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::err_coded(ApiErrorCode::Validation, message)),
        ),
        Ok(Err(error)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                error.to_string(),
            )),
        ),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                error.to_string(),
            )),
        ),
    }
}

const OPENS_ACCESS_LOCALLY: &str =
    "granting access requires an answer from the machine Kronn runs on, or with the API token";

/// An answer that grants access reached the write unconfirmed: the card became
/// a Docker elevation after the read. Said as the read would have said it.
fn unconfirmed_opening(trusted: bool, enrolled: bool) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !trusted {
        return crate::api::strong_confirm::local_or_token_required(OPENS_ACCESS_LOCALLY);
    }
    if enrolled {
        return crate::api::strong_confirm::proof_required();
    }
    (
        StatusCode::CONFLICT,
        Json(ApiResponse::<()>::err_coded(
            ApiErrorCode::Conflict,
            "this card changed while you answered: it now grants access. Read it again, then answer",
        )),
    )
        .into_response()
}

/// The answer itself; `confirmed` says whether it may grant access, `trusted`
/// whether the caller is local or carries the operator token.
async fn answer_confirmed(
    state: AppState,
    discussion_id: String,
    question_id: String,
    request: AnswerDiscussionQuestionRequest,
    confirmed: bool,
    trusted: bool,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let (pseudo, email) = {
        let config = state.config.read().await;
        (
            config
                .server
                .pseudo
                .clone()
                .unwrap_or_else(|| "Human".into()),
            config.server.avatar_email.clone(),
        )
    };
    let lease = match dispute_lease(&state, &discussion_id, &question_id, true).await {
        Ok(lease) => lease,
        Err(refusal) => return (*refusal).into_response(),
    };
    let resolution_discussion_id = discussion_id.clone();
    let pseudo_for_grant = pseudo.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            let _lease = lease;
            // The card may have appeared since the read: an answer that grants
            // access and was not confirmed leaves it as it was.
            if !confirmed
                && access_answer(conn, &resolution_discussion_id, &question_id, &request)?
                    == AccessAnswer::Opens
            {
                return Ok(None);
            }
            let answered = discussion_questions::answer_with_confirmation(
                conn,
                &resolution_discussion_id,
                &question_id,
                &request,
                &pseudo,
                email.as_deref(),
                confirmed,
            );
            // KT-1433: an elevation is recorded with its answer, on the same
            // connection, so an answered card never leaves the grant unwritten.
            let elevated = match &answered {
                Ok(question) => record_elevation(conn, question, &pseudo_for_grant, confirmed),
                Err(_) => None,
            };
            // KT-1485 — « environment repaired, relaunch » runs the validations again.
            let relaunched = match &answered {
                Ok(question) => environment_relaunch(conn, question),
                Err(_) => None,
            };
            Ok(Some((answered, elevated.or(relaunched))))
        })
        .await;
    let result = match result {
        Ok(None) => {
            let enrolled = if trusted {
                match crate::api::strong_confirm::is_enrolled().await {
                    Ok(enrolled) => enrolled,
                    Err(refused) => return refused,
                }
            } else {
                false
            };
            return unconfirmed_opening(trusted, enrolled);
        }
        Ok(Some((answered, elevated))) => {
            if let Some(exec_id) = elevated {
                resume_after_elevation(&state, exec_id);
            }
            Ok(answered)
        }
        Err(error) => Err(error),
    };
    let answered = match result {
        Ok(Ok(question)) => {
            release_held_reviews(&state, &discussion_id, &question).await;
            // Wake the durable queue promptly; replay never enqueues a second job.
            state.agent_dispatch_notify.notify_one();
            let question = resume_and_reload(&state, &discussion_id, question).await;
            (StatusCode::OK, Json(ApiResponse::ok(question)))
        }
        Ok(Err(AnswerError::NotFound)) => (
            StatusCode::NOT_FOUND,
            Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Discussion question not found",
            )),
        ),
        Ok(Err(AnswerError::Conflict)) => (
            StatusCode::CONFLICT,
            Json(ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                "This question has already been answered",
            )),
        ),
        Ok(Err(AnswerError::Invalid(message))) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::err_coded(ApiErrorCode::Validation, message)),
        ),
        Ok(Err(AnswerError::Failed(error))) | Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::err_coded(
                ApiErrorCode::QuestionAnswer,
                error.to_string(),
            )),
        ),
    };
    answered.into_response()
}

/// Refuse an arbitration. With a message, same shape as `answer`: the refusal
/// is a decision, so it is published, routed to the asker and dispatched the
/// same way. Without one (KT-1955) the card only closes: no lease, no resume,
/// and no notify unless the close relayed the earlier answers of an ended
/// step's message — the rule lives here and in the database, so every client
/// of the route gets it. Human-only: this route is on no bridge-token list.
pub async fn decline(
    State(state): State<AppState>,
    Path((discussion_id, question_id)): Path<(String, String)>,
    Json(request): Json<DeclineDiscussionQuestionRequest>,
) -> (StatusCode, Json<ApiResponse<DiscussionQuestion>>) {
    let (pseudo, email) = {
        let config = state.config.read().await;
        (
            config
                .server
                .pseudo
                .clone()
                .unwrap_or_else(|| "Human".into()),
            config.server.avatar_email.clone(),
        )
    };
    let silent = discussion_questions::is_blank_refusal(&request);
    // A silent close decides no dispute, but it can complete an audit briefing,
    // which writes docs (KT-2098).
    let lease = match dispute_lease(&state, &discussion_id, &question_id, !silent).await {
        Ok(lease) => lease,
        Err(refusal) => return *refusal,
    };
    let resolution_discussion_id = discussion_id.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            let _lease = lease;
            Ok(discussion_questions::decline_reporting_relay(
                conn,
                &resolution_discussion_id,
                &question_id,
                &request,
                &pseudo,
                email.as_deref(),
            ))
        })
        .await;
    // KT-2122 — a card that held a review holds it while pending, nothing more:
    // any refusal, with or without a message, releases it.
    if let Ok(Ok((question, _))) = &result {
        release_held_reviews(&state, &discussion_id, question).await;
    }
    match result {
        // The one dispatch a blank refusal can enqueue: the earlier answers of
        // an ended step's message, which waited for this card (KT-1401).
        Ok(Ok((question, relayed))) if silent => {
            if relayed {
                state.agent_dispatch_notify.notify_one();
            }
            (StatusCode::OK, Json(ApiResponse::ok(question)))
        }
        Ok(Ok((question, _))) => {
            state.agent_dispatch_notify.notify_one();
            let question = resume_and_reload(&state, &discussion_id, question).await;
            (StatusCode::OK, Json(ApiResponse::ok(question)))
        }
        Ok(Err(AnswerError::NotFound)) => (
            StatusCode::NOT_FOUND,
            Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Discussion question not found",
            )),
        ),
        Ok(Err(AnswerError::Conflict)) => (
            StatusCode::CONFLICT,
            Json(ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                "This question has already been decided",
            )),
        ),
        Ok(Err(AnswerError::Invalid(message))) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::err_coded(ApiErrorCode::Validation, message)),
        ),
        Ok(Err(AnswerError::Failed(error))) | Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::err_coded(
                ApiErrorCode::QuestionDecline,
                error.to_string(),
            )),
        ),
    }
}

/// Put a card its author withdrew back to pending (KT-2588). It decides and
/// launches nothing. Human-only: this route is on no bridge-token list.
pub async fn reopen(
    State(state): State<AppState>,
    Path((discussion_id, question_id)): Path<(String, String)>,
    Json(request): Json<ReopenDiscussionQuestionRequest>,
) -> (StatusCode, Json<ApiResponse<DiscussionQuestion>>) {
    let pseudo = {
        let config = state.config.read().await;
        config.server.pseudo.clone()
    }
    .unwrap_or_else(|| "Human".into());
    let result = state
        .db
        .with_conn(move |conn| {
            Ok(discussion_questions::reopen(
                conn,
                &discussion_id,
                &question_id,
                &request,
                &pseudo,
            ))
        })
        .await;
    match result {
        Ok(Ok(question)) => (StatusCode::OK, Json(ApiResponse::ok(question))),
        Ok(Err(AnswerError::NotFound)) => (
            StatusCode::NOT_FOUND,
            Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Discussion question not found",
            )),
        ),
        Ok(Err(AnswerError::Conflict)) => (
            StatusCode::CONFLICT,
            Json(ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                "This card can no longer be reopened",
            )),
        ),
        Ok(Err(AnswerError::Invalid(message))) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::err_coded(ApiErrorCode::Validation, message)),
        ),
        Ok(Err(AnswerError::Failed(error))) | Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                error.to_string(),
            )),
        ),
    }
}

/// Comment on an arbitration without deciding it. The asker receives the text
/// like an answer; the question stays pending.
pub async fn comment(
    State(state): State<AppState>,
    Path((discussion_id, question_id)): Path<(String, String)>,
    Json(request): Json<CommentDiscussionQuestionRequest>,
) -> (StatusCode, Json<ApiResponse<DiscussionQuestion>>) {
    let (pseudo, email) = {
        let config = state.config.read().await;
        (
            config
                .server
                .pseudo
                .clone()
                .unwrap_or_else(|| "Human".into()),
            config.server.avatar_email.clone(),
        )
    };
    let result = state
        .db
        .with_conn(move |conn| {
            Ok(discussion_questions::comment(
                conn,
                &discussion_id,
                &question_id,
                &request,
                &pseudo,
                email.as_deref(),
            ))
        })
        .await;
    match result {
        Ok(Ok(question)) => {
            state.agent_dispatch_notify.notify_one();
            (StatusCode::OK, Json(ApiResponse::ok(question)))
        }
        Ok(Err(AnswerError::NotFound)) => (
            StatusCode::NOT_FOUND,
            Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Discussion question not found",
            )),
        ),
        Ok(Err(AnswerError::Conflict)) => (
            StatusCode::CONFLICT,
            Json(ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                "This question has already been decided",
            )),
        ),
        Ok(Err(AnswerError::Invalid(message))) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::err_coded(ApiErrorCode::Validation, message)),
        ),
        Ok(Err(AnswerError::Failed(error))) | Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::err_coded(
                ApiErrorCode::QuestionComment,
                error.to_string(),
            )),
        ),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    fn workflow(id: &str, name: &str, variables: serde_json::Value) -> crate::models::Workflow {
        serde_json::from_value(json!({
            "id": id,
            "name": name,
            "project_id": null,
            "trigger": {"type": "Manual"},
            "steps": [{"name": "approval", "step_type": {"type": "Gate"}}],
            "actions": [],
            "safety": {
                "sandbox": false,
                "max_files": null,
                "max_lines": null,
                "require_approval": false
            },
            "workspace_config": null,
            "concurrency_limit": null,
            "variables": variables,
            "enabled": true,
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        }))
        .unwrap()
    }

    fn source_run() -> crate::models::WorkflowRun {
        serde_json::from_value(json!({
            "id": "source-run",
            "workflow_id": "source-workflow",
            "status": "Running",
            "trigger_context": null,
            "step_results": [],
            "tokens_used": 0,
            "workspace_path": null,
            "started_at": Utc::now(),
            "finished_at": null
        }))
        .unwrap()
    }

    fn question_message() -> crate::models::DiscussionMessage {
        crate::models::DiscussionMessage {
            id: "step-question".into(),
            role: crate::models::MessageRole::Agent,
            channel: crate::models::MessageChannel::Main,
            content: "```kronn-question\n{\"version\":1,\"key\":\"resume\",\"question\":\"Continue?\",\"options\":[{\"id\":\"yes\",\"label\":\"Yes\"}],\"resume\":{\"workflow_id\":\"resume-workflow\",\"variables\":{\"ticket\":\"KT-883\"}}}\n```".into(),
            agent_type: Some(crate::models::AgentType::Codex),
            timestamp: Utc::now(),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: Some("native-step-message".into()),
            duration_ms: None,
            target_agent: None,
            reply_to_message_id: None,
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
        }
    }

    #[tokio::test]
    async fn resolving_a_step_question_launches_its_declared_workflow_once() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO discussions (id, title, agent, created_at, updated_at)
                     VALUES ('room', 'Room', 'Codex', 'now', 'now')",
                    [],
                )?;
                crate::db::workflows::insert_workflow(
                    conn,
                    &workflow("source-workflow", "Implementation", json!([])),
                )?;
                crate::db::workflows::insert_workflow(
                    conn,
                    &workflow(
                        "resume-workflow",
                        "Resume implementation",
                        json!([{"name": "ticket", "label": "Ticket", "placeholder": ""}]),
                    ),
                )?;
                crate::db::workflows::insert_run(conn, &source_run())?;
                crate::db::workflow_step_rooms::begin_activity(
                    conn,
                    "source-run",
                    "orchestrate",
                    "Orchestrate",
                    "room",
                    "Codex",
                )?;
                let session = crate::db::workflow_step_rooms::join(
                    conn,
                    "source-run",
                    "orchestrate",
                    "room",
                    "Codex",
                    "step-session",
                )?;
                crate::db::discussions::insert_cli_message_with_targets_and_dispatches(
                    conn,
                    "room",
                    &question_message(),
                    &[],
                    &[],
                    session.session_pk,
                )?;
                crate::db::workflow_step_rooms::finish_activity(conn, "source-run", "orchestrate")?;
                crate::db::workflow_step_rooms::revoke(conn, &[session.session_pk])?;
                conn.execute(
                    "UPDATE workflow_runs SET status='Success', finished_at='now'
                      WHERE id='source-run'",
                    [],
                )?;
                discussion_questions::answer(
                    conn,
                    "room",
                    "question:step-question:0",
                    &discussion_questions::AnswerDiscussionQuestionRequest {
                        revision: None,
                        selected_option_ids: vec!["yes".into()],
                        item_answers: vec![],
                        text: None,
                        idempotency_key: "answer-once".into(),
                    },
                    "Romu",
                    None,
                )
                .map_err(anyhow::Error::from)?;
                Ok(())
            })
            .await
            .unwrap();

        launch_question_resume(&state, "room", "question:step-question:0")
            .await
            .unwrap();
        launch_question_resume(&state, "room", "question:step-question:0")
            .await
            .unwrap();

        state
            .db
            .with_read_conn(|conn| {
                let runs: Vec<(String, Option<String>)> = {
                    let mut statement = conn.prepare(
                        "SELECT id, triggered_by_run_id FROM workflow_runs
                          WHERE workflow_id='resume-workflow'",
                    )?;
                    let rows = statement
                        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    rows
                };
                assert_eq!(runs.len(), 1, "an idempotent replay starts no second run");
                assert_eq!(runs[0].1.as_deref(), Some("source-run"));
                let question = discussion_questions::list(conn, "room")?
                    .questions
                    .into_iter()
                    .next()
                    .unwrap();
                let resume = question.resume.unwrap();
                assert_eq!(
                    resume.state,
                    discussion_questions::DiscussionQuestionResumeState::Launched
                );
                assert_eq!(resume.run_id.as_deref(), Some(runs[0].0.as_str()));
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn only_allowing_a_discussion_tool_requires_operator_confirmation() {
        use crate::db::discussion_mcp as mcp;
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        db.with_conn(|conn| {
            conn.execute("INSERT INTO discussions (id,title,agent,created_at,updated_at) VALUES ('d','Test','Codex','now','now')", [])?;
            let card = mcp::Request::new(mcp::Tool {
                server: "Playwright".into(), tool: "browser_navigate".into(), fingerprint: "test".into(),
            });
            let mut msg = question_message();
            msg.content = card.markdown("fr");
            card.record(conn, "d", &msg.id)?;
            crate::db::discussions::insert_message(conn, "d", &msg)?;
            let id = "question:step-question:0";
            assert_eq!(access_answer(conn, "d", id, &choosing(mcp::ALLOW))?, AccessAnswer::Opens);
            assert_eq!(access_answer(conn, "d", id, &choosing(mcp::DENY))?, AccessAnswer::Plain);
            Ok(())
        }).await.unwrap();
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state =
            crate::AppState::new_defaults(config, db.clone(), crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let refused = answer_confirmed(
            state,
            "d".into(),
            "question:step-question:0".into(),
            choosing(mcp::ALLOW),
            false,
            false,
        )
        .await;
        assert_eq!(
            coded(refused).await,
            (StatusCode::UNAUTHORIZED, "local_or_token_required".into())
        );
        db.with_conn(|conn| {
            let permissions = mcp::permissions(conn, "d")?;
            assert!(permissions.approved.is_empty());
            assert_eq!(permissions.pending.len(), 1);
            Ok(())
        })
        .await
        .unwrap();
    }

    // ── KT-2332: answers that open Docker ──────────────────────────────────

    const ELEVATION_ROOM: &str = "room-elevation";

    /// Kronn's Docker elevation card for a run of project `p1`: its id.
    fn elevation_card(conn: &rusqlite::Connection) -> anyhow::Result<String> {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p1', 'P', '/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )?;
        conn.execute(
            "INSERT INTO discussions (id, title, created_at, updated_at)
             VALUES (?1, 'D', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [ELEVATION_ROOM],
        )?;
        conn.execute(
            "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at)
             VALUES ('task-elevation', 23323, 'T', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )?;
        let mut input = crate::models::LaunchSingleTaskInput::new("task-elevation", ELEVATION_ROOM);
        input.project_id = Some("p1".into());
        let actor = crate::models::OrchestrationActor {
            kind: crate::models::PlanningActorKind::Backend,
            id: Some("orchestrator".into()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        };
        let exec = crate::db::orchestration::launch_single_task(conn, &input, &actor)?
            .execution
            .id;
        crate::db::orchestration::post_docker_elevation_card(conn, &exec)?;
        Ok(conn.query_row(
            "SELECT id FROM discussion_questions WHERE source_message_id LIKE ?1",
            [format!(
                "{}{exec}:%",
                crate::db::orchestration::DOCKER_ELEVATION_PREFIX
            )],
            |row| row.get(0),
        )?)
    }

    fn choosing(choice: &str) -> AnswerDiscussionQuestionRequest {
        AnswerDiscussionQuestionRequest {
            revision: None,
            selected_option_ids: vec![choice.into()],
            item_answers: vec![],
            text: None,
            idempotency_key: format!("elevation-{choice}"),
        }
    }

    /// The project's validations access and the room's Docker capability.
    fn reach(
        conn: &rusqlite::Connection,
    ) -> anyhow::Result<(crate::models::ValidationsAccess, bool)> {
        Ok((
            crate::db::projects::validations_access(conn, "p1")?,
            crate::db::projects::discussion_capability_granted(
                conn,
                ELEVATION_ROOM,
                "validations_docker",
            )?,
        ))
    }

    fn card_state(
        conn: &rusqlite::Connection,
        card: &str,
    ) -> anyhow::Result<discussion_questions::DiscussionQuestionState> {
        Ok(discussion_questions::list(conn, ELEVATION_ROOM)?
            .questions
            .into_iter()
            .find(|question| question.id == card)
            .expect("the elevation card")
            .state)
    }

    /// The guard a replay meets: an answered « project » card whose request
    /// was not confirmed writes nothing; the same card confirmed grants.
    #[tokio::test]
    async fn an_elevation_answer_that_was_not_confirmed_writes_no_grant() {
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let card = elevation_card(conn)?;
            let answered = discussion_questions::answer(
                conn,
                ELEVATION_ROOM,
                &card,
                &choosing("project"),
                "Romu",
                None,
            )
            .map_err(anyhow::Error::from)?;
            assert_eq!(record_elevation(conn, &answered, "Romu", false), None);
            assert_eq!(
                reach(conn)?,
                (crate::models::ValidationsAccess::Sandbox, false)
            );
            assert!(record_elevation(conn, &answered, "Romu", true).is_some());
            assert_eq!(reach(conn)?.0, crate::models::ValidationsAccess::Docker);
            Ok(())
        })
        .await
        .unwrap();
    }

    async fn coded(response: axum::response::Response) -> (StatusCode, serde_json::Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["error_code"].clone(),
        )
    }

    /// KT-2332 round 4 — the write's refusal says what the read would have
    /// said: no standing here (401), the code (403), or, with nothing to
    /// confirm, that the card changed under the answer (409).
    #[tokio::test]
    async fn an_unconfirmed_opening_is_refused_as_the_read_would_refuse_it() {
        for enrolled in [true, false] {
            assert_eq!(
                coded(unconfirmed_opening(false, enrolled)).await,
                (StatusCode::UNAUTHORIZED, "local_or_token_required".into())
            );
        }
        assert_eq!(
            coded(unconfirmed_opening(true, true)).await,
            (StatusCode::FORBIDDEN, "strong_confirmation_required".into())
        );
        assert_eq!(
            coded(unconfirmed_opening(true, false)).await,
            (StatusCode::CONFLICT, "conflict".into())
        );
    }

    /// The card can appear between the read that decides whether the code is
    /// asked and the write: an unconfirmed answer that opens Docker is then
    /// refused on the write connection, and the card keeps waiting. A refusal
    /// still goes through.
    #[tokio::test]
    async fn an_unconfirmed_grant_that_reaches_the_write_leaves_the_card_pending() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let card = state.db.with_conn(elevation_card).await.unwrap();

        let refused = answer_confirmed(
            state.clone(),
            ELEVATION_ROOM.into(),
            card.clone(),
            choosing("project"),
            false,
            false,
        )
        .await;
        assert_eq!(
            coded(refused).await,
            (StatusCode::UNAUTHORIZED, "local_or_token_required".into())
        );
        let after = {
            let card = card.clone();
            state
                .db
                .with_read_conn(move |conn| Ok((card_state(conn, &card)?, reach(conn)?)))
                .await
                .unwrap()
        };
        assert_eq!(
            after,
            (
                discussion_questions::DiscussionQuestionState::Pending,
                (crate::models::ValidationsAccess::Sandbox, false)
            )
        );

        let denied = answer_confirmed(
            state.clone(),
            ELEVATION_ROOM.into(),
            card.clone(),
            choosing("deny"),
            false,
            false,
        )
        .await;
        assert_eq!(denied.status(), StatusCode::OK);
        let answered = state
            .db
            .with_read_conn(move |conn| card_state(conn, &card))
            .await
            .unwrap();
        assert_eq!(
            answered,
            discussion_questions::DiscussionQuestionState::Answered
        );
    }
}

/// A human answered a Docker elevation card Kronn posted (KT-1433): record the
/// grant at the scope chosen and return the execution to resume. Any other
/// card, or one not posted by Kronn, is left alone.
fn record_elevation(
    conn: &rusqlite::Connection,
    question: &DiscussionQuestion,
    human: &str,
    confirmed: bool,
) -> Option<String> {
    if !question
        .source_message_id
        .starts_with(crate::db::orchestration::DOCKER_ELEVATION_PREFIX)
    {
        return None;
    }
    let choice = question
        .answer
        .as_ref()
        .and_then(|answer| answer.selected_option_ids.first().cloned())?;
    // A grant this request was not confirmed for (a replay, a race) is not written.
    if crate::db::orchestration::docker_elevation_grants(&choice) && !confirmed {
        tracing::warn!(question = %question.id, %choice, "Docker elevation not confirmed: nothing granted");
        return None;
    }
    match crate::db::orchestration::record_docker_elevation(
        conn,
        &question.source_message_id,
        &choice,
        human,
    ) {
        Ok(Some(exec_id)) => Some(exec_id),
        Ok(None) => {
            if choice != "deny" {
                tracing::warn!(question = %question.id, %choice, "Docker elevation answer granted nothing");
            }
            None
        }
        Err(error) => {
            tracing::warn!(question = %question.id, %error, "Docker elevation not recorded");
            None
        }
    }
}

/// KT-1485 — the execution a human's answer to Kronn's environment repeat card
/// relaunches. A read error relaunches nothing: the card stays answered and the
/// principal can resume.
fn environment_relaunch(
    conn: &rusqlite::Connection,
    question: &DiscussionQuestion,
) -> Option<String> {
    let chosen = question
        .answer
        .as_ref()
        .map(|answer| answer.selected_option_ids.clone())
        .unwrap_or_default();
    crate::db::orchestration::environment_relaunch_of(conn, &question.source_message_id, &chosen)
        .unwrap_or_else(|error| {
            tracing::warn!(question = %question.id, %error, "environment relaunch not read");
            None
        })
}

/// Resume the integration a Docker elevation was granted for, or the one a
/// human relaunched once its environment was repaired (KT-1485).
fn resume_after_elevation(state: &AppState, exec_id: String) {
    let state = state.clone();
    tokio::spawn(async move {
        let resumed =
            crate::api::orchestration::resume_execution(State(state), Path(exec_id.clone())).await;
        if !resumed.0.success {
            tracing::warn!(execution_id = %exec_id, error = ?resumed.0.error, "integration not resumed after a Docker elevation");
        }
    });
}

/// KT-2022 — the card just settled may have been holding a review back since a
/// restart: propose that review now. A failed wake never fails the answer.
/// Every way a card leaves `pending` calls it (KT-2122).
async fn release_held_reviews(
    state: &AppState,
    discussion_id: &str,
    question: &DiscussionQuestion,
) {
    let Some(task_ref) = question.task_ref.clone() else {
        return;
    };
    let room = discussion_id.to_string();
    let held = state
        .db
        .with_read_conn(move |conn| {
            crate::db::orchestration::held_reviews_released_for_task(conn, &room, &task_ref)
        })
        .await;
    let held = match held {
        Ok(held) => held,
        Err(error) => {
            tracing::warn!(discussion_id, question_id = %question.id, %error, "held reviews not read after a decision card was settled");
            return;
        }
    };
    crate::api::orchestration::wake_released_reviews(state, held).await;
}
