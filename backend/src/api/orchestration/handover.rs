//! Parent-room leadership of an existing task execution.
use super::*;
use crate::db::orchestration::lead;
use crate::models::MessageTarget;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct Request {
    #[serde(flatten)]
    caller: TaskExecCallerRequest,
    version: String,
    #[serde(default)]
    to: Option<MessageTarget>,
}

pub(super) fn target(
    conn: &rusqlite::Connection,
    caller: &PrincipalCaller,
) -> Result<MessageTarget> {
    match caller {
        PrincipalCaller::Cli { agent, session_id } => {
            let session =
                crate::db::discussion_sessions::find_active_session(conn, agent, session_id)?
                    .context(PRINCIPAL_ROOM_REFUSAL)?;
            Ok(MessageTarget::cli(
                crate::db::orchestration::agent_type_from_db(agent)?,
                session.id,
            ))
        }
        PrincipalCaller::RoomAgent(room) => Ok(MessageTarget::agent(
            crate::db::orchestration::agent_type_from_db(room.agent_type.trim())?,
        )),
    }
}

pub(super) fn may_steer(
    conn: &rusqlite::Connection,
    caller: &PrincipalCaller,
    execution: &TaskExecution,
) -> Result<bool> {
    let member = target(conn, caller)?;
    Ok(!(member.cli_session_id.is_some()
        && member.cli_session_id == execution.worker_cli_session_id)
        && lead::permits(
            conn,
            &execution.id,
            member.cli_session_id,
            &member.agent_type,
        )?)
}

pub async fn agent_handover(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(request): Json<Request>,
) -> Json<ApiResponse<Value>> {
    let bridge = bridge.map(|extension| extension.0);
    let source = request.caller;
    if source.spawned_agent.is_some() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            PRINCIPAL_ROOM_REFUSAL,
        ));
    }
    let caller = match principal_caller(
        &source.source_agent,
        &source.source_session_id,
        source.room_agent,
    ) {
        Ok(caller) => caller,
        Err(reason) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, reason)),
    };
    let result = state
        .db
        .with_conn(move |conn| {
            let execution = crate::db::orchestration::get_task_execution(conn, &id)?
                .context(PRINCIPAL_ROOM_REFUSAL)?;
            let room = &execution.parent_discussion_id;
            let member = target(conn, &caller)?;
            if !principal_is_authorized(conn, room, &caller)?
                || !bridge_holds_execution_principal(bridge.as_ref(), &caller, &execution)
                || !principal_session_is_the_grants(conn, bridge.as_ref(), &caller, &execution)?
                || bridge.as_ref().is_some_and(|grant| {
                    member
                        .cli_session_id
                        .is_some_and(|session| !grant.own_sessions.contains(&session))
                })
            {
                bail!(PRINCIPAL_ROOM_REFUSAL);
            }
            change(conn, &id, room, member, &request.version, request.to)
        })
        .await;
    Json(match result {
        Ok(reply) => ApiResponse::ok(reply),
        Err(error) => {
            tracing::debug!(%error, "execution handover refused");
            ApiResponse::err_coded(ApiErrorCode::NotFound, PRINCIPAL_ROOM_REFUSAL)
        }
    })
}

/// The native executor supplies the room and actor. The bridge independently
/// checks its launch grant before reaching the same transition.
pub fn change(
    conn: &rusqlite::Connection,
    id: &str,
    room: &str,
    caller: MessageTarget,
    version: &str,
    to: Option<MessageTarget>,
) -> Result<Value> {
    let outcome = lead::handover(conn, id, room, &caller, version, to.as_ref())?;
    let detail = execution_detail(conn, id)?;
    let steering = lead::permits(conn, id, caller.cli_session_id, &caller.agent_type)?
        && !lead::worker(conn, &detail.lineage.execution, &caller)?;
    let run = run_view::execution_run_view(&detail, steering);
    let reason = match outcome {
        lead::Change::Moved => None,
        lead::Change::Refused(reason) => Some(reason),
    };
    Ok(json!({"changed":reason.is_none(), "reason_code":reason, "lead":detail.lead, "run":run}))
}
