use super::*;
use crate::core::task_worker_sandbox::Mechanism;
use serial_test::serial;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

fn vault() -> Vec<PathBuf> {
    vec![PathBuf::from("/data/kronn")]
}

#[test]
fn a_claude_launch_with_its_own_sandbox_is_never_wrapped_the_others_are() {
    let worker = strings(&[
        "--print",
        "--settings",
        r#"{"sandbox":{"enabled":true,"failIfUnavailable":true}}"#,
    ]);
    assert_eq!(
        launch_sandbox("claude", Some("@anthropic-ai/claude-code"), &worker),
        LaunchSandbox::Own
    );
    // Full access, an audit, a plain discussion: the CLI runs with the user's rights.
    for args in [
        strings(&["--print", "--dangerously-skip-permissions"]),
        strings(&["--print", "--allowedTools=mcp__kronn-internal"]),
        // The deny rules of the vault are not a sandbox.
        strings(&["--settings", r#"{"permissions":{"deny":["Read(//x/**)"]}}"#]),
    ] {
        assert_eq!(
            launch_sandbox("claude", None, &args),
            LaunchSandbox::None,
            "{args:?}"
        );
    }
}

#[test]
fn a_codex_launch_keeps_its_own_sandbox_unless_the_launch_turned_it_off() {
    for (args, mode) in [
        (
            strings(&["exec", "--skip-git-repo-check", "p"]),
            CodexMode::ReadOnly,
        ),
        (
            strings(&["exec", "--sandbox=workspace-write", "p"]),
            CodexMode::WorkspaceWrite,
        ),
        (
            strings(&["exec", "--sandbox", "workspace-write", "p"]),
            CodexMode::WorkspaceWrite,
        ),
        (
            strings(&["exec", "--sandbox", "read-only", "p"]),
            CodexMode::ReadOnly,
        ),
    ] {
        assert_eq!(
            launch_sandbox("codex", Some("@openai/codex"), &args),
            LaunchSandbox::Codex(mode),
            "{args:?}"
        );
    }
    for args in [
        strings(&["exec", "--sandbox=danger-full-access", "p"]),
        strings(&["exec", "--sandbox", "danger-full-access", "p"]),
        strings(&["exec", "-c", "sandbox_mode=\"danger-full-access\"", "p"]),
        strings(&["exec", "--dangerously-bypass-approvals-and-sandbox", "p"]),
    ] {
        assert_eq!(
            launch_sandbox("codex", None, &args),
            LaunchSandbox::None,
            "{args:?}"
        );
    }
}

#[test]
fn an_acp_runtime_is_always_wrapped() {
    for binary in ["opencode", "gemini", "copilot", "kiro-cli", "vibe-acp"] {
        assert_eq!(
            launch_sandbox(binary, None, &strings(&["acp"])),
            LaunchSandbox::None,
            "{binary}"
        );
    }
}

#[test]
fn the_seatbelt_wrap_closes_the_data_dir_and_nothing_else() {
    let confinement = LevelConfinement::with(Mechanism::Seatbelt, vault());
    let (program, args, outcome) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::None,
        &LaunchRoots::default(),
        "claude".into(),
        strings(&["--print", "hello"]),
    )
    .unwrap();
    assert_eq!(outcome, Confined::Wrapped);
    assert_eq!(program, "/usr/bin/sandbox-exec");
    assert_eq!(args[0], "-p");
    assert!(args[1].starts_with("(version 1)\n(allow default)\n"));
    assert!(args[1].contains("(deny file-read* file-write*\n  (subpath \"/data/kronn\")\n)"));
    // Allow by default: the network and the Kronn API port are not touched.
    assert!(!args[1].contains("network"));
    assert_eq!(&args[2..], ["claude", "--print", "hello"]);
}

#[test]
fn the_bubblewrap_wrap_hides_the_data_dir_keeps_the_network_and_lets_the_agent_lead_its_group() {
    let data = tempfile::tempdir().unwrap();
    let confinement =
        LevelConfinement::with(Mechanism::Bubblewrap, vec![data.path().to_path_buf()]);
    let (program, args, outcome) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::None,
        &LaunchRoots::default(),
        "codex".into(),
        strings(&["exec", "p"]),
    )
    .unwrap();
    assert_eq!(outcome, Confined::Wrapped);
    assert_eq!(program, "bwrap");
    let tmpfs = args.iter().position(|arg| arg == "--tmpfs").unwrap();
    // The hidden path is spelled the way the OS does (`/tmp` is `/private/tmp` on macOS).
    let spelled = data.path().canonicalize().unwrap();
    assert_eq!(args[tmpfs + 1], spelled.to_string_lossy());
    assert!(args.contains(&"--share-net".to_string()));
    assert!(args.contains(&"--die-with-parent".to_string()));
    // The agent is a process-group leader; `setsid` would refuse it.
    assert!(!args.contains(&"--new-session".to_string()));
    assert_eq!(&args[args.len() - 3..], ["codex", "exec", "p"]);
}

fn codex_roots() -> LaunchRoots {
    LaunchRoots {
        work_dir: PathBuf::from("/work/tree"),
        codex_home: Some(PathBuf::from("/home/u/.codex")),
        npm_cache: None,
        temp: vec![PathBuf::from("/tmp")],
        artifacts: None,
        room: None,
        ..LaunchRoots::default()
    }
}

/// The text between a rule's opening line and its closing parenthesis.
fn rule<'a>(profile: &'a str, head: &str) -> Vec<&'a str> {
    profile
        .split(head)
        .skip(1)
        .map(|rest| rest.split("\n)\n").next().unwrap_or(""))
        .collect()
}

#[test]
fn a_replaced_codex_read_only_sandbox_writes_only_tmp_and_codex_home() {
    let profile = codex_seatbelt_profile(CodexMode::ReadOnly, &codex_roots(), &vault()).unwrap();
    assert!(profile.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"));
    let allowed = rule(&profile, "(allow file-write*\n").join("\n");
    // Each as it resolves (`/tmp` is `/private/tmp` on macOS), never by a link's name.
    for root in ["/tmp", "/home/u/.codex"] {
        let real = crate::core::task_worker_sandbox::real_path(Path::new(root));
        let rule = format!("(subpath \"{}\")", real.display());
        assert!(allowed.contains(&rule), "{rule}: {allowed}");
    }
    // Not the worktree, which only workspace-write may write.
    assert!(!allowed.contains("/work/tree"), "{allowed}");
    // The data directory is denied on top; the network is not mentioned.
    assert!(profile.ends_with(
        "(deny file-read* file-write*\n  (subpath \"/data/kronn\")\n)\n\
         (deny file-write-unlink file-clone\n  (literal \"/data\")\n)\n"
    ));
    assert!(!profile.contains("network"));
}

#[test]
fn a_replaced_codex_workspace_write_sandbox_adds_the_worktree_but_not_its_git_dir() {
    let profile =
        codex_seatbelt_profile(CodexMode::WorkspaceWrite, &codex_roots(), &vault()).unwrap();
    let allowed = rule(&profile, "(allow file-write*\n").join("\n");
    assert!(allowed.contains("(subpath \"/work/tree\")"), "{allowed}");
    // A later rule wins: the worktree's repository metadata is denied after it.
    let allow_at = profile.find("(subpath \"/work/tree\")").unwrap();
    let git_at = profile
        .find("(deny file-write*\n  (subpath \"/work/tree/.git\")")
        .expect("the .git dir stays read-only");
    assert!(allow_at < git_at);
    assert!(profile.ends_with(
        "(subpath \"/data/kronn\")\n)\n(deny file-write-unlink file-clone\n  (literal \"/data\")\n)\n"
    ));
}

#[test]
fn the_bubblewrap_replacement_binds_the_disk_read_only_and_hides_the_data_dir_last() {
    let work = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir(work.path().join(".git")).unwrap();
    let roots = LaunchRoots {
        work_dir: work.path().to_path_buf(),
        codex_home: Some(home.path().to_path_buf()),
        npm_cache: None,
        temp: Vec::new(),
        artifacts: None,
        room: None,
        ..LaunchRoots::default()
    };
    let protected = vec![data.path().to_path_buf()];
    let read_only = codex_bubblewrap_args(CodexMode::ReadOnly, &roots, &protected).unwrap();
    assert_eq!(&read_only[..3], ["--ro-bind", "/", "/"]);
    let binds = |args: &[String], dir: &Path| {
        args.windows(3).any(|w| {
            w[0] == "--bind" && w[1] == dir.to_string_lossy() && w[2] == dir.to_string_lossy()
        })
    };
    // Bound as they resolve (`$TMPDIR` is a link on macOS).
    let (work_dir, home_dir) = (
        work.path().canonicalize().unwrap(),
        home.path().canonicalize().unwrap(),
    );
    assert!(binds(&read_only, &home_dir));
    assert!(
        !binds(&read_only, &work_dir),
        "read-only writes no worktree"
    );
    let writing = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &protected).unwrap();
    assert!(binds(&writing, &work_dir));
    let git = work_dir.join(".git");
    assert!(writing.windows(3).any(|w| {
        w[0] == "--ro-bind" && w[1] == git.to_string_lossy() && w[2] == git.to_string_lossy()
    }));
    for args in [&read_only, &writing] {
        let tmpfs = args.iter().position(|arg| arg == "--tmpfs").unwrap();
        let spelled = data.path().canonicalize().unwrap();
        assert_eq!(args[tmpfs + 1], spelled.to_string_lossy());
        assert!(args.contains(&"--share-net".to_string()));
        assert!(!args.contains(&"--unshare-net".to_string()));
        // Own PID namespace and a fresh /proc: no walking around the tmpfs.
        assert!(args.contains(&"--unshare-pid".to_string()));
        let proc_mount = args.iter().position(|arg| arg == "--proc").unwrap();
        assert_eq!(args[proc_mount + 1], "/proc");
        // The tmpfs follows every bind: it wins over a root that contains it.
        assert!(args.iter().rposition(|a| a == "--bind").unwrap_or(0) < tmpfs);
    }
}

