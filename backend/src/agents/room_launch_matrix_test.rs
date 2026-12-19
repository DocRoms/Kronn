//! KT-2300 — every agent, at every level, in a room that opens another project:
//! the projects the room plan opens must land on a read policy that takes them.
//! KT-2297 shipped because the HTTP agents' plan opened checkouts that only
//! Claude Code's rules could hold, and no test crossed the two decisions.

use super::*;
use crate::agents::runner::{room_read_policy, RoomReadPolicy};
use crate::core::access::{AccessSource, Confinement, ProjectInput, ProjectKind};
use crate::models::discussion_scope::CheckoutState;
use crate::models::{TrustLevel, TrustScope};

/// Every agent: the match fails to compile when a new one is added.
fn every_agent() -> Vec<AgentType> {
    let all = vec![
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::OpenCode,
        AgentType::Vibe,
        AgentType::GeminiCli,
        AgentType::Kiro,
        AgentType::CopilotCli,
        AgentType::Ollama,
        AgentType::LiteLlm,
        AgentType::Nvidia,
        AgentType::Custom,
    ];
    for agent in &all {
        match agent {
            AgentType::ClaudeCode
            | AgentType::Codex
            | AgentType::OpenCode
            | AgentType::Vibe
            | AgentType::GeminiCli
            | AgentType::Kiro
            | AgentType::CopilotCli
            | AgentType::Ollama
            | AgentType::LiteLlm
            | AgentType::Nvidia
            | AgentType::Custom => {}
        }
    }
    all
}

fn repository(parent: &Path, name: &str) -> PathBuf {
    let path = parent.join(name);
    std::fs::create_dir(&path).unwrap();
    let output = crate::core::cmd::git_cmd()
        .arg("init")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    path.canonicalize().unwrap()
}

fn level(trust: TrustLevel) -> (TrustLevel, AccessSource, TrustLevel) {
    let source = AccessSource {
        scope: TrustScope::Room,
        id: Some("room".into()),
        agent_exception: false,
        migrated: false,
    };
    (trust, source, trust)
}

/// The confinement a launch of this agent must keep for the projects its room
/// opens; `None` where no confinement holds them (HTTP tools, Claude's rules).
fn confined_policy(agent: &AgentType, confinement: Confinement) -> Option<RoomReadPolicy> {
    match confinement {
        Confinement::ClaudeSandbox if *agent == AgentType::ClaudeCode => {
            Some(RoomReadPolicy::ClaudeSandbox)
        }
        Confinement::KronnCodexProfile if *agent == AgentType::Codex => {
            Some(RoomReadPolicy::CodexProfile)
        }
        Confinement::Broker | Confinement::None
            if crate::agents::runner::requires_explicit_full_access(agent) =>
        {
            Some(RoomReadPolicy::Broker)
        }
        _ if crate::agents::runner::is_http_chat_agent(agent) => Some(RoomReadPolicy::HttpTools),
        _ => None,
    }
}

/// The plan and access a room launch builds, as `streaming.rs` composes them.
fn room_launch(
    agent: &AgentType,
    work_dir: &Path,
    trust: TrustLevel,
    native_enabled: bool,
    in_container: bool,
    reach: RoomReach,
) -> (RoomReachPlan, crate::core::access::EffectiveAccess) {
    let own = ProjectInput {
        project_id: Some("own".into()),
        kind: ProjectKind::Own,
        checkout: CheckoutState::Openable,
        overlaps_kronn_data: false,
    };
    let plan = if crate::agents::runner::is_http_chat_agent(agent) {
        // `http_room_access` reads `every_project` without the native switch.
        let every =
            crate::core::access_launch::discussion_access(agent, level(trust), false, &[own])
                .every_project;
        http_plan(agent, work_dir, every, reach)
    } else {
        let confinement = crate::core::access_launch::discussion_access(
            agent,
            level(trust),
            native_enabled,
            &[own],
        )
        .confinement;
        let (full_access, carried) = launch_flags(confinement);
        let plan = plan_as_launched_with(
            agent,
            Some(work_dir),
            full_access,
            in_container,
            carried,
            reach,
        );
        if *agent == AgentType::ClaudeCode && confinement == Confinement::Restricted {
            plan.without_host_sandbox()
        } else {
            plan
        }
    };
    let access = crate::core::access_launch::discussion_access(
        agent,
        level(trust),
        native_enabled,
        &plan.access_projects(Some("own"), false),
    );
    (plan, access)
}

