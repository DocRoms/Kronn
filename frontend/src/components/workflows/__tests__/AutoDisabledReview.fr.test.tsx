import { describe, it, expect, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import type { AutoDisabledWorkflow, PendingApprovalLine } from '../../../types/generated';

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

/** KT-2324 — a schedule is re-enabled once the app's dialog is answered, never through the native confirm. */
async function confirmSchedule(name: string) {
  const dialog = await screen.findByRole('alertdialog');
  expect(dialog).toHaveTextContent(`Réactiver « ${name} » ?`);
  expect(dialog).toHaveTextContent('Ce workflow se déclenche tout seul : le réactiver relance ses runs automatiques.');
  await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Réactiver' })); });
}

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
    expect(rows[1]).toHaveTextContent('Action rapide API « Météo » modifiée par Codex');
    expect(rows[2]).toHaveTextContent('Importé depuis le fichier de « Nightly »');
    expect(rows[3]).not.toHaveTextContent('unforeseen');
    expect(rows[3]).toHaveTextContent('Désactivé automatiquement par Kronn');
  });

  describe('every reason Kronn records, in French (KT-2324)', () => {
    const summaryOf = async (over: Partial<AutoDisabledWorkflow>) => {
      const [row] = await show([item(over)]);
      return row.querySelector('[data-testid="auto-disabled-summary"]')?.textContent ?? null;
    };

    it('a shared reference shadowed by a new quick action or Quick Prompt, keeping its kind, name and author', async () => {
      expect(await summaryOf({ reason: 'dependency_edited_by_agent', disabled_by: 'Codex', summary: 'Quick API « Météo » created by Codex (shadows a shared reference)' }))
        .toBe('Action rapide API « Météo », créée par Codex, porte le nom d’une référence partagée que ce workflow utilise');
      cleanup();
      expect(await summaryOf({ reason: 'imported', disabled_by: 'import', summary: 'Quick Exec « lint » created by import (shadows a shared reference)' }))
        .toBe('Action rapide CLI « lint », créée par un import, porte le nom d’une référence partagée que ce workflow utilise');
      cleanup();
      expect(await summaryOf({ reason: 'created_by_agent', disabled_by: 'an agent', summary: 'Quick Prompt « Revue » created by an agent (shadows a shared reference)' }))
        .toBe('Quick Prompt « Revue », créé par un agent, porte le nom d’une référence partagée que ce workflow utilise');
    });

    it('a bundle an agent proposed, keeping its name', async () => {
      const [row] = await show([item({ reason: 'created_by_agent', disabled_by: 'an agent', summary: 'bundle « Veille presse » proposed by an agent' })]);
      expect(row).toHaveTextContent('Proposé par un agent dans l’ensemble « Veille presse »');
      // The author the backend writes in English reads in French too.
      expect(row).toHaveTextContent('par un agent, le');
      expect(row).not.toHaveTextContent('an agent');
    });

    it('a workflow restored from a backup that failed validation, keeping the reason', async () => {
      expect(await summaryOf({ reason: 'imported', disabled_by: 'import', summary: 'restored from a backup, failed validation: step « build » has no command' }))
        .toBe('Restauré depuis une sauvegarde, refusé par la validation : step « build » has no command');
    });

    it('a CLI quick action edited by an agent', async () => {
      expect(await summaryOf({ reason: 'dependency_edited_by_agent', summary: 'Quick Exec « lint » edited by Codex' }))
        .toBe('Action rapide CLI « lint » modifiée par Codex');
    });

    it('falls back to a generic sentence, for an unknown or a missing reason of a disabled workflow', async () => {
      expect(await summaryOf({ summary: 'a reason a later Kronn writes' })).toBe('Désactivé automatiquement par Kronn');
      cleanup();
      expect(await summaryOf({ summary: '' })).toBe('Désactivé automatiquement par Kronn');
      cleanup();
      // Listed only for its lines to approve: it is not disabled, so no such sentence.
      const line = {
        workflow_id: 'wf', workflow_name: 'PR Review', sub_workflow: false, step: 'build',
        on_failure: false, phase: 'main', line: 'cargo build', approval_hash: 'h-build',
      } as PendingApprovalLine;
      expect(await summaryOf({ reason: 'pending_approval', summary: '', enabled: true, disabled_by: '', pending_lines: [line] })).toBeNull();
    });
  });

  it('names in French where an imported workflow came from (KT-2324)', async () => {
    const rows = await show([
      item({ id: 'a', reason: 'imported', disabled_by: 'import', summary: 'imported from the artifact « Ma Todo »' }),
      item({ id: 'b', reason: 'imported', disabled_by: 'import', summary: 'imported from an artifact' }),
      item({ id: 'c', reason: 'imported', disabled_by: 'import', summary: "imported from the project's resource library" }),
    ]);
    expect(rows[0]).toHaveTextContent('Importé avec l’Artifact « Ma Todo »');
    expect(rows[1]).toHaveTextContent('Importé depuis un Artifact');
    expect(rows[2]).toHaveTextContent('Importé depuis les ressources du dépôt du projet');
    for (const row of rows) expect(row).not.toHaveTextContent('imported from');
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

// KT-2339 — a schedule Kronn paused after repeated configuration failures says
// why and how to fix it, and resumes in one click.
describe('a schedule paused for a configuration cause', () => {
  const paused = (summary: string) => item({
    id: 'nightly', name: 'Nightly', trigger: { type: 'Cron', schedule: '0 3 * * *' } as AutoDisabledWorkflow['trigger'],
    reason: 'repeated_failure', disabled_by: 'Kronn', summary,
  });

  it('names the cause and its fix in French', async () => {
    const [row] = await show([paused('paused after 3 scheduled runs failed: sub_workflow_foreach_needs_worktree')]);
    expect(row).toHaveTextContent('En pause : échecs répétés');
    expect(row).toHaveTextContent('Ses 3 derniers runs planifiés ont échoué pour la même raison : un sous-workflow foreach a besoin d’un worktree git.');
    expect(row).not.toHaveTextContent('paused after');
    cleanup();
    const [refused] = await show([paused('paused before its scheduled run: sub_workflow_foreach_needs_worktree')]);
    expect(refused).toHaveTextContent('Kronn a refusé son run planifié avant de le démarrer');
    // S3 — no run failed: the badge is a neutral pause, not failures.
    expect(screen.getByTestId('auto-disabled-reason')).toHaveTextContent('En pause par Kronn');
    expect(refused).not.toHaveTextContent('échecs répétés');
    cleanup();
    const [other] = await show([paused('paused after 3 scheduled runs failed: a_cause_from_later')]);
    expect(other).toHaveTextContent('une erreur dans les réglages du workflow');
  });

  it('counts a paused schedule apart from the workflows an agent changed or that were imported', async () => {
    await show([paused('paused before its scheduled run: sub_workflow_foreach_needs_worktree'), item({ id: 'edited' })]);
    const banner = screen.getByTestId('auto-disabled-banner');
    expect(banner).toHaveTextContent('1 workflow a été modifié par un agent ou importé');
    expect(banner).toHaveTextContent('1 workflow planifié a été mis en pause par Kronn : ses runs ne pouvaient qu’échouer.');
    cleanup();
    await show([paused('paused before its scheduled run: sub_workflow_foreach_needs_worktree')]);
    expect(screen.getByTestId('auto-disabled-banner')).not.toHaveTextContent('modifié par un agent');
  });

  it('requires isolation and enables the schedule in one confirmed click', async () => {
    const onRequireIsolation = vi.fn().mockResolvedValue(undefined);
    const nativeConfirm = vi.fn(() => true);
    vi.stubGlobal('confirm', nativeConfirm);
    await act(async () => {
      render(<I18nProvider><AutoDisabledReview items={[paused('paused after 3 scheduled runs failed: sub_workflow_foreach_needs_worktree')]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} onRequireIsolation={onRequireIsolation} /></I18nProvider>);
    });
    fireEvent.click(screen.getByText('Détails'));
    await act(async () => { fireEvent.click(screen.getByTestId('auto-disabled-require-isolation')); });
    expect(onRequireIsolation).not.toHaveBeenCalled();
    await confirmSchedule('Nightly');
    expect(onRequireIsolation).toHaveBeenCalledWith('nightly');
    expect(nativeConfirm).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  // S2 — a schedule paused on a disabled sub-workflow offers to open it or to enable both.
  it('offers to re-enable the disabled sub-workflow with the schedule, or to open it', async () => {
    const onReenable = vi.fn().mockResolvedValue(undefined);
    const onOpen = vi.fn();
    const stopped = { ...paused('paused before its scheduled run: sub_workflow_child_disabled'), disabled_sub_workflow: { id: 'child', name: 'Revue', step: 'review_each' } };
    await act(async () => {
      render(<I18nProvider><AutoDisabledReview items={[stopped]} onReenable={onReenable} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={onOpen} onRequireIsolation={vi.fn()} /></I18nProvider>);
    });
    fireEvent.click(screen.getByText('Détails'));
    expect(screen.getByTestId('auto-disabled-row')).toHaveTextContent('un sous-workflow qu’il lance est désactivé');
    expect(screen.queryByTestId('auto-disabled-require-isolation')).toBeNull();
    fireEvent.click(screen.getByTestId('auto-disabled-open-child'));
    expect(onOpen).toHaveBeenCalledWith('child');
    // Round 3 (SHOULD-FIX 3) — alone it would pause again: only « re-enable both » is offered.
    expect(within(screen.getByTestId('auto-disabled-row')).queryByRole('button', { name: 'Réactiver' })).toBeNull();
    const reenable = screen.getByTestId('auto-disabled-reenable-child');
    expect(reenable).toHaveTextContent('Réactiver « Revue » et ce workflow');
    await act(async () => { fireEvent.click(reenable); });
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('Réactiver le sous-workflow « Revue », puis « Nightly » ?');
    expect(onReenable).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Réactiver' })); });
    expect(onReenable).toHaveBeenCalledWith(['child', 'nightly']);
  });

  // Round 3 (SHOULD-FIX 3) — « Tout réactiver » enables the sub-workflow a schedule stops on, first.
  it('re-enables the sub-workflow a paused schedule stops on with « Tout réactiver »', async () => {
    const onReenable = vi.fn().mockResolvedValue(undefined);
    const nativeConfirm = vi.fn(() => true);
    vi.stubGlobal('confirm', nativeConfirm);
    const stopped = { ...paused('paused before its scheduled run: sub_workflow_child_disabled'), disabled_sub_workflow: { id: 'child', name: 'Revue', step: 'review_each' } };
    await act(async () => {
      render(<I18nProvider><AutoDisabledReview items={[stopped, item({ id: 'edited' })]} onReenable={onReenable} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} /></I18nProvider>);
    });
    fireEvent.click(screen.getByText('Détails'));
    await act(async () => { fireEvent.click(screen.getByText('Tout réactiver')); });
    // KT-2324 — asked in the app's dialog, in French.
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('Réactiver les 3 workflows ?');
    expect(dialog).toHaveTextContent('1 d’entre eux se déclenche tout seul et relancera ses runs automatiques.');
    expect(onReenable).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Tout réactiver' })); });
    expect(onReenable).toHaveBeenCalledWith(['child', 'nightly', 'edited']);
    expect(nativeConfirm).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  // KT-2324 (review) — « Tout réactiver » says, in French, the lines it approves and the one schedule it resumes.
  it('says in French what « Tout réactiver » approves, and speaks of one schedule in the singular', async () => {
    const onApprove = vi.fn().mockResolvedValue(undefined);
    const lines: PendingApprovalLine[] = ['h-a', 'h-b'].map(hash => ({
      workflow_id: 'nightly', workflow_name: 'Nightly', sub_workflow: false, step: 'write_ctx', on_failure: false,
      phase: 'main', line: `python3 ${hash}.py`, approval_hash: hash,
    }));
    const nightly = { ...paused('paused after 3 scheduled runs failed: sub_workflow_foreach_needs_worktree'), pending_lines: lines };
    await act(async () => {
      render(<I18nProvider><AutoDisabledReview items={[nightly]} onReenable={vi.fn()} onApprove={onApprove} onEdit={vi.fn()} onOpen={vi.fn()} /></I18nProvider>);
    });
    fireEvent.click(screen.getByText('Détails'));
    await act(async () => { fireEvent.click(screen.getByText('Tout réactiver')); });
    await act(async () => { fireEvent.click(screen.getByText('Approuver ces 2 lignes et tout réactiver')); });
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('Réactiver le workflow ?');
    expect(dialog).toHaveTextContent('Les 2 lignes en attente d’approbation seront aussi approuvées. Ce workflow se déclenche tout seul : le réactiver relance ses runs automatiques.');
    expect(dialog).not.toHaveTextContent('d’entre eux');
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Approuver ces 2 lignes et tout réactiver' })); });
    expect(onApprove).toHaveBeenCalledWith(lines, ['nightly']);
  });

  // Round 4 (NIT) — approving its lines enables the disabled sub-workflow too: alone it would pause again.
  it('approves the lines of a paused schedule and enables its disabled sub-workflow with it, once confirmed', async () => {
    const onApprove = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('confirm', vi.fn(() => true));
    const lines: PendingApprovalLine[] = [{
      workflow_id: 'nightly', workflow_name: 'Nightly', sub_workflow: false, step: 'write_ctx', on_failure: false,
      phase: 'main', line: 'python3 write_ctx.py', approval_hash: 'h-short',
    }];
    const stopped = {
      ...paused('paused before its scheduled run: sub_workflow_child_disabled'),
      disabled_sub_workflow: { id: 'child', name: 'Revue', step: 'review_each' }, pending_lines: lines,
    };
    const { container } = render(<I18nProvider><AutoDisabledReview items={[stopped]} onReenable={vi.fn()} onApprove={onApprove} onEdit={vi.fn()} onOpen={vi.fn()} /></I18nProvider>);
    await act(async () => {});
    fireEvent.click(screen.getByText('Détails'));
    await act(async () => { fireEvent.click(container.querySelector<HTMLButtonElement>('.wf-pending-approve')!); });
    await confirmSchedule('Nightly');
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('Réactiver le sous-workflow « Revue », puis « Nightly » ?');
    expect(onApprove).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Réactiver' })); });
    expect(onApprove).toHaveBeenCalledWith(lines, ['child', 'nightly']);
    vi.unstubAllGlobals();
  });

  // Round 4 (NIT) — paused for another cause, it still runs a disabled sub-workflow: the combined action only.
  it('offers the combined action to a schedule paused for another cause that runs a disabled sub-workflow', async () => {
    const onReenable = vi.fn().mockResolvedValue(undefined);
    const onRequireIsolation = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('confirm', vi.fn(() => true));
    const both = {
      ...paused('paused after 3 scheduled runs failed: sub_workflow_foreach_needs_worktree'),
      disabled_sub_workflow: { id: 'child', name: 'Revue', step: 'review_each' },
    };
    await act(async () => {
      render(<I18nProvider><AutoDisabledReview items={[both]} onReenable={onReenable} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} onRequireIsolation={onRequireIsolation} /></I18nProvider>);
    });
    fireEvent.click(screen.getByText('Détails'));
    const row = screen.getByTestId('auto-disabled-row');
    expect(within(row).queryByRole('button', { name: 'Réactiver' })).toBeNull();
    expect(screen.getByTestId('auto-disabled-reenable-child')).toHaveTextContent('Réactiver « Revue » et ce workflow');
    // Isolation alone would leave it on its disabled sub-workflow: the child is enabled first.
    await act(async () => { fireEvent.click(screen.getByTestId('auto-disabled-require-isolation')); });
    await confirmSchedule('Nightly');
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('Réactiver le sous-workflow « Revue », puis « Nightly » ?');
    expect(onRequireIsolation).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Réactiver' })); });
    expect(onReenable).toHaveBeenCalledWith(['child']);
    expect(onRequireIsolation).toHaveBeenCalledWith('nightly');
    vi.unstubAllGlobals();
  });

  // S5 — a project-less schedule is offered a project, never isolation.
  it('asks a project-less schedule for a project, not for isolation', async () => {
    const onEdit = vi.fn();
    await act(async () => {
      render(<I18nProvider><AutoDisabledReview items={[paused('paused before its scheduled run: sub_workflow_foreach_needs_project')]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={onEdit} onOpen={vi.fn()} onRequireIsolation={vi.fn()} /></I18nProvider>);
    });
    fireEvent.click(screen.getByText('Détails'));
    expect(screen.getByTestId('auto-disabled-row')).toHaveTextContent('Rattachez ce workflow à un projet');
    expect(screen.queryByTestId('auto-disabled-require-isolation')).toBeNull();
    fireEvent.click(screen.getByTestId('auto-disabled-attach-project'));
    expect(onEdit).toHaveBeenCalledWith('nightly');
  });
});
