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
import es from '../../lib/i18n/locales/es';
import fr from '../../lib/i18n/locales/fr';
import zh from '../../lib/i18n/locales/zh';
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

const card = (kind: MessageKind, id = 'kronn-publish:disc-test:fp') => ({
  id, role: 'User', channel: 'main',
  content: '**Ready to publish: one PR per repository**\n\n```kronn-publish\n{"version":1,"discussion_id":"disc-test"}\n```',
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

describe('the id pill of a message Kronn composed the id of (KT-2353)', () => {
  it('shows the head of the card\'s fingerprint, not the « kronn-pu » every card starts with', () => {
    const id = 'kronn-publish:7c9e6679-7425-40de-944b-e07fc1f90ae7:3f2a9b0c41d7e8a5';
    render(<I18nProvider><MessageBubble {...props} msg={card('orchestration', id)} /></I18nProvider>);
    expect(screen.getByText('#3f2a9b0c').closest('button')).toHaveClass('disc-message-id-pill');
    expect(screen.queryByText('#kronn-pu')).toBeNull();
  });

  it('keeps the head of a plain message id', () => {
    const msg = { ...card('standard', '5d1e2f3a-0b4c-4d6e-8f70-9a1b2c3d4e5f'), content: 'Hello' };
    render(<I18nProvider><MessageBubble {...props} msg={msg} /></I18nProvider>);
    expect(screen.getByText('#5d1e2f3a')).toBeInTheDocument();
  });
});

describe('the line above the card (KT-2505)', () => {
  const inLocale = (dictionary: Record<string, string>) => (key: string) => dictionary[key] ?? key;
  const written = (heading: string, kind: MessageKind = 'orchestration') => ({
    ...card(kind), content: card(kind).content.replace('Ready to publish: one PR per repository', heading),
  });

  it('reads in the reader\'s language, whatever language the room wrote it in', () => {
    for (const [dictionary, heading, expected] of [
      [es, 'Ready to publish: one PR per repository', 'Listo para publicar: una PR por repositorio'],
      [zh, 'Prêt à publier : une PR par dépôt', '准备发布：每个仓库一个 PR'],
      [fr, 'Ready to publish: one PR per repository', 'Prêt à publier : une PR par dépôt'],
      [en, 'Prêt à publier : une PR par dépôt', 'Ready to publish: one PR per repository'],
    ] as const) {
      const { unmount } = render(
        <I18nProvider><MessageBubble {...props} t={inLocale(dictionary)} msg={written(heading)} /></I18nProvider>,
      );
      expect(screen.getByText(expected)).toBeInTheDocument();
      if (heading !== expected) expect(screen.queryByText(heading)).toBeNull();
      unmount();
    }
  });

  it('leaves a look-alike\'s own words as written', () => {
    render(<I18nProvider><MessageBubble {...props} t={inLocale(es)} msg={written('Ready to publish: one PR per repository', 'standard')} /></I18nProvider>);
    expect(screen.getByText('Ready to publish: one PR per repository')).toBeInTheDocument();
  });
});
