import { useEffect, useMemo, useState } from 'react';
import { externalApi, type ExternalApiConnectionView } from '../lib/api';
import { canRunAudit } from '../lib/agentCapabilities';
import { connectionAgent } from '../lib/auditLaunchChoice';
import { AGENT_LABELS, isUsable } from '../lib/constants';
import type { AgentDetection, AgentType, ModelTier, ModelTiersConfig } from '../types/generated';

const LOCAL_AGENTS = new Set<AgentType>(['Ollama']);
const HTTP_AGENTS = new Set<AgentType>(['LiteLlm', 'Nvidia', 'Custom']);

export type AuditAgentKind = 'cli' | 'http' | 'local';

export interface AuditAgentChoice {
  key: string;
  agent: AgentType;
  label: string;
  usable: boolean;
  kind: AuditAgentKind;
  connection: ExternalApiConnectionView | null;
}

export interface AuditAgentGroup {
  kind: AuditAgentKind;
  items: AuditAgentChoice[];
}

const TIER_KEY: Partial<Record<AgentType, keyof ModelTiersConfig>> = {
  ClaudeCode: 'claude_code', Codex: 'codex', OpenCode: 'open_code', GeminiCli: 'gemini_cli',
  Kiro: 'kiro', Vibe: 'vibe', CopilotCli: 'copilot_cli', Ollama: 'ollama', LiteLlm: 'lite_llm',
  Nvidia: 'nvidia',
};

export function auditAgentKind(agent: AgentType): AuditAgentKind {
  return LOCAL_AGENTS.has(agent) ? 'local' : HTTP_AGENTS.has(agent) ? 'http' : 'cli';
}

/** The model an agent (or its named connection) runs at a tier; '' if unknown. */
export function auditTierModel(
  tier: ModelTier, agent: AgentType | null, connection: ExternalApiConnectionView | null,
  modelTiers: ModelTiersConfig | null | undefined,
): string {
  if (connection) return connection[`${tier}_model`] ?? connection.default_model ?? '';
  const key = agent ? TIER_KEY[agent] : undefined;
  const config = key ? modelTiers?.[key] : undefined;
  return (config?.[tier] as string | null | undefined) ?? '';
}

/** Who can write the audit: the detected agents and the named connections. */
export function useAuditAgentChoices(agents: AgentDetection[]) {
  const [connections, setConnections] = useState<ExternalApiConnectionView[]>([]);

  useEffect(() => {
    let alive = true;
    externalApi.list()
      .then(list => { if (alive) setConnections(list ?? []); })
      .catch(() => { if (alive) setConnections([]); });
    return () => { alive = false; };
  }, []);

  const choices = useMemo<AuditAgentGroup[]>(() => {
    // A named connection replaces the bare provider slot of the same preset.
    const connected = new Set(connections.map(c => connectionAgent(c)));
    const detected: AuditAgentChoice[] = agents
      .filter(a => canRunAudit(a) || (!isUsable(a) && auditAgentKind(a.agent_type) === 'cli' && a.agent_type !== 'Vibe'))
      .filter(a => !(HTTP_AGENTS.has(a.agent_type) && connected.has(a.agent_type)))
      .map(a => ({
        key: a.agent_type, agent: a.agent_type, label: AGENT_LABELS[a.agent_type] ?? a.name,
        usable: canRunAudit(a), kind: auditAgentKind(a.agent_type), connection: null,
      }));
    const named: AuditAgentChoice[] = connections.map(c => ({
      key: `conn:${c.id}`, agent: connectionAgent(c), label: c.display_name,
      usable: !!c.endpoint, kind: 'http', connection: c,
    }));
    const all = [...detected, ...named];
    return (['cli', 'http', 'local'] as const)
      .map(kind => ({ kind, items: all.filter(e => e.kind === kind) }))
      .filter(g => g.items.length > 0);
  }, [agents, connections]);

  return { choices, connections };
}
