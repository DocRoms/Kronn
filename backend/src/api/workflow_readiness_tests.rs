//! KT-1138 — a saved chain says whether it can start, on every write and read.
use super::*;
use crate::models::{BundleRequest, WorkflowBlockerKind};

fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

/// A PR Review SHADOW step: inline Python reading its inputs from stdin.
fn stdin_step(name: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name, "step_type": {"type": "Exec"}, "exec_command": "python3",
        "exec_args": ["-c", "import json, sys; print(json.load(sys.stdin))", "{{run.id}}"],
        "exec_stdin": "{\"config\":{{review_config}}}",
        // What an agent may claim; none of it is honoured from an agent.
        "exec_unmodelled_args_approved": true,
        "exec_agent_written": false,
        "exec_agent_lines": []
    })
}

fn sub_step(name: &str, target: &str) -> serde_json::Value {
    serde_json::json!({"name": name, "step_type": {"type": "SubWorkflow"}, "sub_workflow_id": target})
}

/// WF1 → WF2 (with a rollback) → WF3, as the reproduction's agent bundle.
fn shadow_bundle() -> BundleRequest {
    let variables = serde_json::json!([{"name": "review_config", "label": "c", "placeholder": "", "required": false}]);
    serde_json::from_value(serde_json::json!({
        "child_workflows": [
            {"bundle_id": "wf3", "name": "WF3", "project_id": null,
             "trigger": {"type": "Manual"}, "exec_allowlist": ["python3"], "variables": variables,
             "steps": [stdin_step("review"), stdin_step("publish")]},
            {"bundle_id": "wf2", "name": "WF2", "project_id": null,
             "trigger": {"type": "Manual"}, "exec_allowlist": ["python3"], "variables": variables,
             "steps": [stdin_step("reserve"), sub_step("review_each", "@bundle:wf3")],
             "on_failure": [stdin_step("release_after_failure")]}
        ],
        "workflow": {"name": "WF1", "project_id": null, "trigger": {"type": "Manual"},
                     "exec_allowlist": ["python3"], "variables": variables,
                     "steps": [stdin_step("inventory"), sub_step("check_each", "@bundle:wf2")]}
    }))
    .unwrap()
}

async fn load(state: &AppState, id: &str) -> Workflow {
    let id = id.to_string();
    state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
        .unwrap()
        .unwrap()
}

async fn verdict(state: &AppState, id: &str) -> WorkflowReadiness {
    let Json(response) = readiness(State(state.clone()), Path(id.to_string())).await;
    response.data.expect("readiness")
}

fn located(readiness: &WorkflowReadiness) -> Vec<(String, String, bool, bool)> {
    readiness
        .blockers
        .iter()
        .map(|b| {
            (
                b.workflow_name.clone(),
                b.step.clone().unwrap_or_default(),
                b.on_failure,
                b.human_only,
            )
        })
        .collect()
}

/// A human saves a workflow of `steps`, allowed to run `bash`.
async fn create_human(state: &AppState, name: &str, steps: serde_json::Value) -> String {
    let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
        "name": name, "project_id": null, "trigger": {"type": "Manual"},
        "exec_allowlist": ["bash"], "steps": steps
    }))
    .unwrap();
    let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
    created.data.expect("created").id
}

fn bash_step() -> serde_json::Value {
    serde_json::json!({"name": "t", "step_type": {"type": "Exec"},
                       "exec_command": "bash", "exec_args": ["-c", "echo ok"]})
}

/// The workflow is now one imported from the `repo` repository as `slug`.
async fn import(state: &AppState, id: &str, slug: &str) {
    let (id, slug) = (id.to_string(), slug.to_string());
    state
        .db
        .with_conn(move |conn| {
            crate::db::repository_resources::upsert_alignment(
                conn,
                "repo",
                "workflow",
                &slug,
                &id,
                "repository-hash",
                "database-hash",
                "2026-10-14T10:00:00Z",
                true,
            )
        })
        .await
        .unwrap();
}

