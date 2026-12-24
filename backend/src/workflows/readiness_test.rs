use super::*;
use crate::models::{ExecScriptFile, WorkflowSafety, WorkflowTrigger, WorkflowWarningKind};

fn workflow(id: &str, steps: Vec<WorkflowStep>, on_failure: Vec<WorkflowStep>) -> Workflow {
    Workflow {
        refs: Default::default(),
        project_scope: None,
        pinned: false,
        id: id.into(),
        name: format!("name-{id}"),
        project_id: None,
        trigger: WorkflowTrigger::Manual,
        steps,
        actions: vec![],
        safety: WorkflowSafety {
            sandbox: false,
            max_files: None,
            max_lines: None,
            require_approval: false,
        },
        workspace_config: None,
        concurrency_limit: None,
        concurrency_key: None,
        guards: None,
        artifacts: HashMap::new(),
        on_failure,
        exec_allowlist: vec!["python3".into(), "bash".into()],
        variables: vec![],
        enabled: true,
        retention: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

/// The shape of the PR Review SHADOW steps: inline Python reading its inputs
/// with `json.load(sys.stdin)`, the stdin line written by an agent.
fn agent_stdin_step(name: &str) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::Exec,
        exec_command: Some("python3".into()),
        exec_args: vec![
            "-c".into(),
            "import json, sys; print(json.load(sys.stdin))".into(),
            "{{run.id}}".into(),
        ],
        exec_stdin: Some("{\"config\":{{review_config}}}".into()),
        exec_agent_written: Some(true),
        exec_agent_lines: vec!["stdin".into()],
        ..Default::default()
    }
}

fn sub(name: &str, target: &str) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::SubWorkflow,
        sub_workflow_id: Some(target.into()),
        ..Default::default()
    }
}

fn chain() -> HashMap<String, Workflow> {
    let wf3 = workflow(
        "wf3",
        vec![agent_stdin_step("review"), agent_stdin_step("publish")],
        vec![],
    );
    let wf2 = workflow(
        "wf2",
        vec![agent_stdin_step("reserve"), sub("review_each", "wf3")],
        vec![agent_stdin_step("release_after_failure")],
    );
    let wf1 = workflow(
        "wf1",
        vec![agent_stdin_step("inventory"), sub("check_each", "wf2")],
        vec![],
    );
    [wf1, wf2, wf3]
        .into_iter()
        .map(|wf| (wf.id.clone(), wf))
        .collect()
}

fn approve_all(workflows: &mut HashMap<String, Workflow>) {
    for wf in workflows.values_mut() {
        for step in wf.steps.iter_mut().chain(wf.on_failure.iter_mut()) {
            if step.step_type == StepType::Exec {
                step.exec_unmodelled_args_approved = Some(true);
            }
        }
    }
}

#[test]
fn a_saved_enabled_chain_with_pending_approvals_is_not_ready() {
    let workflows = chain();
    let readiness = assess(&workflows["wf1"], &workflows);
    assert!(readiness.enabled, "saved and enabled");
    assert!(!readiness.ready, "{}", readiness.summary);
    assert_eq!(readiness.checked_workflow_ids, vec!["wf1", "wf2", "wf3"]);
    let named: Vec<(&str, &str, bool)> = readiness
        .blockers
        .iter()
        .map(|b| {
            (
                b.workflow_id.as_str(),
                b.step.as_deref().unwrap(),
                b.on_failure,
            )
        })
        .collect();
    assert_eq!(
        named,
        vec![
            ("wf1", "inventory", false),
            ("wf2", "reserve", false),
            ("wf2", "release_after_failure", true),
            ("wf3", "review", false),
            ("wf3", "publish", false),
        ]
    );
    for blocker in &readiness.blockers {
        assert_eq!(blocker.kind, WorkflowBlockerKind::HumanApproval);
        assert!(blocker.human_only);
        assert_eq!(blocker.phase.as_deref(), Some("stdin"));
        assert_eq!(blocker.reason.as_deref(), Some("unmodelled_program"));
        assert!(
            blocker.action.contains("cannot approve"),
            "{}",
            blocker.action
        );
    }
    assert_eq!(readiness.human_approval_count, 5);
    assert!(readiness.summary.starts_with("NOT READY"));
    assert!(readiness.summary.contains("neither means"));
}

#[test]
fn every_step_the_run_refuses_is_a_blocker_with_its_runtime_refusal() {
    let workflows = chain();
    let readiness = assess(&workflows["wf1"], &workflows);
    let steps: Vec<&WorkflowStep> = workflows
        .values()
        .flat_map(|wf| wf.steps.iter().chain(&wf.on_failure))
        .collect();
    let refused = steps
        .iter()
        .filter(|step| crate::core::inline_code::runtime_refusal(step).is_some())
        .count();
    assert_eq!(refused, readiness.blockers.len());
}

#[test]
fn a_human_approval_of_every_line_makes_the_chain_ready() {
    let mut workflows = chain();
    approve_all(&mut workflows);
    let readiness = assess(&workflows["wf1"], &workflows);
    assert!(readiness.ready, "{:?}", readiness.blockers);
    assert_eq!(readiness.human_approval_count, 0);
    assert!(readiness.summary.starts_with("READY"));
    assert!(readiness.summary.contains("not a guarantee"));
}

#[test]
fn a_clean_workflow_is_ready() {
    let step = WorkflowStep {
        name: "tests".into(),
        step_type: StepType::Exec,
        exec_command: Some("bash".into()),
        exec_args: vec!["-c".into(), "echo ok".into()],
        ..Default::default()
    };
    let wf = workflow("clean", vec![step], vec![]);
    let readiness = assess(&wf, &HashMap::new());
    assert!(readiness.ready);
    assert!(readiness.blockers.is_empty());
    assert_eq!(readiness.checked_workflow_ids, vec!["clean"]);
}

