import { describe, expect, it } from 'vitest';
import type { AgentDetection } from '../../types/generated';
import { fleetAgents } from '../agentFleet';

const agent = (over: Partial<AgentDetection>): AgentDetection => ({
  name: 'Claude Code', agent_type: 'ClaudeCode', installed: true, enabled: true, path: null, version: null,
  latest_version: null, origin: 'host', install_command: null, host_managed: false, host_label: null,
  runtime_available: false, rtk_available: false, rtk_hook_configured: false,
  ...over,
} as AgentDetection);

describe('agentFleet (KT-2335)', () => {
  it('leaves the API connections out', () => {
    const agents = [
      agent({}),
      agent({ agent_type: 'Codex', installed: false, runtime_available: true }),
      agent({ agent_type: 'GeminiCli', installed: false, runtime_available: false }),
      agent({ agent_type: 'Kiro', enabled: false }),
      agent({ agent_type: 'LiteLlm' }),
      agent({ agent_type: 'Nvidia' }),
    ];
    expect(fleetAgents(agents).map(a => a.agent_type)).toEqual(['ClaudeCode', 'Codex', 'GeminiCli', 'Kiro']);
  });
});
