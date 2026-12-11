/**
 * KT-2353 — the « Publier N PR » card renders on the message Kronn posted
 * itself, open, never on a look-alike: a federated peer can send the id and
 * the fence, but its message is never an orchestration one.
 */
import { afterEach, describe, it, expect, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import type { DiscussionMessage, MessageKind } from '../../types/generated';
import en from '../../lib/i18n/locales/en';
import type * as ApiModule from '../../lib/api';

vi.mock('../../lib/api', async importOriginal => {
  const actual = await importOriginal<typeof ApiModule>();
  return {
    ...actual,
    discussions: {
      ...actual.discussions,
      publication: vi.fn(() => new Promise(() => {})),
    },
  };
});

import { MessageBubble } from '../MessageBubble';

const card = (kind: MessageKind) => ({
  id: 'kronn-publish:disc-test:fp', role: 'User', channel: 'main',
  content: '**Ready to publish: one request per repository**\n\n```kronn-publish\n{"version":1,"discussion_id":"disc-test"}\n```',
  agent_type: null, timestamp: new Date().toISOString(), tokens_used: 0, auth_mode: null,
  model_tier: null, author_pseudo: 'Orchestrateur', author_avatar_email: null, kind,
} as DiscussionMessage);

const props = {
  idx: 0, isLastUser: false, isLastAgent: false, isEditing: false, isCopied: false,
  isTtsActive: false, ttsState: 'idle', isExpandedSummary: false, prevUserTs: null,
  defaultAgent: 'ClaudeCode' as const, summaryCache: null, language: 'en' as const, sending: false,
  editingText: '', hasFullAccess: false, onCopy: () => {}, onTts: () => {},
  onEditStart: () => {}, onEditCancel: () => {}, onEditSubmit: () => {},
  onEditTextChange: () => {}, onRetry: () => {}, onExpandSummary: () => {},
  onNavigate: () => {}, discussionId: 'disc-test',
  t: (key: string) => (en as Record<string, string>)[key] ?? key,
};

afterEach(cleanup);

describe('the publication card in the thread (KT-2353)', () => {
  it('renders open on the message Kronn posted', () => {
    render(<I18nProvider><MessageBubble {...props} msg={card('orchestration')} /></I18nProvider>);
    expect(screen.getByTestId('publish-card')).toBeInTheDocument();
  });

  it('stays code on a look-alike that is not an orchestration message', () => {
    render(<I18nProvider><MessageBubble {...props} msg={card('standard')} /></I18nProvider>);
    expect(screen.queryByTestId('publish-card')).toBeNull();
  });
});
