import type { AgentDetection, AgentType } from '../types/generated';

/** LiteLLM and NVIDIA are API connections, listed apart from the agents. */
const EXTERNAL_API_AGENTS: readonly AgentType[] = ['LiteLlm', 'Nvidia'];

export function fleetAgents(agents: readonly AgentDetection[]): AgentDetection[] {
  return agents.filter(agent => !EXTERNAL_API_AGENTS.includes(agent.agent_type));
}