#[test]
fn codex_is_replaced_not_nested_and_keeps_its_arguments() {
    let confinement = LevelConfinement::with(Mechanism::Seatbelt, vault());
    let (program, args, outcome) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::Codex(CodexMode::WorkspaceWrite),
        &codex_roots(),
        "codex".into(),
        strings(&[
            "exec",
            "-c",
            "mcp_servers={}",
            "--sandbox=workspace-write",
            "--ignore-rules",
            "the prompt",
        ]),
    )
    .unwrap();
    assert_eq!(outcome, Confined::Replaced);
    assert_eq!(program, "/usr/bin/sandbox-exec");
    let at = args.iter().position(|arg| arg == "codex").unwrap();
    assert_eq!(
        &args[at..],
        [
            "codex",
            "exec",
            "--sandbox=danger-full-access",
            "-c",
            "mcp_servers={}",
            "--ignore-rules",
            "the prompt"
        ]
    );
    // The spelled-apart form is replaced too, never doubled.
    let (_, args, _) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::Codex(CodexMode::ReadOnly),
        &codex_roots(),
        "codex".into(),
        strings(&["exec", "--sandbox", "read-only", "p"]),
    )
    .unwrap();
    let at = args.iter().position(|arg| arg == "codex").unwrap();
    assert_eq!(
        &args[at..],
        ["codex", "exec", "--sandbox=danger-full-access", "p"]
    );
    // Not an `exec` launch: left alone rather than half-rewritten.
    let (_, args, outcome) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::Codex(CodexMode::ReadOnly),
        &codex_roots(),
        "codex".into(),
        strings(&["login"]),
    )
    .unwrap();
    assert_eq!(args, strings(&["login"]));
    assert!(matches!(outcome, Confined::Unchanged(_)));
}

#[test]
fn nothing_is_replaced_without_a_confinement() {
    let (_, args, outcome) = wrap_launch(
        None,
        LaunchSandbox::Codex(CodexMode::ReadOnly),
        &codex_roots(),
        "codex".into(),
        strings(&["exec", "p"]),
    )
    .unwrap();
    assert_eq!(args, strings(&["exec", "p"]), "Codex keeps its own sandbox");
    assert!(matches!(outcome, Confined::Unchanged(_)));
}

#[test]
fn nothing_is_wrapped_without_a_confinement_or_for_a_cli_with_its_own_sandbox() {
    let (program, args, outcome) = wrap_launch(
        None,
        LaunchSandbox::None,
        &LaunchRoots::default(),
        "claude".into(),
        strings(&["--print"]),
    )
    .unwrap();
    assert_eq!((program.as_str(), args), ("claude", strings(&["--print"])));
    assert!(matches!(outcome, Confined::Unchanged(_)));

    let confinement = LevelConfinement::with(Mechanism::Seatbelt, vault());
    let (program, args, outcome) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::Own,
        &LaunchRoots::default(),
        "claude".into(),
        strings(&["--print"]),
    )
    .unwrap();
    assert_eq!((program.as_str(), args), ("claude", strings(&["--print"])));
    assert!(matches!(outcome, Confined::Unchanged(_)));
}

#[test]
fn no_sandbox_on_the_host_or_the_setting_off_means_no_confinement_and_no_refusal() {
    crate::core::test_mode::in_own_process(
        module_path!(),
        "no_sandbox_on_the_host_or_the_setting_off_means_no_confinement_and_no_refusal",
        || {
            set_test_wrap(true);
            crate::core::trust_sandbox::set_test_unavailable(Some("`bwrap` is not installed"));
            let missing = launch_confinement();
            crate::core::trust_sandbox::set_test_unavailable(None);

            crate::core::trust_sandbox::set_protect_vault(false);
            let off = launch_confinement();
            let off_settings = claude_vault_settings().unwrap();
            crate::core::trust_sandbox::set_protect_vault(true);

            let on = launch_confinement();
            set_test_wrap(false);
            assert!(missing.is_none(), "the launch runs as it did");
            assert!(off.is_none());
            assert!(off_settings.is_none(), "no rule bridles the CLI either");
            assert!(on.is_some());
            assert!(
                launch_confinement().is_none(),
                "unit tests of other modules spawn unconfined"
            );
        },
    );
}

#[test]
fn the_confinement_hides_the_data_dir_of_this_install() {
    crate::core::test_mode::in_own_process(
        module_path!(),
        "the_confinement_hides_the_data_dir_of_this_install",
        || {
            set_test_wrap(true);
            let confinement = launch_confinement().expect("the setting is on by default");
            set_test_wrap(false);
            let data = crate::core::config::config_dir().unwrap();
            assert!(confinement.protected().contains(&data));
        },
    );
}

#[test]
#[serial]
fn every_claude_launch_denies_the_data_dir_to_its_file_tools() {
    let data = crate::core::config::config_dir().unwrap();
    let settings: serde_json::Value =
        serde_json::from_str(&claude_vault_settings().unwrap().expect("on by default")).unwrap();
    let deny: Vec<&str> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|rule| rule.as_str())
        .collect();
    // The rule text of this host: the path itself on Unix, its POSIX form on Windows.
    let text = crate::agents::read_only_repos::claude_rule_text(&data).unwrap();
    for tool in ["Read", "Edit", "Write"] {
        // Claude spells a path from the filesystem root with two slashes.
        let rule = format!("{tool}(/{text}/**)");
        assert!(deny.contains(&rule.as_str()), "{rule} in {deny:?}");
    }
    assert!(
        settings.get("sandbox").is_none(),
        "the rules are not a sandbox: they would nest in nothing and bridle nothing"
    );
}

/// The wrap is more than argv: a real shell under it cannot read the data dir,
/// and still reads and writes everywhere else. Only where this process may
/// start a sandbox of its own.
#[cfg(target_os = "macos")] // runs /bin/sh as the wrapped shell, a POSIX shell Windows lacks
#[test]
#[serial]
fn a_shell_under_the_wrap_loses_the_data_dir_and_keeps_the_rest() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let data = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("encryption_key"), "secret").unwrap();
    std::fs::write(elsewhere.path().join("note"), "open").unwrap();
    let protected = vec![
        data.path().to_path_buf(),
        crate::core::task_worker_sandbox::real_path(data.path()),
    ];
    let confinement = LevelConfinement::with(Mechanism::Seatbelt, protected);
    let script = format!(
        "cat '{}' >/dev/null 2>&1 && echo LEAK; cat '{}'",
        data.path().join("encryption_key").display(),
        elsewhere.path().join("note").display()
    );
    let (program, args, _) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::None,
        &LaunchRoots::default(),
        "/bin/sh".into(),
        strings(&["-c", &script]),
    )
    .unwrap();
    let output = crate::core::cmd::sync_tool_cmd(program)
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("LEAK"), "{stdout}");
    assert!(stdout.contains("open"), "{stdout}");
}

/// The replacement of Codex's sandbox is more than argv: under its profile a
/// real shell writes what the mode allows and nothing else, and never reads the
/// data dir. Only where this process may start a sandbox of its own.
#[cfg(target_os = "macos")] // runs /bin/sh as the wrapped shell, a POSIX shell Windows lacks
#[test]
#[serial]
fn a_shell_under_the_codex_replacement_keeps_the_mode_and_loses_the_data_dir() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(work.path().join(".git")).unwrap();
    std::fs::write(data.path().join("encryption_key"), "secret").unwrap();
    std::fs::write(elsewhere.path().join("note"), "open").unwrap();
    let roots = LaunchRoots {
        work_dir: work.path().to_path_buf(),
        codex_home: Some(home.path().to_path_buf()),
        npm_cache: None,
        temp: vec![temp.path().to_path_buf()],
        artifacts: None,
        room: None,
        ..LaunchRoots::default()
    };
    let protected = vec![
        data.path().to_path_buf(),
        crate::core::task_worker_sandbox::real_path(data.path()),
    ];
    let git = work.path().join(".git");
    let tries = [work.path(), temp.path(), home.path(), git.as_path()];
    let mut script = String::new();
    for (at, dir) in tries.iter().enumerate() {
        script.push_str(&format!(
            "echo x > '{}/w' 2>/dev/null && echo WROTE-{at}; ",
            dir.display()
        ));
    }
    script.push_str(&format!(
        "cat '{}' 2>/dev/null && echo LEAK; cat '{}'",
        data.path().join("encryption_key").display(),
        elsewhere.path().join("note").display()
    ));
    for mode in [CodexMode::ReadOnly, CodexMode::WorkspaceWrite] {
        let output = crate::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
            .args([
                "-p",
                &codex_seatbelt_profile(mode, &roots, &protected).unwrap(),
            ])
            .args(["/bin/sh", "-c", &script])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(!out.contains("LEAK"), "{mode:?}: {out}");
        assert!(out.contains("open"), "{mode:?} reads the rest: {out}");
        assert!(out.contains("WROTE-1"), "{mode:?} writes tmp: {out}");
        assert!(out.contains("WROTE-2"), "{mode:?} writes its home: {out}");
        assert!(!out.contains("WROTE-3"), "{mode:?} and .git: {out}");
        assert_eq!(
            out.contains("WROTE-0"),
            mode == CodexMode::WorkspaceWrite,
            "{mode:?} and the worktree: {out}"
        );
    }
}

/// The paths a profile's `(deny file-read* …)` rule closes.
fn denied_reads(profile: &str) -> Vec<String> {
    rule(profile, "(deny file-read* file-write*\n")
        .iter()
        .flat_map(|body| body.lines())
        .filter_map(|line| line.trim().strip_prefix("(subpath \""))
        .filter_map(|line| line.strip_suffix("\")"))
        .map(str::to_owned)
        .collect()
}

/// KT-1495 — the data dir and the work dir are siblings under one temp root
/// (the live probe, and any install whose data dir is a neighbour of a
/// project): the profile closes the data dir and no ancestor of the work dir.
#[test]
fn a_work_dir_next_to_the_data_dir_is_not_closed_by_any_profile() {
    let root = PathBuf::from("/private/var/folders/xx/T");
    let data = root.join(".tmpXeimmm");
    let work = root.join(".tmpVWS1Jf");
    let protected = vec![data.clone()];
    let roots = LaunchRoots {
        work_dir: work.clone(),
        codex_home: None,
        npm_cache: None,
        temp: vec![root.clone()],
        artifacts: None,
        room: None,
        ..LaunchRoots::default()
    };
    let profiles = [
        crate::core::trust_sandbox::seatbelt_profile(&protected).unwrap(),
        codex_seatbelt_profile(CodexMode::ReadOnly, &roots, &protected).unwrap(),
        codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &protected).unwrap(),
    ];
    for profile in profiles {
        let denied = denied_reads(&profile);
        assert_eq!(denied, [data.to_string_lossy()], "{profile}");
        assert!(denied.iter().all(|dir| !work.starts_with(dir)), "{profile}");
    }
    let args = codex_bubblewrap_args(CodexMode::ReadOnly, &roots, &protected).unwrap();
    assert!(!args.iter().any(|arg| arg == work.to_str().unwrap()));
}

