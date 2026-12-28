//! KT-2451 — a launch whose inputs settle it is refused, never left retryable:
//! no later try, npx or deferral meets anything else.
#![cfg(unix)] // #!/bin/sh stand-in agents made executable through std::os::unix

use std::path::{Path, PathBuf};

use kronn::agents::runner::{
    start_agent_classified, AgentStartConfig, RegisteredProjects, StartFailure, StartFailureKind,
};
use kronn::core::access::{AccessSource, Confinement, EffectiveAccess};
use kronn::models::{AgentType, TrustLevel, TrustScope};

fn tokens() -> kronn::models::setup::TokensConfig {
    kronn::models::setup::TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: Vec::new(),
        disabled_overrides: Vec::new(),
    }
}

fn access(agent: &AgentType, confinement: Confinement) -> EffectiveAccess {
    let source = AccessSource {
        scope: TrustScope::Instance,
        id: None,
        agent_exception: false,
        migrated: false,
    };
    let level = (TrustLevel::Standard, source, TrustLevel::Standard);
    let mut access = kronn::core::access_launch::discussion_access(agent, level, true, &[]);
    access.confinement = confinement;
    access
}

async fn start(config: AgentStartConfig<'_>) -> StartFailure {
    match start_agent_classified(config).await {
        Ok(_) => panic!("the launch must be refused before anything starts"),
        Err(failure) => failure,
    }
}

