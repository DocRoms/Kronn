// ─── Shared constants across pages ──────────────────────────────────────────

import type {
  AgentType,
  AgentsConfig,
  ModelTier,
  ModelTiersConfig,
  TrustScopeView,
} from '../types/generated';
import { ACCESS_AGENT_KEYS, isNativeAgent, isNativeEnabled } from './agentFullAccess';
import { agentLevel, fullOnly } from './accessRows';

export const AGENT_COLORS: Record<string, string> = {
  ClaudeCode: '#D4714E',
  'Claude Code': '#D4714E',
  Codex: '#10a37f',
  OpenCode: '#7c3aed',
  Vibe: '#FF7000',
  GeminiCli: '#4285f4',
  'Gemini CLI': '#4285f4',
  Kiro: '#7B61FF',
  CopilotCli: '#238636',
  'GitHub Copilot': '#238636',
  Ollama: '#60A5FA',
  LiteLlm: '#14B8A6',
  Nvidia: '#76B900',
};

export const AGENT_LABELS: Record<string, string> = {
  ClaudeCode: 'Claude Code',
  Codex: 'Codex',
  OpenCode: 'OpenCode',
  Vibe: 'Vibe',
  GeminiCli: 'Gemini CLI',
  Kiro: 'Kiro',
  CopilotCli: 'GitHub Copilot',
  Ollama: 'Ollama',
  LiteLlm: 'LiteLLM',
  Nvidia: 'NVIDIA',
};

export const ALL_AGENT_TYPES: AgentType[] = ['ClaudeCode', 'Codex', 'OpenCode', 'Vibe', 'GeminiCli', 'Kiro', 'CopilotCli', 'Ollama', 'LiteLlm', 'Nvidia'];

export const MODEL_TIER_ICONS: Record<ModelTier, string> = {
  economy: '⚡',
  default: '🎯',
  reasoning: '🧠',
};

const MODEL_TIER_CONFIG_KEY: Partial<Record<AgentType, keyof ModelTiersConfig>> = {
  ClaudeCode: 'claude_code',
  Codex: 'codex',
  OpenCode: 'open_code',
  GeminiCli: 'gemini_cli',
  Kiro: 'kiro',
  Vibe: 'vibe',
  CopilotCli: 'copilot_cli',
  Ollama: 'ollama',
  LiteLlm: 'lite_llm',
  Nvidia: 'nvidia',
};

/** Display an explicitly configured model, never an embedded catalogue guess.
 * Callers with a runtime catalogue resolve its assignments separately; without
 * either source, the caller supplies an honest unknown/default label. */
export function modelForAgentTier(
  agent: AgentType,
  tier: ModelTier,
  modelTiers: ModelTiersConfig | null | undefined,
  defaultModelLabel: string,
): string {
  const configKey = MODEL_TIER_CONFIG_KEY[agent];
  const config = configKey ? modelTiers?.[configKey] : null;
  const configured = config?.[tier];
  if (configured) return configured;
  if (['Ollama', 'LiteLlm', 'Nvidia'].includes(agent) && config?.default) return config.default;
  return defaultModelLabel;
}

export const AGENT_MENTIONS: ReadonlyArray<{
  trigger: string;
  type: AgentType;
  label: string;
}> = [
  { trigger: '@claude', type: 'ClaudeCode', label: 'Claude Code' },
  { trigger: '@codex', type: 'Codex', label: 'Codex' },
  { trigger: '@opencode', type: 'OpenCode', label: 'OpenCode' },
  { trigger: '@vibe', type: 'Vibe', label: 'Vibe' },
  { trigger: '@gemini', type: 'GeminiCli', label: 'Gemini CLI' },
  { trigger: '@kiro', type: 'Kiro', label: 'Kiro' },
  { trigger: '@copilot', type: 'CopilotCli', label: 'GitHub Copilot' },
  { trigger: '@ollama', type: 'Ollama', label: 'Ollama' },
  { trigger: '@litellm', type: 'LiteLlm', label: 'LiteLLM' },
  { trigger: '@nvidia', type: 'Nvidia', label: 'NVIDIA' },
];

/** Return every canonical agent mention found in text, once each and in the
 * order the human wrote them.
 *
 * Shared by every composer that launches explicitly mentioned agents. Keeping
 * the boundary rule here prevents discussion creation, send, and edit/resend
 * from drifting.
 */
