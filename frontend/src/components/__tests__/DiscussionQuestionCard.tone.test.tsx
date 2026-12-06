// KT-1867 — a waiting decision is not a failure: pending takes the attention
// tokens, a resolved card the neutral ones, and only a refused fence is red.
// KT-1903 — the card is a ThreadCard, whose stylesheet draws the states.
// jsdom does not apply stylesheets, so the rules are read from the files.
import { cleanup, render, screen } from '@testing-library/react';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cssText } from '../../test/cssBlocks';

const { questionsMock } = vi.hoisted(() => ({ questionsMock: vi.fn() }));

vi.mock('../../lib/api', () => ({ discussions: { questions: questionsMock } }));
vi.mock('../../lib/I18nContext', () => ({ useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t: (key: string) => key }) }));

import { DiscussionQuestionCard } from '../DiscussionQuestionCard';
import { ThreadNotices } from '../ThreadNotices';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';

const CARD_CSS = cssText(join(__dirname, '..', 'DiscussionQuestionCard.css'));
const THREAD_CSS = cssText(join(__dirname, '..', 'ui', 'ThreadCard.css'));

const rule = (source: string, selector: string): string => {
  const start = source.indexOf(`${selector} {`);
  expect(start, `${selector} rule exists`).toBeGreaterThanOrEqual(0);
  return source.slice(start, source.indexOf('}', start));
};

function question(over: Record<string, unknown> = {}) {
  return {
    id: 'q-1',
    discussion_id: 'd-1',
    source_message_id: 'm-1',
    fence_index: 0,
    key: 'k',
    question: 'Which one?',
    context: null,
    td_errors: null,
    options: [{ id: 'a', label: 'A', description: null }],
    multiple: false,
    recommended_option_ids: [],
    task_ref: null,
    state: 'pending',
    answer: null,
    created_at: '2026-09-06T08:00:00Z',
    updated_at: '2026-09-06T08:00:00Z',
    ...over,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  resetDiscussionQuestions();
});
afterEach(() => cleanup());

describe('question card tone', () => {
  it('draws a pending card and its banner with the attention tokens, never the error ones', async () => {
    questionsMock.mockResolvedValue({ questions: [question()], pending_count: 1 });
    render(<>
      <ThreadNotices discussionId="d-1" messageRevision="m-1" />
      <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={0} />
    </>);
    expect(await screen.findByTestId('disc-question-q-1')).toHaveAttribute('data-state', 'pending');
    // KT-1904 — the banner is the thread slot's attention notice, not its danger one.
    expect(screen.getByTestId('disc-question-banner')).toHaveAttribute('data-tone', 'warning');

    expect(screen.getByTestId('disc-question-q-1')).toHaveClass('ui-thread-card');
    const card = rule(THREAD_CSS, '.ui-thread-card[data-state="pending"]');
    expect(card).toMatch(/--ui-thread-card-edge: var\(--kr-status-warning\)/);
    expect(card).toMatch(/background-color: rgba\(var\(--kr-warning-rgb\)/);
    expect(THREAD_CSS).not.toMatch(/--kr-(status-)?(error|danger)/);
    expect(CARD_CSS).not.toMatch(/\.disc-question-send/);
  });

  it('draws a resolved card with the neutral style', async () => {
    questionsMock.mockResolvedValue({
      questions: [question({
        state: 'answered',
        answer: {
          selected_option_ids: ['a'],
          item_answers: [],
          text: null,
          author_pseudo: 'Romu',
          answered_at: '2026-09-06T09:00:00Z',
        },
      })],
      pending_count: 0,
    });
    render(<DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={0} />);
    const card = await screen.findByTestId('disc-question-q-1');
    expect(card).toHaveAttribute('data-detail', 'answered');
    expect(card).toHaveAttribute('data-state', 'resolved');

    // The base rule is the neutral one; only pending is tinted.
    const base = rule(THREAD_CSS, '.ui-thread-card');
    expect(base).toMatch(/background-color: var\(--kr-bg-surface\)/);
    expect(base).not.toMatch(/--kr-error|--kr-warning/);
    expect(THREAD_CSS).not.toMatch(/data-state="resolved"/);
  });

  it('keeps the error tokens for a fence that could not be recorded', async () => {
    questionsMock.mockResolvedValue({ questions: [], pending_count: 0 });
    render(
      <DiscussionQuestionCard
        discussionId="d-1"
        sourceMessageId="m-1"
        fenceIndex={0}
        source={JSON.stringify({ version: '1', key: 'k', question: 'Which one?' })}
      />,
    );
    expect(await screen.findByTestId('disc-question-invalid')).toHaveAttribute('data-detail', 'invalid');

    const invalid = rule(CARD_CSS, '.ui-thread-card.disc-question-invalid');
    expect(invalid).toMatch(/border-color: var\(--kr-error\)/);
    expect(rule(CARD_CSS, '.disc-question-invalid .ui-thread-card-icon')).toMatch(/color: var\(--kr-error\)/);
  });
});