/// The adapter toggles as they were, put back when dropped.
struct Toggles([(&'static str, Option<std::ffi::OsString>); 2]);

impl Toggles {
    fn capture() -> Self {
        Self(
            ["KRONN_ACP_ADAPTER_CLAUDE", "KRONN_ACP_ADAPTER_CODEX"]
                .map(|name| (name, kronn::core::child_env::var_os(name))),
        )
    }
}

impl Drop for Toggles {
    fn drop(&mut self) {
        for (name, previous) in &self.0 {
            match previous {
                Some(value) => kronn::core::child_env::set_var(name, value),
                None => kronn::core::child_env::remove_var(name),
            }
        }
    }
}

// R7-8 — a room launch whose registered projects could not be read cannot hide
// them: the same list is unread at the next try, so it is a refusal.
#[tokio::test]
async fn a_room_launch_whose_registered_projects_are_unread_is_a_refusal() {
    let work = tempfile::tempdir().unwrap();
    let work = work.path().canonicalize().unwrap();
    let work = work.to_str().unwrap();
    for (agent, confinement) in [
        (AgentType::Codex, Confinement::KronnCodexProfile),
        (AgentType::ClaudeCode, Confinement::ClaudeSandbox),
    ] {
        let mut access = access(&agent, confinement);
        access.registered_unread = Some("database locked".into());
        let failure = start(AgentStartConfig {
            work_dir: Some(work),
            access: Some(&access),
            mcp_context_override: Some(""),
            ..AgentStartConfig::new(
                &agent,
                work,
                "prompt",
                &tokens(),
                RegisteredProjects::Known(Vec::new()),
            )
        })
        .await;
        assert_eq!(
            failure.kind,
            StartFailureKind::Refused,
            "{agent:?}: {failure}"
        );
        assert!(
            failure
                .message
                .contains("registered projects could not be read"),
            "{agent:?}: {failure}"
        );
    }
}

// R7-9 — Kronn's data directory spelled with a character no Claude rule takes:
// every Claude command line is refused where it is built, on the direct route
// and on the adapter's. The next try meets the same path.
#[test]
#[serial_test::serial(acp_adapter_env_toggle)]
fn a_claude_rule_no_path_spells_is_a_refusal_on_both_routes() {
    if crate::own_process::delegated(
        module_path!(),
        "a_claude_rule_no_path_spells_is_a_refusal_on_both_routes",
    ) {
        return;
    }
    kronn::core::test_mode::in_own_process_async(
        module_path!(),
        "a_claude_rule_no_path_spells_is_a_refusal_on_both_routes",
        || async {
            let _toggles = Toggles::capture();
            let base = tempfile::tempdir().unwrap();
            let base = base.path().canonicalize().unwrap();
            let (work, data) = (base.join("work"), base.join("data[1]"));
            for dir in [&work, &data] {
                std::fs::create_dir_all(dir).unwrap();
            }
            // Alone in its process: the data directory is process-wide.
            kronn::core::child_env::set_var("KRONN_DATA_DIR", &data);
            // Decided, unconfined: no policy of its own, the vault rules only.
            let access = access(&AgentType::ClaudeCode, Confinement::None);
            let work = work.to_str().unwrap();
            for adapter in ["0", "1"] {
                kronn::core::child_env::set_var("KRONN_ACP_ADAPTER_CLAUDE", adapter);
                let failure = start(AgentStartConfig {
                    work_dir: Some(work),
                    access: Some(&access),
                    mcp_context_override: Some(""),
                    ..AgentStartConfig::new(
                        &AgentType::ClaudeCode,
                        work,
                        "prompt",
                        &tokens(),
                        RegisteredProjects::Known(Vec::new()),
                    )
                })
                .await;
                let shown = format!("adapter {adapter}: {:?} {failure}", failure.kind);
                assert_eq!(failure.kind, StartFailureKind::Refused, "{shown}");
                assert!(failure.message.contains("data[1]"), "{shown}");
            }
        },
    );
}

// R7-10 — the check an ACP adapter runs before its spawn reads `npx` as the
// spawn does: a package resolved to `npx` writes its cache, whatever the
// caller guessed. A launch only that cache's rename could expose is refused.
#[test]
fn the_spawn_check_reads_npx_as_the_spawn_does() {
    if crate::own_process::delegated(
        module_path!(),
        "the_spawn_check_reads_npx_as_the_spawn_does",
    ) {
        return;
    }
    kronn::core::test_mode::in_own_process(
        module_path!(),
        "the_spawn_check_reads_npx_as_the_spawn_does",
        || {
            use kronn::agents::runner::{spawn_refusal, ConfinedLaunch};
            use kronn::core::vault_guard::{launch_confinement_for, set_test_wrap, CodexMode};
            // Outside every temp root: only the npm cache makes it writable.
            let parent = Path::new(env!("CARGO_TARGET_TMPDIR"));
            std::fs::create_dir_all(parent).unwrap();
            let root = tempfile::Builder::new().tempdir_in(parent).unwrap();
            let root = root.path().canonicalize().unwrap();
            let (bin, home) = (root.join("bin"), root.join("home"));
            // The work folder inside a repository two folders inside the cache.
            let repo: PathBuf = home.join(".npm/x/repo");
            let work = repo.join("sub");
            for dir in [&bin, &work] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let status = kronn::core::cmd::git_cmd()
                .args(["init", "-q"])
                .arg(&repo)
                .status()
                .unwrap();
            assert!(status.success());
            kronn::core::test_mode::write_executable(&bin.join("npx"), "#!/bin/sh\nexit 1\n");
            // Alone in its process: PATH, HOME and the wrap are process-wide.
            let path = [bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")];
            kronn::core::child_env::set_var("PATH", std::env::join_paths(path).unwrap());
            kronn::core::child_env::set_var("HOME", &home);
            set_test_wrap(true);
            let family = kronn::core::child_env::AgentFamily::from_launch(
                "codex",
                Some("@openai/codex"),
                "OPENAI_API_KEY",
            );
            let sandbox = kronn::core::vault_guard::LaunchSandbox::Codex(CodexMode::WorkspaceWrite);
            if launch_confinement_for(family, sandbox, false).is_none() {
                return kronn::core::cmd::skip_without_real_sandbox(
                    "no sandbox can be applied here",
                );
            }
            let args: Vec<String> = ["exec", "--sandbox", "workspace-write", "-"]
                .map(String::from)
                .to_vec();
            let registered = kronn::agents::runner::codex_registered_hiding(
                cfg!(target_os = "linux"),
                &work,
                &[],
                &RegisteredProjects::Known(Vec::new()),
            );
            let refusal = spawn_refusal(
                ConfinedLaunch {
                    binary: "codex",
                    npx_package: Some("@openai/codex"),
                    args: &args,
                    // The caller's guess: the spawn resolves the package to `npx`.
                    npx: false,
                    env_key: "OPENAI_API_KEY",
                    full_access: false,
                    task_worker: false,
                    run_artifacts: &[],
                    codex_room: None,
                    codex_registered: &registered,
                },
                &work,
            );
            set_test_wrap(false);
            let refusal = refusal.expect("the npm cache is writable at the spawn");
            assert!(refusal.contains(".npm"), "{refusal}");
        },
    );
}
