import { useEffect, useMemo, useState } from 'react';
import { externalApi, type ExternalApiConnectionView } from '../lib/api';
import { canRunAudit } from '../lib/agentCapabilities';
import { externalAgentTargets } from '../lib/externalAgentIdentity';
import type { AgentSwitchTarget } from '../components/AgentSwitchPicker';
import type { AgentDetection, AgentType, ModelTier, ModelTiersConfig } from '../types/generated';

const LOCAL_AGENTS = new Set<AgentType>(['Ollama']);
const HTTP_AGENTS = new Set<AgentType>(['LiteLlm', 'Nvidia', 'Custom']);

export type AuditAgentKind = 'cli' | 'http' | 'local';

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

  const targets = useMemo<AgentSwitchTarget[]>(() => {
    const named = externalAgentTargets(connections)
      .map(({ agent, connectionId, label, modelTiers }) => ({ agent, connectionId, label, modelTiers }));
    // A named connection replaces the bare provider slot of the same preset.
    const connected = new Set(named.map(target => target.agent));
    const detected = agents
      .filter(agent => canRunAudit(agent) && !(HTTP_AGENTS.has(agent.agent_type) && connected.has(agent.agent_type)))
      .map(agent => ({ agent: agent.agent_type }));
    return [...detected, ...named];
  }, [agents, connections]);

  return { targets, connections };
}
