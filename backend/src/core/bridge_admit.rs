//! The bridge-token gate, as one decision any caller can ask for: the HTTP
//! middleware for CLI agents and the in-process executor of HTTP agents run
//! the same checks, so one rule protects both (KT-1346).
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::Value;

use crate::core::bridge_token::{self, BridgeCaller, BridgeGrant, BridgeRoute, Reach};
use crate::db::Database;

/// A request the gate let through, with what the handler and the response
/// scoping need.
pub struct Admitted {
    pub route: &'static BridgeRoute,
    pub grant: Arc<BridgeGrant>,
    pub caller: BridgeCaller,
    pub reach: Reach,
    /// The body the handler must receive: the caller's, or the gate's
    /// prepared one (project forced or kept).
    pub body: Option<Value>,
}

#[derive(Debug)]
pub struct Denied {
    pub status: StatusCode,
    pub message: String,
}

fn denied(status: StatusCode, message: impl Into<String>) -> Denied {
    Denied {
        status,
        message: message.into(),
    }
}

/// Whether this agent is at Accès complet in every room of the token (the
/// lowest level wins; a human exception for the agent only lowers it, and the
/// old switch's migrated rows, which decide confinement, never count), read on each call
/// so a lowered level applies on the next one. A worker's room never is: the
/// worker posts there without being its agent (KT-1270).
fn rooms_at_full_access(
    conn: &rusqlite::Connection,
    rooms: &[String],
    agent: Option<&crate::core::api_access::AgentIdentity>,
) -> anyhow::Result<bool> {
    if rooms.is_empty() {
        return Ok(false);
    }
    for room in rooms {
        if crate::db::orchestration::discussion_is_execution_room(conn, room)? {
            return Ok(false);
        }
    }
    let origin = crate::db::trust::TrustOrigin {
        discussion_ids: rooms.to_vec(),
        ..Default::default()
    };
    let room = crate::db::trust::effective(conn, &origin)?.level;
    let level = match agent {
        Some(agent) => {
            let key = crate::db::trust::agent_key(&agent.agent_type);
            room.min(crate::db::trust::human_effective_for_agent(conn, &origin, &key)?.level)
        }
        None => room,
    };
    Ok(level == crate::models::TrustLevel::Full)
}

/// Whether a launch with `scope` is at Accès complet now, as `admit` decides
/// it, for a tool executor that scopes a list or a credential itself
/// (KT-2286). A failed read answers no.
pub(crate) async fn scope_at_full_access(db: &Database, scope: &bridge_token::BridgeScope) -> bool {
    if scope.workflow_run_id.is_some() || scope.room_grant_discussions.is_empty() {
        return false;
    }
    let rooms = scope.room_grant_discussions.clone();
    let agent = scope.agent.clone();
    db.with_read_conn(move |conn| rooms_at_full_access(conn, &rooms, agent.as_ref()))
        .await
        .unwrap_or(false)
}

