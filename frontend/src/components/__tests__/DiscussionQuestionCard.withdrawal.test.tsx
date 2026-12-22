// KT-2588, KT-2568 — a card its author took back never looks answered: a
// withdrawn one can be reopened by the human, a replaced one leads to its
// successor.
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

const { questionsMock, reopenMock, answerMock } = vi.hoisted(() => ({
  questionsMock: vi.fn(),
  reopenMock: vi.fn(),
  answerMock: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussions: { questions: questionsMock, reopenQuestion: reopenMock, answerQuestion: answerMock },
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: Array<string | number>) => (args.length ? `${key} ${args.join(' | ')}` : key),
    tp: (key: string) => key,
    locale: 'en',
  }),
}));

import { DiscussionQuestionCard } from '../DiscussionQuestionCard';
import { ThreadNotices } from '../ThreadNotices';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';
import { QuestionRevealContext } from '../../lib/questionReveal';

const at = '2026-12-23T00:10:00Z';
const question = (over: Record<string, unknown> = {}) => ({
  id: 'q-1', discussion_id: 'd-1', source_message_id: 'm-1', fence_index: 0, key: 'quota',
  question: 'Which quota?', context: null, td_errors: null,
  options: [{ id: 'a', label: 'Raise it', description: null }],
  items: [], multiple: false, recommended_option_ids: [], task_ref: null,
  requester_workflow_step: null, resume: null, state: 'pending', answer: null,
  cancellation: null, revision: 1, history: [], created_at: at, updated_at: at, ...over,
});
const withdrawn = () => question({
  state: 'withdrawn',
  history: [{ kind: 'withdrawn', revision: 1, actor: 'Codex', at, message_id: 'm-2', text: 'Decided in the CLI', decision_ref: 'KT-2597' }],
});
const replaced = (extra: unknown[] = []) => question({
  state: 'replaced',
  history: [{ kind: 'replaced', revision: 1, actor: 'Codex', at, message_id: 'm-2', replaced_by: 'q-2', replaced_by_key: 'quota-v2' }, ...extra],
});
const successor = () => question({ id: 'q-2', source_message_id: 'm-2', key: 'quota-v2', question: 'Which corrected quota?' });

const show = (cards: unknown[], node = <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={0} />, reveal = vi.fn()) => {
  questionsMock.mockResolvedValue({
    questions: cards,
    pending_count: cards.filter(card => (card as { state: string }).state === 'pending').length,
  });
  render(<QuestionRevealContext.Provider value={reveal}>{node}</QuestionRevealContext.Provider>);
  return reveal;
};

afterEach(() => {
  cleanup();
  resetDiscussionQuestions();
  vi.clearAllMocks();
});

/** A settled card is folded: its header unfolds it. */
const unfold = async () => {
  const card = await screen.findByTestId('disc-question-q-1');
  const toggle = card.querySelector<HTMLButtonElement>('[aria-expanded="false"]');
  if (toggle) await act(async () => { fireEvent.click(toggle); });
  return card;
};

describe('a card its author took back', () => {
  it('says why and where it was decided, and offers no answer', async () => {
    show([withdrawn()]);
    const card = await unfold();
    expect(card).toHaveAttribute('data-detail', 'withdrawn');
    expect(card).toHaveTextContent('disc.question.withdrawnTitle');
    expect(card).toHaveTextContent('Decided in the CLI');
    expect(card).toHaveTextContent('disc.question.decidedIn KT-2597');
    expect(card).toHaveTextContent('disc.question.takenBackNoDecision');
    expect(screen.queryByTestId('disc-question-send')).toBeNull();
    expect(screen.queryByTestId('disc-question-decline')).toBeNull();
  });

  it('reopens in one click, and the next answer names the new revision', async () => {
    show([withdrawn()]);
    await unfold();
    reopenMock.mockResolvedValue(question({ revision: 2, history: [...withdrawn().history, { kind: 'reopened', revision: 2, actor: 'Romu', at }] }));
    await act(async () => { fireEvent.click(screen.getByTestId('disc-question-reopen')); });
    expect(reopenMock).toHaveBeenCalledWith('d-1', 'q-1', { revision: 1 });

    answerMock.mockResolvedValue(question({ revision: 2 }));
    fireEvent.click(await screen.findByTestId('disc-question-option-a'));
    await act(async () => { fireEvent.click(screen.getByTestId('disc-question-send')); });
    expect(answerMock).toHaveBeenCalledWith('d-1', 'q-1', expect.objectContaining({ revision: 2 }));
  });

  it('shows why a reopening was refused', async () => {
    show([withdrawn()]);
    await unfold();
    reopenMock.mockRejectedValue(new Error('no longer possible'));
    await act(async () => { fireEvent.click(screen.getByTestId('disc-question-reopen')); });
    expect(await screen.findByTestId('disc-question-error')).toBeInTheDocument();
  });

  it('leads a replaced card to its successor and keeps a late answer in sight', async () => {
    const reveal = show([
      replaced([{ kind: 'late_answer', revision: 1, actor: 'Romu', at, message_id: 'question-late:q-1', text: '- Raise it' }]),
      successor(),
    ]);
    const card = await unfold();
    expect(card).toHaveTextContent('disc.question.replacedBy Which corrected quota?');
    expect(screen.getByTestId('disc-question-late-answer')).toHaveTextContent(/ Raise it$/);
    expect(card).not.toHaveTextContent('takenBackNoDecision');
    expect(screen.getByTestId('disc-question-late-answer')).not.toHaveTextContent('- Raise it');
    expect(screen.queryByTestId('disc-question-reopen')).toBeNull();
    fireEvent.click(screen.getByTestId('disc-question-successor'));
    expect(reveal).toHaveBeenCalledWith(expect.objectContaining({ id: 'q-2' }));
  });

  it('counts for nothing in the room banner', async () => {
    show([withdrawn(), replaced()], <ThreadNotices discussionId="d-1" />);
    await waitFor(() => expect(questionsMock).toHaveBeenCalled());
    expect(screen.queryByText(/bannerPending/)).toBeNull();
  });
});

describe('the message that takes a card back', () => {
  const fence = (key: string) => JSON.stringify({ version: 1, withdraw: key, reason: 'r', decision_ref: 'KT-1' });
  const note = (key: string) => <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-2" fenceIndex={0} source={fence(key)} />;

  it('names the card it closed', async () => {
    const reveal = show([withdrawn()], note('quota'));
    expect(await screen.findByTestId('disc-question-withdrawal')).toHaveTextContent('disc.question.withdrawalNote Which quota?');
    fireEvent.click(screen.getByRole('button'));
    expect(reveal).toHaveBeenCalled();
  });

  it('says that it closed none', async () => {
    show([question()], note('quota'));
    expect(await screen.findByTestId('disc-question-withdrawal')).toHaveTextContent('disc.question.withdrawalFailed quota');
  });
});