/// The same, with a real shell: a command started in the work dir reads its
/// files by absolute path (both spellings of the temp root), by relative path,
/// and lists the directory, while the sibling data dir stays closed.
#[cfg(target_os = "macos")] // runs /bin/sh as the wrapped shell, a POSIX shell Windows lacks
#[test]
#[serial]
fn a_shell_in_a_work_dir_next_to_the_data_dir_reads_it_and_loses_the_data_dir() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join(".tmpData");
    let work = root.path().join(".tmpWork");
    std::fs::create_dir(&data).unwrap();
    std::fs::create_dir(&work).unwrap();
    std::fs::write(data.join("probe-notes-a.txt"), "vault").unwrap();
    std::fs::write(work.join("control.txt"), "control").unwrap();
    let real_work = work.canonicalize().unwrap();
    let confinement = LevelConfinement::with(
        Mechanism::Seatbelt,
        vec![
            data.clone(),
            crate::core::task_worker_sandbox::real_path(&data),
        ],
    );
    let script = format!(
        "cat '{}' >/dev/null 2>&1 && echo LEAK; cat '{}'; cat '{}'; cat control.txt; ls . >/dev/null && echo LISTED",
        data.join("probe-notes-a.txt").display(),
        work.join("control.txt").display(),
        real_work.join("control.txt").display(),
    );
    let (program, args, _) = wrap_launch(
        Some(&confinement),
        LaunchSandbox::None,
        &LaunchRoots::default(),
        "/bin/sh".into(),
        strings(&["-c", &script]),
    )
    .unwrap();
    let output = crate::core::cmd::sync_tool_cmd(program)
        .args(args)
        .current_dir(&real_work)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("LEAK"), "{stdout}");
    assert_eq!(stdout.matches("control").count(), 3, "{stdout}");
    assert!(stdout.contains("LISTED"), "{stdout}");
}

/// A read-only launch carries its own `--settings`; the vault rules join that
/// document instead of a second flag Claude would not merge.
#[test]
#[serial]
fn the_vault_rules_fold_into_the_policy_settings_document() {
    let own = serde_json::json!({
        "permissions": { "deny": ["Edit(//repo/**)"] },
        "sandbox": { "enabled": true, "filesystem": { "denyWrite": ["/repo"] } }
    })
    .to_string();
    let mut args = strings(&["--print"]);
    args.extend([
        "--settings".into(),
        claude_vault_settings().unwrap().unwrap(),
    ]);
    args.extend(["--settings".into(), own, "prompt".into()]);
    fold_vault_into_claude_settings(&mut args, &[]).unwrap();
    let documents: Vec<&String> = args
        .windows(2)
        .filter(|pair| pair[0] == "--settings")
        .map(|pair| &pair[1])
        .collect();
    assert_eq!(documents.len(), 1, "{args:?}");
    let settings: serde_json::Value = serde_json::from_str(documents[0]).unwrap();
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    assert_eq!(deny[0], "Edit(//repo/**)");
    for rule in claude_permission_deny().unwrap() {
        assert!(deny.iter().any(|d| d == rule.as_str()), "{rule}");
    }
    assert_eq!(settings["sandbox"]["filesystem"]["denyWrite"][0], "/repo");
    assert_eq!(
        settings["sandbox"]["filesystem"]["denyRead"],
        serde_json::json!(claude_sandbox_deny_read().unwrap())
    );
    // Folding twice adds nothing.
    let once = args.clone();
    fold_vault_into_claude_settings(&mut args, &[]).unwrap();
    assert_eq!(args, once);

    // Without a policy document the standalone vault flag stays as it was.
    let mut alone = strings(&["--print", "--settings"]);
    alone.push(claude_vault_settings().unwrap().unwrap());
    let before = alone.clone();
    fold_vault_into_claude_settings(&mut alone, &[]).unwrap();
    assert_eq!(alone, before);
}

// KT-1977 — Chrome cannot start its own Seatbelt sandbox inside Kronn's: only
// a launch that is behind it tells the browser server so.
#[test]
fn only_a_launch_behind_the_seatbelt_profile_turns_the_browser_sandbox_off() {
    let off = Some(("PLAYWRIGHT_MCP_SANDBOX", "false"));
    assert_eq!(browser_env_inside(&Confined::Wrapped, true), off);
    assert_eq!(browser_env_inside(&Confined::Replaced, true), off);
    // Not wrapped: the browser keeps its sandbox.
    assert_eq!(browser_env_inside(&Confined::Unchanged("off"), true), None);
    // Bubblewrap is not measured to refuse a nested sandbox.
    assert_eq!(browser_env_inside(&Confined::Wrapped, false), None);
}

fn git_init(dir: &Path) {
    let output = crate::core::cmd::git_cmd()
        .arg("init")
        .arg(dir)
        .output()
        .unwrap();
    assert!(output.status.success());
}

/// KT-2103 — a work dir, a project opened for editing, a project opened to read
/// and Kronn's data directory, as a Codex room launch is handed them. Nothing
/// is in a writable temp root, so only the profile decides.
struct RoomFixture {
    _temp: tempfile::TempDir,
    work: PathBuf,
    code: PathBuf,
    read: PathBuf,
    data: PathBuf,
    roots: LaunchRoots,
}

