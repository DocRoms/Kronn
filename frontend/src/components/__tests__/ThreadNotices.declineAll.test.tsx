// KT-2288 — the banner refuses every pending card at once, after counting them.
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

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

import { ThreadNotices } from '../ThreadNotices';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';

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

beforeEach(() => {
  vi.clearAllMocks();
  resetDiscussionQuestions();
});
afterEach(() => cleanup());

describe('ThreadNotices — Tout refuser (KT-2288)', () => {
  it('counts the pending cards, then refuses each without a message', async () => {
    serve([question('q-1'), closed('q-0'), question('q-2')]);
    declineMock.mockImplementation((_d: string, id: string) => Promise.resolve(closed(id)));
    render(<ThreadNotices discussionId="d-1" messageRevision="r-1" onRevealMessage={vi.fn()} />);
    await act(async () => { fireEvent.click(await screen.findByTestId('disc-question-decline-all')); });

    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('disc.question.declineAllTitle.other 2');
    expect(dialog).toHaveTextContent('disc.question.declineAllMessage');
    expect(declineMock).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'disc.question.declineAllConfirm.other 2' }));
    });

    await waitFor(() => expect(screen.queryByTestId('disc-question-banner')).toBeNull());
    expect(declineMock).toHaveBeenCalledTimes(2);
    expect(declineMock.mock.calls.map(call => [call[0], call[1], call[2].reason])).toEqual([
      ['d-1', 'q-1', null],
      ['d-1', 'q-2', null],
    ]);
    // Each refusal is its own decision: never one key for two cards.
    expect(declineMock.mock.calls[0][2].idempotency_key).not.toBe(declineMock.mock.calls[1][2].idempotency_key);
  });

  it('refuses nothing when the confirmation is cancelled', async () => {
    serve([question('q-1'), question('q-2')]);
    render(<ThreadNotices discussionId="d-1" messageRevision="r-1" />);
    await act(async () => { fireEvent.click(await screen.findByTestId('disc-question-decline-all')); });
    await act(async () => { fireEvent.click(await screen.findByRole('button', { name: 'ui.confirm.cancel' })); });
    expect(declineMock).not.toHaveBeenCalled();
    expect(screen.getByTestId('disc-question-banner')).toBeInTheDocument();
  });

  it('keeps going past a failure, then says how many stayed open and why', async () => {
    serve([question('q-1'), question('q-2'), question('q-3')]);
    declineMock.mockImplementation((_d: string, id: string) => (id === 'q-2'
      ? Promise.reject(new Error('already answered'))
      : Promise.resolve(closed(id))));
    render(<ThreadNotices discussionId="d-1" messageRevision="r-1" />);
    await act(async () => { fireEvent.click(await screen.findByTestId('disc-question-decline-all')); });
    serve([closed('q-1'), question('q-2'), closed('q-3')]);
    await act(async () => {
      fireEvent.click(await screen.findByRole('button', { name: 'disc.question.declineAllConfirm.other 3' }));
    });

    expect(declineMock).toHaveBeenCalledTimes(3);
    const error = await screen.findByTestId('disc-question-decline-all-error');
    expect(error).toHaveTextContent('disc.question.declineAllFailed.one 1');
    expect(error).toHaveTextContent('already answered');
    await waitFor(() => expect(screen.getByTestId('disc-question-banner')).toHaveTextContent('disc.question.bannerPending.one'));
  });
});
