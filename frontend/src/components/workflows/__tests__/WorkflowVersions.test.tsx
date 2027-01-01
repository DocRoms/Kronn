import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { I18nProvider } from '../../../lib/I18nContext';
import type { WorkflowRevisionSummary } from '../../../types/generated';
import { WorkflowVersions } from '../WorkflowVersions';

const api = vi.hoisted(() => ({
  revisions: vi.fn(), revision: vi.fn(), restoreRevision: vi.fn(), deleteRevision: vi.fn(),
}));
vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  const mock = buildApiMock();
  return { ...mock, workflows: { ...mock.workflows, ...api } };
});

const version = (revision: number, over: Partial<WorkflowRevisionSummary> = {}): WorkflowRevisionSummary => ({
  id: `r${revision}`, revision, author_kind: 'person', created_at: '2026-12-28T08:00:00Z',
  changed: ['scripts/collect.py'], runs: 0, ...over,
});
const three = () => [
  version(3, { restored_from: 1 }),
  version(2, { author_kind: 'agent', author: 'Codex', runs: 2 }),
  version(1, { author_kind: 'unknown', changed: [] }),
];
const show = (onRestored = vi.fn()) => {
  render(<I18nProvider><WorkflowVersions workflowId="w1" savedAt="x" onRestored={onRestored} /></I18nProvider>);
  return onRestored;
};
const card = (revision: number) => screen.findByTestId(`workflow-version-${revision}`);
const openCard = async (revision: number) => {
  const shown = await card(revision);
  fireEvent.click(within(shown).getByRole('button', { name: `Version ${revision}` }));
  return shown;
};

beforeEach(() => {
  vi.clearAllMocks();
  api.revisions.mockResolvedValue(three());
  api.revision.mockImplementation((_: string, revision: number) => Promise.resolve({
    ...version(revision), definition: {}, contents: { 'scripts/collect.py': `print(${revision})` },
  }));
});
afterEach(cleanup);

describe('WorkflowVersions (KT-2522)', () => {
  it('says who made each version, what it changed and which runs used it', async () => {
    show();
    expect(await card(3)).toHaveTextContent('par vous · reprend la version 1 · 1 fichier modifié');
    expect(await card(2)).toHaveTextContent('par Codex · 1 fichier modifié · 2 runs');
    expect(await card(1)).toHaveTextContent('avant l’historique · première version gardée');
    expect(within(await card(3)).queryByRole('button', { name: /Supprimer/ })).toBeNull();
  });

  it('compares a version with the one before it, then with the present one', async () => {
    show();
    const shown = await openCard(2);
    expect(await within(shown).findByText('scripts/collect.py')).toBeInTheDocument();
    expect(shown).toHaveTextContent('print(1)');
    expect(shown).toHaveTextContent('print(2)');
    expect(shown).not.toHaveTextContent('workflow.json');
    fireEvent.click(within(shown).getByRole('tab', { name: 'Avec l’actuelle' }));
    await waitFor(() => expect(shown).toHaveTextContent('print(3)'));
    expect(shown).not.toHaveTextContent('print(1)');
  });

  it('puts a version back once confirmed', async () => {
    const restored = show();
    fireEvent.click(within(await openCard(1)).getByRole('button', { name: 'Rétablir' }));
    expect(api.restoreRevision).not.toHaveBeenCalled();
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Rétablir' }));
    await waitFor(() => expect(restored).toHaveBeenCalledOnce());
    expect(api.restoreRevision).toHaveBeenCalledWith('w1', 1);
    expect(api.revisions).toHaveBeenCalledTimes(2);
  });

  it('says why a version cannot be put back', async () => {
    api.restoreRevision.mockRejectedValue(new ApiRequestError('gone', 'not_found'));
    const restored = show();
    fireEvent.click(within(await openCard(1)).getByRole('button', { name: 'Rétablir' }));
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Rétablir' }));
    expect(await screen.findByRole('alert')).toBeInTheDocument();
    expect(restored).not.toHaveBeenCalled();
  });

  it('removes a past version once confirmed', async () => {
    show();
    fireEvent.click(within(await card(2)).getByRole('button', { name: 'Supprimer la version 2' }));
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Supprimer' }));
    await waitFor(() => expect(api.deleteRevision).toHaveBeenCalledWith('w1', 2));
  });

  it('pages a long history', async () => {
    api.revisions.mockResolvedValue(Array.from({ length: 45 }, (_, index) => version(45 - index)));
    show();
    await card(45);
    expect(screen.queryByTestId('workflow-version-25')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Page 3' }));
    expect(await card(1)).toHaveTextContent('première version gardée');
    expect(await card(5)).toHaveTextContent('1 fichier modifié');
  });
});
