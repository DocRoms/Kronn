import { describe, it, expect } from 'vitest';
import { settingsAgentAnchor } from '../settingsSearch';

describe('settingsAgentAnchor', () => {
  it('leads to the agent itself, a card or a line to install, and Ollama to the local models (KT-2337)', () => {
    expect(settingsAgentAnchor({ agent_type: 'Kiro', name: 'Kiro' })).toBe('agent-config-Kiro');
    expect(settingsAgentAnchor({ agent_type: 'Codex', name: 'Codex' })).toBe('agent-config-Codex');
    expect(settingsAgentAnchor({ agent_type: 'Ollama', name: 'Ollama' })).toBe('settings-local-models');
  });
});
