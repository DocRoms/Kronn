/**
 * KT-2241 / KT-1914 — the row under a message (read aloud, author kind, the
 * session total and the auth chip) reads its labels from the locale files, in
 * the language of the interface.
 */
import { describe, it, expect, vi } from 'vitest';
import { render, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { dictionaries } from '../../lib/i18n/testing';
import type { UILocale } from '../../lib/i18n';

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
import type { DiscussionMessage } from '../../types/generated';

function message(overrides: Partial<DiscussionMessage> = {}): DiscussionMessage {
  return {
    id: 'msg-locale',
    role: 'Agent',
    channel: 'main',
    content: 'An answer.',
    agent_type: 'ClaudeCode',
    timestamp: '2026-11-20T10:30:00.000Z',
    tokens_used: 10,
    auth_mode: 'override',
    model_tier: null,
    model: null,
    author_pseudo: null,
    author_avatar_email: null,
    lint_report: null,
    session_tokens_at_message: 4200,
    ...overrides,
  } as DiscussionMessage;
}

function renderIn(locale: UILocale, msg: DiscussionMessage) {
  const dict = dictionaries[locale] as Record<string, string>;
  const t = (key: string, ...args: (string | number)[]) =>
    args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), dict[key] ?? key);
  const props: Omit<MessageBubbleProps, 'msg'> = {
    idx: 1, isLastUser: false, isLastAgent: false, isEditing: false, isCopied: false,
    isTtsActive: false, ttsState: 'idle', isExpandedSummary: false, prevUserTs: null,
    defaultAgent: 'ClaudeCode', summaryCache: null, language: locale, sending: false,
    editingText: '', hasFullAccess: false, discussionId: 'disc-locale', projectId: null, t,
    onCopy: vi.fn(), onTts: vi.fn(), onEditStart: vi.fn(), onEditCancel: vi.fn(),
    onEditSubmit: vi.fn(), onEditTextChange: vi.fn(), onRetry: vi.fn(),
    onRetryAgentDispatch: vi.fn(), onExpandSummary: vi.fn(), onNavigate: vi.fn(),
    onReply: vi.fn(), onReplyNavigate: vi.fn(), onDelete: vi.fn(),
  };
  const view = render(<I18nProvider><MessageBubble {...props} msg={msg} /></I18nProvider>);
  return view.container.querySelector('.disc-msg-bubble') as HTMLElement;
}

describe('the row under a message follows the interface language', () => {
  it.each([
    // Each language writes its own punctuation: the French space before the colon stays French.
    ['fr', 'Lire à voix haute', 'clé API', /^session\u00a0: .+ tok$/],
    ['en', 'Read aloud', 'API key', /^session: .+ tok$/],
    ['es', 'Leer en voz alta', 'clave de API', /^sesión: .+ tok$/],
    ['zh', '朗读', 'API 密钥', /^进程：.+ tok$/],
  ] as const)('%s: read aloud, auth chip and session total', (locale, readAloud, apiKey, session) => {
    const bubble = renderIn(locale, message());
    const listen = bubble.querySelector('.disc-tts-btn') as HTMLElement;
    expect(listen.getAttribute('aria-label') ?? listen.textContent).toContain(readAloud);
    expect(bubble.querySelector('.disc-msg-auth-mode')).toHaveTextContent(apiKey);
    expect(bubble.querySelector('.disc-msg-session-tokens')?.textContent).toMatch(session);
  });

  it('writes the human author kind and the anonymous author in the language of the interface', () => {
    const en = renderIn('en', message({ role: 'User', agent_type: null, auth_mode: null, session_tokens_at_message: null }));
    expect(within(en).getByText('· human')).toBeInTheDocument();
    expect(en.querySelector('.disc-msg-author-name')).toHaveTextContent('anonymous');
  });
});
