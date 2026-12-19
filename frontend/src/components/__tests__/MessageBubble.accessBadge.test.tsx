/**
 * KT-2526 — an agent turn's access badge shows the access that turn ran with,
 * stored on its message, not the room's level of today. A message with no
 * record (older than the record, or unreadable) follows the room's level.
 */
import { describe, it, expect, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';

vi.mock('../../lib/api', async () => {
  const real = await vi.importActual<object>('../../lib/api');
  return { ...real, config: { getUiLanguage: vi.fn().mockResolvedValue('fr') } };
});

import { MessageBubble } from '../MessageBubble';
import type { DiscussionMessage } from '../../types/generated';

function makeMessage(over: Partial<DiscussionMessage>): DiscussionMessage {
  return {
    id: 'msg-access',
    role: 'Agent',
    channel: 'main',
    content: 'Done.',
    agent_type: 'ClaudeCode',
    timestamp: new Date().toISOString(),
    tokens_used: 0,
    auth_mode: null,
    ...over,
  };
}

const baseProps = {
  idx: 0, isLastUser: false, isLastAgent: false, isEditing: false, isCopied: false,
  isTtsActive: false, ttsState: 'idle' as const, isExpandedSummary: false, prevUserTs: null,
  defaultAgent: 'ClaudeCode' as const, summaryCache: null, language: 'en', sending: false,
  editingText: '', onCopy: () => {}, onTts: () => {}, onEditStart: () => {},
  onEditCancel: () => {}, onEditSubmit: () => {}, onEditTextChange: () => {}, onRetry: () => {},
  onExpandSummary: () => {}, discussionId: 'disc-access', projectId: null, onNavigate: () => {},
  t: (key: string) => key,
};

/** `room` is the agent's level in force in the room now. */
function renderBubble(
  over: Partial<DiscussionMessage>,
  room: { full: boolean; migrated?: boolean },
) {
  return render(
    <I18nProvider>
      <MessageBubble
        {...baseProps}
        hasFullAccess={room.full}
        fullAccessMigrated={room.migrated}
        msg={makeMessage(over)}
      />
    </I18nProvider>,
  );
}

describe('MessageBubble — the access badge of a turn', () => {
  it('keeps Full access on a turn that ran at Full once the room is lowered to Standard', () => {
    renderBubble({ access: { level: 'full' } }, { full: false });
    const badge = screen.getByTestId('msg-access-badge');
    expect(badge.textContent).toContain('trust.level.full');
    expect(badge.getAttribute('data-migrated')).toBeNull();
  });

  it('keeps the former-setting wording on a turn the old switch ran unconfined', () => {
    renderBubble({ access: { level: 'full', migrated: true } }, { full: false });
    const badge = screen.getByTestId('msg-access-badge');
    expect(badge.textContent).toContain('access.agent.migrated');
    expect(badge.textContent).not.toContain('trust.level.full');
  });

  it('shows no badge on a turn that ran at Standard once the room is raised to Full', () => {
    renderBubble({ access: { level: 'standard' } }, { full: true });
    expect(screen.queryByTestId('msg-access-badge')).toBeNull();
  });

  it('shows no badge on a turn that ran at Trusted in a room now at Full', () => {
    renderBubble({ access: { level: 'trusted' } }, { full: true });
    expect(screen.queryByTestId('msg-access-badge')).toBeNull();
  });

  it('says Full access on a turn that ran at Full, whatever wording the room uses now', () => {
    renderBubble({ access: { level: 'full' } }, { full: true, migrated: true });
    expect(screen.getByTestId('msg-access-badge').textContent).toContain('trust.level.full');
  });

  it.each([
    ['no record', {}],
    ['a null record', { access: null }],
  ] as const)('follows the room level on a turn with %s', (_label, over) => {
    const { unmount } = renderBubble(over, { full: true });
    expect(screen.getByTestId('msg-access-badge').textContent).toContain('trust.level.full');
    unmount();
    const migrated = renderBubble(over, { full: true, migrated: true });
    expect(screen.getByTestId('msg-access-badge').textContent).toContain('access.agent.migrated');
    migrated.unmount();
    renderBubble(over, { full: false });
    expect(screen.queryByTestId('msg-access-badge')).toBeNull();
  });

  it('never badges a human message', () => {
    renderBubble({ role: 'User', agent_type: null }, { full: true });
    expect(screen.queryByTestId('msg-access-badge')).toBeNull();
  });
});
