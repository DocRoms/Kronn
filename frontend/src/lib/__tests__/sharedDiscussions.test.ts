// KT-2371 — the sharer is told whom it shared with and gets no « X shared … »
// toast for its own share; list rows name the agent as people read it.
import { describe, it, expect } from 'vitest';
import { contactNames, isContactInvite, readableAgentName } from '../sharedDiscussions';
import type { Contact } from '../../types/generated';

const bob = {
  id: 'c-bob', pseudo: 'Bob', status: 'accepted', avatar_email: null,
  kronn_url: 'http://127.0.0.1:3141', invite_code: 'kronn:Bob@127.0.0.1:3141',
  created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
} as Contact;

describe('shared discussions', () => {
  it('hears an invite from a contact, not its own share coming back', () => {
    expect(isContactInvite([bob], 'kronn:Bob@127.0.0.1:3141')).toBe(true);
    expect(isContactInvite([bob], 'kronn:Alice@127.0.0.1:3140')).toBe(false);
  });

  it('names the contacts a discussion was shared with', () => {
    expect(contactNames([bob], ['c-bob'])).toBe('Bob');
  });

  it('names the agent as people read it', () => {
    expect(readableAgentName('ClaudeCode')).toBe('Claude Code');
    expect(readableAgentName('GeminiCli')).toBe('Gemini CLI');
  });
});
