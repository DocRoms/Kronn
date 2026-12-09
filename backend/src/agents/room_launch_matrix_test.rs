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
        plan_as_launched_with(
            agent,
            Some(work_dir),
            full_access,
            in_container,
            carried,
            reach,
        )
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
