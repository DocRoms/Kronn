import { describe, it, expect, vi } from 'vitest';
import { act, fireEvent, render, screen } from '@testing-library/react';
import type { AutoDisabledWorkflow } from '../../../types/generated';

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});

import { I18nProvider } from '../../../lib/I18nContext';
import { AutoDisabledReview } from '../AutoDisabledReview';

const item = (over: Partial<AutoDisabledWorkflow>): AutoDisabledWorkflow => ({
  id: 'wf', name: 'PR Review', project_id: null, trigger: { type: 'Manual' }, reason: 'agent_edit',
  disabled_at: '2026-11-27T15:42:00Z', disabled_by: 'Claude Code', summary: 'steps changed by Claude Code',
  enabled: false, pending_lines: [], unlisted_approvals: 0, sub_workflow_ids: [], ...over,
});

async function show(items: AutoDisabledWorkflow[]) {
  await act(async () => {
    render(<I18nProvider><AutoDisabledReview items={items} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} /></I18nProvider>);
  });
  fireEvent.click(screen.getByText('Détails'));
  return screen.getAllByTestId('auto-disabled-row');
}

describe('AutoDisabledReview in French', () => {
  it('shows the reason in French and the date in the French format', async () => {
    const [row] = await show([item({})]);
    expect(row).toHaveTextContent('Modifié : étapes (par Claude Code)');
    expect(row).not.toHaveTextContent('changed by');
    expect(row).toHaveTextContent(/le 27\/11\/2026/);
  });

  it('translates the other stored reasons and never shows a raw English one', async () => {
    const rows = await show([
      item({ id: 'a', reason: 'created_by_agent', summary: 'created by Codex' }),
      item({ id: 'b', reason: 'dependency_edited_by_agent', summary: 'Quick API « Météo » edited by Codex' }),
      item({ id: 'c', reason: 'imported', summary: 'imported from the file of « Nightly »' }),
      item({ id: 'd', summary: 'something unforeseen happened' }),
    ]);
    expect(rows[0]).toHaveTextContent('Créé par Codex');
    expect(rows[1]).toHaveTextContent('Quick API « Météo » modifié par Codex');
    expect(rows[2]).toHaveTextContent('Importé depuis le fichier de « Nightly »');
    expect(rows[3]).not.toHaveTextContent('unforeseen');
  });

  it('says in French that re-enabling also re-enables the sub-workflow', async () => {
    const rows = await show([
      item({ id: 'root', sub_workflow_ids: ['sub'] }),
      item({ id: 'sub', name: 'Sélection multi-dépôts' }),
    ]);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toHaveTextContent('Réactive aussi le sous-workflow « Sélection multi-dépôts ».');
  });
});
