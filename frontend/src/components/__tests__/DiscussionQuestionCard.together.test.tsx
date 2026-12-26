// #1076 — answers chosen on several cards of one message leave together.
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { questionsMock, answerMock, togetherMock } = vi.hoisted(() => ({
  questionsMock: vi.fn(),
  answerMock: vi.fn(),
  togetherMock: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussions: { questions: questionsMock, answerQuestion: answerMock, answerQuestions: togetherMock },
}));

vi.mock('../../lib/I18nContext', () => {
  const t = (key: string, ...args: Array<string | number>) => (args.length ? `${key} ${args.join(' ')}` : key);
  return { useT: () => ({ t, tp: t, locale: 'en' }) };
});

import { DiscussionQuestionCard } from '../DiscussionQuestionCard';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';

const card = (index: number, over: Record<string, unknown> = {}) => ({
  id: `q-${index}`,
  discussion_id: 'd-1',
  source_message_id: 'm-1',
  fence_index: index,
  key: `key-${index}`,
  question: `Question ${index}`,
  context: null,
  td_errors: null,
  options: [{ id: 'a', label: 'Yes', description: null }, { id: 'b', label: 'No', description: null }],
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
  created_at: '2026-12-26T08:00:00Z',
  updated_at: '2026-12-26T08:00:00Z',
  ...over,
});

type Card = ReturnType<typeof card>;

const answered = (question: Card) => ({
  ...question,
  state: 'answered',
  answer: {
    selected_option_ids: ['a'], item_answers: [], text: null,
    author_pseudo: 'Romu', answered_at: '2026-12-26T08:01:00Z', message_id: `answer-${question.id}`,
  },
});

async function show(cards: Card[]) {
  questionsMock.mockResolvedValue({ questions: cards, pending_count: cards.length });
  render(<>{cards.map(({ id, source_message_id, fence_index }) => (
    <DiscussionQuestionCard key={id} discussionId="d-1" sourceMessageId={source_message_id} fenceIndex={fence_index} />
  ))}</>);
  await screen.findByTestId(`disc-question-${cards[0].id}`);
}

const inCard = (id: string) => within(screen.getByTestId(`disc-question-${id}`));
const choose = (id: string, label = 'Yes') => fireEvent.click(inCard(id).getByText(label));
const together = () => screen.queryAllByTestId('disc-question-send-together');

beforeEach(() => {
  vi.clearAllMocks();
  resetDiscussionQuestions();
});
afterEach(() => cleanup());

describe('answering several cards together', () => {
  it('offers it from the second choice, and sends only the cards chosen', async () => {
    const cards = [card(0), card(1), card(2)];
    togetherMock.mockResolvedValue({ questions: [answered(cards[0]), answered(cards[1])], errors: [] });
    await show(cards);
    choose('q-0');
    expect(together()).toHaveLength(0);
    choose('q-1');
    expect(together()).toHaveLength(2);
    fireEvent.click(together()[0]);
    await waitFor(() => expect(togetherMock).toHaveBeenCalledTimes(1));
    const [room, request] = togetherMock.mock.calls[0];
    expect(room).toBe('d-1');
    expect(request.answers.map((item: { question_id: string }) => item.question_id)).toEqual(['q-0', 'q-1']);
    expect(request.answers[1].answer).toMatchObject({ revision: 1, selected_option_ids: ['a'], text: null });
    expect(request.answers[0].answer.idempotency_key).toBeTruthy();
    expect(answerMock).not.toHaveBeenCalled();
    await waitFor(() => expect(inCard('q-1').queryByTestId('disc-question-send')).toBeNull());
    expect(inCard('q-2').getByTestId('disc-question-send')).toBeTruthy();
    expect(together()).toHaveLength(0);
  });

  it('forgets a choice taken back', async () => {
    await show([card(0), card(1)]);
    choose('q-0');
    choose('q-1');
    choose('q-1');
    expect(together()).toHaveLength(0);
  });

  it('leaves out other messages, typed text and the cards Kronn acts on', async () => {
    await show([
      card(0), card(1),
      card(2, { source_message_id: 'm-2' }),
      card(3, { key: 'kronn-ceiling-1' }),
      card(4, { task_ref: 'audit-td-batch' }),
      card(5, { source_message_id: 'orch-elevation:docker:x' }),
    ]);
    ['q-0', 'q-2', 'q-3', 'q-4', 'q-5'].forEach(id => choose(id));
    fireEvent.change(inCard('q-1').getByRole('textbox'), { target: { value: 'a remark' } });
    expect(together()).toHaveLength(0);
  });

  it('says when an answer was not recorded and reads the cards again', async () => {
    const cards = [card(0), card(1)];
    togetherMock.mockResolvedValue({
      questions: [answered(cards[1])],
      errors: [{ question_id: 'q-0', error: 'already answered' }],
    });
    await show(cards);
    choose('q-0');
    choose('q-1');
    const reads = questionsMock.mock.calls.length;
    fireEvent.click(together()[0]);
    expect((await screen.findByTestId('disc-question-error')).textContent).toContain('sendTogetherRefused');
    expect(questionsMock.mock.calls.length).toBeGreaterThan(reads);
  });
});
