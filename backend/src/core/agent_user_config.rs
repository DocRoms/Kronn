//! Whether the agents Kronn launches read the personal configuration of the
//! machine (`~/.claude`, `~/.codex`: hooks, skills, agents, `CLAUDE.md` /
//! `AGENTS.md`, `env`, `apiKeyHelper`).
//!
//! One setting, two layers, folded like the other Workers switches: the
//! project's own value (`ProjectWorkspace::agents_read_user_config`), else the
//! global one (`WorkersConfig::agents_read_user_config`). The default is
//! `true`: an agent reads what it always read. A run that must not depend on
//! the machine turns it off.
//!
//! Only the CLIs that have a switch for it honour it ([`honours`]): Claude Code
//! (`--setting-sources project,local`) and Codex (`exec --ignore-user-config`,
//! credentials stay in `CODEX_HOME`). The two do not cover the same files: Codex
//! drops `config.toml` only and still reads `~/.codex/AGENTS.md`, where its RTK
//! hook lives ([`skips_rtk_hook`]). Gemini CLI, OpenCode and the others have
//! no such switch: they keep reading their own configuration, and the settings
//! page says so. On the direct route (`KRONN_ACP_ADAPTER_CODEX=0`) Codex is not
//! switched either, see [`apply_to_launch`].
//!
//! The global value and each project's own are process-wide, published at boot,
//! on every config save, on every save of a project's workspace settings and
//! when the project table is rebuilt (`task_worker_lane_settings::rebuild`), so
//! a launch asks [`ignored_for`] with only its project id.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use crate::models::AgentType;

/// The `--setting-sources` value of a Claude launch that ignores the user's.
pub const CLAUDE_SETTING_SOURCES: &str = "project,local";
/// The `codex exec` switch that skips `$CODEX_HOME/config.toml`, keeping the
/// credentials. It does NOT skip `$CODEX_HOME/AGENTS.md`: the CLI help only names
/// `config.toml`, and Codex's own loader reads `AGENTS.md` from `CODEX_HOME` with no
/// reference to the flag (openai/codex, `codex-rs/config/src/loader/mod.rs`
/// `load_user_config_layer`; `codex-rs/codex-home/src/instructions/mod.rs`).
pub const CODEX_IGNORE_USER_CONFIG: &str = "--ignore-user-config";

static GLOBAL_READS: AtomicBool = AtomicBool::new(true);
static PROJECTS: RwLock<Option<HashMap<String, bool>>> = RwLock::new(None);

/// Whether `agent` has a switch that keeps the user's configuration out.
pub fn honours(agent: &AgentType) -> bool {
    matches!(agent, AgentType::ClaudeCode | AgentType::Codex)
}

/// Whether the switch keeps `agent`'s RTK hook from running. Only Claude Code: its hook
/// is in `~/.claude/settings.json`, which `--setting-sources project,local` skips;
/// Codex's is in `~/.codex/AGENTS.md`, which `--ignore-user-config` leaves loaded.
/// The settings page mirrors it (`RTK_HOOK_IGNORED_AGENTS`).
pub fn skips_rtk_hook(agent: &AgentType) -> bool {
    matches!(agent, AgentType::ClaudeCode)
}

/// The project's own value over the global one.
pub fn resolve(global: bool, project: Option<bool>) -> bool {
    project.unwrap_or(global)
}

/// Publish the global value (Settings > Workers).
pub fn set_global(reads: bool) {
    GLOBAL_READS.store(reads, Ordering::Relaxed);
}

/// The global value in force.
pub fn global_reads() -> bool {
    GLOBAL_READS.load(Ordering::Relaxed)
}

/// Publish one project's own value (`None` removes it: the project follows the
/// global one).
pub fn set_project(project_id: &str, reads: Option<bool>) {
    let mut projects = PROJECTS.write().unwrap_or_else(|e| e.into_inner());
    let map = projects.get_or_insert_with(HashMap::new);
    match reads {
        Some(value) => {
            map.insert(project_id.to_string(), value);
        }
        None => {
            map.remove(project_id);
        }
    }
}