export function mentionedAgents(text: string): AgentType[] {
  const matches: Array<{ type: AgentType; index: number }> = [];
  for (const mention of AGENT_MENTIONS) {
    const escaped = mention.trigger.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const matcher = new RegExp(
      `(^|[\\s([{])${escaped}(?=$|[\\s\\])},.!?;:])`,
      'gi',
    );
    let match: RegExpExecArray | null;
    while ((match = matcher.exec(text)) !== null) {
      matches.push({
        type: mention.type,
        index: match.index + match[1].length,
      });
    }
  }
  matches.sort((left, right) => left.index - right.index);
  return matches
    .filter((match, index, all) => (
      all.findIndex(candidate => candidate.type === match.type) === index
    ))
    .map(match => match.type);
}

/** Canonical mention for the human of this Kronn instance. Agents must use
 *  this exact trigger instead of inventing a pseudo, so a message addressed to
 *  the human renders like any other mention. */
export const USER_MENTION_TRIGGER = '@user';

/** Agents RTK can hook to compress shell output (token savings). Kiro/Copilot/
 *  Vibe/Ollama are out of scope (not in RTK's list / no shell to hook / local).
 *  Single source of truth — shared by the RTK Settings card and the
 *  new-discussion "no RTK" cost warning. */
export const RTK_APPLICABLE: ReadonlySet<AgentType> = new Set<AgentType>([
  'ClaudeCode', 'Codex', 'GeminiCli',
]);

/** RTK is "active" for an agent when the binary is installed AND the agent's
 *  hook is wired. `rtk_available`/`rtk_hook_configured` come from agent
 *  detection (`AgentDetection`). */
export function isRtkActive(agent: { rtk_available: boolean; rtk_hook_configured: boolean }): boolean {
  return agent.rtk_available && agent.rtk_hook_configured;
}

export type AgentMentionColors = Partial<Record<AgentType, string>>;

const AGENT_CONFIG_KEY: Partial<Record<AgentType, keyof AgentsConfig>> = {
  ClaudeCode: 'claude_code',
  Codex: 'codex',
  OpenCode: 'open_code',
  Vibe: 'vibe',
  GeminiCli: 'gemini_cli',
  Kiro: 'kiro',
  CopilotCli: 'copilot_cli',
  Ollama: 'ollama',
  // LiteLlm was missing here: a saved mention colour was silently dropped for it.
  // Both HTTP providers are listed now (KT-337).
  LiteLlm: 'lite_llm',
  Nvidia: 'nvidia',
};

const isRgbHex = (value: string | null | undefined): value is string =>
  typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value);

/** Extract validated per-agent mention colors from persisted config. Invalid
 *  hand-edited TOML values are ignored and fall back to the built-in palette. */
export function agentMentionColors(agentAccess: AgentsConfig | null | undefined): AgentMentionColors {
  if (!agentAccess) return {};
  const colors: AgentMentionColors = {};
  for (const agentType of ALL_AGENT_TYPES) {
    const key = AGENT_CONFIG_KEY[agentType];
    if (!key || key === 'model_tiers') continue;
    const config = agentAccess[key];
    if (config && typeof config === 'object' && 'mention_color' in config) {
      const color = config.mention_color;
      if (isRgbHex(color)) colors[agentType] = color;
    }
  }
  return colors;
}

export const agentColor = (
  agentType: string | null | undefined,
  overrides?: AgentMentionColors,
): string => {
  const override = agentType ? overrides?.[agentType as AgentType] : undefined;
  return isRgbHex(override) ? override : AGENT_COLORS[agentType ?? ''] ?? '#8b5cf6';
};

/** KT-1936 — the theme token that writes each default agent colour as text. */
export const AGENT_TEXT_TOKENS: Record<string, string> = {
  ClaudeCode: '--kr-agent-claude-text',
  'Claude Code': '--kr-agent-claude-text',
  Codex: '--kr-agent-codex-text',
  OpenCode: '--kr-agent-opencode-text',
  Vibe: '--kr-agent-vibe-text',
  GeminiCli: '--kr-agent-gemini-text',
  'Gemini CLI': '--kr-agent-gemini-text',
  Kiro: '--kr-agent-kiro-text',
  CopilotCli: '--kr-agent-copilot-text',
  'GitHub Copilot': '--kr-agent-copilot-text',
  Ollama: '--kr-agent-ollama-text',
  LiteLlm: '--kr-agent-litellm-text',
  Nvidia: '--kr-agent-nvidia-text',
};

/** Text-safe companion to the agent brand palette.
 *
 * The brand colours are kept by `agentColor()` for dots, borders and tinted
 * surfaces. As small text most of them fall under 4.5:1 on some surface of
 * some theme (KT-1936), so labels use a theme-aware AA token per agent
 * (`--kr-agent-<agent>-text`, held by themeContrast.test.ts). A deliberate
 * user override is left untouched: it is their configured mention colour,
 * not our default.
 */
