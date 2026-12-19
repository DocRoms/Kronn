import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const mocks = vi.hoisted(() => ({
  proposal: vi.fn(),
  decideProposalItem: vi.fn(),
  get: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  planning: mocks,
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join('/')}` : key,
  }),
}));

import { PlanningActionCard } from '../PlanningActionCard';
import { parsePlanningProposal } from '../../lib/planningProposal';

describe('PlanningActionCard', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('rejects malformed action payloads before they become buttons', () => {
    expect(parsePlanningProposal({ action: 'create' })).toBeNull();
    expect(parsePlanningProposal({ action: 'delete', task_id: 'KT-1' })).toBeNull();
    expect(parsePlanningProposal({ action: 'status', task_id: 'KT-1', status: 'deleted' })).toBeNull();
    expect(parsePlanningProposal({ action: 'create', title: 'Task', priority: 'urgent' })).toBeNull();
    expect(parsePlanningProposal({ action: 'complete', task_id: 'KT-1' })).toEqual({
      action: 'complete',
      task_id: 'KT-1',
    });
  });

  it('keeps a durable create proposal behind an idempotent human decision', async () => {
    mocks.proposal.mockResolvedValue({
      id: 'proposal:message-1:0',
      discussion_id: 'disc-1',
      source_message_id: 'message-1',
      fence_index: 0,
      aggregate_state: 'pending',
      items: [{
        id: 'proposal:message-1:0:item:0',
        item_index: 0,
        action: 'create',
        payload: { title: 'Upgrade PHP', priority: 'high', is_primary: true },
        state: 'pending',
      }],
      project_id: 'p1',
      project_name: 'Kronn',
      created_at: '2026-07-26T00:00:00Z',
      updated_at: '2026-07-26T00:00:00Z',
    });
    mocks.decideProposalItem.mockResolvedValue({
      item: {
        id: 'proposal:message-1:0:item:0',
        item_index: 0,
        action: 'create',
        payload: { title: 'Upgrade PHP', priority: 'high', is_primary: true },
        state: 'accepted',
        result_task_id: 'task-new',
      },
      aggregate_state: 'applied',
    });
    render(
      <PlanningActionCard
        discussionId="disc-1"
        sourceMessageId="message-1"
        fenceIndex={0}
        proposal={{
          action: 'create',
          title: 'Upgrade PHP',
          priority: 'high',
          is_primary: true,
        }}
      />,
    );

    expect(mocks.decideProposalItem).not.toHaveBeenCalled();
    // The card names the project the task will land in.
    expect(await screen.findByText('planning.proposalProject:Kronn')).toBeInTheDocument();
    fireEvent.click(await screen.findByText('planning.acceptProposal'));
    await waitFor(() => expect(mocks.decideProposalItem).toHaveBeenCalledWith(
      'proposal:message-1:0',
      'proposal:message-1:0:item:0',
      expect.objectContaining({
        decision: 'accept',
        idempotency_key: expect.any(String),
      }),
    ));
    expect(await screen.findByText('planning.proposalItem.accepted')).toBeInTheDocument();
  });

  // S9 — the human gate names the task a proposed subtask goes under.
  it('shows a proposed subtask\'s parent by its reference and title', async () => {
    mocks.proposal.mockResolvedValue({
      id: 'proposal:message-1:0', discussion_id: 'disc-1', source_message_id: 'message-1', fence_index: 0,
      aggregate_state: 'pending', project_id: 'p1', project_name: 'Kronn',
      created_at: '2026-07-26T00:00:00Z', updated_at: '2026-07-26T00:00:00Z',
      items: [
        { id: 'i0', item_index: 0, action: 'create', payload: { title: 'Sub', parent_id: 'KT-920' }, state: 'pending' },
        { id: 'i1', item_index: 1, action: 'create', payload: { title: 'Other', parent_id: 'KT-404' }, state: 'pending' },
      ],
    });
    mocks.get.mockImplementation((ref: string) => (ref === 'KT-920'
      ? Promise.resolve({ reference: 'KT-920', title: 'Refonte du site' })
      : Promise.reject(new Error('not found'))));
    render(
      <PlanningActionCard
        discussionId="disc-1"
        sourceMessageId="message-1"
        fenceIndex={0}
        proposal={{ action: 'create_many', parent_id: 'KT-920', tasks: [{ title: 'Sub' }, { title: 'Other', parent_id: 'KT-404' }] }}
      />,
    );
    expect(await screen.findByText('planning.proposalParent:KT-920/Refonte du site')).toBeInTheDocument();
    expect(screen.getByText('planning.proposalParentRef:KT-404')).toBeInTheDocument();
    expect(mocks.get).toHaveBeenCalledTimes(2);
  });

  // KT-1903 — a ThreadCard: pending while it waits, resolved and folded once applied.
  it('draws a waiting proposal pending and an applied one resolved, folded to its decisions', async () => {
    const base = {
      id: 'proposal:message-1:0', discussion_id: 'disc-1', source_message_id: 'message-1', fence_index: 0,
      project_id: 'p1', project_name: 'Kronn', created_at: '2026-07-26T00:00:00Z', updated_at: '2026-07-26T00:00:00Z',
    };
    const item = (state: string) => ({
      id: 'proposal:message-1:0:item:0', item_index: 0, action: 'create',
      payload: { title: 'Upgrade PHP', priority: 'high', is_primary: true }, state,
    });
    mocks.proposal.mockResolvedValue({ ...base, aggregate_state: 'pending', items: [item('pending')] });
    const props = { discussionId: 'disc-1', sourceMessageId: 'message-1', fenceIndex: 0,
      proposal: { action: 'create' as const, title: 'Upgrade PHP', priority: 'high' as const, is_primary: true } };
    const { unmount } = render(<PlanningActionCard {...props} />);
    const card = screen.getByRole('region', { name: 'planning.proposalCreate:1' });
    await waitFor(() => expect(card).toHaveAttribute('data-state', 'pending'));
    expect(card).toHaveTextContent('planning.proposalState.pending');
    unmount();

    mocks.proposal.mockResolvedValue({ ...base, aggregate_state: 'applied', items: [item('accepted')] });
    render(<PlanningActionCard {...props} />);
    const applied = screen.getByRole('region', { name: 'planning.proposalCreate:1' });
    await waitFor(() => expect(applied).toHaveAttribute('data-state', 'resolved'));
    expect(applied).toHaveAttribute('data-detail', 'applied');
    expect(screen.getByTestId('thread-card-disclosure')).toHaveTextContent('planning.proposalDecided:planning.proposalDecided.n0:1/planning.proposalDecided.n1:0');
    expect(screen.getByTestId('thread-card-disclosure')).toHaveAttribute('aria-expanded', 'false');
  });

  // The card says what the proposal does, the item which task: the title once,
  // and each decision a labelled design-system button.
  it('names a one-task proposal once and decides its item from labelled buttons', async () => {
    mocks.proposal.mockResolvedValue({
      id: 'proposal:message-1:0', discussion_id: 'disc-1', source_message_id: 'message-1', fence_index: 0,
      aggregate_state: 'pending',
      items: [{ id: 'proposal:message-1:0:item:0', item_index: 0, action: 'create', payload: { title: 'Upgrade PHP' }, state: 'pending' }],
      created_at: '2026-07-26T00:00:00Z', updated_at: '2026-07-26T00:00:00Z',
    });
    mocks.decideProposalItem.mockResolvedValue({
      item: { id: 'proposal:message-1:0:item:0', item_index: 0, action: 'create', payload: { title: 'Upgrade PHP' }, state: 'rejected' },
      aggregate_state: 'dismissed',
    });
    render(
      <PlanningActionCard discussionId="disc-1" sourceMessageId="message-1" fenceIndex={0}
        proposal={{ action: 'create', title: 'Upgrade PHP' }} />,
    );

    expect(screen.getByRole('heading', { name: 'planning.proposalCreate:1' })).toBeInTheDocument();
    expect(await screen.findAllByText('Upgrade PHP')).toHaveLength(1);
    const accept = screen.getByRole('button', { name: 'planning.acceptProposal' });
    const reject = screen.getByRole('button', { name: 'planning.rejectProposal' });
    for (const button of [accept, reject]) {
      expect(button).toHaveClass('ui-button');
      expect(button.querySelector('.ui-button-icon svg')).not.toBeNull();
    }

    fireEvent.click(reject);
    fireEvent.change(screen.getByPlaceholderText('planning.proposalRejectReason'), { target: { value: 'later' } });
    fireEvent.click(screen.getByRole('button', { name: 'planning.rejectProposal' }));
    await waitFor(() => expect(mocks.decideProposalItem).toHaveBeenCalledWith(
      'proposal:message-1:0',
      'proposal:message-1:0:item:0',
      expect.objectContaining({ decision: 'reject', reason: 'later' }),
    ));
  });

  it('opens the discussion plan from the primary of an « open » card', () => {
    const opened = vi.fn();
    window.addEventListener('kronn:open-discussion-plan', opened);
    render(<PlanningActionCard discussionId="disc-1" proposal={{ action: 'open' }} />);
    const card = screen.getByRole('region', { name: 'planning.proposalOpen' });
    expect(card).not.toHaveAttribute('data-state');
    fireEvent.click(screen.getByRole('button', { name: 'planning.proposalOpen' }));
    expect(opened).toHaveBeenCalledTimes(1);
    expect((opened.mock.calls[0][0] as CustomEvent).detail).toEqual({ discussionId: 'disc-1' });
    window.removeEventListener('kronn:open-discussion-plan', opened);
    expect(mocks.proposal).not.toHaveBeenCalled();
  });

  it('previews every durable item title before applying a multi-task proposal', async () => {
    mocks.proposal.mockResolvedValue({
      id: 'proposal:message-1:0',
      discussion_id: 'disc-1',
      source_message_id: 'message-1',
      fence_index: 0,
      aggregate_state: 'pending',
      items: ['Serve stable', 'Persist agent jobs', 'Make edit and resend atomic']
        .map((title, item_index) => ({
          id: `proposal:message-1:0:item:${item_index}`,
          item_index,
          action: 'create',
          payload: { title },
          state: 'pending',
        })),
      created_at: '2026-07-26T00:00:00Z',
      updated_at: '2026-07-26T00:00:00Z',
    });
    render(
      <PlanningActionCard
        discussionId="disc-1"
        sourceMessageId="message-1"
        fenceIndex={0}
        proposal={{
          action: 'create_many',
          tasks: [
            { title: 'Serve stable' },
            { title: 'Persist agent jobs' },
            { title: 'Make edit and resend atomic' },
          ],
        }}
      />,
    );

    expect(screen.getByText('planning.proposalCreate:3')).toBeInTheDocument();
    expect(await screen.findByText('Serve stable')).toBeInTheDocument();
    expect(screen.getByText('Persist agent jobs')).toBeInTheDocument();
    expect(screen.getByText('Make edit and resend atomic')).toBeInTheDocument();
    expect(mocks.decideProposalItem).not.toHaveBeenCalled();
  });

  it('reuses the idempotency key when a failed decision is retried', async () => {
    mocks.proposal.mockResolvedValue({
      id: 'proposal:message-1:0',
      discussion_id: 'disc-1',
      source_message_id: 'message-1',
      fence_index: 0,
      aggregate_state: 'pending',
      items: [{
        id: 'proposal:message-1:0:item:0',
        item_index: 0,
        action: 'complete',
        payload: { task_id: 'task-1' },
        state: 'pending',
      }],
      created_at: '2026-07-26T00:00:00Z',
      updated_at: '2026-07-26T00:00:00Z',
    });
    mocks.decideProposalItem
      .mockRejectedValueOnce(new Error('offline'))
      .mockResolvedValueOnce({
        item: {
          id: 'proposal:message-1:0:item:0',
          item_index: 0,
          action: 'complete',
          payload: { task_id: 'task-1' },
          state: 'accepted',
        },
        aggregate_state: 'applied',
      });

    render(
      <PlanningActionCard
        discussionId="disc-1"
        sourceMessageId="message-1"
        fenceIndex={0}
        proposal={{ action: 'complete', task_id: 'task-1' }}
      />,
    );

    fireEvent.click(await screen.findByText('planning.acceptProposal'));
    const retry = await screen.findByText('planning.retry');
    const firstKey = mocks.decideProposalItem.mock.calls[0][2].idempotency_key;
    fireEvent.click(retry);
    await waitFor(() => expect(mocks.decideProposalItem).toHaveBeenCalledTimes(2));
    expect(mocks.decideProposalItem.mock.calls[1][2].idempotency_key).toBe(firstKey);
  });

  it('refreshes when the same proposal is decided from another UI surface', async () => {
    const pending = {
      id: 'proposal:message-1:0',
      discussion_id: 'disc-1',
      source_message_id: 'message-1',
      fence_index: 0,
      aggregate_state: 'pending',
      items: [{
        id: 'proposal:message-1:0:0',
        item_index: 0,
        action: 'create',
        payload: { title: 'Cross-surface task' },
        state: 'pending',
      }],
      created_at: '2026-07-26T00:00:00Z',
      updated_at: '2026-07-26T00:00:00Z',
    };
    mocks.proposal
      .mockResolvedValueOnce(pending)
      .mockResolvedValueOnce({
        ...pending,
        aggregate_state: 'applied',
        items: [{ ...pending.items[0], state: 'accepted' }],
      });

    render(
      <PlanningActionCard
        discussionId="disc-1"
        sourceMessageId="message-1"
        fenceIndex={0}
        proposal={{ action: 'create', title: 'Cross-surface task' }}
      />,
    );
    expect(await screen.findByText('planning.proposalItem.pending')).toBeInTheDocument();

    window.dispatchEvent(new CustomEvent('kronn:plan-proposals-changed', {
      detail: { discussionId: 'disc-1' },
    }));

    expect(await screen.findByText('planning.proposalItem.accepted')).toBeInTheDocument();
    expect(mocks.proposal).toHaveBeenCalledTimes(2);
  });
});
