// KT-2287 — a pending card leads to the room's other pending cards.
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ReactNode } from 'react';

const { questionsMock, declineMock } = vi.hoisted(() => ({
  questionsMock: vi.fn(),
  declineMock: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussions: { questions: questionsMock, declineQuestion: declineMock },
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) => [key, ...args].join(' '),
    tp: (key: string, count: number, ...args: (string | number)[]) =>
      [`${key}.${count === 1 ? 'one' : 'other'}`, count, ...args].join(' '),
  }),
}));

import { DiscussionQuestionCard } from '../DiscussionQuestionCard';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';
import { QuestionRevealContext, type RevealQuestion } from '../../lib/questionReveal';

function question(id: string, over: Partial<Record<string, unknown>> = {}) {
  return {
    id,
    discussion_id: 'd-1',
    source_message_id: `m-${id}`,
    fence_index: 0,
    key: `key-${id}`,
    question: `Question ${id}?`,
    context: null,
    td_errors: null,
    options: [{ id: 'a', label: 'A', description: null }],
    items: [],
    multiple: false,
    recommended_option_ids: [],
    task_ref: null,
    requester_workflow_step: null,
    resume: null,
    state: 'pending',
    answer: null,
    cancellation: null,
    revision: 1,
    history: [],
    created_at: '2026-12-07T08:00:00Z',
    updated_at: '2026-12-07T08:00:00Z',
    ...over,
  };
}

const closed = (id: string) => question(id, {
  state: 'cancelled',
  cancellation: { author_pseudo: 'Romu', cancelled_at: '2026-12-07T09:00:00Z', relayed_answers: false },
});

function serve(list: ReturnType<typeof question>[]) {
  questionsMock.mockResolvedValue({
    questions: list,
    pending_count: list.filter(q => q.state === 'pending').length,
  });
}

function card(id: string, reveal: RevealQuestion | null, wrap = true) {
  const node = <DiscussionQuestionCard discussionId="d-1" sourceMessageId={`m-${id}`} fenceIndex={0} />;
  const tree: ReactNode = wrap
    ? <QuestionRevealContext.Provider value={reveal}>{node}</QuestionRevealContext.Provider>
    : node;
  return render(<>{tree}</>);
}

beforeEach(() => {
  vi.clearAllMocks();
  resetDiscussionQuestions();
});
afterEach(() => cleanup());

describe('DiscussionQuestionCard — previous / next (KT-2287)', () => {
  it('says where the card stands among the pending ones and leads to its neighbours', async () => {
    serve([question('q-1'), closed('q-0'), question('q-2'), question('q-3')]);
    const reveal = vi.fn<RevealQuestion>();
    card('q-2', reveal);
    const position = await screen.findByTestId('disc-question-nav-position');
    // The settled card does not count: second of three.
    expect(position).toHaveTextContent('disc.question.navPosition 2 3');
    expect(screen.getByTestId('disc-question-nav')).toHaveAttribute('aria-label', 'disc.question.navLabel');

    fireEvent.click(screen.getByRole('button', { name: 'disc.question.navPrevious' }));
    expect(reveal).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: 'q-1' }),
      ['[data-testid="disc-question-nav-prev"]', '[data-testid="disc-question-nav-next"]'],
    );
    fireEvent.click(screen.getByRole('button', { name: 'disc.question.navNext' }));
    expect(reveal).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: 'q-3' }),
      ['[data-testid="disc-question-nav-next"]', '[data-testid="disc-question-nav-prev"]'],
    );
  });

  it('disables the way out at either end', async () => {
    serve([question('q-1'), question('q-2')]);
    card('q-1', vi.fn());
    expect(await screen.findByTestId('disc-question-nav-prev')).toBeDisabled();
    expect(screen.getByTestId('disc-question-nav-next')).toBeEnabled();
    expect(screen.getByTestId('disc-question-nav-position')).toHaveTextContent('1 2');
  });

  it('shows nothing for a lone pending card, a settled card, or outside a thread', async () => {
    serve([question('q-1')]);
    card('q-1', vi.fn());
    await screen.findByTestId('disc-question-q-1');
    expect(screen.queryByTestId('disc-question-nav')).toBeNull();
    cleanup();

    resetDiscussionQuestions();
    serve([closed('q-1'), question('q-2'), question('q-3')]);
    card('q-1', vi.fn());
    await screen.findByTestId('disc-question-q-1');
    expect(screen.queryByTestId('disc-question-nav')).toBeNull();
    cleanup();

    resetDiscussionQuestions();
    serve([question('q-1'), question('q-2')]);
    card('q-1', null, false);
    await screen.findByTestId('disc-question-q-1');
    expect(screen.queryByTestId('disc-question-nav')).toBeNull();
  });
});
