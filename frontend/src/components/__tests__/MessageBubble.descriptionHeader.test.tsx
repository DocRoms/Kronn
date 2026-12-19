/**
 * KT-2343 — a custom-API helper message heads its description with a header
 * the server writes in English for the model. In Discussions the person
 * reads it in the language of the interface, on a line of its own, in a
 * helper conversation only; editing keeps the stored text.
 */
import { describe, it, expect, vi } from 'vitest';
import { fireEvent, render, within } from '@testing-library/react';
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
import { DESCRIPTION_HEADER, MASKED_DESCRIPTION_HEADER } from '../customApiAiHelperUtils';
import type { DiscussionMessage } from '../../types/generated';

function message(content: string): DiscussionMessage {
  return {
    id: 'msg-helper',
    role: 'User',
    channel: 'main',
    content,
    agent_type: null,
    timestamp: '2026-12-13T10:30:00.000Z',
    tokens_used: 0,
    auth_mode: null,
    model_tier: null,
    model: null,
    author_pseudo: null,
    author_avatar_email: null,
    lint_report: null,
    session_tokens_at_message: null,
  } as DiscussionMessage;
}

function renderIn(locale: UILocale, msg: DiscussionMessage, isLastUser = false, customApiHelper = true) {
  const dict = dictionaries[locale] as Record<string, string>;
  const t = (key: string, ...args: (string | number)[]) =>
    args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), dict[key] ?? key);
  const onEditStart = vi.fn();
  const props: Omit<MessageBubbleProps, 'msg'> = {
    idx: 1, isLastUser, isLastAgent: false, isEditing: false, isCopied: false,
    isTtsActive: false, ttsState: 'idle', isExpandedSummary: false, prevUserTs: null,
    defaultAgent: 'ClaudeCode', summaryCache: null, language: locale, sending: false,
    editingText: '', hasFullAccess: false, discussionId: 'disc-helper', customApiHelper, projectId: null, t,
    onCopy: vi.fn(), onTts: vi.fn(), onEditStart, onEditCancel: vi.fn(),
    onEditSubmit: vi.fn(), onEditTextChange: vi.fn(), onRetry: vi.fn(),
    onRetryAgentDispatch: vi.fn(), onExpandSummary: vi.fn(), onNavigate: vi.fn(),
    onReply: vi.fn(), onReplyNavigate: vi.fn(), onDelete: vi.fn(),
  };
  const view = render(<I18nProvider><MessageBubble {...props} msg={msg} /></I18nProvider>);
  return { bubble: view.container.querySelector('.disc-msg-bubble') as HTMLElement, container: view.container, onEditStart, dict };
}

const BODY = '    Use token=***REDACTED*** on staging\n\n=== ÉTAT ACTUEL DU FORMULAIRE ===\n- name : Svc';

describe('the helper description header reads in the language of the interface', () => {
  it.each([
    ['fr', '=== DESCRIPTION (version masquée) ===', '=== DESCRIPTION ==='],
    ['en', '=== DESCRIPTION (masked version) ===', '=== DESCRIPTION ==='],
    ['es', '=== DESCRIPCIÓN (versión ocultada) ===', '=== DESCRIPCIÓN ==='],
    ['zh', '=== 描述（已隐藏的版本）===', '=== 描述 ==='],
  ] as const)('%s: both headers', (locale, masked, plain) => {
    const shown = renderIn(locale, message(`${MASKED_DESCRIPTION_HEADER}\n${BODY}`)).bubble;
    expect(shown.textContent).toContain(masked);
    expect(shown.textContent).not.toContain(MASKED_DESCRIPTION_HEADER);
    expect(shown.textContent).toContain('ÉTAT ACTUEL DU FORMULAIRE');
    const placed = renderIn(locale, message(`${DESCRIPTION_HEADER}\n${BODY}`)).bubble;
    expect(placed.textContent).toContain(plain);
  });

  it('shows the header on a line of its own, above the description', () => {
    const { bubble } = renderIn('fr', message(`${MASKED_DESCRIPTION_HEADER}\n${BODY}`));
    const header = Array.from(bubble.querySelectorAll('p, pre, code'))
      .find(element => element.textContent?.includes('=== DESCRIPTION (version masquée) ==='));
    expect(header).toBeDefined();
    expect(header?.textContent).not.toContain('Use token');
    const description = Array.from(bubble.querySelectorAll('pre, code'))
      .find(element => element.textContent?.includes('Use token=***REDACTED*** on staging'));
    expect(description).toBeDefined();
  });

  it('leaves the header as written outside a helper conversation', () => {
    const { bubble } = renderIn('fr', message(`${MASKED_DESCRIPTION_HEADER}\n${BODY}`), false, false);
    expect(bubble.textContent).toContain(MASKED_DESCRIPTION_HEADER);
    expect(bubble.textContent).not.toContain('=== DESCRIPTION (version masquée) ===');
  });

  it('leaves a header that does not open the message as written', () => {
    const content = `Question first\n${MASKED_DESCRIPTION_HEADER}\n    words`;
    const { bubble } = renderIn('fr', message(content));
    expect(bubble.textContent).toContain(MASKED_DESCRIPTION_HEADER);
  });

  it('edits the stored text, header included', () => {
    const content = `${MASKED_DESCRIPTION_HEADER}\n${BODY}`;
    const { bubble, container, onEditStart, dict } = renderIn('fr', message(content), true);
    expect(bubble.textContent).toContain('=== DESCRIPTION (version masquée) ===');
    fireEvent.click(within(container).getByLabelText(dict['disc.editResend']));
    expect(onEditStart).toHaveBeenCalledWith('msg-helper', content);
  });
});
