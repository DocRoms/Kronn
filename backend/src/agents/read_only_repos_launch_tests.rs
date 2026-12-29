use super::*;
use crate::core::run_dirs;

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("work");
    let repo = temp.path().join("API équipe");
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&repo).unwrap();
    let output = crate::core::cmd::git_cmd()
        .arg("init")
        .arg(&repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        temp,
        work.canonicalize().unwrap(),
        repo.canonicalize().unwrap(),
    )
}

const OWN_RUN: &str = "3e7f4d85-af84-4c3b-8a0d-4a5b6c7d8e9f";
const OTHER_RUN: &str = "4f805e96-b095-4d4c-9b1e-5b6c7d8e9fa0";
const LINKED_RUN: &str = "5a916fa7-c1a6-4e5d-8c2f-6c7d8e9fa0b1";

fn run_dir(run: &str) -> PathBuf {
    run_dirs::ensure(run).unwrap().canonicalize().unwrap()
}

/// The arguments the launch of `agent` gets, the way the adapters build them.
fn launch_args(agent: &AgentType, work: &Path, policy: &ReadOnlyRepos) -> Vec<String> {
    runner::adapter_policy_args(agent, work, policy).unwrap()
}

/// KT-1587 — a directory under the run artifacts root is vetted as it was
/// given. One that fails is no grant: not in the typed grant, no
/// `--add-dir` (Claude), no read entry (Codex).
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
#[serial_test::serial]
fn a_run_artifacts_path_that_fails_vetting_reaches_no_argument() {
    let (temp, work, _repo) = fixture();
    let own = run_dir(OWN_RUN);
    let other = run_dir(OTHER_RUN);
    let root = own.parent().unwrap().to_path_buf();
    let inside = root.join(LINKED_RUN);
    std::os::unix::fs::symlink(&other, &inside).unwrap();
    let outside = temp.path().join("link-to-own");
    std::os::unix::fs::symlink(&own, &outside).unwrap();
    let refused = [
        root.join(OTHER_RUN).join("..").join(OWN_RUN),
        root.join("a").join("..").join(OWN_RUN),
        inside.clone(),
        outside,
        root.clone(),
    ];
    for bad in refused {
        let dirs = [bad.display().to_string()];
        let policy = ReadOnlyRepos::resolve_with_dirs(&AgentType::ClaudeCode, &work, &[], &dirs)
            .unwrap()
            .expect("a refused directory still leaves the policy in force");
        assert!(policy.granted_dirs().is_empty(), "{bad:?}");
        assert!(policy.roots_for_tests().is_empty(), "{bad:?}");
        for agent in [AgentType::ClaudeCode, AgentType::Codex] {
            let args = launch_args(&agent, &work, &policy);
            let text = args.join("\n");
            assert!(
                !args.iter().any(|arg| arg == "--add-dir"),
                "{bad:?}: {text}"
            );
            for run in [&own, &other] {
                assert!(!text.contains(run.to_str().unwrap()), "{bad:?}: {text}");
            }
        }
    }
    let _ = std::fs::remove_file(&inside);

    // The vetted own run is granted, in both agents' arguments.
    let dirs = [own.display().to_string()];
    let policy = ReadOnlyRepos::resolve_with_dirs(&AgentType::ClaudeCode, &work, &[], &dirs)
        .unwrap()
        .unwrap();
    assert_eq!(policy.granted_dirs(), std::slice::from_ref(&own));
    let claude = launch_args(&AgentType::ClaudeCode, &work, &policy);
    assert!(claude
        .windows(2)
        .any(|pair| pair[0] == "--add-dir" && pair[1] == own.to_str().unwrap()));
    let codex = launch_args(&AgentType::Codex, &work, &policy).join(" ");
    assert!(codex.contains(&format!(
        "{}=\"read\"",
        serde_json::to_string(&own).unwrap()
    )));
    assert!(!codex.contains(other.to_str().unwrap()), "{codex}");
    run_dirs::remove(OWN_RUN);
    run_dirs::remove(OTHER_RUN);
}

