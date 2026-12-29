//! KT-2103 — the level a Claude Code room launch runs under.
use super::*;
use crate::core::access::{Confinement, ProjectKind};
use crate::db::migrations;
use crate::db::trust::AgentLevelOrigin;

fn connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    migrations::run(&connection).unwrap();
    connection
}

fn own() -> ProjectInput {
    ProjectInput {
        project_id: Some("p".into()),
        kind: ProjectKind::Own,
        checkout: crate::models::discussion_scope::CheckoutState::Openable,
        overlaps_kronn_data: false,
    }
}

fn confinement(level: (TrustLevel, AccessSource, TrustLevel)) -> Confinement {
    discussion_access(&AgentType::ClaudeCode, level, true, &[own()]).confinement
}

#[cfg(unix)] // a confined room needs sandbox-exec or bwrap: Windows has neither
#[test]
fn a_room_with_no_setting_and_no_switch_is_confined_at_standard() {
    let conn = connection();
    let level = room_level(&conn, "room", &AgentType::ClaudeCode, false).unwrap();
    assert_eq!(level.0, TrustLevel::Standard);
    assert_eq!(confinement(level), Confinement::ClaudeSandbox);
}

#[cfg(unix)] // a confined room needs sandbox-exec or bwrap: Windows has neither
#[test]
fn trusted_is_confined_like_standard() {
    let conn = connection();
    crate::db::trust::set_level(
        &conn,
        TrustScope::Room,
        Some("room"),
        TrustLevel::Trusted,
        "t",
    )
    .unwrap();
    let level = room_level(&conn, "room", &AgentType::ClaudeCode, false).unwrap();
    assert_eq!(confinement(level), Confinement::ClaudeSandbox);
}

#[test]
fn a_switch_that_is_on_stays_unconfined_and_never_opens_every_project() {
    let conn = connection();
    let level = room_level(&conn, "room", &AgentType::ClaudeCode, true).unwrap();
    let access = discussion_access(&AgentType::ClaudeCode, level, true, &[own()]);
    assert_eq!(access.confinement, Confinement::None);
    assert!(!access.every_project);
}

#[cfg(unix)] // a confined room needs sandbox-exec or bwrap: Windows has neither
#[test]
fn a_level_a_human_wrote_for_the_agent_outranks_the_old_switch() {
    let conn = connection();
    crate::db::trust::set_agent_level(
        &conn,
        TrustScope::Room,
        Some("room"),
        &crate::db::trust::agent_key(&AgentType::ClaudeCode),
        TrustLevel::Standard,
        AgentLevelOrigin::Human,
        "t",
    )
    .unwrap();
    let level = room_level(&conn, "room", &AgentType::ClaudeCode, true).unwrap();
    assert_eq!(confinement(level), Confinement::ClaudeSandbox);
}

#[test]
fn a_room_at_full_with_the_switch_off_is_unconfined() {
    let conn = connection();
    crate::db::trust::set_level(&conn, TrustScope::Room, Some("room"), TrustLevel::Full, "t")
        .unwrap();
    let level = room_level(&conn, "room", &AgentType::ClaudeCode, false).unwrap();
    assert_eq!(confinement(level), Confinement::None);
}

fn codex_confinement(level: (TrustLevel, AccessSource, TrustLevel)) -> Confinement {
    discussion_access(&AgentType::Codex, level, true, &[own()]).confinement
}

// KT-2103 — a Codex room launch reads the same level: Standard and Confiance run
// inside Kronn's profile, Accès complet and a switch that is on stay unconfined.
#[cfg(unix)] // a confined room needs sandbox-exec or bwrap: Windows has neither
#[test]
#[serial_test::serial]
fn a_codex_room_is_confined_by_kronns_profile_at_standard_and_trusted() {
    let conn = connection();
    let level = room_level(&conn, "room", &AgentType::Codex, false).unwrap();
    assert_eq!(codex_confinement(level), Confinement::KronnCodexProfile);
    crate::db::trust::set_level(
        &conn,
        TrustScope::Room,
        Some("room"),
        TrustLevel::Trusted,
        "t",
    )
    .unwrap();
    let level = room_level(&conn, "room", &AgentType::Codex, false).unwrap();
    assert_eq!(codex_confinement(level), Confinement::KronnCodexProfile);
}

