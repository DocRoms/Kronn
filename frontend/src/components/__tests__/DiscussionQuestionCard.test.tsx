import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { questionsMock, answerMock, commentMock } = vi.hoisted(() => ({
  questionsMock: vi.fn(),
  answerMock: vi.fn(),
  commentMock: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussions: { questions: questionsMock, answerQuestion: answerMock, commentQuestion: commentMock },
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: Array<string | number>) =>
      (args.length ? `${key} ${args.join(' ')}` : key),
  }),
}));

import { ApiRequestError } from '../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../lib/strongConfirm';
import { DiscussionQuestionCard } from '../DiscussionQuestionCard';
import { ThreadNotices } from '../ThreadNotices';
import { refreshDiscussionQuestions, resetDiscussionQuestions } from '../../lib/discussionQuestions';

function question(over: Partial<Record<string, unknown>> = {}) {
  return {
    id: 'q-1',
    discussion_id: 'd-1',
    source_message_id: 'm-1',
    fence_index: 0,
    key: 'quota-policy',
    question: 'Comment fermer une escalade ?',
    context: 'Huit exécutions bloquent la délégation.',
    td_errors: null,
    options: [
      { id: 'a', label: 'Suivre le statut de la tâche', description: 'done/archived libère' },
      { id: 'b', label: 'Réarmement explicite', description: null },
    ],
    multiple: false,
    recommended_option_ids: ['a'],
    task_ref: 'KT-593',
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
  questionsMock.mockResolvedValue({ questions: [question()], pending_count: 1 });
});

afterEach(() => cleanup());

const renderCard = (fenceIndex: number | undefined = 0, messageId = 'm-1') => render(
  <DiscussionQuestionCard discussionId="d-1" sourceMessageId={messageId} fenceIndex={fenceIndex} />,
);