#[test]
fn every_agent_at_every_level_holds_the_projects_its_room_opens() {
    let dir = tempfile::tempdir().unwrap();
    let own = repository(dir.path(), "own");
    let other = repository(dir.path(), "other");
    let mut refused = Vec::new();
    let mut opened = 0;
    for agent in every_agent() {
        for trust in [TrustLevel::Standard, TrustLevel::Trusted, TrustLevel::Full] {
            for (native_enabled, in_container) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                for access in [ScopeAccess::Read, ScopeAccess::Code] {
                    let reach = RoomReach {
                        granted: vec![ReachedProject {
                            id: "other".into(),
                            name: "other".into(),
                            path: other.display().to_string(),
                            access,
                        }],
                        requestable: Vec::new(),
                    };
                    let (plan, launch_access) =
                        room_launch(&agent, &own, trust, native_enabled, in_container, reach);
                    let checkouts = plan.checkouts();
                    if checkouts.is_empty() {
                        continue;
                    }
                    opened += 1;
                    let policy = room_read_policy(&agent, false, Some(&launch_access), true);
                    let expected = confined_policy(&agent, launch_access.confinement);
                    // Claude Code's rules refuse any other agent at the launch, and
                    // a confined launch must keep its own confinement.
                    if (policy == RoomReadPolicy::ClaudeRules && agent != AgentType::ClaudeCode)
                        || expected.is_some_and(|expected| expected != policy)
                    {
                        refused.push(format!(
                            "{agent:?} at {trust:?}, native {native_enabled}, container {in_container}, \
                             {access:?}: {} checkout(s) opened, policy {policy:?} \
                             (expected {expected:?}, {:?})",
                            checkouts.len(),
                            launch_access.confinement,
                        ));
                    }
                }
            }
        }
    }
    assert!(
        opened > 0,
        "the matrix opened no checkout: it proves nothing"
    );
    assert!(
        refused.is_empty(),
        "a room opens projects its launch then refuses:\n{}",
        refused.join("\n")
    );
}

/// The room Romu's cross-repository work runs in: Accès complet, a project
/// granted for code, whatever agent takes the next turn. Every agent writes
/// it and reaches every registered project; none is refused at the launch.
#[test]
fn at_full_access_every_agent_writes_every_project_of_its_room() {
    let dir = tempfile::tempdir().unwrap();
    let own = repository(dir.path(), "own");
    let other = repository(dir.path(), "other");
    let mut short = Vec::new();
    for agent in every_agent() {
        let reach = RoomReach {
            granted: vec![ReachedProject {
                id: "other".into(),
                name: "other".into(),
                path: other.display().to_string(),
                access: ScopeAccess::Code,
            }],
            requestable: Vec::new(),
        };
        // `native_enabled`: a native agent at Accès complet is one its owner enabled.
        let (plan, access) = room_launch(&agent, &own, TrustLevel::Full, true, false, reach);
        let edit = plan.granted[0].edit;
        let policy = room_read_policy(&agent, false, Some(&access), !plan.checkouts().is_empty());
        if !edit.allowed()
            || !access.every_project
            || access.launchable.is_err()
            || (policy == RoomReadPolicy::ClaudeRules && agent != AgentType::ClaudeCode)
        {
            short.push(format!(
                "{agent:?}: edit {edit:?}, every project {}, launchable {:?}, confinement {:?}, policy {policy:?}",
                access.every_project, access.launchable, access.confinement,
            ));
        }
    }
    assert!(
        short.is_empty(),
        "at Accès complet, an agent cannot write every project of its room:\n{}",
        short.join("\n")
    );
}

/// KT-2451 — a room turn as `streaming.rs` launches it, on a host whose facts
/// the test sets: the access of the room's own project decides the plan, the
/// plan's checkouts go to the launch, and a scripted `claude` first on `PATH`
/// records the argv. Returns the plan, the launch access and that argv for the
/// direct CLI route and the ACP adapter route.
/// What a Claude Code room turn is handed.
#[derive(Clone, Copy, PartialEq)]
enum Handed {
    /// The plan and the decision, as `streaming` builds them.
    AsStreaming,
    /// The checkouts of a plan no host decision trimmed.
    Untrimmed,
}

