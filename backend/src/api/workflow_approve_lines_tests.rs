//! KT-2152 — `POST /api/workflows/approve-lines`: the lines the review showed,
//! across workflows, approved and their workflows enabled in one transaction,
//! or nothing at all.

use super::*;
use serde_json::json;

fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

/// A workflow an agent wrote: disabled, its `terraform` line waiting for a
/// human, and with `rollback` a waiting line in its failure steps too.
async fn agent_workflow(state: &AppState, name: &str, rollback: bool) -> Workflow {
    let mut body = json!({
        "name": name, "project_id": null, "trigger": {"type": "Manual"},
        "exec_allowlist": ["terraform"],
        "steps": [{"name": "plan", "step_type": {"type": "Exec"},
                   "exec_command": "terraform", "exec_args": ["plan", "{{x}}"]}],
    });
    if rollback {
        body["on_failure"] = json!([{"name": "undo", "step_type": {"type": "Exec"},
            "exec_command": "terraform", "exec_args": ["destroy", "{{x}}"]}]);
    }
    let request: CreateWorkflowRequest = serde_json::from_value(body).unwrap();
    let Json(created) = create_as(state.clone(), request, WorkflowWriter::Agent).await;
    let created = created.data.expect("an agent's workflow is saved");
    assert!(!created.enabled);
    created
}

async fn review(state: &AppState) -> Vec<AutoDisabledWorkflow> {
    state.db.with_read_conn(approval_review).await.unwrap()
}

/// The lines the review shows for `ids`, as the screen sends them.
fn shown(review: &[AutoDisabledWorkflow], ids: &[&str]) -> Vec<ShownApprovalLine> {
    review
        .iter()
        .filter(|item| ids.contains(&item.id.as_str()))
        .flat_map(|item| &item.pending_lines)
        .map(|line| ShownApprovalLine {
            workflow_id: line.workflow_id.clone(),
            step: line.step.clone(),
            on_failure: line.on_failure,
            approval_hash: line.approval_hash.clone(),
        })
        .collect()
}

fn request(lines: Vec<ShownApprovalLine>, ids: &[&str]) -> ApproveWorkflowLinesRequest {
    ApproveWorkflowLinesRequest {
        lines,
        ids: ids.iter().map(|id| id.to_string()).collect(),
    }
}

async fn stored(state: &AppState, id: &str) -> Workflow {
    let id = id.to_owned();
    state
        .db
        .with_read_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
        .unwrap()
        .unwrap()
}

fn approved(wf: &Workflow) -> bool {
    wf.steps
        .iter()
        .chain(&wf.on_failure)
        .any(|step| step.exec_unmodelled_args_approved == Some(true))
}

#[tokio::test]
async fn the_shown_lines_are_approved_and_their_workflows_enabled_exactly() {
    let state = state();
    let a = agent_workflow(&state, "a", true).await;
    let b = agent_workflow(&state, "b", false).await;
    let other = agent_workflow(&state, "other", false).await;
    let lines = shown(&review(&state).await, &[&a.id, &b.id]);
    assert_eq!(lines.len(), 3, "{lines:?}");

    let answer = approve_shown_lines(state.clone(), request(lines, &[&b.id, &a.id])).await;
    assert!(answer.success, "{:?}", answer.error);
    let a_stored = stored(&state, &a.id).await;
    assert!(a_stored.enabled);
    assert_eq!(a_stored.steps[0].exec_unmodelled_args_approved, Some(true));
    assert_eq!(
        a_stored.on_failure[0].exec_unmodelled_args_approved,
        Some(true)
    );
    let b_stored = stored(&state, &b.id).await;
    assert!(b_stored.enabled);
    assert_eq!(b_stored.steps[0].exec_unmodelled_args_approved, Some(true));
    // Enabled by a human: the record of why Kronn disabled them goes.
    let after = review(&state).await;
    assert!(
        after.iter().all(|item| item.id != a.id && item.id != b.id),
        "{after:?}"
    );
    // A workflow not named is left as it was.
    let untouched = stored(&state, &other.id).await;
    assert!(!untouched.enabled && !approved(&untouched));
    let waiting = after.iter().find(|item| item.id == other.id).unwrap();
    assert_eq!(waiting.pending_lines.len(), 1);
}

/// Checked again in the transaction that writes: a line added since the list
/// was shown, or a shown line changed since, refuses the whole list.
#[tokio::test]
async fn a_list_that_moved_since_it_was_shown_approves_nothing() {
    let state = state();
    let a = agent_workflow(&state, "a", false).await;
    let b = agent_workflow(&state, "b", false).await;
    let lines = shown(&review(&state).await, &[&a.id, &b.id]);
    assert_eq!(lines.len(), 2);

    // An agent adds a waiting line to `b` after the review was shown.
    let mut steps = stored(&state, &b.id).await.steps;
    steps.push(
        serde_json::from_value(json!({"name": "apply", "step_type": {"type": "Exec"},
            "exec_command": "terraform", "exec_args": ["apply", "{{x}}"]}))
        .unwrap(),
    );
    let Json(edited) = update_as(
        state.clone(),
        b.id.clone(),
        serde_json::from_value(json!({ "steps": steps })).unwrap(),
        WorkflowWriter::Agent,
    )
    .await;
    assert!(edited.success, "{:?}", edited.error);
    let answer = approve_shown_lines(state.clone(), request(lines.clone(), &[&a.id, &b.id])).await;
    assert!(!answer.success);
    assert_eq!(answer.error_code.as_deref(), Some("changed_meanwhile"));
    for id in [&a.id, &b.id] {
        let wf = stored(&state, id).await;
        assert!(!wf.enabled && !approved(&wf), "{id}: nothing is applied");
    }

    // An agent changes `a`'s shown line: its hash no longer waits.
    let mut steps = stored(&state, &a.id).await.steps;
    steps[0].exec_args = vec!["show".into(), "{{x}}".into()];
    let Json(edited) = update_as(
        state.clone(),
        a.id.clone(),
        serde_json::from_value(json!({ "steps": steps })).unwrap(),
        WorkflowWriter::Agent,
    )
    .await;
    assert!(edited.success, "{:?}", edited.error);
    let only_a: Vec<_> = lines
        .into_iter()
        .filter(|line| line.workflow_id == a.id)
        .collect();
    let answer = approve_shown_lines(state.clone(), request(only_a, &[&a.id])).await;
    assert_eq!(answer.error_code.as_deref(), Some("changed_meanwhile"));
    let wf = stored(&state, &a.id).await;
    assert!(!wf.enabled && !approved(&wf));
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

/// Human only, as `reenable` is: a bridge token and an agent-marked request
/// are refused, and nothing is approved.
#[tokio::test]
async fn an_agent_cannot_approve_the_shown_lines() {
    let state = state();
    let a = agent_workflow(&state, "a", false).await;
    let lines = shown(&review(&state).await, &[&a.id]);
    let marked = Some(axum::Extension(
        crate::core::bridge_token::AgentMarker::default(),
    ));
    for (bridge, marker) in [(bridge(), None), (None, marked)] {
        let response = approve_lines(
            State(state.clone()),
            bridge,
            marker,
            crate::api::strong_confirm::Strong::without_proof(
                "POST",
                "/api/workflows/approve-lines",
            ),
            Json(request(lines.clone(), &[&a.id])),
        )
        .await;
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["error"], AGENT_APPROVE_REFUSAL, "{answer}");
        let wf = stored(&state, &a.id).await;
        assert!(!wf.enabled && !approved(&wf));
    }
}
