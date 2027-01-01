//! KT-2774 — `kronn.gates.decide(run, decision)`: a page asks, a person decides. Whether they
//! already let this page give this answer to this Gate is settled here, on the wait itself.
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use rusqlite::{Connection, OptionalExtension};

use crate::api::workflows::{DecideRunRequest, GateAdmission};
use crate::core::bridge_token::{agent_authored, AgentMark, BridgeCaller};
use crate::db::live_page_action_trusts::digest;
use crate::db::live_page_approvals::{self as approvals, Hold, Key, Print};
use crate::models::{
    ApiErrorCode, ApiResponse, DecidePageGateRequest, LivePage, LivePageApproval,
    LivePageApprovalKind, PageGateDecision, Workflow, WorkflowRun,
};
use crate::AppState;

type Answer = ApiResponse<PageGateDecision>;

/// What the card said is no longer what waits.
const CHANGED: &str = "This Gate, its workflow or the page changed since it was shown: ask again";
const NOT_ALLOWED: &str = "no_longer_allowed";

/// One answer a page asks for, on the Gate a run waits on.
struct Case {
    page: LivePage,
    workflow: Workflow,
    run_project: String,
    seen: String,
    print: Option<Print>,
}

impl Case {
    fn read(
        conn: &Connection,
        page_id: &str,
        run: &WorkflowRun,
        request: &DecidePageGateRequest,
    ) -> anyhow::Result<Option<Self>> {
        let page = crate::db::live_pages::get_live_page(conn, page_id)?;
        let workflow = crate::db::workflows::get_workflow(conn, &run.workflow_id)?;
        let (Some(page), Some(workflow)) = (page.map(|found| found.page), workflow) else {
            return Ok(None);
        };
        // A page sees, and decides, the runs of its own project only.
        let of = run.project_id.as_ref().or(workflow.project_id.as_ref());
        if page.project_id.is_some() && page.project_id.as_ref() != of {
            return Ok(None);
        }
        let wait = crate::db::workflows::gate_wait(run);
        if !wait.is_some_and(|(_, step, _)| step == request.gate_step) {
            return Ok(None);
        }
        // A tab left on an older page, or a list read before the run moved on.
        let older = page.current_revision_id != request.page_revision_id;
        let now = crate::db::workflows::gate_wait_id(run);
        if older || (request.wait_id.is_some() && request.wait_id != now) {
            return Ok(None);
        }
        let (step, decision) = (&request.gate_step, &request.decision);
        let print = approvals::gate_print(conn, &page, run, &workflow, step, decision)?;
        let covers = print.as_ref().map(|print| &print.fingerprint);
        let seen = digest(serde_json::json!([
            page.id,
            page.current_revision_id,
            run.id,
            wait,
            workflow.name,
            decision,
            request.comment,
            covers
        ]))?;
        Ok(Some(Self {
            run_project: run.project_id.clone().unwrap_or_default(),
            page,
            workflow,
            seen,
            // A comment is an instruction to what runs next: a person reads each one.
            print: print.filter(|_| request.comment.is_none()),
        }))
    }

    fn key<'a>(&'a self, request: &'a DecidePageGateRequest) -> Key<'a> {
        Key {
            page_id: &self.page.id,
            kind: LivePageApprovalKind::Gate,
            subject: &request.gate_step,
            decision: &request.decision,
            workflow_id: &self.workflow.id,
            run_project: &self.run_project,
        }
    }
}

pub async fn decide(
    State(state): State<AppState>,
    bridge: Option<Extension<BridgeCaller>>,
    marker: AgentMark,
    Path(id): Path<String>,
    Json(mut request): Json<DecidePageGateRequest>,
) -> Json<Answer> {
    if agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "Only the page a person has open decides a Gate",
        ));
    }
    request.decision = request.decision.to_ascii_lowercase();
    request.comment = request.comment.filter(|comment| !comment.trim().is_empty());
    Json(answer(&state, id, request).await)
}

