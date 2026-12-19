/**
 * KT-2369 — in a shared discussion a message a contact wrote is its author's
 * to edit: this side never offers « Edit and resend » on it. A message that did
 * not reach a member says so, in every language, with what to do.
 */
import { afterEach, describe, it, expect, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import type { DiscussionMessage } from '../../types/generated';
import en from '../../lib/i18n/locales/en';
import fr from '../../lib/i18n/locales/fr';
import es from '../../lib/i18n/locales/es';
import zh from '../../lib/i18n/locales/zh';

vi.mock('../../lib/api', async () => {
  const real = await vi.importActual<object>('../../lib/api');
  return {
    ...real,
    config: {
      getUiLanguage: vi.fn().mockResolvedValue('fr'),
      getServerConfig: vi.fn().mockResolvedValue({ pseudo: null, avatar_email: null }),
      getAgentAccess: vi.fn().mockResolvedValue(null),
    },
  };
});

import { MessageBubble, type MessageBubbleProps } from '../MessageBubble';

const LOCALES = { en, fr, es, zh } as const;

function interpolate(text: string, args: readonly (string | number)[]): string {
  return args.reduce<string>((acc, arg, index) => acc.split(`{${index}}`).join(String(arg)), text);
}

function message(overrides: Partial<DiscussionMessage> = {}): DiscussionMessage {
  return {
    id: 'm-1', role: 'User', channel: 'main', content: 'hello', agent_type: null,
    timestamp: '2026-12-11T10:30:00.000Z', tokens_used: 0, auth_mode: null, model_tier: null,
    author_pseudo: 'Bob', author_avatar_email: null, lint_report: null, ...overrides,
  };
}

function props(language: keyof typeof LOCALES): Omit<MessageBubbleProps, 'msg'> {
  const dict = LOCALES[language] as Record<string, string>;
  return {
    idx: 0, isLastUser: true, isLastAgent: false, isEditing: false, isCopied: false,
    isTtsActive: false, ttsState: 'idle', isExpandedSummary: false, prevUserTs: null,
    defaultAgent: 'ClaudeCode', summaryCache: null, language, sending: false,
    editingText: '', hasFullAccess: false, onCopy: () => {}, onTts: () => {},
    onEditStart: () => {}, onEditCancel: () => {}, onEditSubmit: () => {},
    onEditTextChange: () => {}, onRetry: () => {}, onExpandSummary: () => {},
    onNavigate: () => {}, discussionId: 'disc-test', projectId: null,
    t: (key: string, ...args: (string | number)[]) => interpolate(dict[key] ?? key, args),
  };
}

afterEach(cleanup);

describe('a message a contact wrote (KT-2369)', () => {
  it('is not offered « Edit and resend », while a message written here is', () => {
    const { rerender } = render(
      <I18nProvider><MessageBubble {...props('en')} msg={message()} /></I18nProvider>,
    );
    expect(screen.getByLabelText(en['disc.editResend'])).toBeInTheDocument();
    rerender(
      <I18nProvider><MessageBubble {...props('en')} msg={message()} fromPeer="Bob" /></I18nProvider>,
    );
    expect(screen.queryByLabelText(en['disc.editResend'])).toBeNull();
  });
});

describe('a message a member did not receive (KT-2369)', () => {
  it.each(Object.keys(LOCALES) as (keyof typeof LOCALES)[])(
    'names the member and what to do in %s',
    language => {
      const dict = LOCALES[language] as Record<string, string>;
      render(
        <I18nProvider>
          <MessageBubble {...props(language)} msg={message({ author_pseudo: null })} undeliveredTo={['Bob', '']} />
        </I18nProvider>,
      );
      const marker = screen.getByTestId('message-undelivered');
      expect(marker).toHaveTextContent(
        interpolate(dict['disc.notDelivered'], [`Bob, ${dict['disc.deletedContact']}`]),
      );
      expect(marker).toHaveTextContent(
        interpolate(dict['disc.notDeliveredHint'], [`Bob, ${dict['disc.deletedContact']}`]),
      );
    },
  );

  // KT-2409 (review round 5, S1) — a member whose Kronn could not save the
  // message is told apart: sending it again reaches it, no re-pair needed.
  it.each(Object.keys(LOCALES) as (keyof typeof LOCALES)[])(
    'says a member could not save it, apart from a refusal, in %s',
    language => {
      const dict = LOCALES[language] as Record<string, string>;
      const { rerender } = render(
        <I18nProvider>
          <MessageBubble {...props(language)} msg={message({ author_pseudo: null })} undeliveredTo={['Bob']} notStoredBy={['Bob']} />
        </I18nProvider>,
      );
      const marker = () => screen.getByTestId('message-undelivered');
      expect(marker()).toHaveTextContent(interpolate(dict['disc.notDeliveredHintNotStored'], ['Bob']));
      expect(marker()).not.toHaveTextContent(interpolate(dict['disc.notDeliveredHint'], ['Bob']));
      rerender(
        <I18nProvider>
          <MessageBubble {...props(language)} msg={message({ author_pseudo: null })} undeliveredTo={['Bob', 'Carol']} notStoredBy={['Bob']} />
        </I18nProvider>,
      );
      expect(marker()).toHaveTextContent(interpolate(dict['disc.notDeliveredHintNotStored'], ['Bob']));
      // Review round 6 (NIT-4) — the generic line names the others.
      expect(marker()).toHaveTextContent(interpolate(dict['disc.notDeliveredHint'], ['Carol']));
      expect(marker()).not.toHaveTextContent(interpolate(dict['disc.notDeliveredHint'], ['Bob, Carol']));
      // A reason a newer Kronn sent is not guessed: its own line, not the generic one.
      rerender(
        <I18nProvider>
          <MessageBubble {...props(language)} msg={message({ author_pseudo: null })} undeliveredTo={['Bob', 'Dan']} unknownRefusalBy={['Dan']} />
        </I18nProvider>,
      );
      expect(marker()).toHaveTextContent(interpolate(dict['disc.notDeliveredHintUnknown'], ['Dan']));
      expect(marker()).toHaveTextContent(interpolate(dict['disc.notDeliveredHint'], ['Bob']));
      expect(marker()).not.toHaveTextContent(interpolate(dict['disc.notDeliveredHint'], ['Bob, Dan']));
    },
  );

  it('says nothing for a message every member received', () => {
    render(<I18nProvider><MessageBubble {...props('en')} msg={message()} /></I18nProvider>);
    expect(screen.queryByTestId('message-undelivered')).toBeNull();
  });
});