async fn claude_room_turn(
    host: crate::core::access::HostFacts,
    own_dir: &Path,
    other: &Path,
    handed: Handed,
) -> (
    RoomReachPlan,
    crate::core::access::EffectiveAccess,
    Vec<Vec<String>>,
) {
    use crate::core::access::{effective_access, AccessInput, LaunchKind};
    struct Restore(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            for (name, previous) in &self.0 {
                match previous {
                    Some(value) => crate::core::child_env::set_var(name, value),
                    None => crate::core::child_env::remove_var(name),
                }
            }
        }
    }
    let _restore = Restore(
        ["PATH", "KRONN_ACP_ADAPTER_CLAUDE"]
            .into_iter()
            .map(|name| (name, crate::core::child_env::var_os(name)))
            .collect(),
    );
    let access_of = |projects: &[ProjectInput]| {
        effective_access(&AccessInput {
            agent: &AgentType::ClaudeCode,
            launch: LaunchKind::Discussion,
            level: TrustLevel::Standard,
            source: level(TrustLevel::Standard).1,
            reach_level: TrustLevel::Standard,
            host,
            native_enabled: false,
            http_tools_enabled: true,
            read_policy: false,
            projects,
        })
    };
    let own = ProjectInput {
        project_id: Some("own".into()),
        kind: ProjectKind::Own,
        checkout: CheckoutState::Openable,
        overlaps_kronn_data: false,
    };
    let confinement = access_of(&[own]).confinement;
    let (full_access, carried) = launch_flags(confinement);
    let reach = RoomReach {
        granted: vec![ReachedProject {
            id: "other".into(),
            name: "other".into(),
            path: other.display().to_string(),
            access: ScopeAccess::Code,
        }],
        requestable: Vec::new(),
    };
    let plan = plan_as_launched_with(
        &AgentType::ClaudeCode,
        Some(own_dir),
        full_access,
        false,
        carried,
        reach,
    );
    let plan = if confinement == Confinement::Restricted && handed == Handed::AsStreaming {
        plan.without_host_sandbox()
    } else {
        plan
    };
    let access = access_of(&plan.access_projects(Some("own"), false));
    let bin = tempfile::tempdir().unwrap();
    let argv_file = bin.path().join("argv");
    let script = bin.path().join("claude");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n{}",
            argv_file.display(),
            crate::acp::test_support::CLAUDE_TURN_WITH_CACHE
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = crate::core::child_env::var_os("PATH").unwrap_or_default();
    crate::core::child_env::set_var(
        "PATH",
        std::env::join_paths(
            std::iter::once(bin.path().to_path_buf()).chain(std::env::split_paths(&path)),
        )
        .unwrap(),
    );
    let tokens = crate::models::setup::TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: Vec::new(),
        disabled_overrides: Vec::new(),
    };
    let work_text = own_dir.display().to_string();
    let checkouts = plan.checkouts();
    let mut argvs = Vec::new();
    for adapter in [false, true] {
        if adapter {
            crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
        } else {
            crate::core::child_env::set_var("KRONN_ACP_ADAPTER_CLAUDE", "0");
        }
        let _ = std::fs::remove_file(&argv_file);
        let mut process = crate::agents::runner::start_agent_with_config(
            crate::agents::runner::AgentStartConfig {
                access: Some(&access),
                full_access,
                room_checkouts: &checkouts,
                ..crate::agents::runner::AgentStartConfig::new(
                    &AgentType::ClaudeCode,
                    &work_text,
                    "hello",
                    &tokens,
                    crate::agents::runner::RegisteredProjects::Known(Vec::new()),
                )
            },
        )
        .await
        .unwrap();
        while process.next_line().await.is_some() {}
        argvs.push(
            std::fs::read_to_string(&argv_file)
                .expect("the CLI was spawned")
                .lines()
                .map(str::to_owned)
                .collect(),
        );
    }
    (plan, access, argvs)
}

/// The `--settings` documents of an argv.
fn settings_of(argv: &[String]) -> Vec<serde_json::Value> {
    argv.windows(2)
        .filter(|pair| pair[0] == "--settings")
        .map(|pair| {
            // A document too large for an argument is handed over as a file.
            let document = if pair[1].starts_with('{') {
                pair[1].clone()
            } else {
                std::fs::read_to_string(&pair[1])
                    .unwrap_or_else(|error| panic!("{error}: {}", pair[1]))
            };
            serde_json::from_str(&document)
                .unwrap_or_else(|error| panic!("{error}: {} in {argv:?}", pair[1]))
        })
        .collect()
}

const NO_SANDBOX: crate::core::access::HostFacts = crate::core::access::HostFacts {
    in_container: false,
    sandbox_available: false,
    windows_or_wsl: false,
};

