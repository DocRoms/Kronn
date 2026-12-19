import type { Discussion } from '../types/generated';

export function sourceAgentShortLabel(sourceAgent: string): string {
  const known: Record<string, string> = {
    ClaudeCode: 'CC',
    Codex: 'CX',
    GeminiCli: 'GM',
    Copilot: 'CP',
    Kiro: 'KI',
    Vibe: 'VI',
    Ollama: 'OL',
    Cursor: 'CU',
  };
  return known[sourceAgent] ?? sourceAgent.slice(0, 2).toUpperCase();
}

export function unseenBasis(
  discussion: Pick<Discussion, 'message_count' | 'messages' | 'non_system_message_count'>,
): number {
  if (typeof discussion.non_system_message_count === 'number') {
    return discussion.non_system_message_count;
  }
  if (discussion.messages?.length) {
    return discussion.messages.filter(message => message.role !== 'System').length;
  }
  return discussion.message_count ?? 0;
}

/** A composed id (`kronn-publish:<room>:<fingerprint>`) shows its last part
 *  that reads as an id (8+ characters, a digit or hex only), not a kind or a
 *  state word; one made of short parts only (`delivery-summary:exec-1:0`)
 *  shows them whole. */
export function messageShortLabel(id: string): string {
  const [, ...after] = id.split(':');
  const parts = [...after].reverse();
  const own = parts.find(part => part.length >= 8 && (/\d/.test(part) || /^[0-9a-f-]+$/i.test(part)))
    ?? parts.find(part => part.length >= 8);
  if (own) return `#${own.slice(0, 8)}`;
  return after.length ? `#${after.join(':')}` : `#${id.slice(0, 8)}`;
}
