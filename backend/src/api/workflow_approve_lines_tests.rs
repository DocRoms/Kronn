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

/// KT-2713: the workflow page approves the steps it shows and leaves the rest
/// waiting, without enabling; a step is approved with all its lines or not at
/// all, and a workflow enabled leaves none waiting.
#[tokio::test]
async fn a_step_shown_is_approved_alone_with_all_its_lines() {
    let state = state();
    let wf = agent_workflow(&state, "a", true).await;
    let page: Vec<ShownApprovalLine> = unsafe_steps_of(&wf)
        .into_iter()
        .map(|line| ShownApprovalLine {
            workflow_id: wf.id.clone(),
            step: line.step_name,
            on_failure: line.on_failure,
            approval_hash: line.approval_hash.expect("a line to approve"),
        })
        .collect();
    let list = review(&state).await;
    let named = |lines: &[ShownApprovalLine]| -> std::collections::BTreeSet<String> {
        lines.iter().map(|l| l.approval_hash.clone()).collect()
    };
    assert_eq!(
        named(&page),
        named(&shown(&list, &[&wf.id])),
        "one identity"
    );
    let main: Vec<_> = page.iter().filter(|l| !l.on_failure).cloned().collect();
    assert!(!shown_lines_match(&list, &request(main.clone(), &[&wf.id])));

    let mut two_lines = list.clone();
    let item = two_lines.iter_mut().find(|i| i.id == wf.id).unwrap();
    let mut setup = item.pending_lines[0].clone();
    setup.approval_hash = "another line of the step".into();
    item.pending_lines.push(setup);
    assert!(!shown_lines_match(&two_lines, &request(main.clone(), &[])));

    // The step keeps its name but runs something else: neither chain is written.
    let other = agent_workflow(&state, "b", true).await;
    let before = shown(&review(&state).await, &[&other.id]);
    stored_edit(&state, &other.id, |wf| {
        wf.steps[0].exec_args.push("--more".into());
    })
    .await;
    let answer = approve_shown_lines(state.clone(), request(before, &[])).await;
    assert_eq!(answer.error_code.as_deref(), Some("changed_meanwhile"));
    assert!(!approved(&stored(&state, &other.id).await));

    let answer = approve_shown_lines(state.clone(), request(main, &[])).await;
    assert!(answer.success, "{:?}", answer.error);
    let saved = stored(&state, &wf.id).await;
    assert!(!saved.enabled);
    assert_eq!(saved.steps[0].exec_unmodelled_args_approved, Some(true));
    assert_ne!(
        saved.on_failure[0].exec_unmodelled_args_approved,
        Some(true)
    );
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

/// Writes `edit` on the stored workflow `id`, as a change Kronn's saves would
/// not make (a test only).
async fn stored_edit(
    state: &AppState,
    id: &str,
    edit: impl FnOnce(&mut Workflow) + Send + 'static,
) {
    let id = id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            let mut wf = crate::db::workflows::get_workflow(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("workflow {id} vanished"))?;
            edit(&mut wf);
            crate::db::workflows::update_workflow(conn, &wf)?;
            Ok(())
        })
        .await
        .unwrap();
}

/// Two lines that print alike are not the same line: a shown line whose
/// arguments were regrouped since keeps its text, not its identity, and is not
/// approved.
#[tokio::test]
async fn a_line_that_prints_alike_but_changed_is_not_approved() {
    let state = state();
    let a = agent_workflow(&state, "a", false).await;
    stored_edit(&state, &a.id, |wf| {
        wf.steps[0].exec_args = vec!["show".into(), "plan".into(), "{{x}}".into()];
    })
    .await;
    let before = review(&state).await;
    let lines = shown(&before, &[&a.id]);
    stored_edit(&state, &a.id, |wf| {
        wf.steps[0].exec_args = vec!["show plan".into(), "{{x}}".into()];
    })
    .await;
    let after = review(&state).await;
    let text = |items: &[AutoDisabledWorkflow]| {
        let item = items.iter().find(|item| item.id == a.id).unwrap();
        (
            item.pending_lines[0].line.clone(),
            item.pending_lines[0].approval_hash.clone(),
        )
    };
    let ((shown_text, shown_hash), (now_text, now_hash)) = (text(&before), text(&after));
    assert_eq!(shown_text, now_text, "the two lines print alike");
    assert_ne!(shown_hash, now_hash, "but are not the same line");

    let answer = approve_shown_lines(state.clone(), request(lines, &[&a.id])).await;
    assert_eq!(answer.error_code.as_deref(), Some("changed_meanwhile"));
    let wf = stored(&state, &a.id).await;
    assert!(!wf.enabled && !approved(&wf));
}

