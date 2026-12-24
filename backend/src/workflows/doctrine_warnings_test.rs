use super::*;
use crate::models::{WorkflowSafety, WorkflowTrigger};
use std::collections::HashMap;

fn workflow(steps: Vec<WorkflowStep>) -> Workflow {
    Workflow {
        refs: Default::default(),
        project_scope: None,
        pinned: false,
        id: "wf".into(),
        name: "PR review".into(),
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
        on_failure: vec![],
        exec_allowlist: vec!["python3".into(), "gh".into(), "curl".into(), "bash".into()],
        variables: vec![],
        enabled: false,
        retention: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

fn exec(name: &str, command: &str, args: &[&str]) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::Exec,
        exec_command: Some(command.into()),
        exec_args: args.iter().map(|a| a.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn bash_32_can_reject_a_quoted_heredoc_in_a_substitution() {
    let script = "out=$(python3 - <<'PY'\nprint(\"x ` y\")\nPY\n)\necho \"$out\"";
    let mut wf = workflow(vec![exec("sanitize", "bash", &["-c", script])]);
    wf.on_failure.push(exec(
        "rollback",
        "/bin/bash",
        &["-lc", "out=\"$(\ncat <<-\"TXT\"\n\t`\n\tTXT\n)\""],
    ));
    let found = warnings(&wf, &[]);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0].steps, ["sanitize"]);
    assert_eq!(found[1].steps, ["rollback"]);
    assert!(found[0].message.contains("Bash 3.2"));
    assert!(found[0].action.contains("python3"));
}

#[test]
fn only_warn_about_odd_backticks_in_a_bash_command_substitution() {
    let wf = workflow(vec![
        exec("even", "bash", &["-c", "out=$(cat <<EOF\n`two`\nEOF\n)"]),
        exec("plain", "bash", &["-c", "x=$(date)\ncat <<'EOF'\n`\nEOF"]),
        exec("other", "python3", &["-c", "out=$(cat <<EOF\n`\nEOF\n)"]),
        exec(
            "argument",
            "bash",
            &["file.sh", "-c", "out=$(cat <<EOF\n`\nEOF\n)"],
        ),
        exec("comment", "bash", &["-c", "# out=$(cat <<EOF\n`\nEOF\n)"]),
        exec("string", "bash", &["-c", "out=$(cat <<<EOF\n`\nEOF\n)"]),
        exec(
            "quoted",
            "bash",
            &["-c", "echo 'out=$(cat <<EOF\n`\nEOF\n)'"],
        ),
    ]);
    assert!(warnings(&wf, &[]).is_empty());
}

fn github() -> ConfiguredApi {
    ConfiguredApi::from_base_url("GitHub", "https://api.github.com").unwrap()
}

/// The shape observed on the PR review chain: one long script, a mode argument.
fn big_script() -> String {
    format!("import sys\n{}\nprint(sys.argv[1])", "x = 1\n".repeat(80))
}

#[test]
fn a_script_copied_into_several_exec_steps_is_one_warning() {
    let script = big_script();
    let steps = ["collect-files", "collect-reviews", "collect-comments"]
        .iter()
        .map(|name| exec(name, "python3", &["-c", &script, "_", name]))
        .collect();
    let found = warnings(&workflow(steps), &[]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, WorkflowWarningKind::DuplicatedExecScript);
    assert_eq!(
        found[0].steps,
        vec!["collect-files", "collect-reviews", "collect-comments"]
    );
    assert!(found[0].message.contains(&script.len().to_string()));
    assert!(found[0].action.contains("exec_script_files"));
    assert!(found[0].action.contains("authoring_doctrine"));
}

#[test]
fn the_same_long_exec_args_copied_whole_are_flagged_too() {
    let long = "a".repeat(120);
    let args = ["run", long.as_str(), long.as_str()];
    let found = warnings(
        &workflow(vec![exec("one", "make", &args), exec("two", "make", &args)]),
        &[],
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].steps, vec!["one", "two"]);
}

