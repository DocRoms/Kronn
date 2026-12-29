//! KT-2103 — the access of one discussion turn, read for the launch: the level
//! in force for (room, agent), the host's facts, and the decision of
//! [`effective_access`]. Slice B wires Claude Code, Codex and the native ACP agents.

use anyhow::Result;
use rusqlite::Connection;

use crate::core::access::{
    effective_access, AccessInput, AccessSource, EffectiveAccess, HostFacts, LaunchKind,
    ProjectInput,
};
use crate::db::trust::{self, TrustOrigin};
use crate::models::{AgentType, TrustLevel, TrustScope};

/// What the host can do, read once per launch.
pub fn host_facts() -> HostFacts {
    HostFacts {
        in_container: crate::core::env::is_docker(),
        sandbox_available: crate::core::trust_sandbox::host_sandbox().is_ok(),
        windows_or_wsl: cfg!(windows) || crate::agents::wsl::is_wsl(),
    }
}

/// The level a room's agent runs under, with where it comes from, and the
/// level reach follows (the room's own, no agent exception).
///
/// A level a human set (a room, workflow or instance level, or an agent's own
/// row) always decides: the old per-agent switch and its migration rows can
/// only lower it. With no human row anywhere, the switch's rows decide for
/// Claude Code and Codex once the boot migration ran, the switch itself before
/// it (and for the other agents). A native agent's switch is its enable, never a level.
pub fn room_level(
    conn: &Connection,
    discussion_id: &str,
    agent: &AgentType,
    switch_on: bool,
) -> Result<(TrustLevel, AccessSource, TrustLevel)> {
    level_for(conn, &TrustOrigin::room(discussion_id), agent, switch_on)
}

/// [`room_level`] for any origin: a room, a workflow run, or the instance alone.
pub fn level_for(
    conn: &Connection,
    origin: &TrustOrigin,
    agent: &AgentType,
    switch_on: bool,
) -> Result<(TrustLevel, AccessSource, TrustLevel)> {
    let key = trust::agent_key(agent);
    let found = trust::effective_for_agent(conn, origin, &key)?;
    let human = trust::human_effective_for_agent(conn, origin, &key)?;
    let reach_level = trust::effective(conn, origin)?.level;
    decide(conn, &key, found, human, reach_level, switch_on)
}

fn decide(
    conn: &Connection,
    key: &str,
    found: trust::AgentTrust,
    human: trust::AgentTrust,
    reach_level: TrustLevel,
    switch_on: bool,
) -> Result<(TrustLevel, AccessSource, TrustLevel)> {
    if human.explicit {
        // The old switch's rows may confine more (a scope at Full whose switch
        // was off), never less than what the human chose.
        if found.level < human.level {
            return Ok((found.level, AccessSource::from(&found), reach_level));
        }
        return Ok((human.level, AccessSource::from(&human), reach_level));
    }
    // Once migrated, the switch's rows are its only voice: a row the owner
    // removed must not come back through the switch. A row that only confines
    // holds the switch too.
    if switch_on && !trust::switch_carried(conn, key)? {
        let level = human
            .cap
            .map_or(TrustLevel::Full, |cap| cap.min(TrustLevel::Full));
        let source = AccessSource {
            scope: TrustScope::Instance,
            id: None,
            agent_exception: true,
            migrated: true,
        };
        return Ok((level, source, reach_level));
    }
    // A row of the old switch never passes a cap a human or a principal set.
    let level = human.cap.map_or(found.level, |cap| cap.min(found.level));
    Ok((level, AccessSource::from(&found), reach_level))
}

/// Whether Codex in a container launches with no sandbox: the old switch until
/// the boot migration carried it into rows, then the level rows alone.
pub(crate) fn codex_container_full_access(
    conn: &Connection,
    origin: &TrustOrigin,
    switch_on: bool,
) -> Result<bool> {
    let codex = AgentType::Codex;
    if !trust::switch_carried(conn, &trust::agent_key(&codex))? {
        return Ok(switch_on);
    }
    Ok(level_for(conn, origin, &codex, switch_on)?.0 == TrustLevel::Full)
}