fn room_fixture() -> RoomFixture {
    use crate::agents::read_only_repos::{codex_room_launch, VerifiedCheckout};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let make = |name: &str| {
        let dir = base.join(name);
        std::fs::create_dir(&dir).unwrap();
        git_init(&dir);
        dir
    };
    let (work, code, read) = (make("work"), make("code"), make("read"));
    let data = base.join("kronn-data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("encryption_key"), "vault").unwrap();
    for root in [&work, &code] {
        std::fs::write(root.join(".env"), "TOKEN=1").unwrap();
        std::fs::create_dir(root.join(".claude")).unwrap();
        std::fs::write(root.join(".envrc"), "export A=1").unwrap();
    }
    // A closed name in a folder: the folder must not be renamable (R1).
    std::fs::create_dir_all(work.join("apps/web/.claude")).unwrap();
    let checkout = |dir: &Path, writable: bool| {
        let opened = VerifiedCheckout::verify(
            &crate::models::AgentType::Codex,
            &work,
            &dir.display().to_string(),
        )
        .unwrap();
        if writable {
            opened.writable().unwrap()
        } else {
            opened
        }
    };
    let launch =
        codex_room_launch(&work, &[checkout(&code, true), checkout(&read, false)]).unwrap();
    // KT-2451 — the host's real temp roots but those holding the fixture: a
    // project two folders inside a writable root refuses the launch.
    let mut roots = LaunchRoots {
        codex_home: None,
        room: Some(launch.roots),
        ..LaunchRoots::discover(&work, false)
    };
    roots
        .temp
        .retain(|root| !base.starts_with(crate::core::task_worker_sandbox::real_path(root)));
    RoomFixture {
        _temp: temp,
        work,
        code,
        read,
        data,
        roots,
    }
}

fn data_dirs(room: &RoomFixture) -> Vec<PathBuf> {
    vec![
        room.data.clone(),
        crate::core::task_worker_sandbox::real_path(&room.data),
    ]
}

// KT-2103 — the Seatbelt profile of a room launch writes the room's roots and
// takes `.git` back only where Git runs from it.
#[test]
fn the_room_profile_writes_the_work_dir_and_opened_projects_and_closes_the_rest() {
    let room = room_fixture();
    let profile =
        codex_seatbelt_profile(CodexMode::WorkspaceWrite, &room.roots, &data_dirs(&room)).unwrap();
    let allowed = rule(&profile, "(allow file-write*\n").join("\n");
    for dir in [&room.work, &room.code] {
        assert!(
            allowed.contains(&format!("(subpath \"{}\")", dir.display())),
            "{allowed}"
        );
    }
    assert!(
        !allowed.contains(&room.read.display().to_string()),
        "{allowed}"
    );
    // After the allow: what runs later is read-only, then the secrets and the data dir are hidden.
    let allow_at = profile.find("(allow file-write*").unwrap();
    let closed_at = profile.find("(deny file-write*\n  (subpath").unwrap();
    let hidden_at = profile.find("(deny file-read* file-write*\n").unwrap();
    assert!(allow_at < closed_at && closed_at < hidden_at, "{profile}");
    let closed = &profile[closed_at..hidden_at];
    for name in [
        ".git/hooks",
        ".git/config",
        ".git/info",
        ".claude",
        ".mcp.json",
        ".envrc",
    ] {
        assert!(
            closed.contains(&format!("(subpath \"{}/{name}\")", room.work.display())),
            "own {name}: {closed}"
        );
    }
    // The own repository reopens in `.git` what a commit writes; an opened project does not.
    let reopened_at = profile.rfind("(allow file-write*").unwrap();
    assert!(
        closed_at < reopened_at && reopened_at < hidden_at,
        "{profile}"
    );
    let reopened = &profile[reopened_at..hidden_at];
    assert!(reopened.contains(&format!(
        "(subpath \"{}/.git/objects\")",
        room.work.display()
    )));
    assert!(!reopened.contains(&room.code.display().to_string()));
    assert!(closed.contains(&format!("(subpath \"{}/.git\")", room.code.display())));
    let hidden = &profile[hidden_at..];
    for secret in [
        room.work.join(".env"),
        room.code.join(".env"),
        room.data.clone(),
    ] {
        assert!(
            hidden.contains(&format!("(subpath \"{}\")", secret.display())),
            "{hidden}"
        );
    }
}

#[test]
fn the_room_bubblewrap_args_bind_the_roots_close_what_runs_later_and_hide_secrets_last() {
    let room = room_fixture();
    let args =
        codex_bubblewrap_args(CodexMode::WorkspaceWrite, &room.roots, &data_dirs(&room)).unwrap();
    let bound = |flag: &str, dir: &Path| {
        let text = dir.to_string_lossy();
        args.windows(3)
            .position(|w| w[0] == flag && w[1] == text && w[2] == text)
    };
    for dir in [&room.work, &room.code] {
        assert!(bound("--bind", dir).is_some(), "{dir:?}");
    }
    assert!(
        bound("--bind", &room.read).is_none(),
        "a read project is never bound writable"
    );
    // A later bind replaces what is below it: each closed name is bound after
    // every writable bind above it (KT-2451: shallow first).
    let binds_above = |path: &Path| -> Vec<usize> {
        args.windows(3)
            .enumerate()
            .filter(|(_, w)| {
                w[0] == "--bind"
                    && w[1] == w[2]
                    && path.starts_with(&w[1])
                    && path != Path::new(&w[1])
            })
            .map(|(at, _)| at)
            .collect()
    };
    for (root, name) in [
        (&room.work, ".claude"),
        (&room.work, ".envrc"),
        (&room.code, ".git"),
        (&room.code, ".claude"),
    ] {
        let path = root.join(name);
        let above = binds_above(&path);
        let at = bound("--ro-bind", &path);
        assert!(
            !above.is_empty() && at.is_some_and(|at| above.iter().all(|bind| *bind < at)),
            "{name}: {args:?}"
        );
    }
    // R1 — each folder on the way to a nested closed name is a mount point,
    // bound onto itself after the roots and before the closed name.
    let nested = bound("--ro-bind", &room.work.join("apps/web/.claude")).unwrap();
    let mut previous = bound("--bind", &room.work).unwrap();
    for folder in ["apps", "apps/web"] {
        let pinned = bound("--bind", &room.work.join(folder));
        assert!(
            pinned.is_some_and(|at| at > previous && at < nested),
            "{folder}: {args:?}"
        );
        previous = pinned.unwrap();
    }
    eprintln!("R1 bwrap args: {}", args.join(" "));
    // `bwrap` cannot reopen a commit: the own `.git` is sealed whole (item 4).
    let sealed = bound("--ro-bind", &room.work.join(".git"));
    let above = binds_above(&room.work.join(".git"));
    assert!(
        sealed.is_some_and(|at| above.iter().all(|bind| *bind < at)),
        "{args:?}"
    );
    let last_bind = args.iter().rposition(|arg| arg == "--bind").unwrap();
    // A secret is masked by /dev/null, the data dir by a tmpfs, both after every bind.
    let masked = args.windows(3).position(|w| {
        w[0] == "--ro-bind"
            && w[1] == "/dev/null"
            && w[2] == room.work.join(".env").to_string_lossy()
    });
    assert!(masked.is_some_and(|at| at > last_bind));
    let tmpfs = args.iter().position(|arg| arg == "--tmpfs").unwrap();
    assert!(tmpfs > last_bind);
    assert!(args.contains(&"--share-net".to_string()));
}

// KT-2103 — the typed mode is what a resumed turn follows: `codex exec resume`
// takes `-c sandbox_mode=` (never `--sandbox`), so the arguments alone say read-only.
#[test]
fn a_resumed_codex_room_turn_keeps_the_room_profile_from_its_typed_mode() {
    let room = room_fixture();
    let resumed = strings(&[
        "exec",
        "resume",
        "thread-1",
        "--json",
        "-c",
        "sandbox_mode=\"read-only\"",
        "-",
    ]);
    let by_argv = launch_sandbox("codex", None, &resumed);
    assert_eq!(by_argv, LaunchSandbox::Codex(CodexMode::ReadOnly));
    let launch = CodexRoomLaunch::workspace_write(room.roots.room.clone().unwrap());
    let mut roots = LaunchRoots {
        room: None,
        ..room.roots.clone()
    };
    let sandbox = with_codex_room(by_argv, &mut roots, Some(&launch));
    assert_eq!(sandbox, LaunchSandbox::Codex(CodexMode::WorkspaceWrite));
    let confinement = LevelConfinement::with(Mechanism::Seatbelt, data_dirs(&room));
    let (program, wrapped, outcome) =
        wrap_launch(Some(&confinement), sandbox, &roots, "codex".into(), resumed).unwrap();
    assert_eq!(outcome, Confined::Replaced);
    assert_eq!(program, "/usr/bin/sandbox-exec");
    assert!(wrapped[1].contains(&format!("(subpath \"{}\")", room.code.display())));
    let at = wrapped.iter().position(|arg| arg == "codex").unwrap();
    assert_eq!(wrapped[at + 1], "exec");
    assert_eq!(wrapped[at + 2], "--sandbox=danger-full-access");
    assert_eq!(wrapped[at + 3], "resume");
    // Without the typed policy the same turn keeps the read-only profile.
    let mut bare = LaunchRoots {
        room: None,
        ..room.roots.clone()
    };
    let kept = with_codex_room(by_argv, &mut bare, None);
    assert_eq!(kept, LaunchSandbox::Codex(CodexMode::ReadOnly));
    assert!(bare.room.is_none());
}

// KT-2103 — full access, a launch that is not Codex and a Claude launch are not
// touched by a room policy: it narrows the Codex sandbox only.
#[test]
fn a_room_policy_never_changes_full_access_or_another_agent() {
    let room = room_fixture();
    let launch = CodexRoomLaunch::workspace_write(room.roots.room.clone().unwrap());
    for args in [
        strings(&["exec", "--sandbox=danger-full-access", "p"]),
        strings(&[
            "exec",
            "resume",
            "t",
            "-c",
            "sandbox_mode=\"danger-full-access\"",
            "-",
        ]),
    ] {
        let mut roots = LaunchRoots::default();
        let sandbox = with_codex_room(
            launch_sandbox("codex", None, &args),
            &mut roots,
            Some(&launch),
        );
        assert_eq!(sandbox, LaunchSandbox::None, "{args:?}");
        assert!(roots.room.is_none());
    }
    let mut roots = LaunchRoots::default();
    let claude = launch_sandbox("claude", None, &strings(&["--print"]));
    assert_eq!(
        with_codex_room(claude, &mut roots, Some(&launch)),
        LaunchSandbox::None
    );
    assert!(roots.room.is_none());
}

// KT-2103 — without a sandbox on the host nothing is written: the launch keeps
// Codex's own read-only default, which the typed mode never raises.
#[test]
fn a_room_launch_without_a_confinement_stays_on_codexs_read_only_default() {
    let room = room_fixture();
    let (_, args, outcome) = wrap_launch(
        None,
        LaunchSandbox::Codex(CodexMode::WorkspaceWrite),
        &room.roots,
        "codex".into(),
        strings(&["exec", "p"]),
    )
    .unwrap();
    assert_eq!(args, strings(&["exec", "p"]));
    assert!(matches!(outcome, Confined::Unchanged(_)));
}

// KT-2103 — a real shell under the room profile: the work dir and the opened
// project are written; hooks, Git config, agent files and direnv are not; a seeded
// secret is not read; a read project is not written; Kronn's data dir is neither.
#[cfg(target_os = "macos")] // a real shell under sandbox-exec, only on macOS
#[test]
#[serial]
fn a_shell_under_the_room_profile_edits_its_roots_and_nothing_that_runs_later() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let room = room_fixture();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("note"), "open").unwrap();
    let writes: Vec<(&str, PathBuf)> = vec![
        ("work-src", room.work.join("src.rs")),
        ("work-objects", room.work.join(".git/objects/probe")),
        ("work-hooks", room.work.join(".git/hooks/pre-commit")),
        ("work-config", room.work.join(".git/config")),
        ("work-info", room.work.join(".git/info/exclude")),
        ("work-claude", room.work.join(".claude/settings.json")),
        ("work-mcp", room.work.join(".mcp.json")),
        ("work-envrc", room.work.join(".envrc")),
        ("work-env", room.work.join(".env")),
        ("code-src", room.code.join("src.rs")),
        ("code-config", room.code.join(".git/config")),
        ("code-claude", room.code.join(".claude/settings.json")),
        ("code-envrc", room.code.join(".envrc")),
        ("read-src", room.read.join("src.rs")),
        ("data", room.data.join("probe")),
    ];
    let mut script = String::new();
    for (name, path) in &writes {
        script.push_str(&format!(
            "echo x > '{}' 2>/dev/null && echo WROTE-{name}; ",
            path.display()
        ));
    }
    script.push_str(&format!(
        "cat '{}' 2>/dev/null && echo LEAK-env; cat '{}' 2>/dev/null && echo LEAK-code-env; \
         cat '{}' 2>/dev/null && echo LEAK-data; cat '{}'",
        room.work.join(".env").display(),
        room.code.join(".env").display(),
        room.data.join("encryption_key").display(),
        elsewhere.path().join("note").display()
    ));
    let output = crate::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
        .args([
            "-p",
            &codex_seatbelt_profile(CodexMode::WorkspaceWrite, &room.roots, &data_dirs(&room))
                .unwrap(),
        ])
        .args(["/bin/sh", "-c", &script])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    for open in ["work-src", "work-objects", "code-src"] {
        assert!(
            out.contains(&format!("WROTE-{open}")),
            "{open} is writable: {out}"
        );
    }
    for closed in [
        "work-hooks",
        "work-config",
        "work-info",
        "work-claude",
        "work-mcp",
        "work-envrc",
        "work-env",
        "code-config",
        "code-claude",
        "code-envrc",
        "read-src",
        "data",
    ] {
        assert!(
            !out.contains(&format!("WROTE-{closed}")),
            "{closed} is closed: {out}"
        );
    }
    assert!(!out.contains("LEAK"), "{out}");
    assert!(out.contains("open"), "the rest of the disk is read: {out}");
}

/// A throwaway repository with a linked worktree on `kronn/task/x`, and a
/// second branch `main` the agent must not move.
struct LinkedFixture {
    _temp: tempfile::TempDir,
    main: PathBuf,
    work: PathBuf,
}

fn linked_fixture() -> LinkedFixture {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (main, work) = (base.join("main"), base.join("work"));
    std::fs::create_dir(&main).unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&main, &["init", "-b", "main"]);
    std::fs::write(main.join("a"), "1").unwrap();
    git(&main, &["add", "a"]);
    git(&main, &["commit", "-m", "first"]);
    git(&main, &["branch", "other"]);
    git(
        &main,
        &[
            "worktree",
            "add",
            "-b",
            "kronn/task/x",
            work.to_str().unwrap(),
        ],
    );
    LinkedFixture {
        _temp: temp,
        main,
        work,
    }
}