/// A human approves the workflow's current content, as the run hashes it.
async fn approve_current(state: &AppState, id: &str, slug: &str) {
    let wf = load(state, id).await;
    let slug = slug.to_string();
    state
        .db
        .with_conn(move |conn| {
            let mut portable = wf.clone();
            crate::core::resource_refs::symbolize_workflow(conn, &mut portable)?;
            let rendered = crate::core::repository_resources::render_workflow(&portable, &slug)
                .map_err(anyhow::Error::msg)?;
            crate::db::repository_resources::approve(
                conn,
                "repo",
                "workflow",
                &slug,
                &crate::core::repository_resources::approval_hash(&rendered.document),
            )
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn an_agent_bundle_reports_every_pending_approval_of_its_chain() {
    let state = state();
    let Json(response) =
        crate::api::bundle::create_bundle(State(state.clone()), Json(shadow_bundle())).await;
    assert!(response.success, "{:?}", response.error);
    let created = response.data.unwrap();
    let readiness = &created.readiness;
    assert!(
        !readiness.ready,
        "saved is not ready: {}",
        readiness.summary
    );
    assert_eq!(readiness.workflow_id, created.workflow.id);
    assert_eq!(readiness.checked_workflow_ids.len(), 3);
    let row = |wf: &str, step: &str, rollback: bool| (wf.into(), step.into(), rollback, true);
    // KT-2339 — an agent's bundle saves its children disabled: each call stops there.
    assert_eq!(
        located(readiness),
        vec![
            row("WF1", "inventory", false),
            row("WF1", "check_each", false),
            row("WF2", "reserve", false),
            row("WF2", "release_after_failure", true),
            row("WF2", "review_each", false),
            row("WF3", "review", false),
            row("WF3", "publish", false),
        ]
    );
    let (children, lines): (Vec<_>, Vec<_>) = readiness
        .blockers
        .iter()
        .partition(|b| b.reason.as_deref() == Some("sub_workflow_child_disabled"));
    assert!(lines
        .iter()
        .all(|b| b.kind == WorkflowBlockerKind::HumanApproval
            && b.reason.as_deref() == Some("unmodelled_program")
            && b.phase.as_deref() == Some("stdin")));
    let named: Vec<_> = children
        .iter()
        .map(|b| b.disabled_sub_workflow.as_ref().map(|c| c.name.as_str()))
        .collect();
    assert_eq!(named, vec![Some("WF2"), Some("WF3")]);
    // A disabled child is no line awaiting approval: it is counted apart.
    assert_eq!(readiness.human_approval_count, 5);
    assert_eq!(readiness.disabled_child_count, 2);
    // The envelope says it too, for whoever reads only the notice.
    assert_eq!(response.readiness.as_ref(), Some(readiness));
    assert!(response
        .notice
        .as_deref()
        .is_some_and(|n| n.starts_with("NOT READY")));
}

#[tokio::test]
async fn no_agent_path_approves_clears_provenance_or_lifts_the_refusal() {
    let state = state();
    let Json(response) =
        crate::api::bundle::create_bundle(State(state.clone()), Json(shadow_bundle())).await;
    let created = response.data.unwrap();
    for id in std::iter::once(created.workflow.id.clone())
        .chain(created.child_workflows.iter().map(|c| c.id.clone()))
    {
        let saved = load(&state, &id).await;
        for step in saved.steps.iter().chain(&saved.on_failure) {
            if step.step_type != StepType::Exec {
                continue;
            }
            assert_eq!(step.exec_unmodelled_args_approved, None, "{}", step.name);
            assert_eq!(step.exec_agent_lines, vec!["stdin".to_string()]);
            assert!(crate::core::inline_code::runtime_refusal(step).is_some());
        }
        // An agent re-saving the same steps, claiming approval and a human
        // writer, changes nothing.
        let mut claimed = serde_json::to_value(&saved.steps).unwrap();
        for step in claimed.as_array_mut().unwrap() {
            step["exec_unmodelled_args_approved"] = true.into();
            step["exec_agent_written"] = serde_json::Value::Null;
            step["exec_agent_lines"] = serde_json::json!([]);
        }
        let Json(by_agent) = update_as(
            state.clone(),
            id.clone(),
            serde_json::from_value(serde_json::json!({"steps": claimed})).unwrap(),
            WorkflowWriter::Agent,
        )
        .await;
        assert!(by_agent.success, "{:?}", by_agent.error);
        let readiness = by_agent.readiness.expect("a write carries readiness");
        assert!(!readiness.ready);
        assert!(readiness.blockers.iter().all(|b| b.human_only));
        let resaved = load(&state, &id).await;
        for step in resaved
            .steps
            .iter()
            .filter(|s| s.step_type == StepType::Exec)
        {
            assert_eq!(step.exec_unmodelled_args_approved, None);
            assert!(!step.exec_agent_lines.is_empty(), "provenance kept");
            assert!(crate::core::inline_code::runtime_refusal(step).is_some());
        }
    }
    // Reading is read-only: the verdict endpoint approves nothing.
    let before = verdict(&state, &created.workflow.id).await;
    let after = verdict(&state, &created.workflow.id).await;
    assert_eq!(before.blockers, after.blockers);
}

#[tokio::test]
async fn fixing_the_fixable_leaves_only_human_approvals_then_a_human_lifts_them() {
    let state = state();
    let Json(response) =
        crate::api::bundle::create_bundle(State(state.clone()), Json(shadow_bundle())).await;
    let created = response.data.unwrap();
    let root = created.workflow.id.clone();
    let wf3 = created
        .child_workflows
        .iter()
        .find(|c| c.name == "WF3")
        .unwrap()
        .id
        .clone();

    // An older saved step that interpolates into code, as a legacy row.
    let mut legacy = load(&state, &wf3).await;
    let mut unsafe_step = legacy.steps[0].clone();
    unsafe_step.name = "legacy".into();
    unsafe_step.exec_command = Some("python3".into());
    unsafe_step.exec_args = vec!["-c".into(), "print('{{review_config}}')".into()];
    unsafe_step.exec_stdin = None;
    unsafe_step.exec_agent_written = None;
    unsafe_step.exec_agent_lines = vec![];
    legacy.steps.push(unsafe_step);
    state
        .db
        .with_conn(move |conn| crate::db::workflows::update_workflow(conn, &legacy))
        .await
        .unwrap();
    let readiness = verdict(&state, &root).await;
    let fixable: Vec<_> = readiness
        .blockers
        .iter()
        .filter(|b| !b.human_only)
        .collect();
    assert_eq!(fixable.len(), 1, "{:?}", readiness.blockers);
    assert_eq!(fixable[0].kind, WorkflowBlockerKind::UnsafeInterpolation);
    assert_eq!(fixable[0].workflow_name, "WF3");
    assert!(
        fixable[0].action.contains("Rewrite"),
        "{}",
        fixable[0].action
    );

    // The agent applies the action; what stays needs a human.
    let mut steps = load(&state, &wf3).await.steps;
    steps.last_mut().unwrap().exec_args = vec![
        "-c".into(),
        "import sys; print(sys.argv[1])".into(),
        "{{review_config}}".into(),
    ];
    let Json(fixed) = update_as(
        state.clone(),
        wf3.clone(),
        serde_json::from_value(serde_json::json!({"steps": steps})).unwrap(),
        WorkflowWriter::Agent,
    )
    .await;
    assert!(fixed.success, "{:?}", fixed.error);
    let readiness = verdict(&state, &root).await;
    assert!(!readiness.ready);
    assert!(readiness.blockers.iter().all(|b| b.human_only));
    assert_eq!(readiness.human_approval_count, 6);
    assert_eq!(readiness.disabled_child_count, 2);

    // A human approves every line in the editor: the chain can start.
    for id in
        std::iter::once(root.clone()).chain(created.child_workflows.iter().map(|c| c.id.clone()))
    {
        let saved = load(&state, &id).await;
        let approve = |chain: &[WorkflowStep]| {
            let mut chain = chain.to_vec();
            for step in &mut chain {
                if step.step_type == StepType::Exec {
                    step.exec_unmodelled_args_approved = Some(true);
                }
            }
            chain
        };
        // KT-2212 round 16 (B3): approving an agent's line is an activation,
        // so the save goes the route's proved way.
        let Json(by_human) = crate::api::workflows::update_as_proven(
            state.clone(),
            id,
            serde_json::from_value(serde_json::json!({
                "steps": approve(&saved.steps),
                "on_failure": approve(&saved.on_failure),
            }))
            .unwrap(),
        )
        .await;
        assert!(by_human.success, "{:?}", by_human.error);
    }
    let readiness = verdict(&state, &root).await;
    assert_eq!(readiness.human_approval_count, 0);
    assert_eq!(
        readiness.disabled_child_count, 2,
        "the children are still off"
    );
    // KT-2339 — the human also enables the sub-workflows the agent saved off.
    let children: Vec<String> = created
        .child_workflows
        .iter()
        .map(|c| c.id.clone())
        .collect();
    let Json(enabled) = crate::api::workflows::reenable_as_human(state.clone(), children).await;
    assert!(enabled.success, "{:?}", enabled.error);
    let readiness = verdict(&state, &root).await;
    assert!(readiness.ready, "{:?}", readiness.blockers);
    assert!(readiness.summary.contains("not a guarantee"));
    let Json(got) = get(State(state.clone()), Path(root)).await;
    assert_eq!(got.readiness.map(|r| r.ready), Some(true));
}

#[tokio::test]
async fn create_get_and_list_agree_and_a_clean_workflow_is_ready() {
    let state = state();
    let clean: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
        "name": "clean", "project_id": null, "trigger": {"type": "Manual"},
        "exec_allowlist": ["bash"],
        "steps": [{"name": "t", "step_type": {"type": "Exec"},
                   "exec_command": "bash", "exec_args": ["-c", "echo ok"]}]
    }))
    .unwrap();
    let Json(created) = create_as(state.clone(), clean, WorkflowWriter::Agent).await;
    assert!(created.success, "{:?}", created.error);
    let readiness = created.readiness.clone().expect("create carries readiness");
    assert!(readiness.ready, "{:?}", readiness.blockers);
    assert!(!readiness.enabled, "an agent's draft is saved disabled");
    let id = created.data.unwrap().id;
    let Json(got) = get(State(state.clone()), Path(id.clone())).await;
    assert_eq!(got.readiness, Some(readiness));

    let Json(pending) =
        crate::api::bundle::create_bundle(State(state.clone()), Json(shadow_bundle())).await;
    let root = pending.data.unwrap().workflow.id;
    let Json(list) = list_with_visibility(&state, None).await;
    let list = list.data.unwrap();
    let card = |id: &str| list.iter().find(|w| w.id == id).unwrap();
    assert_eq!(card(&id).blocker_count, Some(0), "zero is reported");
    assert_eq!(card(&id).human_approval_count, Some(0));
    assert_eq!(card(&id).disabled_child_count, Some(0));
    assert_eq!(card(&root).blocker_count, Some(7), "children included");
    // The two disabled children are counted apart from the lines to approve.
    assert_eq!(card(&root).human_approval_count, Some(5));
    assert_eq!(card(&root).disabled_child_count, Some(2));
}