#[test]
#[serial_test::serial]
fn a_codex_switch_that_is_on_or_a_room_at_full_stays_unconfined() {
    let conn = connection();
    let level = room_level(&conn, "room", &AgentType::Codex, true).unwrap();
    assert_eq!(codex_confinement(level), Confinement::None);
    crate::db::trust::set_level(
        &conn,
        TrustScope::Room,
        Some("other"),
        TrustLevel::Full,
        "t",
    )
    .unwrap();
    let level = room_level(&conn, "other", &AgentType::Codex, false).unwrap();
    assert_eq!(codex_confinement(level), Confinement::None);
}

/// KT-2103 — a native agent's switch is its enable, never a level. KT-2451 —
/// Kronn cannot confine its shell: it is refused at Standard and launched,
/// with the shared credential stores, only at Accès complet.
#[test]
#[serial_test::serial]
fn a_native_agent_follows_the_level_and_only_full_access_keeps_the_shared_stores() {
    use crate::agents::runner::native_launch_reach;
    use crate::core::home_credentials::Reach;
    use Reach as CredentialReach;
    let conn = connection();
    let agent = AgentType::GeminiCli;
    // Its switch is on, the room is at Standard: the switch lifts nothing.
    let level = room_level(&conn, "room", &agent, false).unwrap();
    let standard = discussion_access(&agent, level, true, &[own()]);
    assert_eq!(
        standard.launchable,
        Err(crate::core::access::Reason::NativeFullLevelRequired)
    );
    assert_ne!(standard.confinement, Confinement::None);
    assert_eq!(standard.credentials, CredentialReach::Sandboxed);
    assert!(!native_launch_reach(true, Some(&standard), true));
    crate::db::trust::set_level(&conn, TrustScope::Room, Some("room"), TrustLevel::Full, "t")
        .unwrap();
    let level = room_level(&conn, "room", &agent, false).unwrap();
    let full = discussion_access(&agent, level, true, &[own()]);
    assert_eq!(full.confinement, Confinement::None);
    assert_eq!(full.credentials, CredentialReach::FullAccess);
    assert!(native_launch_reach(true, Some(&full), false));
    // S5 — no access decision (an audit, a project-less room, a failed read):
    // the Standard reach, whatever switch it was given.
    assert!(!native_launch_reach(true, None, true));
    assert!(!native_launch_reach(true, None, false));
    // A Claude Code or Codex launch with no decision keeps its given flag.
    assert!(native_launch_reach(false, None, true));
    // What the launch hides follows that flag.
    let reach = |full_access| {
        crate::core::vault_guard::launch_reach(
            crate::core::vault_guard::LaunchSandbox::None,
            full_access,
        )
    };
    assert_eq!(reach(false), Reach::Sandboxed);
    assert_eq!(reach(true), Reach::FullAccess);
    // A native agent that is not enabled is not launchable.
    let level = room_level(&conn, "other", &agent, false).unwrap();
    let off = discussion_access(&agent, level, false, &[own()]);
    assert_eq!(
        off.launchable,
        Err(crate::core::access::Reason::NativeNotEnabled)
    );
}

fn wf(id: &str) -> TrustOrigin {
    TrustOrigin::workflow(id)
}

fn unconfined(conn: &Connection, origin: &TrustOrigin, agent: &AgentType, switch: bool) -> bool {
    step_runs_unconfined(conn, origin, agent, switch).unwrap()
}

#[test]
#[serial_test::serial]
fn a_step_with_no_level_row_keeps_what_the_switch_gave() {
    let conn = connection();
    for agent in [AgentType::ClaudeCode, AgentType::Codex] {
        for switch in [false, true] {
            let expected = switch || (agent == AgentType::Codex && crate::core::env::is_docker());
            assert_eq!(unconfined(&conn, &wf("wf"), &agent, switch), expected);
        }
    }
    // An HTTP agent has nothing to lift: the switch stands whatever the level.
    set_workflow_level(&conn, "wf", TrustLevel::Full);
    assert!(!unconfined(&conn, &wf("wf"), &AgentType::Ollama, false));
    assert!(unconfined(&conn, &wf("wf"), &AgentType::Ollama, true));
}