/// Replace every project's own value with the ones of `projects`.
pub fn set_projects(projects: &[crate::models::Project]) {
    let fresh = projects
        .iter()
        .filter_map(|project| {
            project
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.agents_read_user_config)
                .map(|reads| (project.id.clone(), reads))
        })
        .collect();
    *PROJECTS.write().unwrap_or_else(|e| e.into_inner()) = Some(fresh);
}

/// Whether a launch of `project_id` (none: a discussion without a project)
/// reads the machine's personal configuration.
pub fn reads_for(project_id: Option<&str>) -> bool {
    let own = project_id.and_then(|id| {
        PROJECTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|map| map.get(id).copied())
    });
    resolve(global_reads(), own)
}

/// Whether a launch of `agent` for `project_id` must keep the machine's
/// configuration out: the setting is off and the agent has a switch for it.
pub fn ignored_for(agent: &AgentType, project_id: Option<&str>) -> bool {
    honours(agent) && !reads_for(project_id)
}

/// What a direct launch does with the setting: the switch is added when the
/// launch's project (or the global value) turned the personal configuration off
/// and the agent has a switch. A task worker already reads no source of its own.
///
/// Codex is left out of the direct route: there its only Kronn server comes from
/// `codex_discussion_mcp_overrides`, a dotted key that merges with `config.toml`, and
/// every other server of the project is the one `CodexSync` wrote into that file.
/// `--ignore-user-config` would silently drop them. The adapted route replaces the
/// whole `mcp_servers` table, so it keeps the project's servers and takes the switch
/// (`apply_to_args` in `codex_adapter.rs`).
pub fn apply_to_launch(
    agent: &AgentType,
    project_id: Option<&str>,
    task_worker: bool,
    args: &mut Vec<String>,
) {
    if !task_worker && *agent != AgentType::Codex && ignored_for(agent, project_id) {
        apply_to_args(agent, args);
    }
}