/// A TriggerWorkflow target is its own run, yet it can block what the parent
/// started: the bundle, the read and the on-demand check all report it.
#[tokio::test]
async fn a_triggered_child_s_blockers_reach_bundle_get_and_validate() {
    let state = state();
    let variables = serde_json::json!([{"name": "review_config", "label": "c", "placeholder": "", "required": false}]);
    let bundle: BundleRequest = serde_json::from_value(serde_json::json!({
        "child_workflows": [
            {"bundle_id": "child", "name": "Child", "project_id": null,
             "trigger": {"type": "Manual"}, "exec_allowlist": ["python3"], "variables": variables,
             "steps": [stdin_step("work")], "on_failure": [stdin_step("undo")]}
        ],
        "workflow": {"name": "Parent", "project_id": null, "trigger": {"type": "Manual"},
                     "steps": [{"name": "launch", "step_type": {"type": "TriggerWorkflow"},
                                "sub_workflow_id": "@bundle:child"}]}
    }))
    .unwrap();
    let Json(response) =
        crate::api::bundle::create_bundle(State(state.clone()), Json(bundle)).await;
    assert!(response.success, "{:?}", response.error);
    let created = response.data.unwrap();
    let from_bundle = created.readiness.clone();
    assert!(!from_bundle.ready);
    assert_eq!(from_bundle.checked_workflow_ids.len(), 2);
    assert_eq!(
        located(&from_bundle),
        vec![
            ("Child".into(), "work".into(), false, true),
            ("Child".into(), "undo".into(), true, true),
        ]
    );
    let root = created.workflow.id;
    assert_eq!(verdict(&state, &root).await.blockers, from_bundle.blockers);
    let Json(got) = get(State(state.clone()), Path(root)).await;
    assert_eq!(
        got.readiness.map(|r| r.blockers),
        Some(from_bundle.blockers)
    );
}