fn set_workflow_level(conn: &Connection, id: &str, level: TrustLevel) {
    crate::db::trust::set_level(conn, TrustScope::Workflow, Some(id), level, "t").unwrap();
}

#[test]
fn a_workflow_at_a_lower_level_than_the_switch_confines_a_switched_on_agent() {
    // Argon B RED-4 — a level a human set wins over the old switch.
    let conn = connection();
    set_workflow_level(&conn, "wf", TrustLevel::Standard);
    assert!(!unconfined(&conn, &wf("wf"), &AgentType::ClaudeCode, true));
    // With no level anywhere the switch still lifts the step.
    assert!(unconfined(
        &conn,
        &wf("other"),
        &AgentType::ClaudeCode,
        true
    ));
}

#[test]
fn a_human_level_for_the_agent_confines_or_frees_a_step() {
    let conn = connection();
    let agent = crate::db::trust::agent_key(&AgentType::ClaudeCode);
    crate::db::trust::set_agent_level(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        &agent,
        TrustLevel::Standard,
        AgentLevelOrigin::Human,
        "t",
    )
    .unwrap();
    // Standard by a human beats a switch that is on, here only.
    assert!(!unconfined(&conn, &wf("wf"), &AgentType::ClaudeCode, true));
    assert!(unconfined(
        &conn,
        &wf("other"),
        &AgentType::ClaudeCode,
        true
    ));
    crate::db::trust::set_agent_level(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        &agent,
        TrustLevel::Full,
        AgentLevelOrigin::Human,
        "t",
    )
    .unwrap();
    assert!(unconfined(&conn, &wf("wf"), &AgentType::ClaudeCode, false));
}

#[test]
fn a_workflow_at_full_frees_an_agent_with_no_row_and_the_migration_row_keeps_it_confined() {
    let conn = connection();
    set_workflow_level(&conn, "wf", TrustLevel::Full);
    assert!(unconfined(&conn, &wf("wf"), &AgentType::ClaudeCode, false));
    // What the boot migration writes for a switched-off agent under such a scope.
    let agent = crate::db::trust::agent_key(&AgentType::ClaudeCode);
    crate::db::trust::set_agent_level(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        &agent,
        TrustLevel::Standard,
        AgentLevelOrigin::Migration,
        "migration",
    )
    .unwrap();
    assert!(!unconfined(&conn, &wf("wf"), &AgentType::ClaudeCode, false));
}