#[test]
fn fixable_blockers_are_not_human_only_and_carry_an_action() {
    let interpolated = WorkflowStep {
        name: "echo".into(),
        step_type: StepType::Exec,
        exec_command: Some("python3".into()),
        exec_args: vec!["-c".into(), "print('{{issue.title}}')".into()],
        ..Default::default()
    };
    let outside = WorkflowStep {
        name: "outside".into(),
        step_type: StepType::Exec,
        exec_command: Some("terraform".into()),
        ..Default::default()
    };
    let bare_agent = WorkflowStep {
        name: "plan".into(),
        step_type: StepType::Agent,
        ..Default::default()
    };
    let scripted = WorkflowStep {
        name: "script".into(),
        step_type: StepType::Exec,
        exec_command: Some("python3".into()),
        exec_args: vec!["tool.py".into()],
        exec_script_files: vec![ExecScriptFile {
            path: "tool.py".into(),
            sha256: String::new(),
        }],
        ..Default::default()
    };
    let wf = workflow(
        "mixed",
        vec![interpolated, outside, scripted],
        vec![bare_agent],
    );
    let readiness = assess(&wf, &HashMap::new());
    let kinds: Vec<(WorkflowBlockerKind, &str, bool)> = readiness
        .blockers
        .iter()
        .map(|b| (b.kind, b.step.as_deref().unwrap(), b.human_only))
        .collect();
    assert!(kinds.contains(&(WorkflowBlockerKind::UnsafeInterpolation, "echo", false)));
    assert!(kinds.contains(&(WorkflowBlockerKind::ValidationError, "outside", false)));
    assert!(kinds.contains(&(WorkflowBlockerKind::HumanApproval, "script", true)));
    assert!(kinds.contains(&(WorkflowBlockerKind::MisconfiguredStep, "plan", false)));
    let rollback = readiness
        .blockers
        .iter()
        .find(|b| b.step.as_deref() == Some("plan"))
        .unwrap();
    assert!(rollback.on_failure);
    let rewrite = readiness
        .blockers
        .iter()
        .find(|b| b.kind == WorkflowBlockerKind::UnsafeInterpolation)
        .unwrap();
    assert!(rewrite.action.contains("Rewrite"), "{}", rewrite.action);
    assert_eq!(readiness.human_approval_count, 1);
}

// KT-2652: on Windows the run opened, then failed at this step.
#[test]
fn a_scripted_step_is_flagged_where_no_run_folder_can_hold_its_copy() {
    let scripted = WorkflowStep {
        name: "script".into(),
        step_type: StepType::Exec,
        exec_command: Some("python3".into()),
        exec_args: vec!["tool.py".into()],
        exec_script_files: vec![ExecScriptFile {
            path: "tool.py".into(),
            sha256: "a".repeat(64),
        }],
        ..Default::default()
    };
    let plain = WorkflowStep {
        exec_script_files: vec![],
        ..scripted.clone()
    };
    assert!(scripts_without_run_folder(&scripted, false));
    assert!(!scripts_without_run_folder(&scripted, true));
    assert!(!scripts_without_run_folder(&plain, false));

    let readiness = assess(&workflow("w", vec![scripted], vec![]), &HashMap::new());
    let flagged = readiness.blockers.iter().any(|b| {
        b.reason.as_deref() == Some(SCRIPTS_NEED_RUN_FOLDER_REASON)
            && b.step.as_deref() == Some("script")
    });
    assert_eq!(flagged, cfg!(windows), "{:?}", readiness.blockers);
}

#[test]
fn missing_children_and_cycles_stay_explicit() {
    let a = workflow(
        "a",
        vec![sub("to_b", "b"), sub("to_ghost", "ghost")],
        vec![],
    );
    let b = workflow("b", vec![sub("back_to_a", "a")], vec![]);
    let workflows: HashMap<String, Workflow> = [a.clone(), b]
        .into_iter()
        .map(|w| (w.id.clone(), w))
        .collect();
    let readiness = assess(&a, &workflows);
    assert!(!readiness.ready);
    let cycle = readiness
        .blockers
        .iter()
        .find(|b| b.kind == WorkflowBlockerKind::ChildCycle)
        .expect("cycle reported");
    assert_eq!(cycle.workflow_id, "b");
    assert!(cycle.message.contains("a → b → a"), "{}", cycle.message);
    let missing = readiness
        .blockers
        .iter()
        .find(|b| b.kind == WorkflowBlockerKind::MissingChild)
        .expect("missing child reported");
    assert_eq!(missing.step.as_deref(), Some("to_ghost"));
}

#[test]
fn a_rollback_sub_workflow_is_checked_too() {
    let child = workflow("child", vec![agent_stdin_step("undo")], vec![]);
    let parent = workflow("parent", vec![], vec![sub("rollback", "child")]);
    let workflows: HashMap<String, Workflow> =
        [child].into_iter().map(|w| (w.id.clone(), w)).collect();
    let readiness = assess(&parent, &workflows);
    assert_eq!(readiness.checked_workflow_ids, vec!["parent", "child"]);
    assert_eq!(readiness.blockers.len(), 1);
    assert_eq!(readiness.blockers[0].workflow_id, "child");
}

#[test]
fn a_failed_collection_is_never_ready() {
    let wf = workflow("x", vec![], vec![]);
    let readiness = collection_failure(&wf, "DB error: locked");
    assert!(!readiness.ready);
    assert_eq!(
        readiness.blockers[0].kind,
        WorkflowBlockerKind::CollectionError
    );
}

fn trigger(name: &str, target: &str) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::TriggerWorkflow,
        sub_workflow_id: Some(target.into()),
        ..Default::default()
    }
}

#[test]
fn a_triggered_workflow_and_its_rollback_are_checked() {
    let child = workflow(
        "child",
        vec![agent_stdin_step("work")],
        vec![agent_stdin_step("undo")],
    );
    // A trigger loop back to the parent is allowed and must not recurse forever.
    let parent = workflow("parent", vec![trigger("launch", "child")], vec![]);
    let mut looped = child.clone();
    looped.steps.push(trigger("again", "parent"));
    let workflows: HashMap<String, Workflow> = [looped, parent.clone()]
        .into_iter()
        .map(|w| (w.id.clone(), w))
        .collect();
    let readiness = assess(&parent, &workflows);
    assert!(!readiness.ready);
    assert_eq!(readiness.checked_workflow_ids, vec!["parent", "child"]);
    let located: Vec<(&str, bool)> = readiness
        .blockers
        .iter()
        .map(|b| (b.step.as_deref().unwrap(), b.on_failure))
        .collect();
    assert_eq!(located, vec![("work", false), ("undo", true)]);
    assert!(!readiness
        .blockers
        .iter()
        .any(|b| b.kind == WorkflowBlockerKind::ChildCycle));
}