export const agentTextColor = (
  agentType: string | null | undefined,
  overrides?: AgentMentionColors,
): string => {
  const override = agentType ? overrides?.[agentType as AgentType] : undefined;
  if (isRgbHex(override)) return override;
  return `var(${AGENT_TEXT_TOKENS[agentType ?? ''] ?? '--kr-agent-fallback-text'})`;
};

/**
 * KT-2103 — whether an agent runs held back, as the access line in Settings
 * shows it: a native agent until it is enabled, and below Accès complet
 * (KT-2451: refused there); Claude Code and Codex below Accès complet in the
 * scope that `access` resolves (a room, or the default access). Without that
 * view, no level is claimed. HTTP agents have no host access to hold back, and
 * nothing holds Codex in a container (KT-2451: its sandbox does not run there).
 */
export function isAgentRestricted(
  agentAccess: AgentsConfig | undefined,
  agentType: AgentType,
  access?: TrustScopeView | null,
  inContainer = false,
): boolean {
  if (inContainer && agentType === 'Codex') return false;
  const row = agentLevel(access, agentType);
  if (isNativeAgent(agentType)) {
    const key = ACCESS_AGENT_KEYS[agentType];
    const disabled = key && agentAccess?.[key] ? !isNativeEnabled(agentAccess, agentType) : false;
    return disabled || (row != null && fullOnly(row));
  }
  if (agentType !== 'ClaudeCode' && agentType !== 'Codex') return false;
  return row != null && row.level !== 'full';
}

/** Codex below Accès complet in a container: its sandbox does not run there,
 *  so nothing holds it, at any level. */
export function codexUnconfinedInContainer(
  inContainer: boolean,
  agentAccess: AgentsConfig | undefined,
  agentType: AgentType,
  access?: TrustScopeView | null,
): boolean {
  return inContainer && agentType === 'Codex' && isAgentRestricted(agentAccess, 'Codex', access);
}

/** Extract org/owner from a project's repo_url for grouping.
 *  Returns the org name (e.g. "acme-org") or a fallback label. */
export function getProjectGroup(p: { repo_url: string | null }, localLabel = 'Local', otherLabel = 'Other'): string {
  if (!p.repo_url) return localLabel;
  try {
    const url = p.repo_url.replace('git@github.com:', 'https://github.com/')
      .replace('git@gitlab.com:', 'https://gitlab.com/');
    const parts = new URL(url).pathname.split('/').filter(Boolean);
    return parts[0] || otherLabel;
  } catch { return otherLabel; }
}

/** Whether the agent can introspect the discussion it's running in
 *  (`disc_meta`, `disc_get_message`, `disc_summarize`).
 *
 *  Three paths exist on the backend (cf. `disc_prompts.rs` —
 *  `agent_speaks_mcp` / `agent_uses_slash_markers` gates):
 *    - MCP tools (single-turn, fast) for Claude Code, Kiro, Gemini,
 *      Copilot, Codex (since 0.132) — see
 *      `mcp_scanner::inject_kronn_internal`.
 *    - Native HTTP tools for Ollama and LiteLLM, including compact Planning
 *      reads/writes. Ollama also retains the legacy `KRONN:DISC_*` marker
 *      fallback for discussion-history requests.
 *    - Slash markers for Vibe. Planning writes use human-gated
 *      `kronn-plan-action` proposals because its programmatic runner has no
 *      MCP transport — see `slash_markers.rs` and `disc_prompts.rs`.
 *
 *  Every concrete `AgentType` now has at least one path → returns
 *  `true` unconditionally. Kept as a function rather than inlined
 *  so we still have a single canonical name to grep for when a
 *  future agent breaks the assumption.
 *
 *  History — 0.8.6 (2026-05-20) : Codex flipped to supporting after
 *  upstream Codex 0.132 fixed the exec-mode sandbox that cancelled
 *  MCP tool calls in 0.121. Confirmed by a `tools/call` smoke test
 *  through Codex itself. The earlier `TD-20260510-codex-mcp-sandbox-
 *  block` is closed. */
export function agentSupportsIntrospection(_agentType: AgentType): boolean {
  return true;
}

// ─── Shared predicates (used by Dashboard, DiscussionsPage, McpPage) ────────

/** Check if a path contains a hidden segment (starts with '.') */
export const isHiddenPath = (path: string) => path.split('/').some(s => s.startsWith('.'));

/** A collection sidebar earns its shortcut sections (Récents, À suivre) from this many
 *  items: below it they only repeat rows the full list already shows (KT-2335). */
