/**
 * KT-2353 — the composer names a message as its bubble does: replying to the
 * publication card shows its fingerprint, never the « kronn-pu » every card
 * id starts with.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render } from '@testing-library/react';
import { ChatInput } from '../ChatInput';
import type { Discussion, DiscussionMessage } from '../../types/generated';
import { autoTriggersApi, config as configApi, discussions as discussionsApi } from '../../lib/api';

const disc = {
  id: 'd-reply', title: 'Reply', project_id: null, agent: 'ClaudeCode', language: 'en',
  participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0,
  skill_ids: [], profile_ids: [], directive_ids: [], archived: false, pinned: false,
  workspace_mode: 'Direct', workspace_path: null, worktree_branch: null, tier: 'Default',
  pin_first_message: false, summary_cache: null, summary_up_to_msg_idx: null, shared_id: null,
  shared_with: [], workflow_run_id: null,
  created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
} as unknown as Discussion;

const CARD_ID = 'kronn-publish:7c9e6679-7425-40de-944b-e07fc1f90ae7:3f2a9b0c41d7e8a5';

const card = {
  id: CARD_ID, role: 'User', channel: 'main', content: '**Ready to publish: one PR per repository**',
  agent_type: null, timestamp: '2026-12-01T00:00:00Z', tokens_used: 0, auth_mode: null,
  author_pseudo: 'Orchestrateur', kind: 'orchestration',
} as unknown as DiscussionMessage;

const t = (key: string, ...args: unknown[]) => (args.length ? `${key}(${args.join('|')})` : key);

beforeEach(() => {
  vi.spyOn(autoTriggersApi, 'listDisabled').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'participants').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'nativeAgentMode').mockResolvedValue({ disabled: false });
  vi.spyOn(configApi, 'getServerConfig').mockResolvedValue({ discussion_notes_enabled: true } as never);
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

describe('the message a composer strip names', () => {
  it('shows the replied card by its fingerprint, as its bubble does', async () => {
    await act(async () => {
      render(
        <ChatInput
          discussion={disc} agents={[]} sending={false} disabled={false}
          ttsEnabled={false} ttsState="idle" worktreeError={null}
          onWorktreeErrorDismiss={vi.fn()} onWorktreeRetry={vi.fn()}
          availableSkills={[]} availableDirectives={[]}
          replyTarget={card} onCancelReply={vi.fn()}
          partialPending partialPendingMessageId={CARD_ID} onPartialPendingForce={vi.fn()}
          onSend={vi.fn()} onStop={vi.fn()} onOrchestrate={vi.fn()}
          onTtsToggle={vi.fn()} isAgentRestricted={() => false}
          toast={vi.fn() as never} t={t}
        />,
      );
    });
    expect(document.querySelector('.disc-reply-composer-preview code')).toHaveTextContent(/^#3f2a9b0c$/);
    expect(document.querySelector('.disc-partial-pending-id')).toHaveTextContent(/^#3f2a9b0c$/);
  });

  it('quotes the card by its title in the reader\'s language, never its fence or the room id', async () => {
    const room = '7c9e6679-7425-40de-944b-e07fc1f90ae7';
    const posted = {
      ...card,
      content: `**Prêt à publier : une PR par dépôt**\n\n\`\`\`kronn-publish\n{"discussion_id":"${room}","version":1}\n\`\`\``,
    };
    const english = (key: string, ...args: unknown[]) =>
      key === 'publish.ready' ? 'Ready to publish: one PR per repository' : t(key, ...args);
    await act(async () => {
      render(
        <ChatInput
          discussion={disc} agents={[]} sending={false} disabled={false}
          ttsEnabled={false} ttsState="idle" worktreeError={null}
          onWorktreeErrorDismiss={vi.fn()} onWorktreeRetry={vi.fn()}
          availableSkills={[]} availableDirectives={[]}
          replyTarget={posted} onCancelReply={vi.fn()}
          onSend={vi.fn()} onStop={vi.fn()} onOrchestrate={vi.fn()}
          onTtsToggle={vi.fn()} isAgentRestricted={() => false}
          toast={vi.fn() as never} t={english}
        />,
      );
    });
    const excerpt = document.querySelector('.disc-reply-composer-preview small');
    expect(excerpt).toHaveTextContent(/^Ready to publish: one PR per repository$/);
    for (const raw of ['```', 'kronn-publish', 'discussion_id', room, '**', 'Prêt']) {
      expect(excerpt?.textContent).not.toContain(raw);
    }
  });
});
