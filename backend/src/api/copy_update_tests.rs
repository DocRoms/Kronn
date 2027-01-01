use super::*;

#[test]
fn a_masked_text_is_found_again_only_in_the_text_it_masks() {
    let masked = format!("curl -H '{REDACTED}' https://a.test/{REDACTED}/x");
    assert!(unmasks(&masked, "curl -H 'k' https://a.test/t/x"));
    assert!(!unmasks(&masked, "curl -H 'k' https://b.test/t/x"));
    assert!(!unmasks(&format!("ab{REDACTED}ba"), "aba"));
}

fn step(args: &[&str], approved: bool) -> WorkflowStep {
    serde_json::from_value(serde_json::json!({
        "name": "call", "step_type": {"type": "Exec"}, "agent": "ClaudeCode", "prompt_template": "",
        "mode": {"type": "Normal"}, "exec_command": "curl", "exec_args": args,
        "exec_unmodelled_args_approved": approved}))
    .unwrap()
}

#[test]
fn a_secret_kept_here_never_enters_a_step_that_changed() {
    let here = step(&["-H", "Authorization: s3cret", "https://a.test"], true);
    let header = format!("Authorization: {REDACTED}");
    let mut same = step(&["-H", &header, "https://a.test"], false);
    keep_step(&mut same, &here).unwrap();
    assert_eq!(same.exec_args, here.exec_args);
    assert_eq!(same.exec_unmodelled_args_approved, Some(true));
    let mut moved = step(&["-H", &header, "https://b.test"], false);
    keep_step(&mut moved, &here).unwrap();
    assert_eq!(moved.exec_args[1], header);
    assert_ne!(moved.exec_unmodelled_args_approved, Some(true));
}

#[test]
fn a_secret_kept_here_never_goes_to_another_model_or_host() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let at = "2026-01-01T00:00:00Z";
    let here: QuickPrompt = serde_json::from_value(serde_json::json!({
        "id": "qp", "name": "Ask", "icon": "x", "prompt_template": "use s3cret",
        "variables": [], "agent": "ClaudeCode", "project_id": null,
        "created_at": at, "updated_at": at}))
    .unwrap();
    crate::db::quick_prompts::insert_quick_prompt(&conn, &here).unwrap();
    let mut file = here.clone();
    file.prompt_template = format!("use {REDACTED}");
    file.name = "Ask again".into();
    let mut written = Written::default();
    update_quick_prompt(&conn, file.clone(), &mut written).unwrap();
    let saved = || {
        crate::db::quick_prompts::get_quick_prompt(&conn, "qp")
            .unwrap()
            .unwrap()
    };
    assert_eq!(saved().prompt_template, "use s3cret");
    assert_eq!(saved().name, "Ask again");
    assert!(written.unreviewed.is_empty() && written.before.is_empty());

    file.agent = crate::models::AgentType::Codex;
    update_quick_prompt(&conn, file.clone(), &mut written).unwrap();
    assert_eq!(saved().prompt_template, file.prompt_template);
    assert!(written.holds("prompt", "qp"));
    assert_eq!(written.before[0].2["prompt_template"], "use s3cret");
    // By its id or by a reference to its name.
    for (named, runs) in [
        ("qp", true),
        ("ref:prompt:ask-again", true),
        ("other", false),
    ] {
        let workflow: Workflow = serde_json::from_value(serde_json::json!({
            "id": "wf", "name": "W", "project_id": null, "trigger": {"type": "Manual"},
            "steps": [{"name": "ask", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                "prompt_template": "", "mode": {"type": "Normal"}, "quick_prompt_id": named}],
            "actions": [], "safety": {}, "workspace_config": null, "concurrency_limit": null,
            "enabled": true, "created_at": at, "updated_at": at}))
        .unwrap();
        assert_eq!(
            written.unreviewed[0].named_by(&conn, &workflow).unwrap(),
            runs,
            "{named}"
        );
    }
}