describe('DiscussionQuestionCard', () => {
  it.each([
    ['disc-mcp-allow', 'allow-mcp-discussion'],
    ['disc-mcp-deny', 'deny'],
  ])('sends one scoped MCP decision from %s with no extra form', async (button, decision) => {
    const card = question({
      key: 'kronn-mcp-example',
      question: 'Allow Playwright · browser_navigate?',
      options: [{ id: 'allow-mcp-discussion', label: 'Allow for this discussion' }, { id: 'deny', label: 'Decline' }],
      recommended_option_ids: [],
      task_ref: null,
    });
    questionsMock.mockResolvedValue({ questions: [card], pending_count: 1 });
    answerMock.mockResolvedValue(card);
    renderCard();
    const action = await screen.findByTestId(button);
    expect(screen.queryByTestId('disc-question-text')).toBeNull();
    expect(screen.queryByRole('radio')).toBeNull();
    fireEvent.click(action);
    fireEvent.click(action);
    await waitFor(() => expect(answerMock).toHaveBeenCalledTimes(1));
    expect(answerMock).toHaveBeenCalledWith('d-1', 'q-1', expect.objectContaining({
      selected_option_ids: [decision], text: null,
    }));
  });

  it('warns when the workflow step that asked has already finished', async () => {
    questionsMock.mockResolvedValue({
      questions: [question({
        requester_workflow_step: {
          run_id: 'run-1',
          workflow_id: 'workflow-1',
          workflow_name: 'Implementation',
          step_key: 'orchestrate',
          step_name: 'Orchestrate',
          active: false,
        },
      })],
      pending_count: 1,
    });

    renderCard();
    expect(await screen.findByTestId('disc-question-finished-step-warning')).toHaveTextContent(
      'disc.question.finishedStepWarning Implementation Orchestrate',
    );
  });

  it('refreshes an initially empty room when its first question message arrives', async () => {
    questionsMock.mockResolvedValueOnce({ questions: [], pending_count: 0 });
    const view = render(<ThreadNotices discussionId="d-1" messageRevision="m-0" onRevealMessage={() => {}} />);
    await act(async () => {});
    expect(questionsMock).toHaveBeenCalledTimes(1);

    view.rerender(<>
      <ThreadNotices discussionId="d-1" messageRevision="m-1" onRevealMessage={() => {}} />
      <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={0} />
    </>);

    expect(await screen.findByTestId('disc-question-q-1')).toHaveAttribute('data-state', 'pending');
    expect(screen.getByTestId('disc-question-banner')).toHaveTextContent('disc.question.bannerPending 1');
    expect(questionsMock).toHaveBeenCalledTimes(2);
  });

  it('hands the pending question to the page navigation on one click', async () => {
    const onNavigate = vi.fn();
    render(<ThreadNotices discussionId="d-1" messageRevision="m-1" onRevealMessage={onNavigate} />);
    fireEvent.click(await screen.findByTestId('disc-question-banner-go'));
    expect(onNavigate).toHaveBeenCalledTimes(1);
    expect(onNavigate).toHaveBeenCalledWith('m-1', '[data-testid="disc-question-q-1"]');
  });

  it('revalidates the cached room after its last subscriber leaves and returns', async () => {
    questionsMock.mockResolvedValueOnce({ questions: [], pending_count: 0 });
    const first = renderCard();
    await waitFor(() => expect(screen.getByTestId('disc-question-loading')).toHaveTextContent('disc.question.missing'));
    first.unmount();

    renderCard();
    expect(await screen.findByTestId('disc-question-q-1')).toBeInTheDocument();
    expect(questionsMock).toHaveBeenCalledTimes(2);
  });

  it('shares one refresh timer and focus listener, and stops them with the last subscriber', async () => {
    vi.useFakeTimers();
    try {
      const view = render(<>
        <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={0} />
        <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={1} />
      </>);
      await act(async () => {});
      expect(questionsMock).toHaveBeenCalledTimes(1);
      await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
      expect(questionsMock).toHaveBeenCalledTimes(2);
      await act(async () => { window.dispatchEvent(new Event('focus')); });
      expect(questionsMock).toHaveBeenCalledTimes(3);
      view.unmount();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10000);
        window.dispatchEvent(new Event('focus'));
        window.dispatchEvent(new Event('online'));
      });
      expect(questionsMock).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  /// KT-595 — the whole point: a decision that stays put. It renders the
  /// durable row, not the fence, so it survives a reload and a restart.
  it('shows the pending question, what it blocks, and its options', async () => {
    renderCard();
    expect(await screen.findByTestId('disc-question-q-1')).toHaveAttribute('data-state', 'pending');
    expect(screen.getByText('Comment fermer une escalade ?')).toBeInTheDocument();
    expect(screen.getByText('Huit exécutions bloquent la délégation.')).toBeInTheDocument();
    expect(screen.getByTestId('disc-question-task')).toHaveTextContent('KT-593');
  });

  /// A recommendation is a hint, never a decision already taken. A box the
  /// human did not tick must never read back as their answer.
  it('marks the recommended option without selecting it', async () => {
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    expect(screen.getByText('disc.question.recommended')).toBeInTheDocument();
    expect(screen.getByTestId('disc-question-option-a')).not.toBeChecked();
    expect(screen.getByTestId('disc-question-option-b')).not.toBeChecked();
    expect(screen.getByTestId('disc-question-send')).toBeDisabled();
  });

  it('sends the chosen option and shows the answer in its place', async () => {
    const answered = question({
      state: 'answered',
      answer: {
        selected_option_ids: ['a'],
        text: null,
        author_pseudo: 'Romu - mac',
        answered_at: '2026-09-06T09:00:00Z',
        message_id: 'm-2',
      },
    });
    answerMock.mockResolvedValue(answered);

    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));

    await waitFor(() => expect(answerMock).toHaveBeenCalledWith('d-1', 'q-1', expect.objectContaining({
      selected_option_ids: ['a'],
      text: null,
    })));
    expect(await screen.findByTestId('disc-question-answer')).toHaveTextContent('Romu - mac');
    // Answered, the form is gone: there is nothing left to decide here.
    expect(screen.queryByTestId('disc-question-send')).toBeNull();
  });

  it('requires one outcome per item in an audit batch card', async () => {
    const items = [
      { id: 'TD-1', label: 'First TD', description: null },
      { id: 'TD-2', label: 'Second TD', description: null },
    ];
    const options = [
      { id: 'confirm', label: 'Confirm', description: null },
      { id: 'reject', label: 'Reject', description: null },
      { id: 'accept_decision', label: 'Accepted decision', description: null },
      { id: 'defer', label: 'Defer', description: null },
    ];
    questionsMock.mockResolvedValue({
      questions: [question({ items, options, task_ref: 'audit-td-batch' })],
      pending_count: 1,
    });
    answerMock.mockResolvedValue(question({
      items,
      options,
      task_ref: 'audit-td-batch',
      state: 'answered',
      answer: {
        selected_option_ids: [],
        item_answers: [
          { item_id: 'TD-1', selected_option_id: 'confirm' },
          { item_id: 'TD-2', selected_option_id: 'defer' },
        ],
        text: null,
        author_pseudo: 'Romu - mac',
        answered_at: '2026-09-06T09:00:00Z',
        message_id: 'm-2',
      },
    }));

    renderCard();
    await screen.findByTestId('disc-question-items');
    fireEvent.click(screen.getByTestId('disc-question-item-TD-1-confirm'));
    expect(screen.getByTestId('disc-question-send')).toBeDisabled();
    fireEvent.click(screen.getByTestId('disc-question-item-TD-2-defer'));
    expect(screen.getByTestId('disc-question-send')).toBeEnabled();
    fireEvent.click(screen.getByTestId('disc-question-send'));

    await waitFor(() => expect(answerMock).toHaveBeenCalledWith('d-1', 'q-1', expect.objectContaining({
      selected_option_ids: [],
      item_answers: [
        { item_id: 'TD-1', selected_option_id: 'confirm' },
        { item_id: 'TD-2', selected_option_id: 'defer' },
      ],
    })));
    expect(await screen.findByTestId('disc-question-answer')).toHaveTextContent('First TD: Confirm');
    expect(screen.getByTestId('disc-question-answer')).toHaveTextContent('Second TD: Defer');
  });

  /// KT-1348 (#258) — a batch that recorded only some of its TDs comes back
  /// pending, narrowed to the failed ones with the reason on it: the card keeps
  /// offering to decide them, and the retry sends those alone.
  it('keeps a partially recorded audit batch actionable for the failed TD only', async () => {
    const items = [
      { id: 'TD-1', label: 'First TD', description: null },
      { id: 'TD-2', label: 'Second TD', description: null },
    ];
    const options = [
      { id: 'confirm', label: 'Confirm', description: null },
      { id: 'reject', label: 'Reject', description: null },
    ];
    questionsMock.mockResolvedValue({
      questions: [question({ items, options, task_ref: 'audit-td-batch' })],
      pending_count: 1,
    });
    // The agent's own context keeps its ordinary warning and fills the limit:
    // the failure note is a separate field, so neither cuts the other.
    const agentContext = `Audit findings. ⚠ This intentional trade-off must be reviewed with the owner.${'x'.repeat(3900)}`;
    questionsMock.mockResolvedValue({
      questions: [question({ items, options, task_ref: 'audit-td-batch', context: agentContext })],
      pending_count: 1,
    });
    const partial = question({
      items: [items[1]],
      options,
      task_ref: 'audit-td-batch',
      context: agentContext,
      td_errors: 'Kronn could not record 1 of 2 TD decision(s); the others are saved:\n- TD-2: cannot read sheet',
    });
    answerMock.mockResolvedValueOnce(partial);

    renderCard();
    await screen.findByTestId('disc-question-items');
    fireEvent.click(screen.getByTestId('disc-question-item-TD-1-confirm'));
    fireEvent.click(screen.getByTestId('disc-question-item-TD-2-reject'));
    fireEvent.click(screen.getByTestId('disc-question-send'));

    await waitFor(() => expect(answerMock).toHaveBeenCalledTimes(1));
    const card = await screen.findByTestId('disc-question-q-1');
    await waitFor(() => expect(card).toHaveTextContent('could not record 1 of 2'));
    expect(card).toHaveAttribute('data-state', 'pending');
    expect(screen.getByTestId('disc-question-td-errors')).toHaveTextContent('TD-2: cannot read sheet');
    expect(card).toHaveTextContent('This intentional trade-off must be reviewed with the owner.');
    expect(screen.queryByTestId('disc-question-item-TD-1-confirm')).toBeNull();
    expect(screen.queryByTestId('disc-question-answer')).toBeNull();

    answerMock.mockResolvedValueOnce(question({
      items: [items[1]],
      options,
      task_ref: 'audit-td-batch',
      context: agentContext,
      td_errors: null,
      state: 'answered',
      answer: {
        selected_option_ids: [],
        item_answers: [{ item_id: 'TD-2', selected_option_id: 'reject' }],
        text: null,
        author_pseudo: 'Romu - mac',
        answered_at: '2026-09-06T09:00:00Z',
        message_id: 'm-2',
      },
    }));
    expect(screen.getByTestId('disc-question-send')).toBeEnabled();
    fireEvent.click(screen.getByTestId('disc-question-send'));
    await waitFor(() => expect(answerMock).toHaveBeenLastCalledWith('d-1', 'q-1', expect.objectContaining({
      item_answers: [{ item_id: 'TD-2', selected_option_id: 'reject' }],
    })));
    expect(await screen.findByTestId('disc-question-answer')).toHaveTextContent('Second TD: Reject');
    // Repaired and answered: the resolved alert is gone, the context is not.
    expect(screen.queryByTestId('disc-question-td-errors')).toBeNull();
    expect(screen.getByTestId('disc-question-q-1')).not.toHaveTextContent('could not record');
    expect(screen.getByTestId('disc-question-q-1')).toHaveTextContent('Audit findings.');
  });

  /// Free text is always offered, options or not — the right answer is
  /// regularly one nobody thought to list.
  it('accepts a written answer with no option chosen', async () => {
    answerMock.mockResolvedValue(question({
      state: 'answered',
      answer: {
        selected_option_ids: [],
        text: 'Ni l’un ni l’autre : on expire au bout de 24 h.',
        author_pseudo: 'Romu - mac',
        answered_at: '2026-09-06T09:00:00Z',
        message_id: 'm-2',
      },
    }));

    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.change(screen.getByTestId('disc-question-text'), {
      target: { value: '  Ni l’un ni l’autre  ' },
    });
    fireEvent.click(screen.getByTestId('disc-question-send'));

    await waitFor(() => expect(answerMock).toHaveBeenCalledWith('d-1', 'q-1', expect.objectContaining({
      selected_option_ids: [],
      text: 'Ni l’un ni l’autre',
    })));
  });

  // KT-1903 — the same answer through the ThreadCard shell: Answer is the
  // primary, last on the right, and Ctrl/Cmd+Enter in the note sends it.
  it('sends the same answer from the primary action and from Ctrl/Cmd+Enter in the note', async () => {
    answerMock.mockResolvedValue(question({ state: 'answered', answer: {
      selected_option_ids: ['b'], text: 'Avec un délai', author_pseudo: 'Romu', answered_at: '2026-09-06T09:00:00Z', message_id: 'm-2',
    } }));
    renderCard();
    const card = await screen.findByTestId('disc-question-q-1');
    const buttons = [...card.querySelectorAll('.ui-thread-card-footer button')].map(b => b.getAttribute('data-testid'));
    expect(buttons).toEqual(['disc-question-comment', 'disc-question-decline', 'disc-question-send']);
    expect(screen.getByTestId('disc-question-send')).toHaveAttribute('data-primary', 'true');

    fireEvent.click(screen.getByTestId('disc-question-option-b'));
    const note = screen.getByTestId('disc-question-text');
    fireEvent.change(note, { target: { value: 'Avec un délai' } });
    fireEvent.keyDown(note, { key: 'Enter', ctrlKey: true });

    await waitFor(() => expect(answerMock).toHaveBeenCalledTimes(1));
    expect(answerMock).toHaveBeenCalledWith('d-1', 'q-1', expect.objectContaining({
      selected_option_ids: ['b'],
      item_answers: [],
      text: 'Avec un délai',
    }));
    // Resolved: folded to one line that names the answer and who gave it.
    const line = await screen.findByTestId('thread-card-disclosure');
    expect(line).toHaveAttribute('aria-expanded', 'false');
    expect(line).toHaveTextContent('Réarmement explicite · Avec un délai — Romu');
  });

  it('replaces the choice when only one is allowed, and accumulates when several are', async () => {
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-option-b'));
    expect(screen.getByTestId('disc-question-option-a')).not.toBeChecked();
    expect(screen.getByTestId('disc-question-option-b')).toBeChecked();

    cleanup();
    resetDiscussionQuestions();
    questionsMock.mockResolvedValue({
      questions: [question({ multiple: true })],
      pending_count: 1,
    });
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-option-b'));
    expect(screen.getByTestId('disc-question-option-a')).toBeChecked();
    expect(screen.getByTestId('disc-question-option-b')).toBeChecked();
  });

  it('lets the reader take a single choice back before sending', async () => {
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    const option = screen.getByTestId('disc-question-option-a');
    fireEvent.click(option);
    expect(option).toBeChecked();
    // A checked radio fires no change of its own: the second click must still undo it.
    fireEvent.click(option);
    expect(option).not.toBeChecked();
    expect(screen.getByTestId('disc-question-send')).toBeDisabled();
  });

  it('sends a comment without deciding and keeps the question waiting', async () => {
    commentMock.mockResolvedValue(question());
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    expect(screen.getByTestId('disc-question-comment')).toBeDisabled();

    fireEvent.change(screen.getByTestId('disc-question-text'), {
      target: { value: 'Quel est le problème de ce ticket ?' },
    });
    fireEvent.click(screen.getByTestId('disc-question-comment'));

    await waitFor(() => expect(commentMock).toHaveBeenCalledWith('d-1', 'q-1', {
      text: 'Quel est le problème de ce ticket ?',
      idempotency_key: expect.any(String),
    }));
    expect(answerMock).not.toHaveBeenCalled();
    expect(await screen.findByTestId('disc-question-commented')).toBeInTheDocument();
    expect(screen.getByTestId('disc-question-q-1')).toHaveAttribute('data-state', 'pending');
    expect(screen.getByTestId('disc-question-text')).toHaveValue('');
    // The choice stays open after a comment.
    fireEvent.click(screen.getByTestId('disc-question-option-b'));
    expect(screen.getByTestId('disc-question-send')).toBeEnabled();
  });

  /// A lost response must not record a second decision, and a corrected answer
  /// must not be swallowed as a duplicate of the first. The key settles both.
  it('keeps the idempotency key across a retry and renews it when the answer changes', async () => {
    answerMock.mockRejectedValueOnce(new Error('réseau'));
    answerMock.mockResolvedValue(question({
      state: 'answered',
      answer: {
        selected_option_ids: ['b'],
        text: null,
        author_pseudo: 'Romu - mac',
        answered_at: '2026-09-06T09:00:00Z',
        message_id: 'm-2',
      },
    }));

    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));
    await screen.findByTestId('disc-question-error');

    // Same answer, second attempt: the same key, so the server can recognise
    // the retry rather than writing a second decision.
    fireEvent.click(screen.getByTestId('disc-question-send'));
    await waitFor(() => expect(answerMock).toHaveBeenCalledTimes(2));
    const [, , firstBody] = answerMock.mock.calls[0];
    const [, , retryBody] = answerMock.mock.calls[1];
    expect(retryBody.idempotency_key).toBe(firstBody.idempotency_key);
  });

  it('shows no error and keeps the choice when the code dialog is closed (KT-2332)', async () => {
    answerMock.mockRejectedValue(new StrongConfirmDeclined(
      new ApiRequestError('this action needs the strong confirmation', 'strong_confirmation_required'),
    ));
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));
    await waitFor(() => expect(answerMock).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByTestId('disc-question-send')).not.toBeDisabled());
    expect(screen.queryByTestId('disc-question-error')).toBeNull();
    expect(screen.getByTestId('disc-question-option-a')).toBeChecked();
  });

  it('words a coded refusal in the interface language (KT-2332)', async () => {
    const error = 'opening Docker is answered from the machine Kronn runs on, or with the API token';
    answerMock.mockRejectedValue(new ApiRequestError(error, 'local_or_token_required', {
      success: false, data: null, error, error_code: 'local_or_token_required',
    }));
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));
    expect(await screen.findByTestId('disc-question-error')).toHaveTextContent('refusal.localOrTokenRequired');
  });

  it('renews the key once the answer itself changes', async () => {
    answerMock.mockRejectedValue(new Error('réseau'));
    renderCard();
    await screen.findByTestId('disc-question-q-1');

    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));
    await screen.findByTestId('disc-question-error');

    fireEvent.click(screen.getByTestId('disc-question-option-b'));
    fireEvent.click(screen.getByTestId('disc-question-send'));
    await waitFor(() => expect(answerMock).toHaveBeenCalledTimes(2));
    const [, , firstBody] = answerMock.mock.calls[0];
    const [, , secondBody] = answerMock.mock.calls[1];
    expect(secondBody.idempotency_key).not.toBe(firstBody.idempotency_key);
  });

  /// Review @codex-cli-2 — `sending` is state: two clicks in the same tick both
  /// read it as false and both post. A decision must not be recorded twice
  /// because a mouse bounced.
  it('posts once when the button is clicked twice in the same tick', async () => {
    let release!: (value: unknown) => void;
    answerMock.mockReturnValue(new Promise(resolve => { release = resolve; }));

    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));

    // Dispatched directly, twice, with no render in between — the shape the
    // `sending` state cannot catch, because neither click has seen it change.
    const send = screen.getByTestId('disc-question-send');
    act(() => {
      send.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      send.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });

    expect(answerMock).toHaveBeenCalledTimes(1);
    await act(async () => {
      release(question({ state: 'answered', answer: {
        selected_option_ids: ['a'], text: null, author_pseudo: 'Romu - mac',
        answered_at: '2026-09-06T09:00:00Z', message_id: 'm-2',
      } }));
    });
    await screen.findByTestId('disc-question-answer');
  });

  /// The answer is frozen while it travels: the idempotency key was minted for
  /// the answer as it stood, and letting the choice change under the request
  /// would decouple the two.
  it('refuses to change the answer while it is being sent', async () => {
    answerMock.mockReturnValue(new Promise(() => {}));
    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));

    expect(screen.getByTestId('disc-question-option-b')).toBeDisabled();
    expect(screen.getByTestId('disc-question-text')).toBeDisabled();
  });

  /// Review @codex-cli-2 — a read that started BEFORE the answer and lands
  /// after it is older than what is on screen. Publishing it would put the
  /// answered card back to pending and revive the count.
  it('ignores a read that was already in flight when the answer landed', async () => {
    let releaseRead!: (value: unknown) => void;
    questionsMock.mockReturnValueOnce(new Promise(resolve => { releaseRead = resolve; }));
    answerMock.mockResolvedValue(question({ state: 'answered', answer: {
      selected_option_ids: ['a'], text: null, author_pseudo: 'Romu - mac',
      answered_at: '2026-09-06T09:00:00Z', message_id: 'm-2',
    } }));

    renderCard();
    // The first read is still travelling; let it resolve so the card appears.
    await act(async () => { releaseRead({ questions: [question()], pending_count: 1 }); });
    await screen.findByTestId('disc-question-q-1');

    // A second read leaves, then the answer is recorded before it returns.
    questionsMock.mockReturnValueOnce(new Promise(resolve => { releaseRead = resolve; }));
    refreshDiscussionQuestions('d-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));
    await screen.findByTestId('disc-question-answer');

    // The stale read lands, still saying "pending". It must change nothing.
    await act(async () => { releaseRead({ questions: [question()], pending_count: 1 }); });
    expect(screen.getByTestId('disc-question-q-1')).toHaveAttribute('data-detail', 'answered');
    expect(screen.queryByTestId('disc-question-send')).toBeNull();
  });

  /// A refusal ("someone already decided this") or a lost response must not
  /// leave the card offering to decide something already decided.
  it('reads the durable decision back when the send is refused', async () => {
    answerMock.mockRejectedValue(new Error('Discussion question already answered'));
    questionsMock
      .mockResolvedValueOnce({ questions: [question()], pending_count: 1 })
      .mockResolvedValue({
        questions: [question({ state: 'answered', answer: {
          selected_option_ids: ['b'], text: null, author_pseudo: 'Quelqu’un d’autre',
          answered_at: '2026-09-06T09:00:00Z', message_id: 'm-9',
        } })],
        pending_count: 0,
      });

    renderCard();
    await screen.findByTestId('disc-question-q-1');
    fireEvent.click(screen.getByTestId('disc-question-option-a'));
    fireEvent.click(screen.getByTestId('disc-question-send'));

    expect(await screen.findByTestId('disc-question-answer')).toHaveTextContent('Quelqu’un d’autre');
    expect(screen.queryByTestId('disc-question-send')).toBeNull();
  });

  it('shows an answered question as settled, with no form', async () => {
    questionsMock.mockResolvedValue({
      questions: [question({
        state: 'answered',
        answer: {
          selected_option_ids: ['b'],
          text: 'Avec un réarmement manuel.',
          author_pseudo: 'Romu - mac',
          answered_at: '2026-09-06T09:00:00Z',
          message_id: 'm-2',
        },
      })],
      pending_count: 0,
    });

    renderCard();
    const card = await screen.findByTestId('disc-question-q-1');
    expect(card).toHaveAttribute('data-detail', 'answered');
    expect(screen.getByText('Réarmement explicite')).toBeInTheDocument();
    expect(screen.getByText('Avec un réarmement manuel.')).toBeInTheDocument();
    expect(screen.queryByTestId('disc-question-send')).toBeNull();
  });

  /// A fence the backend never turned into a row: showing the raw JSON would
  /// hand the reader machine notation and no way to answer it.
  it('says the decision is missing instead of printing the fence', async () => {
    questionsMock.mockResolvedValue({ questions: [], pending_count: 0 });
    renderCard();
    await waitFor(() => expect(screen.getByTestId('disc-question-loading'))
      .toHaveTextContent('disc.question.missing'));
  });

  /// KT-607 — when the notation is what refused the question, saying only
  /// "not recorded" leaves the author hunting. The real case was one character.
  it('names the field that kept the question from being recorded', async () => {
    questionsMock.mockResolvedValue({ questions: [], pending_count: 0 });
    render(
      <DiscussionQuestionCard
        discussionId="d-1"
        sourceMessageId="m-1"
        fenceIndex={0}
        source={JSON.stringify({ version: '1', key: 'k', question: 'Une question ?' })}
      />,
    );

    const card = await screen.findByTestId('disc-question-invalid');
    expect(card).toHaveTextContent('disc.question.invalidVersionString');
    expect(card).toHaveTextContent('disc.question.invalidHint');
    // Not a decision to take: there is no form here.
    expect(screen.queryByTestId('disc-question-send')).toBeNull();
  });

  /// And a fence that is fine must never be blamed for an absence it did not
  /// cause — that would send its author looking for a mistake they did not make.
  it('does not blame a valid fence for a row that is missing anyway', async () => {
    questionsMock.mockResolvedValue({ questions: [], pending_count: 0 });
    render(
      <DiscussionQuestionCard
        discussionId="d-1"
        sourceMessageId="m-1"
        fenceIndex={0}
        source={JSON.stringify({ version: 1, key: 'k', question: 'Une question ?' })}
      />,
    );

    await waitFor(() => expect(screen.getByTestId('disc-question-loading'))
      .toHaveTextContent('disc.question.missing'));
    expect(screen.queryByTestId('disc-question-invalid')).toBeNull();
  });

  /// Several cards in one room read one answer between them: the endpoint is
  /// polled, and one request per card would repeat that cost for the same list.
  it('reads the room once however many cards are on screen', async () => {
    questionsMock.mockResolvedValue({
      questions: [question(), question({ id: 'q-2', fence_index: 1 })],
      pending_count: 2,
    });
    render(
      <>
        <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={0} />
        <DiscussionQuestionCard discussionId="d-1" sourceMessageId="m-1" fenceIndex={1} />
      </>,
    );
    expect(await screen.findByTestId('disc-question-q-1')).toBeInTheDocument();
    expect(screen.getByTestId('disc-question-q-2')).toBeInTheDocument();
    expect(questionsMock).toHaveBeenCalledTimes(1);
  });
});
