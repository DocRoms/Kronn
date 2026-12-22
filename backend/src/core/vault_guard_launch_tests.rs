use serial_test::serial;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

/// The launch side of `core::vault_guard`'s test of the same name: the runner
/// refuses too, and leaves the arguments as they were.
#[cfg(unix)] // resolve_room_confined refuses Windows: canonical_directory rejects every Windows root
#[test]
#[serial]
fn a_data_dir_no_rule_spells_refuses_every_claude_policy() {
    let temp = tempfile::tempdir().unwrap();
    let odd = temp.path().join("da[ta]");
    std::fs::create_dir_all(&odd).unwrap();
    let previous = crate::core::child_env::var("KRONN_DATA_DIR").ok();
    crate::core::child_env::set_var("KRONN_DATA_DIR", &odd);
    let outcome = std::panic::catch_unwind(|| {
        let own = serde_json::json!({ "sandbox": { "enabled": true } }).to_string();
        let policy = crate::agents::runner::LaunchPolicy::Claude(strings(&["--settings", &own]));
        let mut args = strings(&["--print", "prompt"]);
        let before = args.clone();
        assert!(policy
            .apply(
                &crate::models::AgentType::ClaudeCode,
                temp.path(),
                &mut args
            )
            .is_err());
        assert_eq!(args, before);
        assert!(crate::agents::runner::agent_command(
            &crate::models::AgentType::ClaudeCode,
            "p",
            false,
            "",
            None
        )
        .is_err());
    });
    match previous {
        Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
        None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
    }
    outcome.unwrap();
}
