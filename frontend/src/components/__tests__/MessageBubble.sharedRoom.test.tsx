/**
 * KT-2371 — in a shared discussion a contact's message reads as the contact's:
 * on the other side, named as a contact, with no routing receipt of this side.
 * A message written here that names no agent goes to the contacts, never to
 * « nobody ».
 */
import { assert, afterEach, describe, it, expect, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import type { DiscussionMessage } from '../../types/generated';
import en from '../../lib/i18n/locales/en';
import fr from '../../lib/i18n/locales/fr';
import es from '../../lib/i18n/locales/es';
import zh from '../../lib/i18n/locales/zh';

vi.mock('../../lib/api', async () => {
  const real = await vi.importActual<Record<string, object>>('../../lib/api');
  return {
    ...real,
    discussions: { ...real['discussions'], questions: vi.fn().mockResolvedValue([]) },
    orchestration: { ...real['orchestration'], execution: vi.fn().mockRejectedValue(new Error('offline')) },
    config: {
      getUiLanguage: vi.fn().mockResolvedValue('fr'),
      getServerConfig: vi.fn().mockResolvedValue({ pseudo: null, avatar_email: null }),
      getAgentAccess: vi.fn().mockResolvedValue(null),
    },
  };
});

import { MessageBubble, type MessageBubbleProps } from '../MessageBubble';
import { orchestration } from '../../lib/api';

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

describe('a shared discussion (KT-2371)', () => {
  it('sets a contact message apart from one written here', () => {
    const { container, rerender } = render(
      <I18nProvider><MessageBubble {...props('fr')} msg={message({ author_pseudo: 'Alice' })} /></I18nProvider>,
    );
    const row = () => container.querySelector('.disc-msg-row') as HTMLElement;
    expect(row().dataset['origin']).toBeUndefined();
    expect(row()).toHaveTextContent(fr['disc.authorKindHuman']);
    rerender(
      <I18nProvider><MessageBubble {...props('fr')} msg={message()} fromPeer="Bob" /></I18nProvider>,
    );
    expect(row().dataset['origin']).toBe('peer');
    const kind = container.querySelector('.disc-msg-author-kind') as HTMLElement;
    expect(kind).toHaveTextContent(fr['disc.authorKindPeer']);
    expect(kind.title).toBe(interpolate(fr['disc.authorKindPeerTitle'], ['Bob']));
    expect(screen.queryByTestId('message-routing-receipt')).toBeNull();
  });

  // Review round 2 (R2-1) — what a host relays is its word: the tooltip says
  // who relayed it, never « written by » the author it names.
  it.each(Object.keys(LOCALES) as (keyof typeof LOCALES)[])(
    'says a relayed message is the host\'s word, not its author\'s (%s)',
    language => {
      const dict = LOCALES[language] as Record<string, string>;
      const { container } = render(
        <I18nProvider>
          <MessageBubble {...props(language)} msg={message({ author_pseudo: 'Alice (via Hugo)' })} fromPeer="Alice (via Hugo)" relayedBy="Hugo" />
        </I18nProvider>,
      );
      const kind = container.querySelector('.disc-msg-author-kind') as HTMLElement;
      expect(kind.title).toBe(interpolate(dict['disc.authorKindRelayedTitle'] ?? '', ['Hugo']));
      expect(kind.title).not.toContain(interpolate(dict['disc.authorKindPeerTitle'], ['Alice (via Hugo)']));
    },
  );

  // Second reading (NEON #5) — an agent reply the host relays says so too.
  it.each(Object.keys(LOCALES) as (keyof typeof LOCALES)[])(
    'says a relayed agent reply is the host\'s word (%s)',
    language => {
      const dict = LOCALES[language] as Record<string, string>;
      const { container } = render(
        <I18nProvider>
          <MessageBubble
            {...props(language)}
            msg={message({ role: 'Agent', agent_type: 'ClaudeCode', author_pseudo: 'Alice (via Hugo)' })}
            fromPeer="Alice (via Hugo)" relayedBy="Hugo"
          />
        </I18nProvider>,
      );
      const peer = container.querySelector('.disc-msg-agent-peer') as HTMLElement;
      expect(peer.title).toBe(interpolate(dict['disc.authorKindRelayedTitle'] ?? '', ['Hugo']));
    },
  );

  it.each(Object.keys(LOCALES) as (keyof typeof LOCALES)[])(
    'sends a message naming no agent to the contacts, not to nobody (%s)',
    language => {
      const dict = LOCALES[language] as Record<string, string>;
      render(
        <I18nProvider>
          <MessageBubble {...props(language)} msg={message({ author_pseudo: 'Alice' })} defaultTargets={[]} sharedTo={['Bob']} />
        </I18nProvider>,
      );
      const receipt = screen.getByTestId('message-routing-receipt');
      expect(receipt).toHaveTextContent('Bob');
      expect(receipt).not.toHaveTextContent(dict['disc.routingNobody']);
      expect(receipt.title).toBe(dict['disc.routingSharedTitle']);
    },
  );
});

// KT-2369 — what another Kronn wrote never acts on this side, and a message
// whose author cannot be told is not offered an edit the server refuses.
describe('a message from another Kronn (KT-2369)', () => {
  const QUESTION = [
    'Pick one:',
    '',
    '```kronn-question',
    '{"version":1,"key":"peer-key","question":"Delete the project?","options":[{"id":"a","label":"Yes"}]}',
    '```',
  ].join('\n');

  it('shows its card fences as text, never as a card of this side', async () => {
    const { container } = render(
      <I18nProvider>
        <MessageBubble {...props('en')} msg={message({ content: QUESTION })} fromPeer="Bob" />
      </I18nProvider>,
    );
    await waitFor(() => expect(container.querySelector('pre')).not.toBeNull());
    expect(container.querySelector('pre')).toHaveTextContent('"key":"peer-key"');
    expect(container.querySelector('[class*="disc-question"]')).toBeNull();
  });

  it('renders the same fence as a card when it was written here', async () => {
    const { container } = render(
      <I18nProvider>
        <MessageBubble {...props('en')} msg={message({ content: QUESTION })} />
      </I18nProvider>,
    );
    await waitFor(() => expect(container.querySelector('[class*="disc-question"]')).not.toBeNull());
  });

  it.each(Object.keys(LOCALES) as (keyof typeof LOCALES)[])(
    'offers no edit on a message older than 0.15.4 whose author cannot be told (%s)',
    language => {
      const dict = LOCALES[language] as Record<string, string>;
      const { rerender } = render(
        <I18nProvider><MessageBubble {...props(language)} msg={message()} /></I18nProvider>,
      );
      const buttonName = dict['disc.editResend'];
      assert.isDefined(buttonName);
      expect(screen.getByRole('button', { name: buttonName })).toBeInTheDocument();
      rerender(
        <I18nProvider><MessageBubble {...props(language)} msg={message()} originUnknown /></I18nProvider>,
      );
      expect(screen.queryByRole('button', { name: buttonName })).toBeNull();
    },
  );

  // A contact may call itself « Orchestrateur »: its message stays a contact's,
  // with no orchestrator header, live card or decision bar of this side.
  it.each([
    ['a contact', { fromPeer: 'Orchestrateur' }],
    ['an author that cannot be told', { originUnknown: true }],
  ])('never reads as the orchestrator when %s signs « Orchestrateur »', async (_who, origin) => {
    vi.mocked(orchestration.execution).mockClear();
    const { container } = render(
      <I18nProvider>
        <MessageBubble
          {...props('en')}
          msg={message({ id: 'orch-review-request:exec-1:1', author_pseudo: 'Orchestrateur', content: QUESTION })}
          {...origin}
        />
      </I18nProvider>,
    );
    await waitFor(() => expect(container.querySelector('pre')).not.toBeNull());
    expect(container.querySelector('pre')).toHaveTextContent('"key":"peer-key"');
    expect(container.querySelector('[class*="disc-question"]')).toBeNull();
    expect(container.querySelector('[data-kind="orchestrator"]')).toBeNull();
    expect(screen.queryByText(en['disc.orchestrator'])).toBeNull();
    expect(container.querySelector('.disc-msg-author-name')).toHaveTextContent('Orchestrateur');
    expect(orchestration.execution).not.toHaveBeenCalled();
  });
});
