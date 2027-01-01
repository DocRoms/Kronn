use super::*;
use crate::api::workflows::{create_as, update_as, update_as_labeled};
use serde_json::{json, Value};

fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

fn exec(code: &str) -> Value {
    json!([{"name": "Collect", "step_type": {"type": "Exec"}, "exec_command": "python3",
            "exec_args": ["-c", code]}])
}

async fn create(state: &AppState) -> Workflow {
    let request = json!({
        "name": "Nightly", "project_id": null, "enabled": true, "trigger": {"type": "Manual"},
        "exec_allowlist": ["python3", "acme"], "steps": exec("print(1)"),
        "guards": {"timeout_seconds": 600}
    });
    let request = serde_json::from_value(request).unwrap();
    let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
    created
        .data
        .unwrap_or_else(|| panic!("{:?}", created.error))
}

async fn save(state: &AppState, id: &str, change: Value, agent: bool) {
    let change = serde_json::from_value(change).unwrap();
    let Json(saved) = if agent {
        let (writer, name) = (WorkflowWriter::Agent, Some("Codex".to_string()));
        update_as_labeled(state.clone(), id.into(), change, writer, name).await
    } else {
        update_as(state.clone(), id.into(), change, WorkflowWriter::Human).await
    };
    assert!(saved.success, "{:?}", saved.error);
}

async fn listed(state: &AppState, id: &str) -> Vec<WorkflowRevisionSummary> {
    let Json(found) = list(State(state.clone()), None, Path(id.into())).await;
    found.data.unwrap()
}

async fn put_back(state: &AppState, id: &str, revision: u32) -> ApiResponse<Workflow> {
    let at = Path((id.to_string(), revision));
    let Json(answer) = restore(State(state.clone()), None, None, at).await;
    answer
}

#[tokio::test]
async fn a_revision_put_back_is_a_new_one_that_says_where_it_comes_from() {
    let state = state();
    let id = create(&state).await.id;
    save(&state, &id, json!({"steps": exec("print(2)")}), true).await;
    save(
        &state,
        &id,
        json!({"name": "Renamed", "guards": {"timeout_seconds": 60}}),
        false,
    )
    .await;
    let revisions = listed(&state, &id).await;
    assert_eq!(revisions.len(), 3);
    assert_eq!(revisions[1].author.as_deref(), Some("Codex"));
    assert_eq!(revisions[1].changed, ["scripts/collect.py"]);
    assert_eq!(revisions[0].changed, ["workflow.json"]);

    let restored = put_back(&state, &id, 1).await;
    let restored = restored
        .data
        .unwrap_or_else(|| panic!("{:?}", restored.error));
    assert_eq!(restored.name, "Nightly");
    assert_eq!(restored.steps[0].exec_args, ["-c", "print(1)"]);
    assert_eq!(restored.guards.and_then(|g| g.timeout_seconds), Some(600));
    assert!(
        !restored.enabled,
        "the agent's edit turned it off: it stays off"
    );
    let newest = &listed(&state, &id).await[0];
    assert_eq!((newest.revision, newest.restored_from), (4, Some(1)));

    let Json(first) = get(State(state.clone()), None, Path((id.clone(), 1))).await;
    let Json(last) = get(State(state.clone()), None, Path((id.clone(), 4))).await;
    let (first, last) = (first.data.unwrap(), last.data.unwrap());
    assert_eq!(first.contents, last.contents);
    assert_eq!(first.definition["steps"], last.definition["steps"]);
    assert_eq!(
        first.definition["steps"][0]["exec_args"][1],
        json!({"file": "scripts/collect.py"})
    );
    assert!(!put_back(&state, &id, 9).await.success);
}

#[tokio::test]
async fn a_field_the_revision_did_not_have_is_cleared() {
    let state = state();
    let id = create(&state).await.id;
    let clear =
        json!({"concurrency_limit": 2, "workspace_config": {"hooks": {}, "base_ref": "main"}});
    save(&state, &id, clear, false).await;
    let restored = put_back(&state, &id, 1).await.data.unwrap();
    assert_eq!(restored.concurrency_limit, None);
    assert!(restored.workspace_config.is_none());
}