/// Decide one request: resolve and freeze the token's project, build its
/// reach (room grants, the run's validated workflow scope), prepare the
/// body, and check every id it names.
pub async fn admit(
    db: &Database,
    grant: Arc<BridgeGrant>,
    route: &'static BridgeRoute,
    path_params: Vec<(String, String)>,
    query: Option<String>,
    body: Option<Value>,
) -> Result<Admitted, Denied> {
    let resolver = grant.clone();
    let binding = db
        // Re-read on every call: a deleted discussion or run kills the token.
        .with_read_conn(move |conn| bridge_token::resolve_grant_project(conn, &resolver))
        .await;
    let project = match binding {
        Ok(bridge_token::ScopeBinding::Bound(project)) => grant
            .freeze(project)
            .map_err(|refusal| denied(StatusCode::UNAUTHORIZED, refusal.0))?,
        Ok(bridge_token::ScopeBinding::Dead) => {
            return Err(denied(
                StatusCode::UNAUTHORIZED,
                "bridge token's discussion or run no longer exists",
            ))
        }
        Ok(bridge_token::ScopeBinding::Conflict) => {
            return Err(denied(
                StatusCode::UNAUTHORIZED,
                "bridge token's discussions belong to different projects",
            ))
        }
        Err(error) => {
            tracing::warn!(target: "kronn::bridge_token", token = %grant.id, "scope resolution failed: {error}");
            return Err(denied(
                StatusCode::SERVICE_UNAVAILABLE,
                "bridge scope check failed",
            ));
        }
    };
    if grant.scope.owns_nothing()
        && project.is_none()
        && !bridge_token::unbound_route_allowed(route)
    {
        return Err(denied(
            StatusCode::FORBIDDEN,
            "this launch has no discussion, run or project: its bridge token reads catalogues only",
        ));
    }
    // The room grants (KT-1270), re-read on every call: a revoke applies to
    // the next request, and a failed read refuses rather than guessing.
    // Without a project, the room's Accès complet or « General · write » applies.
    let reach = if project.is_some() || !grant.scope.room_grant_discussions.is_empty() {
        let owned = grant.scope.room_grant_discussions.clone();
        let run = grant.scope.workflow_run_id.clone();
        let agent = grant.scope.agent.clone();
        let granted = db
            .with_read_conn(move |conn| {
                // A room's own agents reach its grants; a run's steps reach their
                // workflow's validated scope; nothing else widens a token.
                let mut granted = crate::db::discussion_scope::granted_projects(conn, &owned)?;
                if let Some(run) = run {
                    granted.merge(crate::db::discussion_scope::run_granted_projects(
                        conn, &run,
                    )?);
                } else if rooms_at_full_access(conn, &owned, agent.as_ref())? {
                    // Accès complet (KT-2286): every project's resources and the general
                    // ones, read and write, credentials and effects included.
                    granted.merge(bridge_token::GrantedProjects {
                        all: Some(crate::models::discussion_scope::ScopeAccess::Plan),
                        full: true,
                        ..Default::default()
                    });
                }
                Ok(granted)
            })
            .await
            .map_err(|error| {
                tracing::warn!(target: "kronn::bridge_token", token = %grant.id, "grant lookup failed: {error}");
                denied(StatusCode::SERVICE_UNAVAILABLE, "bridge scope check failed")
            })?;
        Reach {
            bound: project.clone(),
            granted,
        }
    } else {
        Reach::bound_only(None)
    };
    let refused = |refusal: bridge_token::Refusal| {
        tracing::warn!(target: "kronn::bridge_token", token = %grant.id, method = route.method,
            route = route.pattern, reason = %refusal.0, "bridge token refused");
        if route.pattern == "/api/quick-apis/{id}/run" {
            return denied(
                StatusCode::FORBIDDEN,
                format!("Quick API refused before execution. {}", refusal.0),
            );
        }
        denied(StatusCode::FORBIDDEN, refusal.0)
    };
    // At Accès complet an edited resource keeps its own project (KT-2286): an
    // update that omits it would otherwise land in the room's project.
    let body = match body {
        Some(Value::Object(mut fields))
            if reach.granted.full && !fields.contains_key("project_id") =>
        {
            let target = path_params.clone();
            let own = db
                .with_read_conn(move |conn| bridge_token::own_project_on_update(conn, route, &target))
                .await
                .map_err(|error| {
                    tracing::warn!(target: "kronn::bridge_token", token = %grant.id, "project lookup failed: {error}");
                    denied(StatusCode::SERVICE_UNAVAILABLE, "bridge scope check failed")
                })?;
            if let Some(own) = own {
                fields.insert("project_id".into(), serde_json::json!(own));
            }
            Some(Value::Object(fields))
        }
        other => other,
    };
    let body = match bridge_token::prepare_body_in(route, &reach, body.as_ref()) {
        Ok(Some(prepared)) => Some(prepared),
        Ok(None) => body,
        Err(refusal) => return Err(refused(refusal)),
    };
    let ids = bridge_token::collect_ids(route, &path_params, query.as_deref(), body.as_ref())
        .map_err(refused)?;
    let checked = grant.clone();
    let gate_reach = reach.clone();
    let gate_body = body.clone();
    let decision = db
        .with_read_conn(move |conn| {
            let mut ids = ids;
            ids.extend(bridge_token::credential_targets(
                conn,
                route,
                query.as_deref(),
                gate_body.as_ref(),
            )?);
            let ids = bridge_token::canonical_ids(conn, ids)?;
            Ok(bridge_token::authorize_in(
                &checked,
                route,
                &gate_reach,
                &ids,
                |kind, id| {
                    bridge_token::residence(conn, kind, id).map_err(|error| {
                        bridge_token::Refusal(format!("scope lookup failed: {error}"))
                    })
                },
            ))
        })
        .await;
    match decision {
        Ok(Ok(())) => {}
        Ok(Err(refusal)) => return Err(refused(refusal)),
        Err(error) => {
            tracing::warn!(target: "kronn::bridge_token", token = %grant.id, "scope check failed: {error}");
            return Err(denied(
                StatusCode::SERVICE_UNAVAILABLE,
                "bridge scope check failed",
            ));
        }
    }
    if route.rule == bridge_token::Rule::Effect {
        tracing::info!(target: "kronn::bridge_token", token = %grant.id, method = route.method,
            route = route.pattern, "bridge token effect");
    }
    let caller = BridgeCaller {
        token_id: grant.id.clone(),
        project,
        own_discussions: grant.own_discussions(),
        own_run: grant.scope.workflow_run_id.clone(),
        agent: grant.scope.agent.clone(),
        room_agent_of: grant.scope.room_grant_discussions.clone(),
        own_execution: grant.scope.task_execution_id.clone(),
        own_sessions: grant.own_sessions(),
        full_access: reach.granted.full,
    };
    Ok(Admitted {
        route,
        grant,
        caller,
        reach,
        body,
    })
}

