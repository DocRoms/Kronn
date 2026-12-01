import type { AgentConfig, AgentsConfig, AgentType } from '../types/generated';

type AgentConfigKey = {
  [K in keyof AgentsConfig]-?: AgentsConfig[K] extends AgentConfig ? K : never
}[keyof AgentsConfig];

/** KT-2103 — `native_enabled` is serialised but kept out of the generated
 *  type (`#[ts(skip)]` on AgentConfig). */
type WithNativeEnable = AgentConfig & { native_enabled?: boolean };

/** The CLI agents an access level confines, and their config slot. */
export const ACCESS_AGENT_KEYS: Partial<Record<AgentType, AgentConfigKey>> = {
  ClaudeCode: 'claude_code',
  Codex: 'codex',
  GeminiCli: 'gemini_cli',
  CopilotCli: 'copilot_cli',
  OpenCode: 'open_code',
  Kiro: 'kiro',
  Vibe: 'vibe',
};

export function supportsAccessLevel(agent: AgentType): boolean {
  return ACCESS_AGENT_KEYS[agent] !== undefined;
}

/**
 * Native ACP agents load repository plugins, tools and MCP servers before any
 * permission check: Kronn runs them only once enabled. Mirrors the backend
 * `core::access::is_native`.
 */
export const NATIVE_AGENTS: readonly AgentType[] = ['OpenCode', 'Vibe', 'CopilotCli', 'GeminiCli', 'Kiro'];

export const isNativeAgent = (agent: AgentType) => NATIVE_AGENTS.includes(agent);

/** Enabled by its own flag, or by the old switch it ran under (the backend's
 *  `native_enabled_for`). */
export function isNativeEnabled(config: AgentsConfig | null | undefined, agent: AgentType): boolean {
  const key = ACCESS_AGENT_KEYS[agent];
  if (!key || !isNativeAgent(agent)) return false;
  const slot = config?.[key] as WithNativeEnable | undefined;
  return Boolean(slot?.native_enabled || slot?.full_access);
}

/**
 * True when a native agent cannot run until it is enabled. Unknown while the
 * settings are loading: the backend refuses on its own. The name predates
 * KT-2103 and is kept for the workflow screens.
 */
export function requiresFullAccessToRun(config: AgentsConfig | null | undefined, agent: AgentType): boolean {
  return Boolean(config) && isNativeAgent(agent) && !isNativeEnabled(config, agent);
}