/// Add the switch that keeps the user's configuration out of a launch's argv.
/// The switch goes in front of the argv (Claude) or right after `exec` (Codex),
/// never behind a trailing prompt. An argv that already carries its own, stricter one (a read-only policy's
/// `--setting-sources`) is left as it is, but for a lone `user` source, which
/// is emptied; calling twice adds nothing.
pub fn apply_to_args(agent: &AgentType, args: &mut Vec<String>) {
    match agent {
        AgentType::ClaudeCode if args.iter().any(|arg| arg == "--setting-sources") => {
            // Below full access the policy holds the user source alone; with the
            // personal configuration off, no source is left. Any other value (a
            // task worker's or a sandbox's empty one) is already as strict.
            if let Some(at) = args.iter().position(|arg| arg == "--setting-sources") {
                if args.get(at + 1).is_some_and(|sources| sources == "user") {
                    args[at + 1] = String::new();
                }
            }
        }
        AgentType::ClaudeCode => {
            // Ahead of everything: the prompt may be the last positional.
            args.splice(
                0..0,
                [
                    "--setting-sources".to_string(),
                    CLAUDE_SETTING_SOURCES.to_string(),
                ],
            );
        }
        AgentType::Codex if !args.iter().any(|arg| arg == CODEX_IGNORE_USER_CONFIG) => {
            // An option of `exec`, ahead of `resume` and the prompt.
            let at = args
                .iter()
                .position(|arg| arg == "exec")
                .map_or(0, |exec| exec + 1);
            args.insert(at, CODEX_IGNORE_USER_CONFIG.into());
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn the_project_value_wins_over_the_global_one() {
        assert!(resolve(true, None));
        assert!(!resolve(false, None));
        assert!(!resolve(true, Some(false)));
        assert!(resolve(false, Some(true)));
    }

    #[test]
    fn only_claude_and_codex_have_a_switch() {
        assert!(honours(&AgentType::ClaudeCode));
        assert!(honours(&AgentType::Codex));
        // Codex drops config.toml only: its RTK hook (AGENTS.md) still runs.
        assert!(skips_rtk_hook(&AgentType::ClaudeCode));
        assert!(!skips_rtk_hook(&AgentType::Codex));
        for other in [AgentType::GeminiCli, AgentType::OpenCode, AgentType::Vibe] {
            assert!(!honours(&other), "{other:?}");
        }
    }

    #[test]
    fn a_claude_launch_gets_the_sources_once_and_ahead_of_the_prompt() {
        let mut args = argv(&["--print", "--verbose", "the prompt"]);
        apply_to_args(&AgentType::ClaudeCode, &mut args);
        apply_to_args(&AgentType::ClaudeCode, &mut args);
        assert_eq!(args.iter().filter(|a| *a == "--setting-sources").count(), 1);
        assert_eq!(args[..2], argv(&["--setting-sources", "project,local"])[..]);
        assert_eq!(args.last().unwrap(), "the prompt");
    }

    #[test]
    fn a_claude_launch_keeps_the_stricter_sources_it_already_has() {
        let mut args = argv(&["--setting-sources", "", "--print", "prompt"]);
        apply_to_args(&AgentType::ClaudeCode, &mut args);
        assert_eq!(args, argv(&["--setting-sources", "", "--print", "prompt"]));
    }

    #[test]
    fn a_codex_launch_gets_the_switch_after_exec_once() {
        let mut args = argv(&["exec", "--json", "-"]);
        apply_to_args(&AgentType::Codex, &mut args);
        apply_to_args(&AgentType::Codex, &mut args);
        assert_eq!(args, argv(&["exec", "--ignore-user-config", "--json", "-"]));
    }

    #[test]
    fn an_agent_without_a_switch_is_left_alone() {
        let mut args = argv(&["run", "prompt"]);
        apply_to_args(&AgentType::OpenCode, &mut args);
        assert_eq!(args, argv(&["run", "prompt"]));
    }

    // Reads the global value other tests flip: serialized with them.
    #[test]
    #[serial_test::serial(agent_user_config)]
    fn a_launch_of_a_project_that_turned_it_off_carries_the_switch() {
        // A snapshot rebuild replaces every project value: stay out of its way.
        let _shared = crate::core::task_worker_lane_settings::test_guard::shared();
        set_project("p-launch-off", Some(false));
        let direct = || argv(&["--print", "prompt"]);
        let mut off = direct();
        apply_to_launch(
            &AgentType::ClaudeCode,
            Some("p-launch-off"),
            false,
            &mut off,
        );
        assert_eq!(off[..2], argv(&["--setting-sources", "project,local"])[..]);
        // Another project, no project, a task worker, an agent without a switch:
        // each keeps its own argv.
        for (agent, project, worker) in [
            (AgentType::ClaudeCode, Some("p-launch-other"), false),
            (AgentType::ClaudeCode, None, false),
            (AgentType::ClaudeCode, Some("p-launch-off"), true),
            (AgentType::GeminiCli, Some("p-launch-off"), false),
            // Direct Codex keeps the project's MCP servers: see `apply_to_launch`.
            (AgentType::Codex, Some("p-launch-off"), false),
        ] {
            let mut args = direct();
            apply_to_launch(&agent, project, worker, &mut args);
            assert_eq!(args, direct(), "{agent:?} {project:?} {worker}");
        }
        set_project("p-launch-off", None);
    }

    #[test]
    fn a_project_value_is_published_and_removed() {
        let _shared = crate::core::task_worker_lane_settings::test_guard::shared();
        set_project("p-agent-user-config", Some(false));
        let own = PROJECTS
            .read()
            .unwrap()
            .as_ref()
            .and_then(|map| map.get("p-agent-user-config").copied());
        assert_eq!(own, Some(false));
        set_project("p-agent-user-config", None);
        let own = PROJECTS
            .read()
            .unwrap()
            .as_ref()
            .and_then(|map| map.get("p-agent-user-config").copied());
        assert_eq!(own, None);
    }
}
