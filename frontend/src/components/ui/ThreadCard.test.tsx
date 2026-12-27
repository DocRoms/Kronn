// KT-1903 — ThreadCard: a section named by its title, a state badge that is
// read, a resolved or refused card folded to one disclosure line, the primary
// action last, Ctrl/Cmd+Enter in a field running it, and the focus kept when
// the card resolves under it.
import { describe, expect, it, vi } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ThreadCard, type ThreadCardState } from './ThreadCard';
import { cssRules } from '../../styles/themeAudit';
import { describeViolations, runAxe } from '../../test/axe';

vi.mock('../../lib/I18nContext', () => ({ useT: () => ({ t: (key: string) => key }) }));

const HERE = dirname(fileURLToPath(import.meta.url));
const CSS = readFileSync(join(HERE, 'ThreadCard.css'), 'utf8');

describe('ThreadCard', () => {
  it('keeps an uncontrolled card open without a state or primary action', () => {
    render(
      <ThreadCard kind="action" title="Review" foldable defaultExpanded
        expanded={undefined} state={undefined} primary={undefined}>
        <p>Changes</p>
      </ThreadCard>,
    );
    const card = screen.getByRole('region', { name: 'Review' });
    expect(card).not.toHaveAttribute('data-state');
    expect(within(card).getByText('Changes')).toBeVisible();
    expect(within(card).getAllByRole('button')).toHaveLength(1);
  });

  it('is a section named by its title, with its icon and its state read as words', () => {
    render(
      <ThreadCard kind="question" icon={<svg data-testid="icon" />} title="Which one?" state="pending" meta="KT-1">
        <p>Body</p>
      </ThreadCard>,
    );
    const card = screen.getByRole('region', { name: 'Which one?' });
    expect(card).toHaveAttribute('data-kind', 'question');
    expect(card).toHaveAttribute('data-state', 'pending');
    expect(within(card).getByRole('heading', { level: 2, name: 'Which one?' })).toBeInTheDocument();
    expect(card).toHaveTextContent('ui.threadCard.state.pending');
    expect(card).toHaveTextContent('KT-1');
    expect(within(card).getByText('Body')).toBeVisible();
    // A pending card has nothing to fold.
    expect(within(card).queryByRole('button')).toBeNull();
  });

  it('can be an article, and names its state in the caller\'s words', () => {
    render(<ThreadCard kind="action" as="article" title="Launch" state="resolved" stateLabel="Completed" />);
    const card = screen.getByRole('article', { name: 'Launch' });
    expect(card).toHaveTextContent('Completed');
    expect(card).not.toHaveTextContent('ui.threadCard.state.resolved');
  });

  it.each<[ThreadCardState, string]>([
    ['resolved', 'Option A — by Romu'],
    ['refused', 'Out of scope'],
  ])('folds a %s card to one disclosure line that opens its body', async (state, summary) => {
    const user = userEvent.setup();
    render(
      <ThreadCard kind="question" title="Which one?" state={state} summary={summary} primary={{ label: 'Reopen', onClick: () => {} }}>
        <p>The whole body</p>
      </ThreadCard>,
    );
    const line = screen.getByRole('button', { name: summary });
    expect(line).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByText('The whole body')).not.toBeVisible();
    expect(screen.queryByRole('button', { name: 'Reopen' })).toBeNull();

    await user.click(line);
    expect(line).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('The whole body')).toBeVisible();
    expect(document.getElementById(line.getAttribute('aria-controls')!)).toContainElement(screen.getByText('The whole body'));
    expect(screen.getByRole('button', { name: 'Reopen' })).toBeVisible();
  });

  it('draws no badge on a read-only card, and folds it only when asked', () => {
    const { rerender } = render(<ThreadCard kind="export" title="Export"><p>Rows</p></ThreadCard>);
    const card = screen.getByRole('region', { name: 'Export' });
    expect(card).not.toHaveAttribute('data-state');
    expect(card.querySelector('.ui-status-badge')).toBeNull();
    expect(screen.getByText('Rows')).toBeVisible();

    rerender(<ThreadCard kind="context" title="Context" foldable summary="3 files"><p>Rows</p></ThreadCard>);
    expect(screen.getByRole('button', { name: '3 files' })).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByText('Rows')).not.toBeVisible();
  });

  it('puts the secondary actions first and the primary last, the primary drawn as such', () => {
    render(
      <ThreadCard
        kind="question"
        title="Which one?"
        state="pending"
        actions={[{ label: 'Comment', onClick: () => {} }, { label: 'Decline', onClick: () => {}, variant: 'ghost' }]}
        primary={{ label: 'Answer', onClick: () => {} }}
        footerNote={<span>Sent</span>}
      />,
    );
    const footer = document.querySelector('.ui-thread-card-footer')!;
    const buttons = within(footer as HTMLElement).getAllByRole('button');
    expect(buttons.map(b => b.textContent)).toEqual(['Comment', 'Decline', 'Answer']);
    // Tinted, not solid (KT-1899): Send stays the discussion's one solid button.
    expect(buttons[2]).toHaveAttribute('data-primary', 'true');
    expect(buttons[2]).toHaveClass('ui-thread-card-primary');
    expect(buttons[2]).not.toHaveAttribute('data-variant', 'primary');
    expect(buttons[1]).toHaveAttribute('data-variant', 'ghost');
    expect(footer.firstElementChild).toHaveTextContent('Sent');
  });

  it('marks a busy primary and holds it', async () => {
    const onClick = vi.fn();
    render(<ThreadCard kind="action" title="Run" state="pending" primary={{ label: 'Launch', onClick, busy: true }} />);
    const launch = screen.getByRole('button', { name: 'Launch' });
    expect(launch).toBeDisabled();
    expect(launch).toHaveAttribute('aria-busy', 'true');
  });

  it('runs the primary on Ctrl+Enter or Cmd+Enter in a field of the body, never when it is held', async () => {
    const user = userEvent.setup();
    const onClick = vi.fn();
    const { rerender } = render(
      <ThreadCard kind="question" title="Which one?" state="pending" primary={{ label: 'Answer', onClick }}>
        <textarea aria-label="Note" />
        <span tabIndex={0}>Not a field</span>
      </ThreadCard>,
    );
    await user.click(screen.getByRole('textbox', { name: 'Note' }));
    await user.keyboard('{Control>}{Enter}{/Control}');
    await user.keyboard('{Meta>}{Enter}{/Meta}');
    expect(onClick).toHaveBeenCalledTimes(2);
    // A plain Enter is a new line, not a send.
    await user.keyboard('{Enter}');
    expect(onClick).toHaveBeenCalledTimes(2);
    // Outside a field the shortcut is not the card's.
    screen.getByText('Not a field').focus();
    await user.keyboard('{Control>}{Enter}{/Control}');
    expect(onClick).toHaveBeenCalledTimes(2);

    rerender(
      <ThreadCard kind="question" title="Which one?" state="pending" primary={{ label: 'Answer', onClick, disabled: true }}>
        <textarea aria-label="Note" />
      </ThreadCard>,
    );
    await user.click(screen.getByRole('textbox', { name: 'Note' }));
    await user.keyboard('{Control>}{Enter}{/Control}');
    expect(onClick).toHaveBeenCalledTimes(2);
  });

  it('keeps the focus on the card when it resolves under the button that was pressed', async () => {
    const user = userEvent.setup();
    function Resolving() {
      const [state, setState] = useState<ThreadCardState>('pending');
      return (
        <ThreadCard
          kind="question"
          title="Which one?"
          state={state}
          summary="Answered"
          primary={state === 'pending' ? { label: 'Answer', onClick: () => setState('resolved') } : undefined}
        />
      );
    }
    render(<Resolving />);
    await user.click(screen.getByRole('button', { name: 'Answer' }));
    expect(screen.getByRole('button', { name: 'Answered' })).toHaveFocus();
  });

  it('leaves the focus alone when it is elsewhere as the card resolves', () => {
    const { rerender } = render(
      <>
        <button type="button">Elsewhere</button>
        <ThreadCard kind="question" title="Which one?" state="pending" summary="Answered" />
      </>,
    );
    screen.getByRole('button', { name: 'Elsewhere' }).focus();
    rerender(
      <>
        <button type="button">Elsewhere</button>
        <ThreadCard kind="question" title="Which one?" state="resolved" summary="Answered" />
      </>,
    );
    expect(screen.getByRole('button', { name: 'Elsewhere' })).toHaveFocus();
  });

  it('draws pending with the attention tokens and the other states neutral', () => {
    const rule = (selector: string) => cssRules(CSS).filter(r => r.selector === selector).map(r => r.body).join(';');
    expect(rule('.ui-thread-card[data-state="pending"]')).toMatch(/--kr-status-warning/);
    expect(rule('.ui-thread-card[data-state="pending"]')).toMatch(/--kr-warning-rgb/);
    expect(CSS).not.toMatch(/--kr-(status-)?(danger|error)/);
    expect(CSS).not.toMatch(/data-state="(resolved|refused)"/);
  });

  // At 400 px a long title fell below its icon: the title's own width is capped
  // to what the icon leaves, so it wraps beside it; the badge may wrap.
  it('keeps the icon on the title\'s line and the folded line beside the badge', () => {
    render(<ThreadCard kind="q" icon={<svg />} title="A title long enough to wrap" state="resolved" summary="Yes" />);
    const head = document.querySelector('.ui-thread-card-head')!;
    const parts = ['ui-thread-card-icon', 'ui-thread-card-title', 'ui-thread-card-state', 'ui-thread-card-disclosure'];
    expect([...head.children].map((el, i) => el.classList.contains(parts[i]))).toEqual([true, true, true, true]);
    const rule = (selector: string) => cssRules(CSS).filter(r => r.selector === selector).map(r => r.body).join(';');
    expect(rule('.ui-thread-card-icon')).toMatch(/flex:\s*none/);
    expect(rule('.ui-thread-card-title')).toMatch(/min-width:\s*0/);
    expect(rule('.ui-thread-card-icon + .ui-thread-card-title'))
      .toMatch(/max-width:\s*calc\(100% - var\(--kr-space-4\) - var\(--kr-space-2\)\)/);
    expect(rule('.ui-thread-card-summary')).toMatch(/text-overflow:\s*ellipsis/);
    expect(rule('.ui-thread-card-disclosure')).toMatch(/flex:\s*1 1 6rem/);
  });

  it('has no axe violation in its three states', async () => {
    const { container } = render(
      <>
        <ThreadCard kind="q" title="Pending one" state="pending" primary={{ label: 'Answer', onClick: () => {} }}>
          <textarea aria-label="Note" />
        </ThreadCard>
        <ThreadCard kind="q" title="Resolved one" state="resolved" summary="Yes" />
        <ThreadCard kind="q" title="Refused one" state="refused" summary="No" />
      </>,
    );
    const results = await runAxe(container);
    expect(describeViolations(results)).toEqual([]);
  });
});