#[test]
fn short_repeated_commands_and_distinct_scripts_are_not_drift() {
    let one = big_script();
    let two = format!("{one}\nprint('other')");
    let found = warnings(
        &workflow(vec![
            exec("test-a", "cargo", &["test"]),
            exec("test-b", "cargo", &["test"]),
            exec("a", "python3", &["-c", &one]),
            exec("b", "python3", &["-c", &two]),
        ]),
        &[],
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn gh_and_curl_toward_a_service_with_a_configured_plugin_are_flagged() {
    let steps = vec![
        exec("files", "gh", &["api", "repos/o/r/pulls/1/files"]),
        exec(
            "inline",
            "python3",
            &[
                "-c",
                "import subprocess; subprocess.run(['gh', 'api', 'graphql'])",
            ],
        ),
        exec("curl", "curl", &["-s", "https://api.github.com/repos/o/r"]),
        exec("unrelated", "curl", &["-s", "https://example.org/x"]),
        exec("tests", "cargo", &["test"]),
    ];
    let found = warnings(&workflow(steps), &[github()]);
    let flagged: Vec<&str> = found
        .iter()
        .map(|w| {
            assert_eq!(w.kind, WorkflowWarningKind::ExecBypassesPlugin);
            w.steps[0].as_str()
        })
        .collect();
    assert_eq!(flagged, vec!["files", "inline", "curl"]);
    assert!(found[0].message.contains("GitHub"));
    assert!(found[0].action.contains("une étape API"));
}

#[test]
fn without_a_configured_plugin_there_is_nothing_to_bypass() {
    let steps = vec![exec("files", "gh", &["api", "repos/o/r/pulls/1/files"])];
    assert!(warnings(&workflow(steps.clone()), &[]).is_empty());
    let jira = ConfiguredApi::from_base_url("Jira", "https://acme.atlassian.net").unwrap();
    assert!(warnings(&workflow(steps), &[jira]).is_empty());
}

#[test]
fn a_plugin_host_with_a_placeholder_still_matches() {
    let api = ConfiguredApi::from_base_url("Jira", "https://${ENV.JIRA_DOMAIN}.atlassian.net/rest")
        .unwrap();
    assert_eq!(api.host, "*.atlassian.net");
    assert!(api.serves("acme.atlassian.net"));
    assert!(!api.serves("atlassian.net.evil.example"));
    assert!(!github().serves("github.com"));
    assert!(github().serves("API.github.com"));
}

#[test]
fn warnings_never_block_and_the_summary_names_them() {
    let script = big_script();
    let steps = vec![
        exec("a", "python3", &["-c", &script, "_", "a"]),
        exec("b", "python3", &["-c", &script, "_", "b"]),
    ];
    let wf = workflow(steps);
    let verdict = crate::workflows::readiness::assess_walk(
        &wf,
        &HashMap::new(),
        &HashMap::new(),
        &[github()],
        None,
        &mut |_| Ok(None),
    );
    assert!(verdict.ready, "{verdict:?}");
    assert!(verdict.blockers.is_empty());
    assert_eq!(verdict.warnings.len(), 1);
    assert!(verdict.summary.starts_with("READY"));
    assert!(verdict
        .summary
        .contains("1 design warning(s), not blockers"));
    let json = serde_json::to_value(&verdict).unwrap();
    assert_eq!(json["warnings"][0]["kind"], "duplicated_exec_script");

    // A clean workflow serialises no `warnings` key at all.
    let clean = crate::workflows::readiness::assess(
        &workflow(vec![exec("t", "cargo", &["test"])]),
        &HashMap::new(),
    );
    assert!(clean.warnings.is_empty());
    assert!(serde_json::to_value(&clean)
        .unwrap()
        .get("warnings")
        .is_none());
    assert!(!clean.summary.contains("design warning"));
}

fn branching(mut step: WorkflowStep, values: &[&str]) -> WorkflowStep {
    step.on_result = values
        .iter()
        .map(|value| crate::models::StepConditionRule {
            contains: value.to_string(),
            action: crate::models::ConditionAction::Stop,
        })
        .collect();
    step
}

fn sub_workflow(name: &str, foreach: bool) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::SubWorkflow,
        sub_workflow_id: Some("child".into()),
        sub_workflow_foreach_file: foreach.then(|| ".kronn/tasks.json".into()),
        ..Default::default()
    }
}