#[test]
fn the_default_todo_workflows_are_ready() {
    // TaskBoard steps are agentless and run no command: no Exec refusal.
    let defaults = crate::core::default_todo::workflows("fr");
    assert!(defaults
        .iter()
        .any(|w| w.steps.iter().any(|s| s.step_type == StepType::TaskBoard)));
    let workflows: HashMap<String, Workflow> =
        defaults.iter().map(|w| (w.id.clone(), w.clone())).collect();
    for wf in &defaults {
        let readiness = assess(wf, &workflows);
        assert!(readiness.ready, "{}: {:?}", wf.name, readiness.blockers);
        assert!(readiness.blockers.is_empty());
    }
}

/// A native ACP Agent step whose agent is not enabled is a blocker before the
/// run, with the runtime's reason code and the way out; enabling the agent
/// (the old switch is not needed) lifts it. The rollback chain and a debate reviewer count too.
#[test]
fn a_native_agent_that_is_not_enabled_blocks_the_run() {
    use crate::core::config::test_saved_access;
    use crate::models::{AgentType, MultiAgentReviewConfig};
    let agent_step = |name: &str, agent: AgentType| WorkflowStep {
        name: name.into(),
        step_type: StepType::Agent,
        agent,
        prompt_template: "Review the change.".into(),
        ..Default::default()
    };
    let mut debated = agent_step("debated", AgentType::ClaudeCode);
    debated.multi_agent_review = Some(MultiAgentReviewConfig {
        reviewer_agent: AgentType::CopilotCli,
        reviewer_tier: None,
        debate_prompt: "Challenge it".into(),
        max_rounds: Some(1),
    });
    let wf = workflow(
        "native",
        vec![agent_step("review", AgentType::CopilotCli), debated],
        vec![agent_step("undo", AgentType::CopilotCli)],
    );
    let full_access_blockers = |readiness: &WorkflowReadiness| -> Vec<WorkflowBlocker> {
        readiness
            .blockers
            .iter()
            .filter(|b| b.reason.as_deref() == Some("native_full_access_required"))
            .cloned()
            .collect()
    };

    let _off = test_saved_access::set(&AgentType::CopilotCli, false);
    let readiness = assess(&wf, &HashMap::new());
    assert!(!readiness.ready);
    let found = full_access_blockers(&readiness);
    let located: Vec<(&str, bool)> = found
        .iter()
        .map(|b| (b.step.as_deref().unwrap(), b.on_failure))
        .collect();
    assert_eq!(
        located,
        vec![("review", false), ("debated", false), ("undo", true)]
    );
    let blocker = &found[0];
    assert_eq!(blocker.kind, WorkflowBlockerKind::MisconfiguredStep);
    assert!(!blocker.human_only, "another agent lifts it too");
    assert!(
        blocker
            .message
            .contains("GitHub Copilot runs only once enabled"),
        "{}",
        blocker.message
    );
    assert!(blocker
        .action
        .contains("enable GitHub Copilot in Settings › Agents and models"));
    assert!(blocker.action.contains("another agent"));

    let _on = crate::core::config::test_native_enabled::set(&AgentType::CopilotCli, true);
    let readiness = assess(&wf, &HashMap::new());
    assert!(full_access_blockers(&readiness).is_empty());
    assert!(readiness.ready, "{:?}", readiness.blockers);
}

/// KT-2451 (Claude 6) — an enabled native agent below the workflow's Accès
/// complet is a blocker before the run, as is one given repositories to keep
/// read-only; the workflow at Full lifts the first. A debate reviewer counts.
#[test]
fn a_native_step_below_full_access_or_reading_only_blocks_the_run() {
    use crate::models::{AgentType, MultiAgentReviewConfig, TrustLevel, TrustScope};
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let _on = crate::core::config::test_native_enabled::set(&AgentType::GeminiCli, true);
    let agent_step = |name: &str, agent: AgentType| WorkflowStep {
        name: name.into(),
        step_type: StepType::Agent,
        agent,
        prompt_template: "Review the change.".into(),
        ..Default::default()
    };
    let mut debated = agent_step("debated", AgentType::ClaudeCode);
    debated.multi_agent_review = Some(MultiAgentReviewConfig {
        reviewer_agent: AgentType::GeminiCli,
        reviewer_tier: None,
        debate_prompt: "Challenge it".into(),
        max_rounds: Some(1),
    });
    let wf = workflow(
        "native-level",
        vec![agent_step("review", AgentType::GeminiCli), debated],
        vec![],
    );
    let located = |readiness: &WorkflowReadiness, reason: &str| -> Vec<String> {
        readiness
            .blockers
            .iter()
            .filter(|b| b.reason.as_deref() == Some(reason))
            .map(|b| b.step.clone().unwrap())
            .collect()
    };
    let readiness = assess_in_db(&conn, &wf, &HashMap::new());
    assert!(!readiness.ready);
    assert_eq!(
        located(&readiness, "native_full_level_required"),
        vec!["review", "debated"]
    );
    let blocker = readiness
        .blockers
        .iter()
        .find(|b| b.reason.as_deref() == Some("native_full_level_required"))
        .unwrap();
    assert!(
        blocker
            .message
            .contains("Gemini CLI starts only with Full access"),
        "{}",
        blocker.message
    );
    assert!(blocker.action.contains("Full access"), "{}", blocker.action);
    crate::db::trust::set_level(
        &conn,
        TrustScope::Workflow,
        Some("native-level"),
        TrustLevel::Full,
        "t",
    )
    .unwrap();
    let readiness = assess_in_db(&conn, &wf, &HashMap::new());
    assert!(located(&readiness, "native_full_level_required").is_empty());
    let mut reading = wf.clone();
    reading.steps[0].read_only_repos = vec!["/elsewhere".into()];
    let readiness = assess_in_db(&conn, &reading, &HashMap::new());
    assert_eq!(
        located(&readiness, "native_read_only_unsupported"),
        vec!["review"]
    );
    // Without the level (the editor's walk), the read-only projects still block:
    // no level lifts them; the level itself is not judged there.
    let readiness = assess(&reading, &HashMap::new());
    assert_eq!(
        located(&readiness, "native_read_only_unsupported"),
        vec!["review"]
    );
    assert!(located(&readiness, "native_full_level_required").is_empty());
}