/// A workflow imported from a repository runs only once a human approved its
/// current content: the run aborts before its first step, so readiness, the
/// list card and the run must agree instead of reporting it READY.
#[tokio::test]
async fn an_unapproved_repository_import_is_not_ready_until_a_human_approves_it() {
    let state = state();
    let id = create_human(&state, "imported", serde_json::json!([bash_step()])).await;
    assert!(verdict(&state, &id).await.ready, "not imported: no gate");

    import(&state, &id, "imported").await;

    let pending = verdict(&state, &id).await;
    assert!(!pending.ready, "the run would abort: {}", pending.summary);
    assert_eq!(pending.human_approval_count, 1);
    let blocker = &pending.blockers[0];
    assert_eq!(blocker.kind, WorkflowBlockerKind::HumanApproval);
    assert_eq!(blocker.step, None, "a workflow-level refusal");
    assert!(blocker.human_only);
    assert_eq!(
        blocker.reason.as_deref(),
        Some("repository_approval_required")
    );
    assert!(
        blocker.message.contains("must be approved"),
        "{}",
        blocker.message
    );
    let Json(list) = list_with_visibility(&state, None).await;
    let card = list.data.unwrap().into_iter().find(|w| w.id == id).unwrap();
    assert_eq!(card.blocker_count, Some(1));
    assert_eq!(card.human_approval_count, Some(1));

    approve_current(&state, &id, "imported").await;
    let approved = verdict(&state, &id).await;
    assert!(approved.ready, "{:?}", approved.blockers);
}