/// Whether a workflow step (or a probe) of `agent` runs with no confinement at
/// the level in force for `origin`. `switch_on` is the old per-agent switch,
/// which still decides until a human writes an exception. An HTTP agent has no
/// confinement to lift and keeps the switch; Codex in a container has no
/// sandbox, so it is unconfined only at Full once the switch lives in rows.
pub fn step_runs_unconfined(
    conn: &Connection,
    origin: &TrustOrigin,
    agent: &AgentType,
    switch_on: bool,
) -> Result<bool> {
    let host = host_facts();
    if matches!(
        agent,
        AgentType::Ollama | AgentType::LiteLlm | AgentType::Nvidia | AgentType::Custom
    ) {
        return Ok(switch_on);
    }
    if *agent == AgentType::Codex && host.in_container {
        return codex_container_full_access(conn, origin, switch_on);
    }
    // A native agent's switch is its enable, never a level: it is held by the broker.
    let native = crate::agents::runner::requires_explicit_full_access(agent);
    let (level, source, reach_level) = level_for(conn, origin, agent, switch_on && !native)?;
    let own = ProjectInput {
        project_id: None,
        kind: crate::core::access::ProjectKind::Own,
        checkout: crate::models::discussion_scope::CheckoutState::Openable,
        overlaps_kronn_data: false,
    };
    let access = effective_access(&AccessInput {
        agent,
        launch: LaunchKind::WorkflowStep,
        level,
        source,
        reach_level,
        host,
        native_enabled: true,
        http_tools_enabled: true,
        read_policy: false,
        projects: &[own],
    });
    Ok(access.confinement == crate::core::access::Confinement::None)
}

/// [`step_runs_unconfined`] for an agent fallback: Codex in a container runs
/// with no sandbox whatever its level, and an unreadable level is `None`.
pub fn fallback_runs_unconfined(
    conn: &Connection,
    origin: &TrustOrigin,
    agent: &AgentType,
    switch_on: bool,
) -> Option<bool> {
    if *agent == AgentType::Codex && host_facts().in_container {
        return Some(true);
    }
    step_runs_unconfined(conn, origin, agent, switch_on).ok()
}

/// The access of a native agent's step: held by Kronn's broker to the step's
/// own project (the work directory), or unlimited at Accès complet. Only native
/// runtimes take it; the others are confined by their process or not at all.
pub fn native_step_access(agent: &AgentType, full_access: bool) -> Option<EffectiveAccess> {
    if !crate::agents::runner::requires_explicit_full_access(agent) {
        return None;
    }
    let level = if full_access {
        TrustLevel::Full
    } else {
        TrustLevel::Standard
    };
    let source = AccessSource {
        scope: TrustScope::Instance,
        id: None,
        agent_exception: false,
        migrated: false,
    };
    let own = ProjectInput {
        project_id: None,
        kind: crate::core::access::ProjectKind::Own,
        checkout: crate::models::discussion_scope::CheckoutState::Openable,
        overlaps_kronn_data: false,
    };
    Some(effective_access(&AccessInput {
        agent,
        launch: LaunchKind::WorkflowStep,
        level,
        source,
        reach_level: level,
        host: host_facts(),
        native_enabled: true,
        http_tools_enabled: true,
        read_policy: false,
        projects: &[own],
    }))
}