/// KT-1587 — a root with more run directories than the Read rules can name
/// leaves a Claude launch without its grant: the rules deny the root whole,
/// and the arguments agree (no `--add-dir <own>` to re-open it).
#[test]
#[serial_test::serial]
#[cfg(unix)] // ReadOnlyRepos::resolve* refuses Windows in check_platform
fn a_claude_launch_past_the_rule_cap_has_no_add_dir_for_its_run() {
    let (_temp, work, _repo) = fixture();
    let own = run_dir(OWN_RUN);
    let crowd: Vec<String> = (0..300)
        .map(|_| uuid::Uuid::new_v4().hyphenated().to_string())
        .collect();
    for id in &crowd {
        run_dir(id);
    }
    let dirs = [own.display().to_string()];
    let policy = ReadOnlyRepos::resolve_with_dirs(&AgentType::ClaudeCode, &work, &[], &dirs)
        .unwrap()
        .unwrap();
    let args = launch_args(&AgentType::ClaudeCode, &work, &policy);
    for id in &crowd {
        run_dirs::remove(id);
    }
    run_dirs::remove(OWN_RUN);

    assert!(
        !args.iter().any(|arg| arg == "--add-dir"),
        "the withheld grant is not opened by the arguments: {args:?}"
    );
    let settings: serde_json::Value =
        serde_json::from_str(&args[args.iter().position(|a| a == "--settings").unwrap() + 1])
            .unwrap();
    let root_rule = format!("Read(/{}/**)", own.parent().unwrap().display());
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    assert!(
        deny.iter().any(|rule| rule.as_str() == Some(&root_rule)),
        "{root_rule} not in {deny:?}"
    );
    assert!(settings["sandbox"]["filesystem"]["allowRead"].is_null());
}

// RED-R4-1 — a Claude Code launch with no access decision below full
// access denies its file tools the registered projects it does not work
// in; a name no rule spells blocks reads outside its directories.
#[cfg(unix)] // Read() deny rules spell POSIX paths: rule_spells refuses a backslash
#[test]
fn a_launch_with_no_access_decision_hides_the_registered_projects() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (main, other) = (base.join("main"), base.join("other"));
    let work = main.join(".kronn/worktrees/x");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(main.join("apps")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let registered = runner::RegisteredProjects::Known(vec![main.clone(), other.clone()]);
    let settings_of = |access: Option<&crate::core::access::EffectiveAccess>,
                       full: bool,
                       agent: &AgentType,
                       registered: &runner::RegisteredProjects| {
        runner::claude_undecided_settings(agent, false, access, full, &work, registered, &[])
            .unwrap()
            .map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap())
    };
    let settings = settings_of(None, false, &AgentType::ClaudeCode, &registered).unwrap();
    let deny: Vec<&str> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|rule| rule.as_str())
        .collect();
    for path in [&other, &main.join("apps")] {
        assert!(
            deny.contains(&format!("Read(/{}/**)", path.display()).as_str()),
            "{deny:?}"
        );
    }
    assert!(
        !deny.iter().any(|rule| rule.contains(".kronn/worktrees/x")),
        "{deny:?}"
    );
    assert!(settings["permissions"]["blockReadsOutsideWorkingDirectories"].is_null());
    // Full access, a decided launch or another agent take nothing.
    assert!(settings_of(None, true, &AgentType::ClaudeCode, &registered).is_none());
    assert!(settings_of(None, false, &AgentType::Codex, &registered).is_none());
    // A name no rule spells, or a list not read, blocks reads outside.
    let odd = base.join("q (old)");
    std::fs::create_dir_all(&odd).unwrap();
    let known = runner::RegisteredProjects::Known(vec![odd]);
    let unknown = runner::RegisteredProjects::Unknown("db".into());
    for registered in [&known, &unknown] {
        let settings = settings_of(None, false, &AgentType::ClaudeCode, registered).unwrap();
        assert_eq!(
            settings["permissions"]["blockReadsOutsideWorkingDirectories"], true,
            "{settings}"
        );
    }
}

// The user's default mode never decides for a launch below full access.
#[test]
fn a_claude_launch_with_no_access_decision_sets_its_own_permission_mode() {
    let temp = tempfile::tempdir().unwrap();
    let registered = runner::RegisteredProjects::Known(Vec::new());
    let rules = |agent: &AgentType, worker: bool, full: bool| {
        runner::claude_launch_policy(
            agent,
            worker,
            None,
            full,
            temp.path(),
            &registered,
            &[],
            None,
        )
        .unwrap()
    };
    assert_eq!(
        rules(&AgentType::ClaudeCode, false, false).unwrap(),
        ["--permission-mode", "dontAsk"]
    );
    assert_eq!(rules(&AgentType::ClaudeCode, false, true), None);
    assert_eq!(rules(&AgentType::ClaudeCode, true, false), None);
    assert_eq!(rules(&AgentType::Codex, false, false), None);
}