/// The gate applies to every workflow a run reaches: an imported child whose
/// content no human approved blocks an approved root, whether the root nests
/// it (SubWorkflow) or starts it (TriggerWorkflow), and the root's card
/// counts both.
#[tokio::test]
async fn an_unapproved_imported_child_blocks_an_approved_root() {
    let state = state();
    let nested = create_human(&state, "nested", serde_json::json!([bash_step()])).await;
    let started = create_human(&state, "started", serde_json::json!([bash_step()])).await;
    let root = create_human(
        &state,
        "root",
        serde_json::json!([
            sub_step("nest", &nested),
            {"name": "start", "step_type": {"type": "TriggerWorkflow"},
             "sub_workflow_id": started}
        ]),
    )
    .await;
    assert!(
        verdict(&state, &root).await.ready,
        "nothing imported: no gate"
    );

    for (id, slug) in [(&root, "root"), (&nested, "nested"), (&started, "started")] {
        import(&state, id, slug).await;
    }
    approve_current(&state, &root, "root").await;

    let pending = verdict(&state, &root).await;
    assert!(
        !pending.ready,
        "a child's run would abort: {}",
        pending.summary
    );
    assert_eq!(pending.human_approval_count, 2);
    let refused: Vec<(&str, bool, bool, bool)> = pending
        .blockers
        .iter()
        .map(|b| {
            (
                b.workflow_id.as_str(),
                b.step.is_none(),
                b.kind == WorkflowBlockerKind::HumanApproval,
                b.human_only,
            )
        })
        .collect();
    assert_eq!(
        refused,
        vec![
            (nested.as_str(), true, true, true),
            (started.as_str(), true, true, true)
        ],
        "the root itself is approved"
    );
    let Json(list) = list_with_visibility(&state, None).await;
    let cards = list.data.unwrap();
    let card = |id: &str| cards.iter().find(|w| w.id == id).unwrap();
    assert_eq!(card(&root).blocker_count, Some(2));
    assert_eq!(card(&root).human_approval_count, Some(2));
    assert_eq!(card(&nested).human_approval_count, Some(1));

    approve_current(&state, &nested, "nested").await;
    approve_current(&state, &started, "started").await;
    let approved = verdict(&state, &root).await;
    assert!(approved.ready, "{:?}", approved.blockers);
}