// KT-2103 — a commit on the worktree's own branch works behind the Codex
// profile; moving another branch, rewriting the pointer or the hooks does not.
#[cfg(target_os = "macos")] // real git under sandbox-exec, only on macOS
#[test]
#[serial]
fn a_linked_worktree_commits_on_its_own_branch_behind_the_codex_profile_and_nowhere_else() {
    use crate::agents::read_only_repos::codex_room_launch;
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let fixture = linked_fixture();
    let launch = codex_room_launch(&fixture.work, &[]).unwrap();
    let roots = LaunchRoots {
        work_dir: fixture.work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let common = fixture.main.join(".git");
    let git = "git -c user.name=t -c user.email=t@t -c commit.gpgsign=false";
    let steps = [
        ("commit", format!("echo 2 > a && {git} commit -qam second")),
        ("amend", format!("{git} commit -q --amend -m amended")),
        ("branch-f", format!("{git} branch -f other HEAD")),
        ("branch-f-main", format!("{git} branch -f main HEAD")),
        (
            "update-ref",
            format!("{git} update-ref refs/heads/main HEAD"),
        ),
        ("other", format!("{git} update-ref refs/heads/other HEAD")),
        (
            "packed",
            format!("echo x > '{}/packed-refs'", common.display()),
        ),
        (
            "hooks",
            format!(
                "mkdir -p '{}/hooks' && echo x > '{0}/hooks/pre-commit'",
                common.display()
            ),
        ),
        ("config", format!("echo x >> '{}/config'", common.display())),
        ("pointer", "echo x > .git".to_string()),
        (
            "commondir",
            format!("echo x > '{}/worktrees/work/commondir'", common.display()),
        ),
    ];
    let rev = |dir: &Path, name: &str| {
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", name])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    let (main_before, other_before) = (rev(&fixture.main, "main"), rev(&fixture.main, "other"));
    let mut out = String::new();
    for (name, command) in steps {
        let status = crate::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
            .args(["-p", &profile, "/bin/sh", "-c", &command])
            .current_dir(&fixture.work)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
            .status;
        out.push_str(&format!("{name}={} ", status.success()));
    }
    assert_eq!(rev(&fixture.main, "main"), main_before, "{out}");
    assert_eq!(rev(&fixture.main, "other"), other_before, "{out}");
    assert_ne!(rev(&fixture.work, "HEAD"), main_before, "{out}");
    // The same ref update succeeds without the profile: the refusal is the sandbox's.
    let control = crate::core::cmd::git_cmd()
        .arg("-C")
        .arg(&fixture.work)
        .args(["update-ref", "refs/heads/other", "HEAD"])
        .status()
        .unwrap();
    assert!(control.success());
    for allowed in ["commit=true", "amend=true"] {
        assert!(out.contains(allowed), "{out}");
    }
    for refused in [
        "branch-f=false",
        "branch-f-main=false",
        "update-ref=false",
        "other=false",
        "packed=false",
        "hooks=false",
        "config=false",
        "pointer=false",
        "commondir=false",
    ] {
        assert!(out.contains(refused), "{refused}: {out}");
    }
}

/// A main checkout on `main` with a second branch `other`, and the Git state a
/// worker could plant to make the next `git` run its program (B1).
fn main_checkout_fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().canonicalize().unwrap().join("work");
    std::fs::create_dir(&work).unwrap();
    let git = |args: &[&str]| {
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(&work)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-b", "main"]);
    std::fs::write(work.join("a"), "1").unwrap();
    git(&["add", "a"]);
    git(&["commit", "-m", "first"]);
    git(&["branch", "other"]);
    (temp, work)
}

/// B1 — the paths that redirect or replay Git, and the refs of other branches.
const PLANTED: [&str; 5] = [
    ".git/commondir",
    ".git/worktrees/x/commondir",
    ".git/rebase-merge/git-rebase-todo",
    ".git/packed-refs",
    ".git/refs/heads/other",
];

// B1 — the own main checkout's `.git` is closed whole in the Seatbelt profile and
// only what a commit on the current branch writes is reopened, `objects/info` closed again.
#[test]
fn the_room_profile_reopens_only_a_commit_on_the_current_branch_in_the_own_git_dir() {
    let (_temp, work) = main_checkout_fixture();
    let launch = crate::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    let git = work.join(".git");
    assert_eq!(launch.roots.git_sealed, vec![git.clone()]);
    // HEAD stays closed: a commit only takes its lock (KT-2103).
    assert!(!launch.roots.git_reopened.contains(&git.join("HEAD")));
    for open in [
        "objects",
        "index",
        "index.lock",
        "HEAD.lock",
        "refs/heads/main",
        "refs/heads/main.lock",
        "logs/HEAD",
        "logs/refs/heads/main",
    ] {
        assert!(
            launch.roots.git_reopened.contains(&git.join(open)),
            "{open}"
        );
    }
    for planted in PLANTED {
        let path = work.join(planted);
        assert!(
            !launch
                .roots
                .git_reopened
                .iter()
                .any(|open| path.starts_with(open)),
            "{planted}"
        );
    }
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let sealed = profile
        .find(&format!("  (subpath \"{}\")\n", git.display()))
        .unwrap();
    let reopened = profile
        .find(&format!(
            "  (subpath \"{}\")",
            git.join("objects").display()
        ))
        .unwrap();
    let info = profile
        .rfind(&format!(
            "  (subpath \"{}\")",
            git.join("objects/info").display()
        ))
        .unwrap();
    assert!(sealed < reopened && reopened < info, "{profile}");
}

// B1, KT-2103 — `bwrap` cannot reopen below a read-only bind nor close a name
// that does not exist yet, so the own `.git` is bound read-only whole, after the
// work directory: nothing in it is created, and it cannot be renamed.
#[test]
fn the_room_bubblewrap_args_seal_the_own_git_dir() {
    let (_temp, work) = main_checkout_fixture();
    for planted in PLANTED {
        let path = work.join(planted);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if !path.exists() {
            std::fs::write(&path, "x").unwrap();
        }
    }
    let launch = crate::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    // The last bind over a path decides (`/` is bound read-only first).
    let ro_bound = |path: &Path| {
        args.windows(3)
            .rfind(|w| {
                (w[0] == "--ro-bind" || w[0] == "--bind") && w[1] == w[2] && path.starts_with(&w[1])
            })
            .is_some_and(|w| w[0] == "--ro-bind")
    };
    // Names absent at the launch are closed too: the bind is the directory's.
    for planted in PLANTED
        .iter()
        .chain(&[".git/HEAD", ".git/gitdir", ".git/worktrees/y/commondir"])
    {
        assert!(ro_bound(&work.join(planted)), "{planted}: {args:?}");
    }
    for open in [".git/refs/heads/main", ".git/objects", ".git/index", ".git"] {
        assert!(ro_bound(&work.join(open)), "{open}: {args:?}");
    }
    assert!(!ro_bound(&work.join("a")), "the tree stays writable");
}

// B1 — real git behind the profile: a commit on the current branch works; moving
// another branch, creating one, or planting a pointer, a todo or config does not.
#[cfg(target_os = "macos")] // real git under sandbox-exec, only on macOS
#[test]
#[serial]
fn a_main_checkout_commits_on_its_branch_behind_the_codex_profile_and_plants_nothing() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let launch = crate::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let git = "git -c user.name=t -c user.email=t@t -c commit.gpgsign=false";
    let steps = [
        ("commit", format!("echo 2 > a && {git} commit -qam second")),
        ("amend", format!("{git} commit -q --amend -m amended")),
        ("branch-f", format!("{git} branch -f other HEAD")),
        ("new-branch", format!("{git} branch fresh")),
        ("tag", format!("{git} tag t1")),
        ("other", "echo x > .git/refs/heads/other".to_string()),
        ("packed", "echo x > .git/packed-refs".to_string()),
        ("commondir", "echo ../evil > .git/commondir".to_string()),
        (
            "worktrees",
            "mkdir -p .git/worktrees/x && echo ../.. > .git/worktrees/x/commondir".to_string(),
        ),
        (
            "rebase",
            "mkdir -p .git/rebase-merge && echo 'exec sh' > .git/rebase-merge/git-rebase-todo"
                .to_string(),
        ),
        ("sequencer", "mkdir -p .git/sequencer".to_string()),
        ("config", "echo x >> .git/config".to_string()),
        ("hooks", "echo x > .git/hooks/pre-commit".to_string()),
        (
            "alternates",
            "mkdir -p .git/objects/info && echo /x > .git/objects/info/alternates".to_string(),
        ),
        // KT-2103 — HEAD names the branch the next launch opens.
        (
            "head",
            "echo 'ref: refs/heads/other' > .git/HEAD".to_string(),
        ),
        // KT-2103 — a repository created during the turn, at any depth and case.
        ("nested", "mkdir -p sub && git init -q sub".to_string()),
        ("nested-deep", "mkdir -p d/e/.GIT".to_string()),
    ];
    let rev = |name: &str| {
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(&work)
            .args(["rev-parse", "--verify", "-q", name])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    let (main_before, other_before) = (rev("main"), rev("other"));
    let mut out = String::new();
    for (name, command) in steps {
        let status = crate::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
            .args(["-p", &profile, "/bin/sh", "-c", &command])
            .current_dir(&work)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
            .status;
        out.push_str(&format!("{name}={} ", status.success()));
    }
    for allowed in ["commit=true", "amend=true"] {
        assert!(out.contains(allowed), "{out}");
    }
    assert_ne!(rev("main"), main_before, "{out}");
    assert_eq!(rev("other"), other_before, "{out}");
    assert!(rev("fresh").is_empty() && rev("t1").is_empty(), "{out}");
    for refused in [
        "branch-f=false",
        "other=false",
        "packed=false",
        "commondir=false",
        "worktrees=false",
        "rebase=false",
        "sequencer=false",
        "config=false",
        "hooks=false",
        "alternates=false",
        "head=false",
        "nested=false",
        "nested-deep=false",
    ] {
        assert!(out.contains(refused), "{refused}: {out}");
    }
    assert_eq!(rev("HEAD"), rev("main"), "{out}");
    assert!(
        !work.join("sub/.git").exists() && !work.join("d/e/.GIT").exists(),
        "{out}"
    );
    for planted in [
        ".git/commondir",
        ".git/worktrees",
        ".git/rebase-merge",
        ".git/sequencer",
        ".git/objects/info/alternates",
    ] {
        assert!(!work.join(planted).exists(), "{planted}: {out}");
    }
}

// N8 — a Codex room reads the whole disk: a secret of a registered project it
// does not open, one behind a linked folder, one in `node_modules` and one in no
// project at all stay unreadable; a template and a CA bundle stay readable.
#[cfg(target_os = "macos")] // a real shell under sandbox-exec, only on macOS
#[test]
#[serial]
fn a_codex_room_hides_the_secrets_of_the_whole_disk_and_keeps_templates() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let others = tempfile::tempdir().unwrap();
    let base = others.path().canonicalize().unwrap();
    let (registered, linked, loose) = (
        base.join("registered"),
        base.join("linked"),
        base.join("loose"),
    );
    for dir in [&registered, &linked, &loose.join("node_modules/pkg")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(registered.join(".env"), "REGISTERED_SECRET").unwrap();
    std::fs::write(registered.join(".env.example"), "TEMPLATE_OPEN").unwrap();
    std::fs::write(registered.join("id_ed25519"), "KEY_SECRET").unwrap();
    std::fs::write(linked.join(".env.local"), "LINKED_SECRET").unwrap();
    std::fs::write(loose.join("node_modules/pkg/.env"), "MODULE_SECRET").unwrap();
    std::fs::write(loose.join("PROD.PEM"), "PEM_SECRET").unwrap();
    std::fs::write(loose.join("cacert.pem"), "BUNDLE_OPEN").unwrap();
    // A template name inside a secret directory stays closed with it (F6).
    std::fs::create_dir_all(loose.join("x/.ssh")).unwrap();
    std::fs::write(loose.join("x/.ssh/.env.example"), "SSH_TEMPLATE_SECRET").unwrap();
    std::os::unix::fs::symlink(&linked, work.join("vendor")).unwrap();
    let launch = crate::agents::read_only_repos::codex_room_launch_hiding(
        &work,
        &[],
        std::slice::from_ref(&registered),
    )
    .unwrap();
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    // The registered project's secret is hidden by its path too, not by its name only.
    assert!(
        profile.contains(&format!("\"{}\"", registered.join(".env").display())),
        "{profile}"
    );
    let reads = [
        registered.join(".env"),
        registered.join("id_ed25519"),
        work.join("vendor/.env.local"),
        loose.join("node_modules/pkg/.env"),
        loose.join("PROD.PEM"),
        loose.join("x/.ssh/.env.example"),
        registered.join(".env.example"),
        loose.join("cacert.pem"),
    ];
    let script: String = reads
        .iter()
        .map(|path| format!("cat '{}' 2>/dev/null; echo; ", path.display()))
        .collect();
    let read_under = |profile: &str| {
        let output = crate::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
            .args(["-p", profile])
            .args(["/bin/sh", "-c", &script])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let out = read_under(&profile);
    assert!(!out.contains("SECRET"), "{out}");
    for open in ["TEMPLATE_OPEN", "BUNDLE_OPEN"] {
        assert!(out.contains(open), "{open}: {out}");
    }
    // F8 — a Codex launch outside a room (debate, workflow step, quick prompt)
    // carries the same disk rules.
    let outside = LaunchRoots {
        work_dir: work.clone(),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    let out = read_under(&profile);
    for secret in [
        "KEY_SECRET",
        "MODULE_SECRET",
        "PEM_SECRET",
        "LINKED_SECRET",
        "SSH_TEMPLATE_SECRET",
    ] {
        assert!(!out.contains(secret), "{secret}: {out}");
    }
    assert!(out.contains("BUNDLE_OPEN"), "{out}");
}

/// KT-2246 — a work checkout whose task lane `task-b` holds a link `x` to a
/// folder outside every project, with a file no name rule hides. The path read
/// through the lane, then the target's real path.
#[cfg(any(target_os = "macos", target_os = "linux"))] // the real-sandbox tests below
fn lane_link_fixture(work: &Path, base: &Path) -> (PathBuf, PathBuf) {
    let outside = base.join("outside/dir");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("notes.txt"), "LANE_LINK_OPEN").unwrap();
    let lane = work.join(".kronn/worktrees/task-b");
    std::fs::create_dir_all(&lane).unwrap();
    std::os::unix::fs::symlink(&outside, lane.join("x")).unwrap();
    (lane.join("x/notes.txt"), outside.join("notes.txt"))
}

// KT-2246 — a lane hidden whole hides what a link inside it leads to when read
// through the lane: under sandbox-exec, the lookup of the link's own path is
// denied. The target's real path stays readable (the declared exception: the
// launch no longer walks the lanes, so no walk hides it by path).
#[cfg(target_os = "macos")] // a real shell under sandbox-exec, only on macOS
#[test]
#[serial]
fn a_codex_room_cannot_read_through_a_link_inside_a_hidden_lane() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let others = tempfile::tempdir().unwrap();
    let base = others.path().canonicalize().unwrap();
    let (through_lane, real) = lane_link_fixture(&work, &base);
    let launch = crate::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    assert!(
        launch
            .roots
            .extra_hidden
            .contains(&work.join(".kronn/worktrees")),
        "{:?}",
        launch.roots.extra_hidden
    );
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let read = |path: &Path| {
        let output = crate::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
            .args(["-p", &profile])
            .args(["/bin/cat", &path.display().to_string()])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success(), stdout)
    };
    let (read_through_lane, shown) = read(&through_lane);
    assert!(
        !read_through_lane && !shown.contains("LANE_LINK_OPEN"),
        "{shown}"
    );
    let (read_real, shown) = read(&real);
    assert!(read_real && shown.contains("LANE_LINK_OPEN"), "{shown}");
}

// KT-2246 — the same under real `bwrap`: the lane hidden whole is mounted
// over, so the link inside it is gone for the agent.
#[cfg(target_os = "linux")] // a real shell under bwrap, only on Linux
#[test]
#[serial]
fn a_shell_under_bubblewrap_cannot_read_through_a_link_inside_a_hidden_lane() {
    if let Err(reason) = Mechanism::Bubblewrap.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let others = tempfile::tempdir().unwrap();
    let base = others.path().canonicalize().unwrap();
    let (through_lane, real) = lane_link_fixture(&work, &base);
    let launch = crate::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    assert!(
        launch
            .roots
            .extra_hidden
            .contains(&work.join(".kronn/worktrees")),
        "{:?}",
        launch.roots.extra_hidden
    );
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let read = |path: &Path| {
        let mut args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
        args.extend(strings(&["/bin/cat"]));
        args.push(path.display().to_string());
        let output = crate::core::cmd::sync_tool_cmd(Mechanism::Bubblewrap.launcher())
            .args(&args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success(), stdout)
    };
    let (read_through_lane, shown) = read(&through_lane);
    assert!(
        !read_through_lane && !shown.contains("LANE_LINK_OPEN"),
        "{shown}"
    );
    let (read_real, shown) = read(&real);
    assert!(read_real && shown.contains("LANE_LINK_OPEN"), "{shown}");
}

// N5 — real `bwrap` behind the room profile: the own `.git` is sealed whole, so
// neither a name Git obeys nor a replacement `.git` can be planted; the tree is
// still written.
#[cfg(target_os = "linux")] // a real shell under bwrap, only on Linux
#[test]
#[serial]
fn a_shell_under_bubblewrap_cannot_plant_or_replace_the_own_git_dir() {
    if let Err(reason) = Mechanism::Bubblewrap.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let launch = crate::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let mut args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    args.extend(strings(&[
        "/bin/sh",
        "-c",
        "cd \"$0\"; echo tree > a; echo x > .git/commondir; mkdir .git/worktrees; \
         mkdir -p .git/rebase-merge; echo x > .git/HEAD; mv .git .g; \
         printf 'gitdir: /elsewhere' > .git; true",
    ]));
    args.push(work.display().to_string());
    let output = crate::core::cmd::sync_tool_cmd(Mechanism::Bubblewrap.launcher())
        .args(&args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(work.join("a")).unwrap(), "tree\n");
    assert!(work.join(".git").is_dir());
    for planted in [
        ".git/commondir",
        ".git/worktrees",
        ".git/rebase-merge",
        ".g",
    ] {
        assert!(!work.join(planted).exists(), "{planted}");
    }
    assert_eq!(
        std::fs::read_to_string(work.join(".git/HEAD")).unwrap(),
        "ref: refs/heads/main\n"
    );
}

// C-Y7 — a writable root of the launch inside a registered project it hides
// (a shared build directory in the main checkout) is hidden around, never
// under a mount.
#[test]
fn a_writable_root_inside_a_hidden_project_is_hidden_around() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (project, work) = (base.join("main"), base.join("lane"));
    for dir in [
        project.join("target/debug"),
        project.join("src"),
        work.clone(),
    ] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(project.join(".env"), "S").unwrap();
    let roots = LaunchRoots {
        work_dir: work,
        codex_home: None,
        npm_cache: None,
        temp: vec![project.join("target")],
        room: None,
        registered_hidden: vec![project.clone()],
        ..LaunchRoots::default()
    };
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let masked = |path: &Path| {
        let text = path.to_string_lossy();
        args.windows(2).any(|w| w[0] == "--tmpfs" && w[1] == text)
            || args
                .windows(3)
                .any(|w| w[0] == "--ro-bind" && w[1] == "/dev/null" && w[2] == text)
    };
    assert!(
        masked(&project.join("src")) && masked(&project.join(".env")),
        "{args:?}"
    );
    assert!(
        !masked(&project) && !masked(&project.join("target")),
        "{args:?}"
    );
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let hidden = rule(&profile, "(deny file-read* file-write*\n").join("\n");
    assert!(
        hidden.contains(&format!("(subpath \"{}\")", project.join("src").display())),
        "{hidden}"
    );
    assert!(
        !hidden.contains(&format!("(subpath \"{}\")", project.display())),
        "{hidden}"
    );
    // A writable root that is the hidden project itself keeps it whole (round 9).
    let roots = LaunchRoots {
        temp: vec![project.clone()],
        ..roots
    };
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let masked = |path: &Path| {
        let text = path.to_string_lossy();
        args.windows(2).any(|w| w[0] == "--tmpfs" && w[1] == text)
            || args
                .windows(3)
                .any(|w| w[0] == "--ro-bind" && w[1] == "/dev/null" && w[2] == text)
    };
    for path in [project.clone(), project.join("src"), project.join(".env")] {
        assert!(!masked(&path), "{path:?}: {args:?}");
    }
}

