import { describe, expect, it } from 'vitest';
import { isNativeAgent, isNativeEnabled, requiresFullAccessToRun, supportsAccessLevel } from '../agentFullAccess';

describe('native agents (KT-2103)', () => {
  it('reads the enable from native_enabled, which the generated type leaves out', () => {
    expect(isNativeEnabled({ open_code: { full_access: false, native_enabled: true } } as never, 'OpenCode')).toBe(true);
    expect(requiresFullAccessToRun({ open_code: { full_access: false, native_enabled: true } } as never, 'OpenCode')).toBe(false);
  });

  it('counts the old switch as an enable, like the backend native_enabled_for', () => {
    expect(isNativeEnabled({ vibe: { full_access: true } } as never, 'Vibe')).toBe(true);
  });

  it('holds a native agent back while neither is set, and says nothing while loading', () => {
    expect(requiresFullAccessToRun({ kiro: { full_access: false, native_enabled: false } } as never, 'Kiro')).toBe(true);
    expect(requiresFullAccessToRun(null, 'Kiro')).toBe(false);
  });

  it('never holds back Claude Code or Codex: their level decides, not an enable', () => {
    const config = { claude_code: { full_access: false }, codex: { full_access: false } } as never;
    expect(requiresFullAccessToRun(config, 'ClaudeCode')).toBe(false);
    expect(requiresFullAccessToRun(config, 'Codex')).toBe(false);
    expect(isNativeAgent('ClaudeCode')).toBe(false);
  });

  it('gives an access level to the CLI agents only', () => {
    expect(supportsAccessLevel('ClaudeCode')).toBe(true);
    expect(supportsAccessLevel('OpenCode')).toBe(true);
    expect(supportsAccessLevel('Ollama')).toBe(false);
  });
});
