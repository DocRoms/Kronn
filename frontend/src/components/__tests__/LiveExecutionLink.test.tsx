// KT-1683 — the Planning task view links to the card of its live execution.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ExecutionDiscussionLink, TaskExecutionStatus } from '../../types/generated';

const { linksMock } = vi.hoisted(() => ({ linksMock: vi.fn() }));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock({ orchestration: { discussionLinks: linksMock as never } });
});
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) => (args.length > 0 ? `${key}:${args.join(',')}` : key),
    locale: 'en',
    setLocale: () => {},
  }),
}));

import { LiveExecutionLink } from '../LiveExecutionLink';

const link = (taskId: string, status: TaskExecutionStatus, parent: string, execution = `exec-${parent}`): ExecutionDiscussionLink => ({
  execution_id: execution, orchestration_run_id: 'run-1', task_id: taskId, task_reference: 'KT-7', task_title: 'Ship it',
  parent_discussion_id: parent, sub_discussion_id: `sub-${parent}`, status, dispatch_job_id: null,
});

afterEach(cleanup);

describe('LiveExecutionLink', () => {
  it('opens the room that runs the live execution of the task', async () => {
    linksMock.mockResolvedValue([
      link('task-7', 'Cancelled', 'room-old'),
      link('task-8', 'Working', 'room-other'),
      link('task-7', 'AwaitingReview', 'room-live'),
    ]);
    const onOpen = vi.fn();
    render(<LiveExecutionLink taskId="task-7" onOpen={onOpen} />);
    const button = await screen.findByTestId('planning-live-execution');
    expect(button).toHaveAccessibleName('planning.liveExecution');
    fireEvent.click(button);
    expect(onOpen).toHaveBeenCalledWith('room-live');
  });

  it('shows nothing when the task has no execution, or only finished ones', async () => {
    linksMock.mockResolvedValue([link('task-7', 'Done', 'room-a'), link('task-7', 'Failed', 'room-b')]);
    render(<LiveExecutionLink taskId="task-7" onOpen={vi.fn()} />);
    await waitFor(() => expect(linksMock).toHaveBeenCalled());
    await Promise.resolve();
    expect(screen.queryByTestId('planning-live-execution')).toBeNull();
  });

  it('shows nothing when the links cannot be read', async () => {
    linksMock.mockRejectedValue(new Error('offline'));
    render(<LiveExecutionLink taskId="task-7" onOpen={vi.fn()} />);
    await waitFor(() => expect(linksMock).toHaveBeenCalled());
    expect(screen.queryByTestId('planning-live-execution')).toBeNull();
  });
});