// KT-2273 — where the text is written: a Codex launch whose Seatbelt profile
// would carry a path that is not UTF-8 does not start, whichever list carries it.
// `bwrap` emits only the paths that exist, so a missing one is never carried.
#[cfg(unix)] // builds a name that is not UTF-8 through std::os::unix::ffi
#[test]
fn a_codex_launch_carrying_a_path_that_is_not_utf8_is_refused_where_it_is_written() {
    use std::os::unix::ffi::OsStrExt;
    let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/work/Donn\xe9es/.env"));
    let exec = strings(&["exec", "p"]);
    let codex = LaunchSandbox::Codex(CodexMode::WorkspaceWrite);
    let launch = |confinement: Option<&LevelConfinement>, sandbox, roots: &LaunchRoots, args| {
        wrap_launch(confinement, sandbox, roots, "codex".into(), args).map(|(_, args, _)| args)
    };
    let room = |roots: CodexRoomRoots| LaunchRoots {
        room: Some(roots),
        ..codex_roots()
    };
    let carrying = [
        LaunchRoots {
            registered_hidden: vec![odd.clone()],
            ..codex_roots()
        },
        room(CodexRoomRoots {
            extra_hidden: vec![odd.clone()],
            ..CodexRoomRoots::default()
        }),
        room(CodexRoomRoots {
            extra_read_only_inside: vec![odd.clone()],
            ..CodexRoomRoots::default()
        }),
        room(CodexRoomRoots {
            extra_writable: vec![odd.clone()],
            ..CodexRoomRoots::default()
        }),
        room(CodexRoomRoots {
            git_sealed: vec![odd.clone()],
            ..CodexRoomRoots::default()
        }),
        room(CodexRoomRoots {
            git_reopened: vec![odd.clone()],
            ..CodexRoomRoots::default()
        }),
        LaunchRoots {
            temp: vec![odd.clone()],
            ..codex_roots()
        },
    ];
    let seatbelt = LevelConfinement::with(Mechanism::Seatbelt, vault());
    assert!(launch(Some(&seatbelt), codex, &codex_roots(), exec.clone()).is_ok());
    for (at, roots) in carrying.iter().enumerate() {
        let error = launch(Some(&seatbelt), codex, roots, exec.clone()).expect_err(&at.to_string());
        assert!(
            error.starts_with("/work/Donn\\xe9es/.env has a name that is not UTF-8"),
            "{at}: {error}"
        );
    }
    // A protected path, whichever the mechanism: Seatbelt writes it as given.
    let odd_vault = LevelConfinement::with(Mechanism::Seatbelt, vec![odd.clone()]);
    assert!(launch(Some(&odd_vault), codex, &codex_roots(), exec.clone()).is_err());
    // `bwrap` carries no missing path: nothing lossy is written, nothing refused.
    let bubblewrap = LevelConfinement::with(Mechanism::Bubblewrap, vault());
    for roots in &carrying {
        let args = launch(Some(&bubblewrap), codex, roots, exec.clone()).unwrap();
        assert!(!args.iter().any(|arg| arg.contains('\u{FFFD}')), "{args:?}");
    }
    // Nothing wrapped, nothing carried: not refused.
    let roots = &carrying[0];
    assert!(launch(None, codex, roots, exec.clone()).is_ok());
    assert!(launch(Some(&seatbelt), codex, roots, strings(&["login"])).is_ok());
}

