import type { AgentType, QuotaAgentRequirements, WorkflowStep } from '../types/generated';

type Requirements = Omit<QuotaAgentRequirements, 'current'>;

export function stepRequirements(step: WorkflowStep): Requirements {
  const settings = step.agent_settings;
  return {
    requires_room: Boolean(step.room_id?.trim()),
    requires_claude: Boolean(settings?.owner_browser || settings?.tools?.cli.length),
    requires_tools: settings?.tools != null,
    requires_http: settings?.max_tokens != null,
  };
}

// Mirrors step_agents::check_requirements and the retained generation budget.
// A named connection remains tied to its step, even when it can carry a room.
export function supportsStep(agent: AgentType, needs: Requirements): boolean {
  const http = ['LiteLlm', 'Ollama', 'Nvidia', 'Custom'].includes(agent);
  if (needs.requires_claude && agent !== 'ClaudeCode') return false;
  if (needs.requires_http && !http) return false;
  if (needs.requires_tools && http) return false;
  return !needs.requires_room || http || agent === 'ClaudeCode' || agent === 'Codex';
}