/// Scope a handler's JSON response the way the bridge does: entries outside
/// the token's scope are dropped (counts follow), an object outside it is
/// refused. A discussion the launch just created is adopted first, so it
/// reads as its own.
pub async fn scope_json(
    db: &Database,
    admitted: &Admitted,
    envelope: &mut Value,
) -> Result<(), Denied> {
    let route = admitted.route;
    let grant = &admitted.grant;
    if !bridge_token::scopes_response(route) {
        return Ok(());
    }
    // A session this launch joined or resumed is the one it holds: the
    // session a later request names proves nothing by itself (KT-1962).
    if matches!(
        route.pattern,
        "/api/discussions/peer-join"
            | "/api/discussions/peer-resume"
            | "/api/discussions/orchestrator-return-resume"
            | "/api/discussions/workflow-step-join"
    ) && envelope["success"] == true
    {
        if let Some(session_pk) = envelope["data"]["session_pk"].as_i64() {
            grant.adopt_session(session_pk);
        }
    }
    // Only a fresh row counts: an idempotent replay returns a discussion
    // chosen by caller-supplied session ids, which proves nothing.
    if route.pattern == "/api/disc/create" && envelope["data"]["created"] == true {
        if let Some(id) = envelope["data"]["disc_id"].as_str() {
            grant.adopt_discussion(id);
        }
    }
    // A media job the token started in a new discussion: that discussion is
    // the token's, like one from `disc/create`.
    if route.pattern == "/api/media/generate" && envelope["data"]["discussion_created"] == true {
        if let Some(id) = envelope["data"]["discussion_id"].as_str() {
            grant.adopt_discussion(id);
        }
    }
    // A Quick Prompt run opens its own discussion for the launch.
    if route.pattern == "/api/mcp/qp-run" && envelope["success"] == true {
        if let Some(id) = envelope["data"]["disc_id"].as_str() {
            grant.adopt_discussion(id);
        }
    }
    // A general resource a project-less room created is the room's to edit:
    // the provenance comes from the token, never from the request.
    if let (Some(kind), true) = (
        bridge_token::general_created_kind(route),
        admitted.reach.writes_general(),
    ) {
        let created = envelope["data"]["id"].as_str().map(str::to_owned);
        if let (Some(id), true) = (created, envelope["success"] == true) {
            let rooms = grant.scope.room_grant_discussions.clone();
            db.with_conn(move |conn| {
                for room in &rooms {
                    crate::db::discussion_scope::record_general_origin(
                        conn,
                        bridge_token::general_kind(kind),
                        &id,
                        room,
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(|_| denied(StatusCode::SERVICE_UNAVAILABLE, "bridge scope check failed"))?;
        }
    }
    // An `ApiResponse` envelope is scoped through its `data`; any other JSON
    // body is scoped as a whole.
    let is_envelope = envelope
        .as_object()
        .is_some_and(|fields| fields.contains_key("success") && fields.contains_key("data"));
    let data = if is_envelope {
        match envelope.get_mut("data") {
            Some(data) if !data.is_null() => data,
            _ => return Ok(()),
        }
    } else {
        envelope
    };
    let quick_api = route.pattern == "/api/quick-apis/{id}/run";
    // A General room has no project. Only for the synchronous reply,
    // check the server-issued run id against its persisted launch room.
    // No grant survives this response, and nested provider ids still
    // undergo the ordinary checks.
    let receipt = if quick_api && admitted.caller.project.is_none() {
        data["run_id"]
            .as_str()
            .zip(admitted.caller.launch_discussion())
            .map(|(id, room)| (id.to_owned(), room.to_owned()))
    } else {
        None
    };
    let wanted = bridge_token::response_ids(route, data);
    let residences = db
        .with_read_conn(move |conn| {
            use bridge_token::{Kind, Residence};
            let mut resolved = bridge_token::resolve_residences(conn, wanted)?;
            if let Some((id,room)) = receipt {
                let own: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM shared_runs WHERE id=?1 AND kind='quick_api' AND project_id IS NULL AND discussion_id=?2)",
                    [&id, &room], |r| r.get(0))?;
                if own {
                    resolved.insert((Kind::Run,id),Some((Kind::Discussion,room,Residence::Global)));
                }
            }
            Ok(resolved)
        })
        .await
        .map_err(|_| denied(StatusCode::SERVICE_UNAVAILABLE, "bridge scope check failed"))?;
    // An export is a bundle: one dependency the token may not see refuses it
    // whole rather than leaving a bundle that imports half a workflow.
    let whole = bridge_token::scoped_whole_or_refused(route).then(|| data.clone());
    bridge_token::scope_response_in(route, data, grant, &admitted.reach, &residences)
        .map_err(|refusal| {
            if quick_api {
                denied(StatusCode::FORBIDDEN, "Quick API result withheld by scope after dispatch. The provider may already have executed the action. Do not retry. Check run history.")
            } else {
                denied(StatusCode::FORBIDDEN, refusal.0)
            }
        })?;
    if whole.is_some_and(|whole| whole != *data) {
        return Err(denied(
            StatusCode::FORBIDDEN,
            "this export bundles a resource outside this bridge token's scope",
        ));
    }
    Ok(())
}