export const SMART_SECTIONS_MIN_ITEMS = 20;

interface AgentSetup {
  installed: boolean;
  runtime_available: boolean;
  native_enabled?: boolean;
  auth_ready?: boolean;
}

/** Native ACP needs the installed CLI. A package runner cannot start it. */
export const hasAgentRuntime = (a: AgentSetup) =>
  a.installed || (a.native_enabled === undefined && a.runtime_available);

/** Unknown sign-in is left to the CLI. Both switches must allow a launch. */
export const isUsable = (a: AgentSetup & { enabled: boolean }) =>
  a.enabled && agentSetupStage(a) === 'ready';

/** KT-2337 — where an agent stands for the person setting Kronn up: ready to run,
 *  present but waiting for its sign-in or key, or not on this machine at all. */
export type AgentSetupStage = 'ready' | 'finish' | 'install';
export const agentSetupStage = (a: AgentSetup): AgentSetupStage =>
  !hasAgentRuntime(a) ? 'install' : a.auth_ready === false || a.native_enabled === false ? 'finish' : 'ready';

/** Whether a room's composer must be disabled because its agent is unavailable.
 *  `nativeModeDisabled` is the header's room-scoped mode: a human/CLI-only room
 *  needs no installed provider. A `Custom` agent is an external HTTP connection
 *  with no local binary — it is absent from agent detection by construction, and
 *  that silence must not be read as "uninstalled". */
export const isRoomAgentDisabled = (
  agent: string,
  agents: Array<{
    agent_type: string;
    installed: boolean;
    runtime_available: boolean;
    enabled: boolean;
    native_enabled?: boolean;
    auth_ready?: boolean;
  }>,
  nativeModeDisabled: boolean,
): boolean => {
  if (agents.length === 0) return false;
  if (nativeModeDisabled) return false;
  if (agent === 'Custom') return false;
  const det = agents.find(a => a.agent_type === agent);
  return !det || !isUsable(det);
};

/** Check if a discussion title is a generated validation title: the full
 *  audit's "Validation audit AI" and the sub-audits' "Validation audit <kind>"
 *  (same family as the backend's `is_validation_title`, KT-1122). The title is
 *  only a display hint: which discussion validates a run is the server's link. */
export const isValidationDisc = (title: string) =>
  title === 'Validation audit AI' || /^Validation audit \S(.*\S)?$/.test(title);

/** 0.8.2 — Tracker MCP name needles. Must stay in sync with backend
 *  `detect_issue_tracker_mcp` in `api/audit/helpers.rs`. The audit
 *  Phase 3 + AutoPilot preset both leverage these to offer ticket
 *  creation; the ProjectCard tracker-hint banner shows when none of
 *  these match any wired MCP server. */
export const TRACKER_MCP_NEEDLES = [
  'github', 'gitlab', 'jira', 'atlassian', 'linear', 'youtrack',
] as const;

/** Substring-match a server name/id against the tracker needles.
 *  Case-insensitive, matches the backend heuristic exactly. */
export const isTrackerMcp = (serverNameOrId: string): boolean => {
  const lower = serverNameOrId.toLowerCase();
  return TRACKER_MCP_NEEDLES.some(n => lower.includes(n));
};

/** 0.8.2 — Parse a GitHub / GitLab remote URL into `{owner, repo}`.
 *  Handles all four common shapes observed in the field:
 *    - `git@github.com:OWNER/REPO.git`        (SSH)
 *    - `https://github.com/OWNER/REPO.git`    (HTTPS + .git)
 *    - `https://github.com/OWNER/REPO`        (HTTPS clean)
 *    - `https://github.com/OWNER/REPO/`       (HTTPS trailing slash)
 *  Returns `null` for non-GitHub/GitLab hosts and malformed inputs.
 *  Powers the AutoPilot deep-link auto-fill of `{owner}/{repo}` in
 *  the `fetch_issue` step path. */
/** 0.8.2 — "Oldest open issue" REST request descriptor per tracker plugin.
 *  Returned by `buildOldestIssueRequest`; consumed by the AutoPilot deep-link
 *  to pre-fill the `fetch_issue` step. Generic by design — adding a new
 *  tracker (e.g. Linear) is a single switch case + matching test. */
export interface OldestIssueRequest {
  endpoint: string;
  query: Record<string, string>;
  path_params?: Record<string, string>;
  extract_path: string;
}