/// Lines an agent wrote are its own whoever puts them back: a person approves them as ever.
#[tokio::test]
async fn putting_back_an_agents_lines_does_not_approve_them() {
    let state = state();
    let id = create(&state).await.id;
    let agents = json!([{"name": "Send", "step_type": {"type": "Exec"}, "exec_command": "acme",
                         "exec_args": ["--to", "{{previous_step.output}}"]}]);
    let both = |last: Value| {
        let mut steps = exec("print(1)");
        steps
            .as_array_mut()
            .unwrap()
            .extend(last.as_array().unwrap().clone());
        json!({ "steps": steps })
    };
    save(&state, &id, both(agents), true).await;
    save(&state, &id, json!({"steps": exec("print(3)")}), false).await;
    let restored = put_back(&state, &id, 2).await;
    let restored = restored
        .data
        .unwrap_or_else(|| panic!("{:?}", restored.error));
    assert_eq!(restored.steps[1].exec_agent_lines, ["main"]);
    assert_eq!(restored.steps[1].exec_unmodelled_args_approved, None);
}

/// The same line, taken out then typed again by a person, is the agent's once more when the
/// agent's revision is the one put back.
#[tokio::test]
async fn a_revision_put_back_keeps_its_own_marks_over_an_identical_line() {
    let state = state();
    let id = create(&state).await.id;
    let steps = json!([{"name": "Send", "step_type": {"type": "Exec"}, "exec_command": "acme",
                        "exec_args": ["--to", "{{previous_step.output}}"]}]);
    save(&state, &id, json!({"steps": steps}), true).await;
    save(&state, &id, json!({"steps": exec("print(3)")}), false).await;
    let mut typed: crate::models::WorkflowStep = serde_json::from_value(steps[0].clone()).unwrap();
    typed.exec_unmodelled_args_approved = Some(true);
    let of = id.clone();
    state
        .db
        .with_conn(move |conn| {
            let mut workflow = crate::db::workflows::get_workflow(conn, &of)?.expect("workflow");
            workflow.steps = vec![typed];
            crate::db::workflows::update_workflow(conn, &workflow)
        })
        .await
        .unwrap();
    let restored = put_back(&state, &id, 2).await;
    let restored = restored
        .data
        .unwrap_or_else(|| panic!("{:?}", restored.error));
    assert_eq!(restored.steps[0].exec_agent_lines, ["main"]);
    let approved = restored.steps[0].exec_unmodelled_args_approved;
    assert_eq!(approved, Some(true), "a person approved this very line");
}

#[tokio::test]
async fn an_agent_neither_puts_back_nor_removes_a_revision() {
    let state = state();
    let id = create(&state).await.id;
    save(&state, &id, json!({"name": "Two"}), false).await;
    let agent: AgentMark = Some(axum::Extension(
        crate::core::bridge_token::AgentMarker::default(),
    ));
    let at = Path((id.clone(), 1));
    let Json(refused) = restore(State(state.clone()), None, agent.clone(), at).await;
    assert!(!refused.success);
    let Json(refused) = delete(State(state.clone()), None, agent, Path((id.clone(), 1))).await;
    assert!(!refused.success);
    let Json(done) = delete(State(state.clone()), None, None, Path((id.clone(), 1))).await;
    assert!(done.success);
    assert_eq!(listed(&state, &id).await.len(), 1);
}

/// By the bridge as in the discussion: full access reads what a project's agent may not.
#[tokio::test]
async fn full_access_reads_what_was_written_in_another_project() {
    let state = state();
    let id = create(&state).await.id;
    let of = id.clone();
    state
        .db
        .with_conn(move |conn| {
            let mut workflow = crate::db::workflows::get_workflow(conn, &of)?.expect("workflow");
            workflow.name = "Here".into();
            crate::db::workflows::update_workflow(conn, &workflow)?;
            conn.execute(
                "UPDATE workflow_revisions SET place = 'elsewhere' WHERE revision = 1",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for (full_access, read) in [(false, 1), (true, 2)] {
        let bridge: Bridge = Some(axum::Extension(BridgeCaller {
            token_id: "t".into(),
            project: None,
            own_discussions: Vec::new(),
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access,
        }));
        let at = Path(id.clone());
        let Json(found) = list(State(state.clone()), bridge.clone(), at).await;
        assert_eq!(found.data.unwrap().len(), read);
        let Json(first) = get(State(state.clone()), bridge, Path((id.clone(), 1))).await;
        assert_eq!(first.success, full_access);
    }
}
