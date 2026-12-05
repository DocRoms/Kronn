import { describe, expect, it } from 'vitest';
import { RTK_HOOK_IGNORED_AGENTS } from '../agentUserConfig';

describe('RTK_HOOK_IGNORED_AGENTS', () => {
  it('holds Claude Code, whose hook the switch keeps out, and not Codex, whose hook is in AGENTS.md', () => {
    expect(RTK_HOOK_IGNORED_AGENTS.has('ClaudeCode')).toBe(true);
    // `--ignore-user-config` skips config.toml only: ~/.codex/AGENTS.md is still read.
    expect(RTK_HOOK_IGNORED_AGENTS.has('Codex')).toBe(false);
  });
});