/// A check that fails (the alignment, the approval or the rendering could not
/// be read) is a collection error the card counts, never a missing approval
/// and never READY: the action is to retry the check, not to approve.
#[tokio::test]
async fn a_failed_approval_check_is_a_blocker_not_a_missing_approval() {
    let state = state();
    let id = create_human(&state, "checked", serde_json::json!([bash_step()])).await;
    let wf = load(&state, &id).await;
    let failed =
        crate::workflows::readiness::assess_with_approvals(&wf, &Default::default(), &mut |_| {
            Err("repository_resource_alignments is locked".into())
        });
    assert!(!failed.ready, "{}", failed.summary);
    assert_eq!(
        failed.human_approval_count, 0,
        "nothing for a human to approve"
    );
    assert_eq!(crate::workflows::readiness::counts(&failed), (1, 0));
    let blocker = &failed.blockers[0];
    assert_eq!(blocker.kind, WorkflowBlockerKind::CollectionError);
    assert_eq!(blocker.workflow_id, id);
    assert_eq!(blocker.step, None, "a workflow-level failure");
    assert!(!blocker.human_only);
    assert_eq!(blocker.reason, None);
    assert!(
        blocker.message.contains("could not run")
            && blocker
                .message
                .contains("repository_resource_alignments is locked"),
        "{}",
        blocker.message
    );
    assert!(
        blocker.action.contains("Retry") && !blocker.action.contains("approve"),
        "{}",
        blocker.action
    );
}

/// Both scans load the catalogue and analyse every relevant step. A busy
/// shared reader must not serialize them with ordinary run and page reads.
#[tokio::test]
async fn workflow_list_releases_the_shared_reader_for_other_screens() {
    let dir = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(
        crate::db::Database::open_path(&dir.path().join("catalogue.db")).unwrap(),
    );
    if db.read_conn.is_none() {
        // Without WAL the writer is the sole connection by design.
        return;
    }
    let app = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db.clone(),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let id = create_human(&app, "imported", serde_json::json!([bash_step()])).await;
    import(&app, &id, "imported").await;
    let wf = load(&app, &id).await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let reader = tokio::spawn(async move {
        db.with_read_conn(move |_| {
            let _ = entered_tx.send(());
            let _ = release_rx.recv_timeout(std::time::Duration::from_secs(30));
            Ok(())
        })
        .await
    });
    entered_rx.await.unwrap();
    let scans = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(
            list_with_visibility(&app, None),
            workflow_readiness(&app, &wf)
        )
    })
    .await;
    release_tx.send(()).unwrap();
    reader.await.unwrap().unwrap();
    let (Json(list), readiness) =
        scans.expect("catalogue scans queued on the shared SQLite reader");
    let cards = list.data.expect("workflow list");
    let card = cards.iter().find(|card| card.id == id).unwrap();
    assert_eq!(card.human_approval_count, Some(1));
    assert_eq!(readiness.human_approval_count, 1);
    assert!(!readiness.ready);
}

#[tokio::test]
async fn routed_api_error_warns_on_save_and_validation_and_a_fallback_removes_it() {
    let state = state();
    for (input, count) in [
        ("{{steps.fetch_ticket.data_json}}", 1),
        (r#"{{steps.fetch_ticket.data_json ?? "null"}}"#, 0),
    ] {
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": format!("lookup-{count}"), "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["python3"],
            "steps": [
                {"name":"fetch_ticket", "step_type":{"type":"ApiCall"},
                 "api_plugin_slug":"example", "api_endpoint_path":"/tickets/42",
                 "on_result":[{"contains":"ERROR","action":{"type":"Goto","step_name":"write_ctx"}}]},
                {"name":"write_ctx", "step_type":{"type":"Exec"}, "exec_command":"python3",
                 "exec_args":["-c", "import sys; print(sys.stdin.read())"], "exec_stdin":input}
            ]
        })).unwrap();
        let Json(saved) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        assert!(saved.success, "{:?}", saved.error);
        let checked = verdict(&state, &saved.data.unwrap().id).await;
        assert_eq!(saved.readiness.as_ref(), Some(&checked));
        assert!(checked.ready, "{:?}", checked.blockers);
        assert_eq!(checked.warnings.len(), count, "{:?}", checked.warnings);
    }
}