async fn answer(state: &AppState, page_id: String, request: DecidePageGateRequest) -> Answer {
    let (id, asked) = (page_id.clone(), request.clone());
    let found = state
        .db
        .with_read_conn(move |conn| {
            let Some(run) = crate::db::workflows::get_run(conn, &asked.run_id)? else {
                return Ok(None);
            };
            let Some(case) = Case::read(conn, &id, &run, &asked)? else {
                return Ok(None);
            };
            let approval = match asked.comment {
                None if asked.wait_id.is_some() => approvals::find(conn, case.key(&asked))?,
                _ => None,
            };
            let sql = "SELECT name FROM projects WHERE id = ?1";
            let project = match &case.page.project_id {
                Some(_) => None,
                None => conn
                    .query_row(sql, [&case.run_project], |row| row.get(0))
                    .optional()?,
            };
            Ok(Some((case, approval, project)))
        })
        .await;
    let (case, approval, project_name) = match found {
        Ok(Some(found)) => found,
        Ok(None) => {
            return ApiResponse::err_coded(
                ApiErrorCode::RunGateNotWaiting,
                "This Gate no longer waits as the page shows it",
            )
        }
        Err(error) => {
            return ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("Unable to read the Gate: {error}"),
            )
        }
    };
    if let Some(shown) = request.confirmed.clone() {
        let remember = request.remember;
        return take(state, page_id, request, move |conn, case, request| {
            if case.seen != shown {
                return Ok(Err(CHANGED.into()));
            }
            if remember {
                let Some(print) = &case.print else {
                    return Ok(Err(CHANGED.into()));
                };
                let id = uuid::Uuid::new_v4().to_string();
                approvals::remember(conn, &id, case.key(request), print)?;
            }
            Ok(Ok(()))
        })
        .await;
    }
    if let Some(approval) = approval {
        let (id, first) = (approval.clone(), case.seen.clone());
        let taken = take(state, page_id.clone(), request, move |conn, case, _| {
            // Another wait than the one just read: this click was not for it.
            if case.print.is_some() && case.seen != first {
                return Ok(Err(CHANGED.into()));
            }
            let held = match &case.print {
                Some(print) => approvals::hold(conn, &id, print, false)?,
                None => Hold::No,
            };
            Ok(match held {
                Hold::Yes => Ok(()),
                _ => Err(NOT_ALLOWED.into()),
            })
        })
        .await;
        if taken.error.as_deref() != Some(NOT_ALLOWED) {
            return taken;
        }
        // It covered something else: it is withdrawn, and the card asks.
        let drop = move |conn: &Connection| approvals::revoke(conn, &page_id, &approval);
        if let Err(error) = state.db.with_conn(drop).await {
            return ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("Unable to withdraw the approval: {error}"),
            );
        }
    }
    ApiResponse::ok(PageGateDecision::Confirm {
        can_remember: case.print.is_some(),
        workflow_name: case.workflow.name,
        project_name,
        seen: case.seen,
    })
}

/// Decides, if `check` agrees on the wait as the deciding transaction finds it.
async fn take(
    state: &AppState,
    page_id: String,
    request: DecidePageGateRequest,
    check: impl FnOnce(&Connection, &Case, &DecidePageGateRequest) -> anyhow::Result<Result<(), String>>
        + Send
        + 'static,
) -> Answer {
    let decision = DecideRunRequest {
        decision: request.decision.clone(),
        comment: request.comment.clone(),
        gate_step: Some(request.gate_step.clone()),
        target: None,
    };
    let run_id = request.run_id.clone();
    let admission: GateAdmission =
        Box::new(
            move |conn, run| match Case::read(conn, &page_id, run, &request)? {
                Some(case) => check(conn, &case, &request),
                None => Ok(Err(CHANGED.into())),
            },
        );
    let Json(decided) = crate::api::workflows::decide_run_admitted(
        state.clone(),
        run_id,
        decision,
        Some(admission),
    )
    .await;
    ApiResponse {
        success: decided.success,
        data: decided.data.map(|decided| PageGateDecision::Decided {
            new_status: decided.new_status,
        }),
        error: decided.error,
        error_code: decided.error_code,
        error_params: decided.error_params,
        notice: None,
        readiness: None,
        error_subject: None,
        connection_notes: Vec::new(),
    }
}

/// `GET /api/pages/{id}/approvals`: what this page does without a card, buttons aside.
pub async fn list(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<LivePageApproval>>> {
    let read = move |conn: &Connection| match crate::db::live_pages::get_live_page(conn, &id)? {
        Some(page) => approvals::list(conn, &page.page).map(Some),
        None => Ok(None),
    };
    Json(match state.db.with_conn(read).await {
        Ok(Some(standing)) => ApiResponse::ok(standing),
        Ok(None) => ApiResponse::err_coded(ApiErrorCode::NotFound, "Artifact not found"),
        Err(error) => ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to list the approvals: {error}"),
        ),
    })
}

/// `DELETE /api/pages/{id}/approvals/{approval}`: the card is back on the next click.
pub async fn revoke(
    State(state): State<AppState>,
    bridge: Option<Extension<BridgeCaller>>,
    marker: AgentMark,
    Path((id, approval)): Path<(String, String)>,
) -> Json<ApiResponse<bool>> {
    if agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "Only a human can withdraw an approval of an Artifact",
        ));
    }
    let drop = move |conn: &Connection| approvals::revoke(conn, &id, &approval);
    Json(match state.db.with_conn(drop).await {
        Ok(done) => ApiResponse::ok(done),
        Err(error) => ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to withdraw the approval: {error}"),
        ),
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "page_gate_tests.rs"]
mod tests;
