// KT-1870 — no control may depend on a width or on hover. jsdom evaluates
// neither media queries nor :hover, so each case reads the real stylesheet
// for the narrow / touch rule and drives the control itself.
import { useState } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cssText, maxWidthBlock } from '../../test/cssBlocks';

/** Every `@media (max-width: <px>px)` block of a stylesheet, joined. */
const allMaxWidthBlocks = (text: string, px: number): string => {
  const blocks: string[] = [];
  for (let at = text.indexOf(`@media (max-width: ${px}px)`); at >= 0; at = text.indexOf(`@media (max-width: ${px}px)`, at + 1)) {
    blocks.push(maxWidthBlock(text.slice(at), px));
  }
  return blocks.join('\n');
};

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ locale: 'en', setLocale: () => {}, t: (key: string) => key }),
}));

import { PromptVariableControlEditor } from '../workflows/PromptVariableControlEditor';
import { QueuedMessages } from '../MessageVariants';
import { MessageCompactContext } from '../messageKinds';
import type { PromptVariable } from '../../types/generated';
import type { QueuedMessage } from '../../hooks/useMessageQueue';

const SRC = join(__dirname, '..', '..');
const WORKFLOWS_CSS = cssText(join(SRC, 'pages', 'WorkflowsPage.css'));
const DISCUSSIONS_CSS = cssText(join(SRC, 'pages', 'DiscussionsPage.css'));
const MESSAGE_CSS = cssText(join(SRC, 'components', 'Message.css'));
const GIT_CSS = cssText(join(SRC, 'components', 'GitPanel.css'));

afterEach(() => cleanup());

function EditorHarness({ onChange }: { onChange: (variable: PromptVariable) => void }) {
  const [variable, setVariable] = useState<PromptVariable>({
    name: 'language', label: 'Language', placeholder: 'Choose', description: null, required: true,
    source: 'user_input', source_ref: null, allow_manual_override: false,
    control: {
      type: 'select',
      options: [
        { value: 'fr', label: 'French', enabled: true },
        { value: 'en', label: 'English', enabled: true },
      ],
      default_value: 'fr',
    },
  });
  return <PromptVariableControlEditor variable={variable} onChange={next => { setVariable(next); onChange(next); }} />;
}

describe('a prompt-variable option at 400 px', () => {
  it('keeps move and delete in the narrow layout', () => {
    const narrow = allMaxWidthBlocks(WORKFLOWS_CSS, 760);
    expect(narrow).toContain('.prompt-variable-option');
    expect(narrow).not.toMatch(/\.prompt-variable-option[^{]*\{[^}]*display:\s*none/);
  });

  it('moves and deletes an option', () => {
    const onChange = vi.fn();
    render(<EditorHarness onChange={onChange} />);
    fireEvent.click(screen.getAllByRole('button', { name: 'variables.optionMoveDown' })[0]);
    expect(onChange.mock.lastCall?.[0].control.options.map((o: { value: string }) => o.value)).toEqual(['en', 'fr']);
    fireEvent.click(screen.getAllByRole('button', { name: 'variables.optionRemove' })[0]);
    expect(onChange.mock.lastCall?.[0].control.options.map((o: { value: string }) => o.value)).toEqual(['fr']);
  });
});

describe('a queued message without hover', () => {
  const queued = [{ id: 'q-1', content: 'later', status: 'queued' }] as unknown as QueuedMessage[];

  it('has no rule that hides its actions until hovered', () => {
    for (const css of [MESSAGE_CSS, DISCUSSIONS_CSS]) {
      expect(css).not.toMatch(/(kr-message-action|disc-queued)[^{]*\{[^}]*(opacity:\s*0;|display:\s*none|visibility:\s*hidden)/);
    }
  });

  it.each([false, true])('is cancelled with compact=%s', async compact => {
    const onRemove = vi.fn();
    render(
      <MessageCompactContext.Provider value={compact}>
        <QueuedMessages messages={queued} onCopy={() => {}} onRetry={() => {}} onRemove={onRemove} onClearAll={() => {}} />
      </MessageCompactContext.Provider>,
    );
    if (compact) {
      fireEvent.click(screen.getByRole('button', { name: 'disc.message.actions' }));
      fireEvent.click(await screen.findByRole('menuitem', { name: 'disc.queuedCancel' }));
    } else {
      fireEvent.click(screen.getByRole('button', { name: 'disc.queuedCancel' }));
    }
    expect(onRemove).toHaveBeenCalledWith('q-1');
  });
});

describe('a diff line on a touch screen', () => {
  it('shows its comment button without hover', () => {
    const start = GIT_CSS.indexOf('@media (hover: none), (pointer: coarse)');
    expect(start).toBeGreaterThanOrEqual(0);
    const block = GIT_CSS.slice(start, GIT_CSS.indexOf('}\n}', start));
    expect(block).toMatch(/\.git-diff-comment-btn\s*\{\s*opacity:\s*1;/);
  });
});

// KT-1898 — the discussion header is a DetailHeader: its title wraps whole
// (DetailHeader.test.tsx) and the agent line under it wraps instead of scrolling.
describe('the discussion header at 400 px', () => {
  // The line scrolls sideways as on a wide screen: wrapping it made the header 540 px high.
  it('keeps the agent line on one row', () => {
    const narrow = allMaxWidthBlocks(DISCUSSIONS_CSS, 639);
    expect(narrow).not.toMatch(/\.disc-room-header-line \.kr-header-line-track\s*\{/);
  });
});