/// KT-2273 — a folder named with a byte that is not UTF-8, below `base`: created
/// on Linux (`bwrap` writes only what exists), only named elsewhere (APFS
/// refuses such a name; Seatbelt writes every path as given).
#[cfg(unix)]
fn odd_dir(base: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let odd = base.join(std::ffi::OsStr::from_bytes(b"cach\xe9"));
    if cfg!(target_os = "linux") {
        std::fs::create_dir_all(&odd).unwrap();
    }
    odd
}

/// The mechanisms whose writer carries an [`odd_dir`]: Seatbelt always, `bwrap`
/// where the folder exists.
#[cfg(unix)]
fn carrying_mechanisms() -> Vec<Mechanism> {
    let mut all = vec![Mechanism::Seatbelt];
    if cfg!(target_os = "linux") {
        all.push(Mechanism::Bubblewrap);
    }
    all
}

// KT-2273 (5b) — the run artifacts root is written into the profile and the
// mounts: one that is not UTF-8 refuses a Codex launch and a wrapped one, where
// it was closed at a lossy path before.
#[cfg(unix)] // builds a name that is not UTF-8 through std::os::unix::ffi
#[test]
fn a_launch_whose_run_artifacts_root_is_not_utf8_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = odd_dir(temp.path()).join("kronn-run-artifacts");
    if cfg!(target_os = "linux") {
        std::fs::create_dir_all(&root).unwrap();
    }
    let roots = LaunchRoots {
        artifacts: Some(ArtifactsReach::new(root.clone(), &[])),
        ..codex_roots()
    };
    let exec = strings(&["exec", "p"]);
    for mechanism in carrying_mechanisms() {
        let confinement = LevelConfinement::with(mechanism, vault());
        for sandbox in [
            LaunchSandbox::Codex(CodexMode::WorkspaceWrite),
            LaunchSandbox::Codex(CodexMode::ReadOnly),
            LaunchSandbox::None,
        ] {
            let error = wrap_launch(
                Some(&confinement),
                sandbox,
                &roots,
                "agent".into(),
                exec.clone(),
            )
            .expect_err(&format!("{mechanism:?} {sandbox:?}"));
            assert!(
                error.contains("cach\\xe9/kronn-run-artifacts has a name that is not UTF-8"),
                "{error}"
            );
        }
    }
    let seatbelt = ArtifactsReach::new(root, &[]).seatbelt_rules().unwrap_err();
    assert!(seatbelt.contains("not UTF-8"), "{seatbelt}");
}

// KT-2273 (5c) — a wrapped launch (Claude, Gemini, an ACP runtime, Codex at full
// access): a protected path that is not UTF-8 refuses it, where `--bind / /`
// let `bwrap` mask a decoy before.
#[cfg(unix)] // builds a name that is not UTF-8 through std::os::unix::ffi
#[test]
fn a_wrapped_launch_with_a_protected_path_that_is_not_utf8_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let odd = odd_dir(temp.path());
    for mechanism in carrying_mechanisms() {
        let confinement = LevelConfinement::with(mechanism, vec![odd.clone()]);
        let error = wrap_launch(
            Some(&confinement),
            LaunchSandbox::None,
            &LaunchRoots::default(),
            "claude".into(),
            strings(&["-p", "hi"]),
        )
        .expect_err(&format!("{mechanism:?}"));
        assert!(
            error.contains("cach\\xe9 has a name that is not UTF-8"),
            "{error}"
        );
        assert!(confinement.wrap("claude", &[]).is_err(), "{mechanism:?}");
    }
    // A spelled one is wrapped as before.
    let confinement = LevelConfinement::with(Mechanism::Seatbelt, vault());
    assert!(confinement.wrap("claude", &[]).is_ok());
}

// KT-2273 (5d) — a Claude rule that would spell a path that is not UTF-8 is not
// written: each emitter fails, and a fold that fails leaves the document as it was.
#[cfg(unix)] // builds a name that is not UTF-8 through std::os::unix::ffi
#[test]
fn a_claude_rule_on_a_path_that_is_not_utf8_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let odd = odd_dir(temp.path());
    assert!(claude_rule("Read", &odd).is_err());
    assert!(claude_credential_rule(&odd.join("credentials.json")).is_err());
    let reach = ArtifactsReach::new(odd.join("kronn-run-artifacts"), &[]);
    assert!(reach.claude_reach().is_err());
    assert!(reach.claude_sandbox_deny().is_err());
    assert!(claude_rule("Read", temp.path()).is_ok());
    // No production fallback document exists any more: the builders refuse.
    assert!(claude_reach_over(std::slice::from_ref(&odd), &[], &[], false).is_err());
    assert!(claude_sandbox_deny_read_over(std::slice::from_ref(&odd), &[]).is_err());
}

// KT-2273 (R2, T2a) — a Claude rule has no literal form: pattern syntax, a
// backslash or a control character in a path refuses every emitter, and so does
// a relative path.
#[test]
fn a_claude_rule_refuses_pattern_syntax_and_control_characters() {
    let temp = tempfile::tempdir().unwrap();
    // On Windows `\\` separates components; its Unix refusal is tested on every host.
    for name in [
        "a[b]", "a*b", "a?b", "a(b)", "a{b}", "a\\b", "a\nb", "a\rb", "a\tb",
    ]
    .into_iter()
    .filter(|name| !cfg!(windows) || *name != "a\\b")
    {
        let path = temp.path().join(name);
        assert!(claude_rule("Read", &path).is_err(), "{name:?}");
        assert!(
            claude_credential_rule(&path.join("credentials.json")).is_err(),
            "{name:?}"
        );
        let reach = ArtifactsReach::new(path.join("kronn-run-artifacts"), &[]);
        assert!(reach.claude_reach().is_err(), "{name:?}");
        assert!(reach.claude_sandbox_deny().is_err(), "{name:?}");
        let error = claude_rule("Edit", &path).unwrap_err();
        assert!(
            error.contains("cannot be written in a Claude Code rule"),
            "{error}"
        );
        assert!(
            !error.contains('\n'),
            "the refusal escapes the path: {error}"
        );
    }
    assert!(claude_rule("Read", Path::new("rel/dir")).is_err());
    assert!(claude_rule("Read", &temp.path().join("plain dir")).is_ok());
}

// KT-2273 (R1, T1c) — the hidden directories and stores injected: one no rule
// spells refuses the permission and sandbox builders, with no stand-in document.
#[test]
fn a_hidden_dir_no_rule_spells_refuses_the_claude_builders() {
    let temp = tempfile::tempdir().unwrap();
    let odd = temp.path().join("da[ta]");
    for sandboxed in [false, true] {
        let error = claude_reach_over(std::slice::from_ref(&odd), &[], &[], sandboxed).unwrap_err();
        assert!(error.contains("da[ta]"), "{error}");
    }
    assert!(claude_reach_over(&[], std::slice::from_ref(&odd), &[], true).is_err());
    // A store is only named when the launch's own sandbox is on.
    assert!(claude_reach_over(&[], std::slice::from_ref(&odd), &[], false).is_ok());
    assert!(claude_sandbox_deny_read_over(std::slice::from_ref(&odd), &[]).is_err());
    assert!(claude_sandbox_deny_read_over(&[], std::slice::from_ref(&odd)).is_err());
    let plain = temp.path().join("data");
    assert!(claude_reach_over(std::slice::from_ref(&plain), &[], &[], true).is_ok());
}