/// KT-2528 — the access of a Claude Code or Codex step that edits its run's
/// worktree below Full access: the OS sandbox of a discussion turn, on that
/// worktree alone. `None` keeps the read-only launch: another agent, Full access,
/// a directory that is no linked worktree apart from the project's checkout, or
/// a host whose sandbox cannot hold the agent.
pub fn sandboxed_step_access(
    agent: &AgentType,
    full_access: bool,
    project_path: &str,
    work_dir: &str,
    registered: &crate::agents::runner::RegisteredProjects,
) -> Option<EffectiveAccess> {
    if full_access || !matches!(agent, AgentType::ClaudeCode | AgentType::Codex) {
        return None;
    }
    if !is_isolated_worktree(project_path, work_dir) {
        return None;
    }
    sandboxed_step_access_on(agent, host_facts(), registered)
}

fn sandboxed_step_access_on(
    agent: &AgentType,
    host: HostFacts,
    registered: &crate::agents::runner::RegisteredProjects,
) -> Option<EffectiveAccess> {
    use crate::agents::runner::RegisteredProjects;
    use crate::core::access::Confinement;
    let own = ProjectInput {
        project_id: None,
        kind: crate::core::access::ProjectKind::Own,
        checkout: crate::models::discussion_scope::CheckoutState::Openable,
        overlaps_kronn_data: false,
    };
    let mut access = effective_access(&AccessInput {
        agent,
        launch: LaunchKind::WorkflowStep,
        level: TrustLevel::Standard,
        source: AccessSource {
            scope: TrustScope::Instance,
            id: None,
            agent_exception: false,
            migrated: false,
        },
        reach_level: TrustLevel::Standard,
        host,
        native_enabled: true,
        http_tools_enabled: true,
        read_policy: false,
        projects: &[own],
    });
    if !matches!(
        access.confinement,
        Confinement::ClaudeSandbox | Confinement::KronnCodexProfile
    ) {
        return None;
    }
    match registered {
        RegisteredProjects::Known(paths) => access.registered = paths.clone(),
        RegisteredProjects::Unknown(why) => access.registered_unread = Some(why.clone()),
    }
    Some(access)
}

/// A linked worktree outside the project's own checkout: its `.git` is a file.
/// A project that is itself a linked worktree is still the owner's checkout.
fn is_isolated_worktree(project_path: &str, work_dir: &str) -> bool {
    let real = |path: &str| std::path::Path::new(path).canonicalize().ok();
    let (Some(project), Some(work)) = (real(project_path), real(work_dir)) else {
        return false;
    };
    project != work
        && work
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file())
}

/// The `full_access` a workflow step launches `agent` with: the confinement
/// follows the level of the workflow (or of the instance when no run is known),
/// never a weaker one than the switch gave. No database (a preview) keeps the
/// switch; a failed read launches confined.
pub async fn step_full_access(
    db: Option<&crate::db::Database>,
    workflow_id: Option<&str>,
    run_id: Option<&str>,
    agent: &AgentType,
    switch_on: bool,
) -> bool {
    let Some(db) = db else { return switch_on };
    let origin = TrustOrigin {
        workflow_id: workflow_id.map(str::to_owned),
        workflow_run_id: run_id.map(str::to_owned),
        ..TrustOrigin::default()
    };
    let agent_owned = agent.clone();
    match db
        .with_read_conn(move |conn| step_runs_unconfined(conn, &origin, &agent_owned, switch_on))
        .await
    {
        Ok(unconfined) => unconfined,
        Err(error) => {
            tracing::warn!("Unable to read the step's access level; it runs confined: {error}");
            false
        }
    }
}

/// The decision for a discussion turn of `agent` over `projects`.
pub fn discussion_access(
    agent: &AgentType,
    level: (TrustLevel, AccessSource, TrustLevel),
    native_enabled: bool,
    projects: &[ProjectInput],
) -> EffectiveAccess {
    let (level, source, reach_level) = level;
    effective_access(&AccessInput {
        agent,
        launch: LaunchKind::Discussion,
        level,
        source,
        reach_level,
        host: host_facts(),
        native_enabled,
        http_tools_enabled: true,
        read_policy: false,
        projects,
    })
}

#[cfg(test)]
#[path = "access_launch_tests.rs"]
mod access_launch_tests;