fn unreachable(found: &[WorkflowWarning]) -> Vec<&WorkflowWarning> {
    found
        .iter()
        .filter(|w| w.kind == WorkflowWarningKind::UnreachableSignal)
        .collect()
}

/// KT-2482 — the « Review PR » rules that could never fire: a JSON fragment on
/// a SubWorkflow, and a line an Exec script prints.
#[test]
fn a_rule_on_a_signal_the_step_never_emits_is_a_warning() {
    let wf = workflow(vec![
        branching(
            sub_workflow("review_each", true),
            &["\"status\":\"Failed\""],
        ),
        branching(
            exec("skip_check", "bash", &["-c", "echo '· ticket: none'"]),
            &["ticket: none", "exit_5"],
        ),
    ]);
    let found = warnings(&wf, &[]);
    let found = unreachable(&found);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0].steps, vec!["review_each"]);
    assert!(
        found[0].message.contains("`\"status\":\"Failed\"`"),
        "{}",
        found[0].message
    );
    assert!(
        found[0].message.contains("SUBWF_FAILED"),
        "{}",
        found[0].message
    );
    assert_eq!(found[1].steps, vec!["skip_check"]);
    assert!(
        found[1].message.contains("`ticket: none`"),
        "{}",
        found[1].message
    );
    assert!(
        !found[1].message.contains("exit_5`"),
        "{}",
        found[1].message
    );
    assert!(
        found[1].action.contains("exit_<code>"),
        "{}",
        found[1].action
    );
}

#[test]
fn the_signals_a_step_emits_raise_no_warning() {
    let wf = workflow(vec![
        branching(
            exec("tests", "bash", &["-c", "true"]),
            &["OK", "ERROR", "killed", "exit_0", "exit_-1"],
        ),
        branching(
            sub_workflow("each", true),
            &["OK", "PARTIAL", "SUBWF_FAILED", "SKIPPED"],
        ),
        branching(sub_workflow("one", false), &["OK", "SUBWF_FAILED"]),
        // An Agent is told in its prompt which signals to write.
        branching(
            WorkflowStep {
                name: "review".into(),
                ..Default::default()
            },
            &["NEEDS_CHANGES", "\"status\":\"Failed\""],
        ),
    ]);
    assert!(unreachable(&warnings(&wf, &[])).is_empty());
    // PARTIAL and SKIPPED come only from a foreach.
    let single = workflow(vec![branching(sub_workflow("one", false), &["PARTIAL"])]);
    assert_eq!(unreachable(&warnings(&single, &[])).len(), 1);
    for value in ["exit_", "exit_x", "ok", " OK"] {
        assert_eq!(
            can_emit(&exec("e", "true", &[]), value),
            Some(false),
            "{value}"
        );
    }
}

/// An exit code is written as an i32 (`exit_{code}`): any other spelling of a
/// number, or one out of range, is never emitted.
#[test]
fn only_the_canonical_spelling_of_an_exit_code_is_reachable() {
    let step = exec("e", "true", &[]);
    for value in [
        "exit_0",
        "exit_3",
        "exit_-1",
        "exit_2147483647",
        "exit_-2147483648",
    ] {
        assert_eq!(can_emit(&step, value), Some(true), "{value}");
    }
    for value in [
        "exit_01",
        "exit_-0",
        "exit_+3",
        "exit_2147483648",
        "exit_99999999999",
    ] {
        assert_eq!(can_emit(&step, value), Some(false), "{value}");
    }
    let wf = workflow(vec![branching(step, &["exit_01"])]);
    assert_eq!(unreachable(&warnings(&wf, &[])).len(), 1);
}