#[test]
fn a_step_never_runs_with_less_confinement_than_its_switch_gave() {
    let conn = connection();
    for level in [TrustLevel::Standard, TrustLevel::Trusted] {
        set_workflow_level(&conn, "wf", level);
        assert!(
            !unconfined(&conn, &wf("wf"), &AgentType::ClaudeCode, false),
            "{level:?}"
        );
        assert!(
            !unconfined(&conn, &wf("wf"), &AgentType::OpenCode, false),
            "{level:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_read_launches_the_step_confined_and_no_database_keeps_the_switch() {
    assert!(step_full_access(None, None, None, &AgentType::ClaudeCode, true).await);
    assert!(!step_full_access(None, None, None, &AgentType::ClaudeCode, false).await);
}

#[test]
fn a_native_step_with_its_switch_on_and_no_level_row_is_refused() {
    let conn = connection();
    for agent in [
        AgentType::OpenCode,
        AgentType::GeminiCli,
        AgentType::CopilotCli,
        AgentType::Kiro,
        AgentType::Vibe,
    ] {
        assert!(!unconfined(&conn, &wf("wf"), &agent, true), "{agent:?}");
        let access = native_step_access(&agent, false).unwrap();
        // KT-2451 — below Accès complet a native step is refused, not brokered.
        assert_eq!(
            access.launchable,
            Err(crate::core::access::Reason::NativeFullLevelRequired),
            "{agent:?}"
        );
        assert!(!access.every_project);
    }
    // Only a human's Accès complet lifts it, as in a room.
    set_workflow_level(&conn, "wf", TrustLevel::Full);
    assert!(unconfined(&conn, &wf("wf"), &AgentType::OpenCode, false));
    assert_eq!(
        native_step_access(&AgentType::OpenCode, true)
            .unwrap()
            .confinement,
        Confinement::None
    );
    assert!(native_step_access(&AgentType::ClaudeCode, true).is_none());
}

// Argon B RED-4 — a level a human set on the room, the workflow or the instance
// wins over the old switch and over the rows its migration wrote.
#[cfg(unix)] // a confined room needs sandbox-exec or bwrap: Windows has neither
#[test]
#[serial_test::serial]
fn a_human_scope_level_wins_over_the_switch_and_its_migration_rows() {
    let conn = connection();
    let claude = AgentType::ClaudeCode;
    let key = crate::db::trust::agent_key(&claude);
    crate::db::trust::set_level(
        &conn,
        TrustScope::Room,
        Some("room"),
        TrustLevel::Standard,
        "t",
    )
    .unwrap();
    let level = room_level(&conn, "room", &claude, true).unwrap();
    assert_eq!(level.0, TrustLevel::Standard);
    assert_eq!(confinement(level), Confinement::ClaudeSandbox);
    // A migration row at Full on (room, agent) does not outrank the room's level.
    crate::db::trust::set_agent_level(
        &conn,
        TrustScope::Room,
        Some("room"),
        &key,
        TrustLevel::Full,
        AgentLevelOrigin::Migration,
        "migration",
    )
    .unwrap();
    let level = room_level(&conn, "room", &claude, true).unwrap();
    assert_eq!(confinement(level), Confinement::ClaudeSandbox);
    // The instance and a workflow decide the same way.
    crate::db::trust::set_level(&conn, TrustScope::Instance, None, TrustLevel::Trusted, "t")
        .unwrap();
    let instance = level_for(&conn, &TrustOrigin::default(), &claude, true).unwrap();
    assert_eq!(instance.0, TrustLevel::Trusted);
    crate::db::trust::set_level(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
        "t",
    )
    .unwrap();
    let origin = TrustOrigin {
        workflow_id: Some("wf".into()),
        ..TrustOrigin::default()
    };
    assert_eq!(
        level_for(&conn, &origin, &claude, true).unwrap().0,
        TrustLevel::Standard
    );
    // A room with no level of its own follows the instance's, not the switch.
    assert_eq!(
        room_level(&conn, "elsewhere", &AgentType::Codex, true)
            .unwrap()
            .0,
        TrustLevel::Trusted
    );
}

// Codex in a container follows the switch only until the boot migration
// carried it into rows; then its rows decide, and the switch alone lifts nothing.
#[test]
fn codex_in_a_container_follows_its_rows_once_the_switch_is_carried() {
    let conn = connection();
    let origin = TrustOrigin::default();
    assert!(codex_container_full_access(&conn, &origin, true).unwrap());
    assert!(!codex_container_full_access(&conn, &origin, false).unwrap());
    crate::db::trust::migrate_agent_switches(&conn, &[("Codex".into(), false)]).unwrap();
    assert!(
        !codex_container_full_access(&conn, &origin, true).unwrap(),
        "carried: the switch read in memory lifts nothing"
    );
    crate::db::trust::set_agent_level(
        &conn,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Full,
        AgentLevelOrigin::Human,
        "t",
    )
    .unwrap();
    assert!(codex_container_full_access(&conn, &origin, false).unwrap());
}

// A row that only confines holds the old switch too: the agent gets no more
// than the row says, whatever the switch.
#[test]
fn a_row_that_only_confines_holds_the_old_switch() {
    let conn = connection();
    crate::db::trust::set_agent_level_as(
        &conn,
        TrustScope::Room,
        Some("room"),
        "GeminiCli",
        TrustLevel::Trusted,
        AgentLevelOrigin::Human,
        "t",
        crate::db::trust::Gated::No,
    )
    .unwrap();
    let level = room_level(&conn, "room", &AgentType::GeminiCli, true).unwrap();
    assert_eq!(level.0, TrustLevel::Trusted);
}

const SANDBOX_HOST: HostFacts = HostFacts {
    in_container: false,
    sandbox_available: true,
    windows_or_wsl: false,
};

fn known(paths: &[&str]) -> crate::agents::runner::RegisteredProjects {
    crate::agents::runner::RegisteredProjects::Known(paths.iter().map(Into::into).collect())
}

// KT-2528 — a step that edits gets a discussion's sandbox, and only where one holds.
#[test]
fn an_editing_step_runs_in_the_sandbox_of_a_discussion_or_only_reads() {
    let registered = known(&["/projects/other"]);
    for (agent, expected) in [
        (AgentType::ClaudeCode, Confinement::ClaudeSandbox),
        (AgentType::Codex, Confinement::KronnCodexProfile),
    ] {
        let access = sandboxed_step_access_on(&agent, SANDBOX_HOST, &registered).unwrap();
        assert_eq!(access.confinement, expected);
        assert_eq!(
            access.registered,
            [std::path::PathBuf::from("/projects/other")]
        );
        for host in [
            HostFacts {
                in_container: true,
                sandbox_available: false,
                ..SANDBOX_HOST
            },
            HostFacts {
                sandbox_available: false,
                ..SANDBOX_HOST
            },
            HostFacts {
                windows_or_wsl: true,
                ..SANDBOX_HOST
            },
        ] {
            assert!(
                sandboxed_step_access_on(&agent, host, &registered).is_none(),
                "{agent:?} keeps the read-only launch on {host:?}"
            );
        }
    }
    let unread = crate::agents::runner::RegisteredProjects::Unknown("locked".into());
    let access = sandboxed_step_access_on(&AgentType::ClaudeCode, SANDBOX_HOST, &unread).unwrap();
    assert!(crate::agents::runner::registered_for_launch(Some(&access)).is_err());
}

// KT-2528 — the owner's checkout is never what a step below Full access edits.
#[cfg(unix)] // the sandbox needs sandbox-exec or bwrap: Windows has neither
#[test]
fn only_an_isolated_worktree_is_edited_below_full_access() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let worktree = temp.path().join("run");
    let plain = temp.path().join("plain");
    for dir in [&project, &worktree, &plain] {
        std::fs::create_dir(dir).unwrap();
    }
    std::fs::create_dir(project.join(".git")).unwrap();
    std::fs::write(worktree.join(".git"), "gitdir: elsewhere").unwrap();
    std::os::unix::fs::symlink(&project, temp.path().join("alias")).unwrap();
    let text = |path: &std::path::Path| path.to_str().unwrap().to_string();
    let (project, worktree, plain) = (text(&project), text(&worktree), text(&plain));
    assert!(is_isolated_worktree(&project, &worktree));
    assert!(!is_isolated_worktree(&project, &project));
    assert!(!is_isolated_worktree(
        &project,
        &text(&temp.path().join("alias"))
    ));
    assert!(!is_isolated_worktree(&project, &plain));
    assert!(!is_isolated_worktree(
        &project,
        &text(&temp.path().join("gone"))
    ));
    // A project that is itself a linked worktree is the owner's checkout.
    assert!(!is_isolated_worktree(&worktree, &worktree));

    let registered = known(&[]);
    let access = |agent: AgentType, full: bool, dir: &str| {
        sandboxed_step_access(&agent, full, &project, dir, &registered)
    };
    assert!(access(AgentType::ClaudeCode, false, &project).is_none());
    assert!(access(AgentType::ClaudeCode, true, &worktree).is_none());
    assert!(access(AgentType::Vibe, false, &worktree).is_none());
    assert!(access(AgentType::LiteLlm, false, &worktree).is_none());
}