/// KT-2451 — Claude Code on a host with no system sandbox (Restricted): a room
/// that opens another project for code hands its launch no checkout, so the
/// launch keeps the Restricted rules (Kronn's tools, reads inside its working
/// directory) instead of a sandbox document the host cannot honour.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(acp_adapter_env_toggle)]
async fn a_restricted_claude_room_turn_receives_no_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let own = repository(dir.path(), "own");
    let other = repository(dir.path(), "other");
    let (plan, access, argvs) =
        claude_room_turn(NO_SANDBOX, &own, &other, Handed::AsStreaming).await;
    assert_eq!(access.confinement, Confinement::Restricted);
    assert!(plan.checkouts().is_empty(), "{:?}", plan.checkouts());
    assert_eq!(
        room_read_policy(
            &AgentType::ClaudeCode,
            false,
            Some(&access),
            !plan.checkouts().is_empty()
        ),
        RoomReadPolicy::Unopened
    );
    // The record names the granted project as not opened, as the launch has it.
    let granted = plan.access_projects(Some("own"), false);
    assert_eq!(granted[1].checkout, CheckoutState::NotOpenable);
    // The Restricted rules of its working directory, every one of them.
    let rules = crate::agents::read_only_repos::restricted_claude_args(&own).unwrap();
    let rules: serde_json::Value = serde_json::from_str(&rules[3]).unwrap();
    let rules = rules["permissions"]["deny"].as_array().unwrap().clone();
    assert!(!rules.is_empty());
    for argv in argvs {
        let documents = settings_of(&argv);
        assert_eq!(documents.len(), 1, "{argv:?}");
        assert!(documents[0].get("sandbox").is_none(), "{argv:?}");
        let denied = documents[0]["permissions"]["deny"].as_array().unwrap();
        assert!(rules.iter().all(|rule| denied.contains(rule)), "{argv:?}");
        assert!(argv.contains(&"--allowedTools=mcp__kronn-internal".to_string()));
        assert!(
            !argv
                .iter()
                .any(|arg| arg == "--permission-mode" || arg == "--add-dir"),
            "{argv:?}"
        );
        assert_eq!(
            documents[0]["permissions"]["blockReadsOutsideWorkingDirectories"], true,
            "{argv:?}"
        );
        assert!(
            !argv.iter().any(|arg| arg.contains("failIfUnavailable")),
            "{argv:?}"
        );
        assert!(
            !argv
                .iter()
                .any(|arg| arg.contains(&other.display().to_string())),
            "the granted checkout reached the launch: {argv:?}"
        );
    }
}

/// KT-2451 — the launch itself holds a Restricted Claude Code to the
/// Restricted rules, whatever checkouts a caller hands it.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(acp_adapter_env_toggle)]
async fn a_restricted_claude_launch_opens_no_checkout_it_is_handed() {
    let dir = tempfile::tempdir().unwrap();
    let own = repository(dir.path(), "own");
    let other = repository(dir.path(), "other");
    let (plan, access, argvs) = claude_room_turn(NO_SANDBOX, &own, &other, Handed::Untrimmed).await;
    assert_eq!(access.confinement, Confinement::Restricted);
    assert_eq!(plan.checkouts().len(), 1);
    assert_eq!(
        room_read_policy(&AgentType::ClaudeCode, false, Some(&access), true),
        RoomReadPolicy::Unopened
    );
    for argv in argvs {
        assert!(argv.contains(&"--allowedTools=mcp__kronn-internal".to_string()));
        assert!(
            !argv
                .iter()
                .any(|arg| arg.contains(&other.display().to_string()) || arg == "--add-dir"),
            "the handed checkout reached the launch: {argv:?}"
        );
    }
}

/// KT-2451 — the same room on a host with a sandbox: Claude Code's checkouts
/// still open in its sandbox, the code grant writable.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(acp_adapter_env_toggle)]
async fn a_sandboxed_claude_room_turn_keeps_its_checkouts() {
    const SANDBOX: crate::core::access::HostFacts = crate::core::access::HostFacts {
        in_container: false,
        sandbox_available: true,
        windows_or_wsl: false,
    };
    let dir = tempfile::tempdir().unwrap();
    let own = repository(dir.path(), "own");
    let other = repository(dir.path(), "other");
    let (plan, access, argvs) = claude_room_turn(SANDBOX, &own, &other, Handed::AsStreaming).await;
    // Relative only when absolute paths would overflow the inline document,
    // which depends on the temp dir's length (long on macOS, short on CI).
    let written = [
        "../other".to_string(),
        other.canonicalize().unwrap().display().to_string(),
    ];
    assert_eq!(access.confinement, Confinement::ClaudeSandbox);
    assert_eq!(plan.checkouts().len(), 1);
    assert!(plan.checkouts()[0].is_writable());
    assert_eq!(
        room_read_policy(&AgentType::ClaudeCode, false, Some(&access), true),
        RoomReadPolicy::ClaudeSandbox
    );
    for argv in argvs {
        let sandboxed = settings_of(&argv)
            .into_iter()
            .find(|document| document.get("sandbox").is_some())
            .unwrap_or_else(|| panic!("no sandbox document: {argv:?}"));
        assert_eq!(sandboxed["sandbox"]["failIfUnavailable"], true, "{argv:?}");
        assert!(
            sandboxed["sandbox"]["filesystem"]["allowWrite"]
                .as_array()
                .is_some_and(|roots| roots.iter().any(|root| written.iter().any(|w| root == w))),
            "the code grant is not writable: {sandboxed}"
        );
    }
}
