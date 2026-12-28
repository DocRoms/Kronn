import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { I18nProvider } from '../../../lib/I18nContext';
import { changeFile } from '../../../lib/workflowChanges';
import type { WorkflowChanges } from '../../../types/generated';
import { WorkflowChangesReview } from '../WorkflowChangesReview';

const { changes, reenableReviewed } = vi.hoisted(() => ({ changes: vi.fn(), reenableReviewed: vi.fn() }));
vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  const mock = buildApiMock();
  return { ...mock, workflows: { ...mock.workflows, changes, reenableReviewed } };
});

const shown = (over: Partial<WorkflowChanges> = {}): WorkflowChanges => ({
  workflow_id: 'w1', revision: 'r1', scheduled: false,
  reenable: [{ id: 'w1', name: 'Nightly' }],
  resources: [{
    workflow_id: 'w1', workflow_name: 'Nightly', kind: 'workflow', id: 'w1', name: 'Nightly',
    edited_by: 'Codex', edited_at: '2026-12-28T08:00:00Z', omitted: [], deleted: false,
    changes: [{ field: 'prompt_template', step: 'fetch', before: 'Read\nthe page', after: 'Read\nevery page' }],
  }],
  ...over,
});
const renderReview = (onReenabled?: () => void) => render(
  <I18nProvider><WorkflowChangesReview workflowId="w1" {...(onReenabled ? { onReenabled } : {})} /></I18nProvider>,
);

beforeEach(() => { vi.clearAllMocks(); changes.mockResolvedValue(shown()); reenableReviewed.mockResolvedValue([]); });
afterEach(cleanup);

describe('WorkflowChangesReview (KT-2089)', () => {
  it('shows who changed what as a diff, then re-enables exactly what was read', async () => {
    const done = vi.fn();
    renderReview(done);
    const resource = await screen.findByTestId('workflow-changes-resource');
    expect(resource).toHaveTextContent('Workflow « Nightly »');
    expect(resource).toHaveTextContent('par Codex');
    expect(resource).toHaveTextContent('fetch › prompt_template');
    expect(resource).toHaveTextContent('the page');
    expect(resource).toHaveTextContent('every page');
    fireEvent.click(screen.getByTestId('workflow-changes-reenable'));
    await waitFor(() => expect(done).toHaveBeenCalledOnce());
    expect(reenableReviewed).toHaveBeenCalledWith(shown());
  });

  it('asks first when the workflow starts on its own', async () => {
    changes.mockResolvedValue(shown({ scheduled: true }));
    renderReview(vi.fn());
    fireEvent.click(await screen.findByTestId('workflow-changes-reenable'));
    const dialog = await screen.findByRole('alertdialog');
    expect(reenableReviewed).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Réactiver' }));
    await waitFor(() => expect(reenableReviewed).toHaveBeenCalledOnce());
  });

  it('reads the changes again when they moved since they were shown', async () => {
    reenableReviewed.mockRejectedValue(new ApiRequestError('changed', 'changed_meanwhile'));
    const done = vi.fn();
    renderReview(done);
    fireEvent.click(await screen.findByTestId('workflow-changes-reenable'));
    expect(await screen.findByRole('alert')).toBeInTheDocument();
    await waitFor(() => expect(changes).toHaveBeenCalledTimes(2));
    expect(done).not.toHaveBeenCalled();
  });

  it('offers no re-enable while lines wait for an approval, nor where it only informs', async () => {
    changes.mockResolvedValue(shown({ reenable: [] }));
    renderReview(vi.fn());
    expect(await screen.findByTestId('workflow-changes-pending')).toBeInTheDocument();
    expect(screen.queryByTestId('workflow-changes-reenable')).toBeNull();
    cleanup();
    changes.mockResolvedValue(shown());
    renderReview();
    await screen.findByTestId('workflow-changes-resource');
    expect(screen.queryByTestId('workflow-changes-reenable')).toBeNull();
  });

  it('says when no earlier version was kept', async () => {
    changes.mockResolvedValue(shown({ resources: [] }));
    renderReview(vi.fn());
    expect(await screen.findByText(/n’a pas gardé la version précédente/)).toBeInTheDocument();
  });
});

describe('changeFile', () => {
  const t = (key: string, ...args: (string | number)[]) => [key, ...args].join(' ');
  it('tells an added, a removed and a reordered step apart', () => {
    expect(changeFile({ field: 'steps', step: 'log', before: null, after: '{}' }, t)).toMatchObject({ path: 'log', status: 'added', added: 1, removed: 0 });
    expect(changeFile({ field: 'steps', step: 'log', before: '{}', after: null }, t)).toMatchObject({ path: 'log', status: 'deleted', added: 0, removed: 1 });
    expect(changeFile({ field: 'x', step: null, before: 'old\nsame', after: 'new\nsame\nlast' }, t).hunks[0]?.lines.map(line => line.text))
      .toEqual(['old', 'new', 'same', 'last']);
    expect(changeFile({ field: 'steps', step: null, before: 'a\nb', after: 'b\na' }, t).path).toBe('wf.changes.order wf.autoDisabled.part.steps');
  });
});