/// A line is never matched by its step's name alone: two steps sharing the
/// name refuse the list, typed, rather than approve the first one.
#[tokio::test]
async fn two_steps_sharing_a_name_are_refused_not_guessed() {
    let state = state();
    let a = agent_workflow(&state, "a", false).await;
    stored_edit(&state, &a.id, |wf| {
        let mut twin = wf.steps[0].clone();
        twin.id = None;
        twin.exec_args = vec!["apply".into(), "{{x}}".into()];
        wf.steps.push(twin);
    })
    .await;
    let lines = shown(&review(&state).await, &[&a.id]);
    assert!(!lines.is_empty());

    let answer = approve_shown_lines(state.clone(), request(lines, &[&a.id])).await;
    assert_eq!(
        answer.error_code.as_deref(),
        Some("approval_step_ambiguous")
    );
    assert_eq!(
        answer.error_params.get("step").map(String::as_str),
        Some("plan")
    );
    let wf = stored(&state, &a.id).await;
    assert!(!wf.enabled && !approved(&wf));
}

/// The review never pins a script: a step that also waits on one is refused,
/// typed, before any code is asked, and left to the editor.
#[tokio::test]
async fn a_step_waiting_on_a_script_pin_is_left_to_the_editor() {
    let state = state();
    let a = agent_workflow(&state, "a", false).await;
    let b = agent_workflow(&state, "b", false).await;
    stored_edit(&state, &b.id, |wf| {
        wf.steps[0].exec_script_files = vec![ExecScriptFile {
            path: "scripts/plan.sh".into(),
            sha256: String::new(),
        }];
    })
    .await;
    let lines = shown(&review(&state).await, &[&a.id, &b.id]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let body = request(lines.clone(), &[&a.id, &b.id]);

    let response = approve_lines(
        State(state.clone()),
        None,
        None,
        crate::api::strong_confirm::Strong::without_proof("POST", "/api/workflows/approve-lines"),
        Json(body.clone()),
    )
    .await;
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["error_code"], "approval_needs_editor", "{answer}");
    assert_eq!(answer["error_params"]["workflow"], "b", "{answer}");

    // The transaction's own path refuses it the same way.
    let answer = approve_shown_lines(state.clone(), body).await;
    assert_eq!(answer.error_code.as_deref(), Some("approval_needs_editor"));
    for id in [&a.id, &b.id] {
        let wf = stored(&state, id).await;
        assert!(!wf.enabled && !approved(&wf), "{id}");
        assert!(wf.steps[0]
            .exec_script_files
            .iter()
            .all(|f| f.sha256.is_empty()));
    }
}

/// All or nothing after a write: the first workflow is written, the second
/// changed between its read and its write; the first write is rolled back.
#[tokio::test]
async fn a_refused_second_write_rolls_back_the_first() {
    let state = state();
    let a = agent_workflow(&state, "a", false).await;
    let b = agent_workflow(&state, "b", false).await;
    let lines = shown(&review(&state).await, &[&a.id, &b.id]);
    let (reached, resume) = before_write_hook::arm(&b.id);
    let approving = tokio::spawn(approve_shown_lines(
        state.clone(),
        request(lines, &[&a.id, &b.id]),
    ));
    reached.notified().await;
    // `b` changes, its lines do not: the list still matches, its revision not.
    stored_edit(&state, &b.id, |wf| wf.name = "b (renamed)".into()).await;
    resume.notify_one();
    let answer = approving.await.unwrap();

    assert_eq!(answer.error_code.as_deref(), Some("changed_meanwhile"));
    for id in [&a.id, &b.id] {
        let wf = stored(&state, id).await;
        assert!(!wf.enabled && !approved(&wf), "{id}: nothing is applied");
    }
    let listed = review(&state).await;
    assert!(
        listed
            .iter()
            .any(|item| item.id == a.id && !item.pending_lines.is_empty()),
        "the first workflow's record and lines stay"
    );
}

/// The journal names what a proof was spent on: a digest of the selection and
/// its counts, never a line; the same lines in another order are the same.
#[test]
fn the_selection_names_its_lines_and_workflows_by_digest_only() {
    let line = |workflow: &str, hash: &str| ShownApprovalLine {
        workflow_id: workflow.into(),
        step: "plan".into(),
        on_failure: false,
        approval_hash: hash.into(),
    };
    let one = request(
        vec![line("wf-a", "h1"), line("wf-b", "h2")],
        &["wf-b", "wf-a"],
    );
    let same = request(
        vec![line("wf-b", "h2"), line("wf-a", "h1")],
        &["wf-a", "wf-b"],
    );
    let other = request(vec![line("wf-a", "h1")], &["wf-a"]);
    let selection = approval_selection(&one);
    assert_eq!(selection, approval_selection(&same));
    assert_ne!(selection, approval_selection(&other));
    assert!(selection.ends_with(" lines:2 workflows:2"), "{selection}");
    assert!(
        !selection.contains("h1") && !selection.contains("plan"),
        "{selection}"
    );
}
