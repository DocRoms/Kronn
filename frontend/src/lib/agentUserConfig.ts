/** The agents whose RTK hook the "agents read the machine's personal settings" switch keeps
 *  from running (`agent_user_config::skips_rtk_hook` in the backend). Codex has a switch
 *  too, but `--ignore-user-config` only skips `$CODEX_HOME/config.toml`: its RTK hook lives
 *  in `~/.codex/AGENTS.md`, which it still reads. */
export const RTK_HOOK_IGNORED_AGENTS: ReadonlySet<string> = new Set(['ClaudeCode']);