/// Kept in step with what a foreach reports.
#[test]
fn every_signal_a_foreach_reports_is_reachable() {
    let foreach = sub_workflow("each", true);
    for (succeeded, failed) in [(2, 0), (1, 1), (0, 2)] {
        let (_, signal) = crate::workflows::sub_workflow_step::aggregate_foreach(succeeded, failed);
        assert_eq!(can_emit(&foreach, signal), Some(true), "{signal}");
    }
}

fn ticket_lookup(signal: &str) -> WorkflowStep {
    WorkflowStep {
        name: "fetch_ticket".into(),
        step_type: StepType::ApiCall,
        api_endpoint_path: Some("/tickets/42".into()),
        api_plugin_slug: Some("example".into()),
        on_result: vec![crate::models::StepConditionRule {
            contains: signal.into(),
            action: crate::models::ConditionAction::Goto {
                step_name: "write_ctx".into(),
                max_iterations: None,
            },
        }],
        ..Default::default()
    }
}

fn route_warnings(steps: Vec<WorkflowStep>) -> Vec<WorkflowWarning> {
    crate::workflows::readiness::assess(&workflow(steps), &HashMap::new()).warnings
}

#[test]
fn routed_api_failure_warns_about_the_actual_exec_input() {
    for signal in ["ERROR", "http_404"] {
        let mut reader = exec("write_ctx", "python3", &[]);
        reader.exec_stdin = Some("{{steps.fetch_ticket.data_json}}".into());
        let found = route_warnings(vec![ticket_lookup(signal), reader]);
        assert_eq!(found.len(), 1, "{found:?}");
        let warning = &found[0];
        assert_eq!(warning.steps, ["fetch_ticket", "write_ctx"]);
        for word in ["write_ctx", "steps.fetch_ticket.data_json", signal, "Goto"] {
            assert!(warning.message.contains(word), "{warning:?}");
        }
        assert!(warning.action.contains(r#"?? "null""#));
    }
}

#[test]
fn routed_data_respects_the_first_matching_rule_and_the_producers_envelope() {
    use crate::models::{ConditionAction, StepConditionRule};
    let read = exec("write_ctx", "python3", &["{{steps.fetch_ticket.data.key}}"]);
    for action in [ConditionAction::Guard, ConditionAction::Stop] {
        let mut lookup = ticket_lookup("http_404");
        lookup.on_result.insert(
            0,
            StepConditionRule {
                contains: "ERROR".into(),
                action,
            },
        );
        assert!(route_warnings(vec![lookup, read.clone()]).is_empty());
    }
    let mut lookup = ticket_lookup("ERROR");
    lookup.step_type = StepType::Exec;
    assert!(route_warnings(vec![lookup, read.clone()]).is_empty());
    let mut lookup = ticket_lookup("ERROR");
    lookup.on_result[0].action = ConditionAction::Goto {
        step_name: "write_ctx".into(),
        max_iterations: Some(0),
    };
    assert!(route_warnings(vec![lookup, read]).is_empty());
}

#[test]
fn routed_data_checks_each_reference_and_respects_both_fallback_quotes() {
    let mut reader = exec(
        "write_ctx",
        "python3",
        &[
            r#"{{steps.fetch_ticket.data_json ?? "null"}}"#,
            "{{steps.fetch_ticket.data.key | sh ?? 'none'}}",
            "{{steps.fetch_ticket.output}}",
        ],
    );
    reader.description = Some("Example {{steps.fetch_ticket.data}}".into());
    assert!(route_warnings(vec![ticket_lookup("ERROR"), reader.clone()]).is_empty());
    reader
        .exec_args
        .push("{{steps.fetch_ticket.data.key | sh}} {{steps.fetch_ticket.data.key}}".into());
    let findings = route_warnings(vec![ticket_lookup("ERROR"), reader]);
    assert_eq!(findings.len(), 1);
    assert!(findings[0].message.contains("steps.fetch_ticket.data.key"));
}

#[test]
fn routed_data_follows_a_jump_past_the_producer_but_stops_at_a_successful_retry() {
    use crate::models::ConditionAction;
    let mut jump = ticket_lookup("OK");
    jump.name = "choose".into();
    let mut producer = ticket_lookup("ERROR");
    producer.on_result.clear();
    let reader = exec("write_ctx", "python3", &["{{steps.fetch_ticket.status}}"]);
    for action in [jump.on_result[0].action.clone(), ConditionAction::Skip] {
        jump.on_result[0].action = action;
        let found = route_warnings(vec![jump.clone(), producer.clone(), reader.clone()]);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("choose"));
    }
    jump.on_result[0].action = ConditionAction::Goto {
        step_name: "fetch_ticket".into(),
        max_iterations: None,
    };
    assert!(route_warnings(vec![jump.clone(), producer.clone(), reader.clone()]).is_empty());
    producer.on_result = ticket_lookup("ERROR").on_result;
    producer.on_result[0].action = ConditionAction::Goto {
        step_name: "choose".into(),
        max_iterations: Some(2),
    };
    assert!(route_warnings(vec![jump, producer, reader]).is_empty());
}

#[test]
fn routed_data_is_advisory_for_nested_body_values_and_previous_step() {
    let mut reader = ticket_lookup("OK");
    reader.name = "write_ctx".into();
    reader.on_result.clear();
    reader.api_body = Some(serde_json::json!({"rows": [{"value": "{{previous_step.data.id}}"}]}));
    let wf = workflow(vec![ticket_lookup("http_404"), reader]);
    let verdict = crate::workflows::readiness::assess(&wf, &HashMap::new());
    assert!(verdict.ready, "{:?}", verdict.blockers);
    assert_eq!(verdict.warnings.len(), 1);
    assert_eq!(
        verdict.warnings[0].kind,
        WorkflowWarningKind::MissingStepData
    );
    assert!(verdict.warnings[0]
        .message
        .contains("previous_step.data.id"));
}

#[test]
fn routed_data_does_not_invent_a_path_through_an_unconditional_branch() {
    use crate::models::ConditionAction;
    let mut jump = ticket_lookup("OK");
    jump.name = "choose".into();
    jump.on_result[0].action = ConditionAction::Skip;
    let mut producer = ticket_lookup("ERROR");
    producer.on_result.clear();
    let mut redirect = ticket_lookup("OK");
    redirect.name = "redirect".into();
    redirect.step_type = StepType::JsonData;
    redirect.json_data_payload = Some(serde_json::json!({}));
    let reader = exec("write_ctx", "python3", &["{{steps.fetch_ticket.data}}"]);
    for action in [
        ConditionAction::Stop,
        ConditionAction::Guard,
        ConditionAction::Goto {
            step_name: "fetch_ticket".into(),
            max_iterations: None,
        },
    ] {
        redirect.on_result[0].action = action;
        assert!(route_warnings(vec![
            jump.clone(),
            producer.clone(),
            redirect.clone(),
            reader.clone(),
        ])
        .is_empty());
    }
}

#[test]
fn routed_data_ignores_unreachable_and_shadowed_jumps() {
    use crate::models::{ConditionAction, StepConditionRule};
    let mut stop = ticket_lookup("OK");
    stop.name = "gate".into();
    stop.step_type = StepType::Exec;
    stop.on_result[0].action = ConditionAction::Stop;
    stop.on_result.push(StepConditionRule {
        contains: "exit_0".into(),
        action: ConditionAction::Skip,
    });
    let reader = exec(
        "write_ctx",
        "python3",
        &["{{previous_step.data}}", "{{steps.fetch_ticket.data}}"],
    );
    assert!(route_warnings(vec![stop, ticket_lookup("ERROR"), reader]).is_empty());
}
