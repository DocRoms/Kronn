// AgentsSection — the RTK badge follows the effective « agents read the
// machine's personal configuration » setting (Settings > Workers). The hook
// lives in that configuration: with it kept out, an agent that has a switch
// for it (Claude Code, Codex) does not run the hook; one without a switch
// (Gemini CLI) still does.

import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, waitFor, cleanup } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { AgentDetection, AgentType } from '../../../types/generated';

const { getWorkersMock } = vi.hoisted(() => ({ getWorkersMock: vi.fn() }));

vi.mock('../../../lib/api', () => buildApiMock({
  config: { getWorkers: getWorkersMock as never },
}));

import { AgentsSection } from '../AgentsSection';

const t = (key: string) => key;

function agent(agent_type: AgentType, name: string): AgentDetection {
  return {
    name, agent_type, installed: true, enabled: true, path: `/bin/${name}`, version: '1.0.0',
    latest_version: null, origin: 'host', install_command: '', host_managed: false,
    host_label: null, runtime_available: true, rtk_available: true, rtk_hook_configured: true,
  } as AgentDetection;
}

function renderSection() {
  return render(
    <AgentsSection
      agents={[agent('ClaudeCode', 'Claude Code'), agent('GeminiCli', 'Gemini CLI'), agent('Codex', 'Codex')]}
      agentAccess={null}
      configLanguage="fr"
      refetchAgents={vi.fn()}
      refetchAgentAccess={vi.fn()}
      toast={vi.fn()}
      t={t}
    />,
  );
}

const states = () => Array.from(document.querySelectorAll('.set-agent-rtk-badge')).map(el => el.getAttribute('data-state'));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('AgentsSection RTK badge and the personal configuration', () => {
  it('shows the hook active everywhere while agents read the personal configuration', async () => {
    getWorkersMock.mockResolvedValue({ agents_read_user_config: true });
    renderSection();
    await waitFor(() => expect(states()).toEqual(['active', 'active', 'active']));
  });

  it('shows the hook ignored for the agents that have the switch, and only those', async () => {
    getWorkersMock.mockResolvedValue({ agents_read_user_config: false });
    renderSection();
    await waitFor(() => expect([...states()].sort()).toEqual(['active', 'ignored', 'ignored']));
  });
});