/** Build the per-tracker "list oldest open issue" request shape.
 *  Each ecosystem has its own URL/query conventions, captured here:
 *    - GitHub REST v3:  `/repos/{owner}/{repo}/issues?state=open&sort=created&direction=asc&per_page=1` → `$[0]`
 *    - GitLab API v4:   `/api/v4/projects/{project_id}/issues?state=opened&order_by=created_at&sort=asc&per_page=1` → `$[0]`
 *      where `{project_id}` is `<owner>/<repo>` (percent-encoded by Kronn's
 *      path-param resolver at runtime — no manual %2F needed here).
 *    - Jira Cloud:      `/rest/api/3/search/jql?jql=…ORDER BY created ASC&maxResults=1` → `$.issues[0]`
 *      (no owner/repo concept; the project key lives in the JQL itself).
 *  Returns `null` for unknown plugins or when the GitHub/GitLab branch
 *  has no parsed `{owner, repo}` AND we still want to surface placeholder
 *  fields (we return the request with empty values — the user fills them). */
export const buildOldestIssueRequest = (
  pluginSlug: string,
  repo: { owner: string; repo: string } | null,
): OldestIssueRequest | null => {
  switch (pluginSlug) {
    case 'mcp-github':
      return {
        endpoint: '/repos/{owner}/{repo}/issues',
        query: { state: 'open', sort: 'created', direction: 'asc', per_page: '1' },
        path_params: { owner: repo?.owner ?? '', repo: repo?.repo ?? '' },
        extract_path: '$[0]',
      };
    case 'mcp-gitlab':
      return {
        endpoint: '/api/v4/projects/{project_id}/issues',
        query: { state: 'opened', order_by: 'created_at', sort: 'asc', per_page: '1' },
        path_params: { project_id: repo ? `${repo.owner}/${repo.repo}` : '' },
        extract_path: '$[0]',
      };
    case 'mcp-jira':
    case 'mcp-atlassian':
      return {
        endpoint: '/rest/api/3/search/jql',
        query: { jql: 'statusCategory != Done ORDER BY created ASC', maxResults: '1' },
        path_params: undefined,
        extract_path: '$.issues[0]',
      };
    default:
      return null;
  }
};

export const parseRepoUrl = (url: string | null | undefined): { owner: string; repo: string } | null => {
  if (!url) return null;
  // Match `(github|gitlab|codeberg).com[:/]<owner>/<repo>` then strip trailing
  // `.git` and slashes. The character classes intentionally reject `/` and
  // `:` inside owner/repo so a malformed URL like `github.com/foo/bar/baz`
  // gives `{owner: foo, repo: bar}` rather than producing junk.
  const m = url.match(/(?:github|gitlab|codeberg)\.(?:com|io|org)[:/]([^/:]+)\/([^/:]+?)(?:\.git)?\/?$/i);
  if (!m) return null;
  return { owner: m[1], repo: m[2] };
};

/** 0.8.2 — Infer the MCP tracker slug from the project's `repo_url`.
 *  Used by the AutoPilot deep-link to pick GitHub vs GitLab vs Jira
 *  WITHOUT relying on which tracker MCP happens to be `is_global`.
 *  Without this, a globally-wired Jira would shadow a project-specific
 *  GitHub config because both match the "actively wired" filter. */
export const inferTrackerSlugFromRepoUrl = (url: string | null | undefined): string | null => {
  if (!url) return null;
  const lower = url.toLowerCase();
  if (lower.includes('github.com')) return 'mcp-github';
  if (lower.includes('gitlab.com') || lower.includes('gitlab.')) return 'mcp-gitlab';
  // Codeberg/Forgejo has its own API (/api/v1/...) — leave null until
  // a dedicated mcp-forgejo plugin lands.
  return null;
};

/** A briefing discussion is created by the backend with a localized
 *  title. Pre-fix the per-page detector used `startsWith('Briefing')`
 *  which only matched FR (`Briefing projet`) and ES (`Briefing del
 *  proyecto`); EN's `Project Briefing` was missed, so English users
 *  saw none of the briefing-specific UI (Zap icon, completion CTA,
 *  refetch-on-open effect). `includes` covers all three localized
 *  shapes and is safe — no other system-created title contains the
 *  word "Briefing". */
export const isBriefingDisc = (title: string) => title.includes('Briefing');

/** A bootstrap discussion always opens with the literal `Bootstrap: `
 *  prefix on every locale (the backend hard-codes the string and
 *  appends the project name). Using `startsWith` keeps user-named
 *  discussions like "About bootstrap testing" out of this branch. */
export const isBootstrapDisc = (title: string) => title.startsWith('Bootstrap: ');

// Keep Settings and discussion cards within the Ollama override API bounds.
export const OLLAMA_CONTEXT_FLOOR = 2_048;
export const OLLAMA_CONTEXT_OVERRIDE_MAX = 1_048_576;