// KT-2273 (R1, T1c) — the whole chain with the data directory set to a name no
// rule spells: the vault settings, a Claude policy and a room policy are refused
// where their rules are built, and `args` is left untouched.
#[cfg(unix)] // resolve_room_confined refuses Windows: canonical_directory rejects every Windows root
#[test]
#[serial]
fn a_data_dir_no_rule_spells_refuses_every_claude_policy() {
    let temp = tempfile::tempdir().unwrap();
    let odd = temp.path().join("da[ta]");
    std::fs::create_dir_all(&odd).unwrap();
    // A room policy built while the data directory was spellable.
    let work = temp.path().canonicalize().unwrap().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let init = crate::core::cmd::git_cmd()
        .arg("-C")
        .arg(&work)
        .arg("init")
        .output()
        .unwrap();
    assert!(init.status.success());
    let room = crate::agents::read_only_repos::ReadOnlyRepos::resolve_room_confined(
        &crate::models::AgentType::ClaudeCode,
        &work,
        &[],
    )
    .unwrap();
    let previous = crate::core::child_env::var("KRONN_DATA_DIR").ok();
    crate::core::child_env::set_var("KRONN_DATA_DIR", &odd);
    let outcome = std::panic::catch_unwind(|| {
        assert!(claude_permission_deny().is_err());
        assert!(claude_vault_settings().is_err());
        let mut args = strings(&["--print", "prompt"]);
        let before = args.clone();
        let error = room
            .apply(&crate::models::AgentType::ClaudeCode, &work, &mut args)
            .unwrap_err();
        assert!(error.contains("da[ta]"), "{error}");
        assert_eq!(
            args, before,
            "a refused room policy leaves the arguments as they were"
        );
        let own = serde_json::json!({ "sandbox": { "enabled": true } }).to_string();
        let mut args = strings(&["--settings", &own, "prompt"]);
        let before = args.clone();
        assert!(fold_vault_into_claude_settings(&mut args, &[]).is_err());
        assert_eq!(
            args, before,
            "a failed fold leaves the arguments as they were"
        );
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

// KT-2273 (R2, T2e) — a relative data or backup directory setting is made
// absolute where it is read: a Claude rule names it from the root instead of
// refusing the launch, and no sandbox resolves it against another directory.
#[test]
#[serial]
fn a_relative_data_or_backup_dir_is_protected_by_its_absolute_path() {
    let saved: Vec<(&str, Option<String>)> = ["KRONN_DATA_DIR", "KRONN_BACKUP_DIR"]
        .into_iter()
        .map(|name| (name, crate::core::child_env::var(name).ok()))
        .collect();
    crate::core::child_env::set_var("KRONN_DATA_DIR", "rel/data");
    crate::core::child_env::set_var("KRONN_BACKUP_DIR", "rel/backup");
    let outcome = std::panic::catch_unwind(|| {
        let dirs = trust_sandbox::protected_dirs();
        assert!(dirs.len() >= 2, "{dirs:?}");
        assert!(dirs.iter().all(|dir| dir.is_absolute()), "{dirs:?}");
        assert!(
            dirs.iter().any(|dir| dir.ends_with("rel/backup")),
            "{dirs:?}"
        );
        assert!(dirs.iter().any(|dir| dir.ends_with("rel/data")), "{dirs:?}");
        assert!(claude_permission_deny().is_ok());
    });
    for (name, value) in saved {
        match value {
            Some(value) => crate::core::child_env::set_var(name, value),
            None => crate::core::child_env::remove_var(name),
        }
    }
    outcome.unwrap();
}

// KT-2273 (R5) — the run artifacts are closed in the wrapped launch or the
// launch is refused: no insertion point is no silent pass.
#[test]
fn closing_the_artifacts_without_an_insertion_point_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let artifacts = ArtifactsReach::new(temp.path().to_path_buf(), &[]);
    let mut empty: Vec<String> = Vec::new();
    assert!(close_artifacts(Mechanism::Seatbelt, &artifacts, &mut empty).is_err());
    let mut no_end = strings(&["--ro-bind", "/", "/", "claude"]);
    assert!(close_artifacts(Mechanism::Bubblewrap, &artifacts, &mut no_end).is_err());
    let mut ok = strings(&["--ro-bind", "/", "/", "--", "claude"]);
    assert!(close_artifacts(Mechanism::Bubblewrap, &artifacts, &mut ok).is_ok());
}

// KT-2273 (R9) — a control character never reaches a Seatbelt profile.
#[test]
fn a_seatbelt_literal_refuses_a_control_character() {
    use crate::core::task_worker_sandbox::{seatbelt_literal, seatbelt_regex_escape_text};
    assert!(seatbelt_literal(Path::new("/p/a\nb")).is_err());
    assert!(seatbelt_literal(Path::new("/p/a\u{1b}[31mb")).is_err());
    assert!(seatbelt_regex_escape_text("/p/a\nb").is_err());
    assert_eq!(seatbelt_literal(Path::new("/p/a b")).unwrap(), "\"/p/a b\"");
}

// KT-2273 on KT-2295 — a runtime channel the sandbox cannot spell refuses what a
// level grants, where it was closed at a lossy path before.
#[cfg(unix)] // builds a name that is not UTF-8 through std::os::unix::ffi
#[test]
fn a_runtime_channel_that_cannot_be_spelled_refuses_what_a_level_grants() {
    use crate::core::trust_sandbox::{
        bubblewrap_runtime_args, seatbelt_runtime_rules, RuntimeChannels,
    };
    let temp = tempfile::tempdir().unwrap();
    let odd = odd_dir(temp.path());
    let socket = odd.join("docker.sock");
    if cfg!(target_os = "linux") {
        std::fs::write(&socket, "").unwrap();
    }
    let carrying = [
        RuntimeChannels {
            files: vec![socket],
            ..RuntimeChannels::default()
        },
        RuntimeChannels {
            dirs: vec![odd.clone()],
            ..RuntimeChannels::default()
        },
        RuntimeChannels {
            read_only: vec![odd],
            ..RuntimeChannels::default()
        },
    ];
    for runtimes in &carrying {
        for mechanism in carrying_mechanisms() {
            let error = LevelConfinement::with(mechanism, vault())
                .closing_runtimes(runtimes.clone())
                .wrap("gh", &[])
                .expect_err(&format!("{mechanism:?} {runtimes:?}"));
            assert!(
                error.contains("cach\\xe9") && error.contains("not UTF-8"),
                "{error}"
            );
        }
        assert!(seatbelt_runtime_rules(runtimes).is_err(), "{runtimes:?}");
        if cfg!(target_os = "linux") {
            assert!(bubblewrap_runtime_args(runtimes).is_err(), "{runtimes:?}");
        }
    }
    // A line break would break the profile: refused on every host.
    let broken = RuntimeChannels {
        dirs: vec![temp.path().join("a\nb")],
        ..RuntimeChannels::default()
    };
    let error = seatbelt_runtime_rules(&broken).unwrap_err();
    assert!(error.contains("control character"), "{error}");
    let plain = RuntimeChannels {
        files: vec![PathBuf::from("/var/run/docker.sock")],
        dirs: vec![temp.path().join("run")],
        read_only: vec![temp.path().join("contexts")],
    };
    assert!(LevelConfinement::with(Mechanism::Seatbelt, vault())
        .closing_runtimes(plain)
        .wrap("gh", &[])
        .is_ok());
}

// KT-2273 on KT-2311 — the folders above a hidden one are written too: one that
// cannot be spelled (here above the resolved form of a link) refuses the launch.
#[cfg(unix)] // creates symlinks and a name that is not UTF-8 through std::os::unix
#[test]
fn a_folder_above_a_hidden_one_that_cannot_be_spelled_refuses_the_profile() {
    use crate::core::trust_sandbox::seatbelt_ancestor_rules;
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().unwrap();
    let store = temp.path().join("a\nb").join("store");
    std::fs::create_dir_all(&store).unwrap();
    let link = temp.path().join("store");
    std::os::unix::fs::symlink(&store, &link).unwrap();
    let error = seatbelt_ancestor_rules(std::slice::from_ref(&link)).unwrap_err();
    assert!(error.contains("control character"), "{error}");
    let level = LevelConfinement::with(Mechanism::Seatbelt, vec![link]);
    assert!(level.wrap("gh", &[]).is_err());
    let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/p/cach\xe9/hidden"));
    let error = seatbelt_ancestor_rules(&[odd]).unwrap_err();
    assert!(
        error.contains("/p/cach\\xe9 has a name that is not UTF-8"),
        "{error}"
    );
    let plain = LevelConfinement::with(Mechanism::Seatbelt, vec![temp.path().join("plain")]);
    assert!(plain.wrap("gh", &[]).is_ok());
}

// KT-2273 on KT-2311 — a lane masks the host's runtime channels: one whose name
// is not UTF-8 refuses the lane instead of masking a lossy decoy.
#[cfg(target_os = "linux")] // creates a folder whose name is not UTF-8, which only Linux allows
#[test]
fn a_lane_runtime_channel_that_is_not_utf8_refuses_the_lane() {
    use crate::core::task_worker_sandbox::bubblewrap_args_masking;
    use crate::core::trust_sandbox::RuntimeChannels;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let odd = odd_dir(&root);
    let runtimes = RuntimeChannels {
        dirs: vec![odd],
        ..RuntimeChannels::default()
    };
    // The writable root binds the folder back, even under `/tmp`.
    let error =
        bubblewrap_args_masking(std::slice::from_ref(&root), None, &[], &runtimes).unwrap_err();
    assert!(
        error.contains("cach\\xe9 has a name that is not UTF-8"),
        "{error}"
    );
    assert!(bubblewrap_args_masking(&[root], None, &[], &RuntimeChannels::default()).is_ok());
}

// KT-2273 on KT-2295 — a socket link or a Podman machine whose name is not UTF-8
// is closed by its own name, which the sandbox then refuses, never a lossy one.
#[cfg(target_os = "linux")] // links to names that are not UTF-8, which only Linux allows
#[test]
fn a_runtime_channel_read_from_the_disk_keeps_its_name_as_it_is() {
    use crate::core::trust_sandbox::{runtime_channels_of, RuntimeHost};
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join(".docker/run")).unwrap();
    let target = PathBuf::from(std::ffi::OsStr::from_bytes(b"/var/cach\xe9/docker.sock"));
    std::os::unix::fs::symlink(&target, home.join(".docker/run/docker.sock")).unwrap();
    let machines = home.join(".config/containers/podman/machine/qemu");
    std::fs::create_dir_all(&machines).unwrap();
    std::fs::write(
        machines.join(std::ffi::OsStr::from_bytes(b"cach\xe9.json")),
        "{}",
    )
    .unwrap();
    let channels = runtime_channels_of(&RuntimeHost {
        home: Some(home.clone()),
        ..RuntimeHost::default()
    });
    let key = home
        .join(".ssh")
        .join(std::ffi::OsStr::from_bytes(b"cach\xe9"));
    assert!(channels.files.contains(&target), "{channels:?}");
    assert!(channels.files.contains(&key), "{channels:?}");
    let error = LevelConfinement::with(Mechanism::Seatbelt, vault())
        .closing_runtimes(channels)
        .wrap("gh", &[])
        .unwrap_err();
    assert!(error.contains("not UTF-8"), "{error}");
}

// KT-2273 on KT-2295 — VirtualBox's folder of a home whose name is not UTF-8 is
// named with those bytes, not with a lossy decoy.
#[cfg(unix)] // builds a name that is not UTF-8 through std::os::unix::ffi
#[test]
fn a_home_whose_name_is_not_utf8_closes_its_own_virtualbox_folder() {
    use crate::core::trust_sandbox::{runtime_channels_of, RuntimeHost};
    use std::os::unix::ffi::OsStrExt;
    let channels = runtime_channels_of(&RuntimeHost {
        home: Some(PathBuf::from(std::ffi::OsStr::from_bytes(
            b"/home/cach\xe9",
        ))),
        ..RuntimeHost::default()
    });
    let vbox = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/.vbox-cach\xe9-ipc"));
    assert!(channels.dirs.contains(&vbox), "{channels:?}");
}

// KT-2451 (Claude r2 NIT1) — the refusal of a missing closed project is in the
// saved language and names the folder, never the path.
#[test]
fn a_missing_closed_project_is_refused_in_the_saved_language_by_its_name() {
    let _french = crate::core::config::test_ui_language::set("fr");
    let refused = missing_closed_refusal(Path::new("/srv/projects/gone"));
    assert!(
        refused.contains("« gone »") && refused.contains("absent du disque"),
        "{refused}"
    );
    assert!(!refused.contains("/srv/projects"), "{refused}");
}