/// KT-1398 — a CollectApiData source that runs a saved Quick Exec by id is
/// read from the Quick Exec itself: awaiting a human's approval, it is a
/// blocker that names the Quick Exec, so the page can approve it in place.
#[test]
fn a_saved_quick_exec_source_awaiting_approval_is_a_named_blocker() {
    let exec = |approved: Option<bool>| crate::models::QuickExec {
        approved_by_trust: None,
        id: "qe-cw".into(),
        name: "CloudWatch — top 5xx".into(),
        icon: "🔎".into(),
        description: String::new(),
        project_id: None,
        command: "aws".into(),
        args: vec![
            "logs".into(),
            "start-query".into(),
            "--start-time".into(),
            "{{from}}".into(),
        ],
        timeout_secs: 30,
        output_format: crate::models::CollectQuickExecOutputFormat::Json,
        variables: vec![],
        pinned: false,
        unmodelled_args_approved: approved,
        agent_written: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    let collect = WorkflowStep {
        name: "cw-start".into(),
        step_type: StepType::CollectApiData,
        collect_api_data: Some(crate::models::CollectApiDataConfig {
            sources: vec![crate::models::CollectApiDataSource {
                alias: "q".into(),
                quick_api_id: String::new(),
                quick_exec_id: "qe-cw".into(),
                quick_exec: None,
                required: true,
                variables: Default::default(),
            }],
            concurrent_limit: None,
        }),
        ..Default::default()
    };
    let wf = workflow("cw", vec![collect], vec![]);
    let pending: HashMap<String, crate::models::QuickExec> =
        [("qe-cw".to_string(), exec(None))].into_iter().collect();
    let verdict = assess_with(&wf, &HashMap::new(), &pending);
    assert!(!verdict.ready);
    assert_eq!(verdict.human_approval_count, 1);
    let blocker = &verdict.blockers[0];
    assert_eq!(blocker.kind, WorkflowBlockerKind::HumanApproval);
    assert!(blocker.human_only);
    let named = blocker
        .quick_exec
        .as_ref()
        .expect("the Quick Exec is named");
    assert_eq!(
        (
            named.id.as_str(),
            named.source_alias.as_str(),
            named.program.as_str()
        ),
        ("qe-cw", "q", "aws")
    );
    assert!(
        blocker
            .message
            .contains("Action rapide CLI « CloudWatch — top 5xx »"),
        "{}",
        blocker.message
    );
    assert!(
        blocker.message.contains("Actions rapides CLI"),
        "{}",
        blocker.message
    );

    let approved: HashMap<String, crate::models::QuickExec> =
        [("qe-cw".to_string(), exec(Some(true)))]
            .into_iter()
            .collect();
    assert!(assess_with(&wf, &HashMap::new(), &approved).ready);
    // Without the Quick Exec map, the old check sees nothing to block.
    assert!(assess(&wf, &HashMap::new()).ready);
}

/// KT-1367 — a Decide step with no decision model saved is a blocker the
/// human clears, and the launch refuses it with the same pointer.
#[test]
fn a_decide_step_without_a_decision_model_blocks_the_workflow() {
    let decide = WorkflowStep {
        name: "decide".into(),
        step_type: StepType::Decide,
        decide: Some(crate::models::DecideConfig {
            state: "{{steps.tests.output}}".into(),
            questions: vec![crate::models::DecideQuestion {
                id: "ship".into(),
                instructions: "Ready to merge?".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    let wf = workflow("wf-decide", vec![decide], vec![]);

    let _none = crate::core::config::test_saved_decision::set(false);
    let readiness = assess(&wf, &HashMap::new());
    let blocker = readiness
        .blockers
        .iter()
        .find(|blocker| blocker.reason.as_deref() == Some("decision_model_missing"))
        .expect("blocked");
    assert!(blocker.human_only);
    assert!(
        blocker
            .action
            .contains("Réglages › Agents et modèles › Ollama"),
        "{}",
        blocker.action
    );

    let mut tiers = crate::models::ModelTiersConfig::default();
    let refusal = crate::workflows::decide_step::launch_refusal(&wf, &tiers).expect("refused");
    assert!(
        refusal.contains("Settings › Agents and models › Ollama"),
        "{refusal}"
    );

    let _saved = crate::core::config::test_saved_decision::set(true);
    let readiness = assess(&wf, &HashMap::new());
    assert!(readiness
        .blockers
        .iter()
        .all(|blocker| blocker.reason.as_deref() != Some("decision_model_missing")));
    tiers.ollama.decision = Some("clef-flash:9b".into());
    assert_eq!(
        crate::workflows::decide_step::launch_refusal(&wf, &tiers),
        None
    );
}

fn decide_on(model: Option<&str>, connection: Option<&str>) -> WorkflowStep {
    WorkflowStep {
        name: "decide".into(),
        step_type: StepType::Decide,
        decide: Some(crate::models::DecideConfig {
            state: "{{steps.tests.output}}".into(),
            questions: vec![crate::models::DecideQuestion {
                id: "ship".into(),
                instructions: "Ready to merge?".into(),
                ..Default::default()
            }],
            model: model.map(str::to_string),
            connection_id: connection.map(str::to_string),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// KT-1697 — a step whose own decision model Ollama does not list, or whose
/// connection cannot be called, is flagged; the configured model never stands
/// in for it, and a step on an installed model does not need the default.
#[test]
fn a_decide_step_on_a_missing_model_or_a_connection_is_flagged_never_swapped() {
    let reasons = |readiness: &WorkflowReadiness| -> Vec<String> {
        readiness
            .blockers
            .iter()
            .filter_map(|blocker| blocker.reason.clone())
            .collect()
    };
    // A saved default exists: it must not rescue the step.
    let _saved = crate::core::config::test_saved_decision::set(true);
    let installed = DecisionModels {
        installed: ["clef-flash:9b".to_string()].into(),
        connections: [(
            "or-1".to_string(),
            "perplexity/pplx-decider-flash-v1.2".to_string(),
        )]
        .into(),
    };

    let missing = workflow("wf", vec![decide_on(Some("ghost:7b"), None)], vec![]);
    let readiness = assess_with_decision_models(&missing, &HashMap::new(), &installed);
    assert_eq!(reasons(&readiness), ["decision_model_not_installed"]);
    assert!(!readiness.ready);
    let blocker = &readiness.blockers[0];
    assert_eq!(blocker.step.as_deref(), Some("decide"));
    assert!(blocker.message.contains("ghost:7b"), "{}", blocker.message);
    assert!(!blocker.human_only);

    let present = workflow("wf", vec![decide_on(Some("clef-flash:9b"), None)], vec![]);
    assert!(assess_with_decision_models(&present, &HashMap::new(), &installed).ready);

    // A connection that serves the step's model is callable; one that is gone,
    // or whose decision model changed, is flagged and never swapped.
    let served = workflow(
        "wf",
        vec![decide_on(
            Some("perplexity/pplx-decider-flash-v1.2"),
            Some("or-1"),
        )],
        vec![],
    );
    assert!(assess_with_decision_models(&served, &HashMap::new(), &installed).ready);
    for (model, connection) in [
        ("perplexity/pplx-decider-flash-v1.2", "conn-gone"),
        ("perplexity/another-decider", "or-1"),
    ] {
        let flagged = workflow("wf", vec![decide_on(Some(model), Some(connection))], vec![]);
        let readiness = assess_with_decision_models(&flagged, &HashMap::new(), &installed);
        assert_eq!(reasons(&readiness), ["decision_connection_unavailable"]);
        assert!(!readiness.blockers[0].human_only);
    }

    // An unreadable catalogue skips the model check rather than guessing.
    assert!(assess(&missing, &HashMap::new()).ready);

    // A step with its own model does not need the configured one.
    let _none = crate::core::config::test_saved_decision::set(false);
    assert!(assess_with_decision_models(&present, &HashMap::new(), &installed).ready);
    let tiers = crate::models::ModelTiersConfig::default();
    assert_eq!(
        crate::workflows::decide_step::launch_refusal(&present, &tiers),
        None
    );
    let default_step = workflow("wf", vec![decide_on(None, None)], vec![]);
    assert!(crate::workflows::decide_step::launch_refusal(&default_step, &tiers).is_some());
}

#[test]
fn pending_lines_name_every_waiting_line_of_the_chain_with_its_owner() {
    let workflows = chain();
    let root = &workflows["wf1"];
    let readiness = assess(root, &workflows);
    let (lines, unlisted) = pending_approval_lines(root, &readiness, &workflows);
    let named: Vec<(&str, &str, bool, &str, bool)> = lines
        .iter()
        .map(|l| {
            (
                l.workflow_id.as_str(),
                l.step.as_str(),
                l.on_failure,
                l.phase.as_str(),
                l.sub_workflow,
            )
        })
        .collect();
    assert_eq!(
        named,
        vec![
            ("wf1", "inventory", false, "stdin", false),
            ("wf2", "reserve", false, "stdin", true),
            ("wf2", "release_after_failure", true, "stdin", true),
            ("wf3", "review", false, "stdin", true),
            ("wf3", "publish", false, "stdin", true),
        ]
    );
    assert_eq!(lines[0].line, "{\"config\":{{review_config}}}");
    assert_eq!(unlisted, 0);
    let hashes: std::collections::HashSet<_> = lines.iter().map(|l| &l.approval_hash).collect();
    assert_eq!(hashes.len(), 5, "one hash per line");
}

#[test]
fn approving_the_lines_empties_the_pending_list() {
    let mut workflows = chain();
    approve_all(&mut workflows);
    let root = &workflows["wf1"];
    let readiness = assess(root, &workflows);
    let (lines, unlisted) = pending_approval_lines(root, &readiness, &workflows);
    assert!(lines.is_empty() && unlisted == 0);
}

fn foreach_step(name: &str, target: &str) -> WorkflowStep {
    WorkflowStep {
        sub_workflow_foreach_file: Some(".kronn/tasks.json".into()),
        ..sub(name, target)
    }
}

fn scheduled(mut wf: Workflow, project: Option<&str>) -> Workflow {
    wf.trigger = WorkflowTrigger::Cron {
        schedule: "0 8 * * 1-5".into(),
        timezone: None,
    };
    wf.project_id = project.map(str::to_string);
    wf
}

fn reasons(readiness: &WorkflowReadiness) -> Vec<&str> {
    readiness
        .blockers
        .iter()
        .filter_map(|b| b.reason.as_deref())
        .collect()
}

/// KT-2339 — a SubWorkflow foreach in a scheduled workflow that does not run
/// in a git worktree can only fail: readiness names the step and the setting.
#[test]
fn a_foreach_without_a_worktree_is_a_blocker() {
    let child = workflow("child", vec![agent_stdin_step("review")], vec![]);
    let workflows = HashMap::from([(child.id.clone(), child)]);
    let mut root = scheduled(
        workflow("root", vec![foreach_step("review_each", "child")], vec![]),
        Some("p1"),
    );
    let readiness = assess(&root, &workflows);
    let blocker = readiness
        .blockers
        .iter()
        .find(|b| b.reason.as_deref() == Some("sub_workflow_foreach_needs_worktree"))
        .expect("the foreach is a blocker");
    assert_eq!(blocker.step.as_deref(), Some("review_each"));
    assert_eq!(blocker.workflow_id, "root");
    assert!(
        blocker.action.contains("require_isolation"),
        "{}",
        blocker.action
    );
    assert!(!readiness.ready);

    root.workspace_config = Some(crate::models::WorkspaceConfig {
        hooks: Default::default(),
        require_isolation: true,
        main_tree_read_only: false,
        base_ref: None,
    });
    let isolated = assess(&root, &workflows);
    assert!(isolated
        .blockers
        .iter()
        .all(|b| b.reason.as_deref() != Some("sub_workflow_foreach_needs_worktree")));
}

/// S1 — a Manual workflow is left out: it runs in its caller's worktree or
/// is refused at launch. Launched by a TriggerWorkflow step, it runs on its
/// own and is flagged.
#[test]
fn only_a_workflow_that_runs_on_its_own_is_checked_for_a_foreach_worktree() {
    let child = workflow("child", vec![agent_stdin_step("review")], vec![]);
    let mut manual = workflow("manual", vec![foreach_step("review_each", "child")], vec![]);
    manual.project_id = Some("p1".into());
    let trigger = WorkflowStep {
        name: "start_manual".into(),
        step_type: StepType::TriggerWorkflow,
        sub_workflow_id: Some("manual".into()),
        ..Default::default()
    };
    let launcher = workflow("launcher", vec![trigger], vec![]);
    let workflows = HashMap::from([
        (child.id.clone(), child),
        (manual.id.clone(), manual.clone()),
    ]);
    assert!(!reasons(&assess(&manual, &workflows)).contains(&"sub_workflow_foreach_needs_worktree"));
    let launched = assess(&launcher, &workflows);
    let blocker = launched
        .blockers
        .iter()
        .find(|b| b.reason.as_deref() == Some("sub_workflow_foreach_needs_worktree"))
        .expect("a triggered run is a run of its own");
    assert_eq!(blocker.workflow_id, "manual");
}

/// KT-2564 — the same workflow reached as a SubWorkflow, then launched by a
/// TriggerWorkflow step: the nested visit must not hide the standalone check
/// a triggered run needs.
#[test]
fn a_workflow_reached_nested_then_triggered_keeps_its_standalone_check() {
    let leaf = workflow("leaf", vec![agent_stdin_step("review")], vec![]);
    let scheduled_child = scheduled(
        workflow("both", vec![foreach_step("review_each", "leaf")], vec![]),
        Some("p1"),
    );
    let mut root = workflow(
        "root",
        vec![sub("nested", "both"), trigger("launch", "both")],
        vec![],
    );
    root.project_id = Some("p1".into());
    let workflows = HashMap::from([
        (leaf.id.clone(), leaf),
        (scheduled_child.id.clone(), scheduled_child),
    ]);
    let readiness = assess(&root, &workflows);
    let blocker = readiness
        .blockers
        .iter()
        .find(|b| b.reason.as_deref() == Some("sub_workflow_foreach_needs_worktree"))
        .expect("the triggered run needs its own worktree");
    assert_eq!(blocker.workflow_id, "both");
}

/// KT-2564 — a triggered launch is refused as `resolve_run_project` refuses
/// it: a multi-project workflow with no home project, out of scope here.
#[test]
fn a_triggered_launch_the_project_scope_refuses_is_a_blocker() {
    let mut child = workflow("child", vec![], vec![]);
    child.project_scope = Some(crate::models::WorkflowProjectScope::Projects {
        project_ids: vec!["p2".into()],
    });
    let mut root = workflow("root", vec![trigger("launch", "child")], vec![]);
    root.project_id = Some("p1".into());
    let workflows = HashMap::from([(child.id.clone(), child.clone())]);
    let readiness = assess(&root, &workflows);
    let refused = readiness
        .blockers
        .iter()
        .find(|b| b.message.contains("serves several projects"))
        .expect("the launch is refused");
    assert_eq!(refused.step.as_deref(), Some("launch"));
    assert_eq!(refused.workflow_id, "root");

    child.project_scope = Some(crate::models::WorkflowProjectScope::Projects {
        project_ids: vec!["p1".into()],
    });
    let allowed = assess(&root, &HashMap::from([(child.id.clone(), child)]));
    assert!(allowed
        .blockers
        .iter()
        .all(|b| !b.message.contains("serves several projects")));
}

/// S5 — a scheduled workflow with no project gets no worktree: the fix is a
/// project, never « Require isolation » alone.
#[test]
fn a_project_less_foreach_asks_for_a_project() {
    let child = workflow("child", vec![agent_stdin_step("review")], vec![]);
    let workflows = HashMap::from([(child.id.clone(), child)]);
    let mut root = scheduled(
        workflow("root", vec![foreach_step("review_each", "child")], vec![]),
        None,
    );
    root.workspace_config = Some(crate::models::WorkspaceConfig {
        hooks: Default::default(),
        require_isolation: true,
        main_tree_read_only: false,
        base_ref: None,
    });
    let readiness = assess(&root, &workflows);
    let found = reasons(&readiness);
    assert!(
        found.contains(&"sub_workflow_foreach_needs_project"),
        "{found:?}"
    );
    assert!(
        !found.contains(&"sub_workflow_foreach_needs_worktree"),
        "{found:?}"
    );
    let blocker = readiness
        .blockers
        .iter()
        .find(|b| b.reason.as_deref() == Some("sub_workflow_foreach_needs_project"))
        .unwrap();
    assert!(blocker.action.contains("project"), "{}", blocker.action);
    assert!(
        !blocker.action.contains("require_isolation"),
        "{}",
        blocker.action
    );
}

/// S2 — a disabled sub-workflow stops every run at the step that runs it;
/// only a human enables it.
#[test]
fn a_disabled_sub_workflow_is_a_blocker() {
    let mut child = workflow("child", vec![agent_stdin_step("review")], vec![]);
    child.enabled = false;
    let workflows = HashMap::from([(child.id.clone(), child.clone())]);
    let root = workflow(
        "root",
        vec![sub("review_each", "child")],
        vec![sub("rollback", "child")],
    );
    let readiness = assess(&root, &workflows);
    let disabled: Vec<_> = readiness
        .blockers
        .iter()
        .filter(|b| b.reason.as_deref() == Some("sub_workflow_child_disabled"))
        .collect();
    assert_eq!(disabled.len(), 2, "{:?}", readiness.blockers);
    assert_eq!(disabled[0].step.as_deref(), Some("review_each"));
    assert!(!disabled[0].on_failure);
    assert!(disabled[1].on_failure);
    assert!(disabled[0].human_only);
    assert!(
        disabled[0].message.contains("name-child"),
        "{}",
        disabled[0].message
    );
    assert!(!readiness.ready);

    child.enabled = true;
    let enabled = HashMap::from([(child.id.clone(), child)]);
    assert!(!reasons(&assess(&root, &enabled)).contains(&"sub_workflow_child_disabled"));
}

fn in_project(mut wf: Workflow, project: &str) -> Workflow {
    wf.project_id = Some(project.into());
    wf
}

/// KT-2223 — a foreach whose sub-workflow runs in another project is refused
/// when the step starts: readiness says so first, with the run's reason.
#[test]
fn a_foreach_child_pinned_to_another_project_is_a_blocker() {
    let child = in_project(
        workflow("child", vec![agent_stdin_step("review")], vec![]),
        "p2",
    );
    let workflows = HashMap::from([(child.id.clone(), child.clone())]);
    let root = in_project(
        workflow("root", vec![foreach_step("review_each", "child")], vec![]),
        "p1",
    );
    let readiness = assess(&root, &workflows);
    assert!(!readiness.ready);
    let blocker = readiness
        .blockers
        .iter()
        .find(|b| b.reason.as_deref() == Some(FOREACH_CHILD_OTHER_PROJECT_REASON))
        .expect("the foreach is a blocker");
    assert_eq!(blocker.workflow_id, "root");
    assert_eq!(blocker.step.as_deref(), Some("review_each"));
    assert!(
        blocker
            .message
            .starts_with(&crate::workflows::sub_workflow_step::foreach_pinned_refusal(&child.name)),
        "{}",
        blocker.message
    );
    assert!(
        blocker.action.contains("project_scope"),
        "{}",
        blocker.action
    );

    // A single (non-foreach) child runs in its own project: nothing to refuse.
    let single = in_project(
        workflow("single", vec![sub("review_one", "child")], vec![]),
        "p1",
    );
    assert!(!reasons(&assess(&single, &workflows)).contains(&FOREACH_CHILD_OTHER_PROJECT_REASON));
}

/// A child in the parent's project, by its own project or by a scope that
/// allows the parent's, runs there: no blocker.
#[test]
fn a_foreach_child_that_runs_in_its_parents_project_is_no_blocker() {
    let root = in_project(
        workflow("root", vec![foreach_step("review_each", "child")], vec![]),
        "p1",
    );
    let same = in_project(
        workflow("child", vec![agent_stdin_step("review")], vec![]),
        "p1",
    );
    let mut scoped = in_project(same.clone(), "p2");
    scoped.project_scope = Some(crate::models::WorkflowProjectScope::Projects {
        project_ids: vec!["p1".into()],
    });
    let mut unpinned = same.clone();
    unpinned.project_id = None;
    for child in [same, scoped, unpinned] {
        let workflows = HashMap::from([(child.id.clone(), child)]);
        let readiness = assess(&root, &workflows);
        let found = reasons(&readiness);
        assert!(
            !found.contains(&FOREACH_CHILD_OTHER_PROJECT_REASON),
            "{found:?}"
        );
    }
}

/// A child moved to another project warns about each foreach parent it
/// breaks: the readiness a save returns names that parent.
#[test]
fn moving_a_foreach_child_to_another_project_warns_about_its_parent() {
    let parent = in_project(
        workflow("parent", vec![foreach_step("review_each", "child")], vec![]),
        "p1",
    );
    let unrelated = in_project(
        workflow(
            "other",
            vec![foreach_step("review_each", "elsewhere")],
            vec![],
        ),
        "p1",
    );
    let echo = WorkflowStep {
        name: "review".into(),
        step_type: StepType::Exec,
        exec_command: Some("bash".into()),
        exec_args: vec!["-c".into(), "echo ok".into()],
        ..Default::default()
    };
    let child = in_project(workflow("child", vec![echo], vec![]), "p1");
    let mut workflows = HashMap::from([
        (parent.id.clone(), parent.clone()),
        (unrelated.id.clone(), unrelated),
        (child.id.clone(), child.clone()),
    ]);
    assert!(assess(&child, &workflows).warnings.is_empty());

    let moved = in_project(child, "p2");
    workflows.insert(moved.id.clone(), moved.clone());
    let readiness = assess(&moved, &workflows);
    let warning = readiness
        .warnings
        .iter()
        .find(|w| w.kind == WorkflowWarningKind::ForeachParentInOtherProject)
        .expect("the parent is named");
    assert_eq!(warning.workflow_id, "parent");
    assert_eq!(warning.steps, vec!["review_each".to_string()]);
    assert!(
        warning.message.contains(&parent.name),
        "{}",
        warning.message
    );
    assert_eq!(readiness.warnings.len(), 1, "{:?}", readiness.warnings);
    // The moved child itself can still start.
    assert!(readiness.ready, "{:?}", readiness.blockers);
}

/// KT-2223 — a nested workflow is checked for the project it runs for, as the
/// run resolves it down the chain, not for the one it is saved with.
#[test]
fn a_nested_foreach_is_checked_for_the_project_its_workflow_runs_for() {
    let blocked = |root: &Workflow, workflows: &HashMap<String, Workflow>| {
        let readiness = assess(root, workflows);
        readiness
            .blockers
            .iter()
            .filter(|b| b.reason.as_deref() == Some(FOREACH_CHILD_OTHER_PROJECT_REASON))
            .map(|b| b.workflow_id.clone())
            .collect::<Vec<_>>()
    };
    let leaf = |project: &str| {
        in_project(
            workflow("leaf", vec![agent_stdin_step("review")], vec![]),
            project,
        )
    };
    let root = in_project(workflow("root", vec![sub("plan", "middle")], vec![]), "p1");

    // The middle has no project: it runs for the root's, which the leaf shares.
    let middle = workflow("middle", vec![foreach_step("each", "leaf")], vec![]);
    let workflows = HashMap::from([
        (middle.id.clone(), middle),
        ("leaf".to_string(), leaf("p1")),
    ]);
    assert!(blocked(&root, &workflows).is_empty());

    // Saved on p2 but serving p1, the middle runs for p1: a leaf pinned to p2 is refused.
    let mut middle = in_project(
        workflow("middle", vec![foreach_step("each", "leaf")], vec![]),
        "p2",
    );
    middle.project_scope = Some(crate::models::WorkflowProjectScope::Projects {
        project_ids: vec!["p1".into()],
    });
    let workflows = HashMap::from([
        (middle.id.clone(), middle),
        ("leaf".to_string(), leaf("p2")),
    ]);
    assert_eq!(blocked(&root, &workflows), vec!["middle".to_string()]);
}

/// A workflow reached under two projects is checked under both: the second
/// one is not hidden by the first visit, and its other findings stay single.
#[test]
fn a_workflow_reached_under_two_projects_is_checked_under_both() {
    let leaf = in_project(
        workflow("leaf", vec![agent_stdin_step("review")], vec![]),
        "p2",
    );
    let middle = workflow(
        "middle",
        vec![agent_stdin_step("prep"), foreach_step("each", "leaf")],
        vec![],
    );
    let other = in_project(workflow("other", vec![sub("via", "middle")], vec![]), "p2");
    // `other` comes first: the middle is first seen running for p2, where the leaf fits.
    let root = in_project(
        workflow(
            "root",
            vec![sub("first", "other"), sub("then", "middle")],
            vec![],
        ),
        "p1",
    );
    let workflows = HashMap::from([
        (leaf.id.clone(), leaf),
        (middle.id.clone(), middle.clone()),
        (other.id.clone(), other),
    ]);
    let readiness = assess(&root, &workflows);
    let pinned: Vec<_> = readiness
        .blockers
        .iter()
        .filter(|b| b.reason.as_deref() == Some(FOREACH_CHILD_OTHER_PROJECT_REASON))
        .collect();
    assert_eq!(pinned.len(), 1, "{:?}", readiness.blockers);
    assert_eq!(pinned[0].workflow_id, "middle");

    let approvals = |readiness: &WorkflowReadiness| {
        readiness
            .blockers
            .iter()
            .filter(|b| b.workflow_id == "middle" && b.kind == WorkflowBlockerKind::HumanApproval)
            .count()
    };
    let alone = approvals(&assess(&middle, &workflows));
    assert!(alone > 0);
    assert_eq!(approvals(&readiness), alone);
}

/// KT-2058 — a model the catalogue knows unavailable blocks its step, with the
/// model, the connection and the way out; on a shadow it only warns.
#[test]
fn a_model_known_unavailable_blocks_its_step_and_warns_for_a_shadow() {
    use crate::db::model_catalog as store;
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let connection = crate::models::ExternalApiConnection {
        id: "conn-a".into(),
        display_name: "Provider A".into(),
        mention_alias: "provider-a".into(),
        endpoint: Some("https://provider.invalid".into()),
        credential_slug: "conn-provider-a".into(),
        origin_preset: crate::models::ExternalApiConnectionPreset::Other,
        economy_model: None,
        default_model: Some("kept".into()),
        reasoning_model: None,
        image_model: None,
        video_model: None,
        decision_model: None,
        tools_enabled: None,
        media_endpoint: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    crate::db::external_api_connections::insert(&conn, &connection).unwrap();
    let models = ["kept", "retired"].map(|id| store::DiscoveredModel {
        model_id: id.into(),
        display_name: id.into(),
        resolved_model: None,
        description: None,
        capabilities: vec!["chat".into()],
        reasoning_modes: Vec::new(),
        default_reasoning_mode: None,
    });
    store::reconcile_live(&conn, "http:conn-a", &AgentType::Custom, &models).unwrap();
    store::mark_unavailable(
        &conn,
        "http:conn-a",
        "retired",
        crate::models::ModelUnavailableReason::NotFound,
        Some("Gone."),
    )
    .unwrap();
    let step = |name: &str, model: Option<&str>| WorkflowStep {
        name: name.into(),
        step_type: StepType::Agent,
        agent: AgentType::Custom,
        prompt_template: "Review.".into(),
        agent_settings: Some(crate::models::AgentSettings {
            connection_id: Some("conn-a".into()),
            model: model.map(str::to_string),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut shadowed = step("fine", None);
    shadowed.shadows = vec![crate::models::StepShadow {
        id: "s1".into(),
        agent: Some(crate::models::ShadowAgent {
            agent: AgentType::Custom,
            model: Some("retired".into()),
            connection_id: Some("conn-a".into()),
            reasoning_effort: None,
        }),
        ..Default::default()
    }];
    let wf = workflow(
        "models",
        vec![shadowed.clone(), step("gone", Some("retired"))],
        vec![],
    );
    let readiness = assess_in_db(&conn, &wf, &HashMap::new());
    assert!(!readiness.ready);
    let blocked: Vec<_> = readiness
        .blockers
        .iter()
        .filter(|b| b.reason.as_deref() == Some("model_unavailable"))
        .collect();
    assert_eq!(blocked.len(), 1, "{:?}", readiness.blockers);
    assert_eq!(blocked[0].step.as_deref(), Some("gone"));
    for part in ["`retired`", "Provider A", "Gone."] {
        assert!(blocked[0].message.contains(part), "{}", blocked[0].message);
    }
    assert!(blocked[0].action.contains("Choisissez un autre modèle"));

    let only_shadow = workflow("shadow-model", vec![shadowed], vec![]);
    let readiness = assess_in_db(&conn, &only_shadow, &HashMap::new());
    assert!(readiness.ready, "{:?}", readiness.blockers);
    assert_eq!(readiness.warnings.len(), 1, "{:?}", readiness.warnings);
    assert_eq!(
        readiness.warnings[0].kind,
        crate::models::WorkflowWarningKind::ShadowModelUnavailable
    );
    assert!(readiness.warnings[0].message.contains("Provider A"));
}
