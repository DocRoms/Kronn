import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../lib/I18nContext';
import { CONFIRM_ARM_MS } from '../../hooks/useArmedConfirm';
import { LivePageGateConfirm } from '../LivePageGateConfirm';
import type { LivePageRun } from '../../lib/live-page-runs';

const run = { run_id: 'run-1', workflow_id: 'wf-1', workflow_name: 'to-test', current_step: 'deploy' } as LivePageRun;

describe('LivePageGateConfirm', () => {
  afterEach(() => vi.useRealTimers());

  it('draws nothing without a pending decision', () => {
    const { container } = render(<LivePageGateConfirm pending={null} confirm={vi.fn()} cancel={vi.fn()} />);
    expect(container).toBeEmptyDOMElement();
  });

  it('names the Gate and decides only on its own button, once armed', () => {
    vi.useFakeTimers();
    const confirm = vi.fn();
    const cancel = vi.fn();
    render(<I18nProvider><LivePageGateConfirm
      pending={{ request: { requestId: 'g', runId: 'run-1', decision: 'reject', comment: null }, run, workflow: 'to-test', project: 'Team A', seen: 's', canRemember: true }}
      confirm={confirm}
      cancel={cancel}
    /></I18nProvider>);
    expect(screen.getByRole('alertdialog')).toHaveTextContent('deploy');
    expect(screen.getByRole('alertdialog')).toHaveTextContent('Team A');
    // KT-2328 — in French, the step type is « validation humaine » and the page an Artifact.
    expect(screen.getByRole('alertdialog')).toHaveAccessibleName('Statuer sur la validation humaine « deploy » de to-test ?');
    expect(screen.getByRole('alertdialog')).toHaveTextContent('Cet Artifact demande à Kronn de décider cette validation humaine.');
    expect(screen.getByRole('alertdialog').textContent).not.toMatch(/\bGate\b|\bPage\b/);
    const button = screen.getByRole('button', { name: 'Rejeter' });
    // The second click of the double-click that opened the card decides nothing.
    fireEvent.click(button);
    expect(confirm).not.toHaveBeenCalled();
    vi.advanceTimersByTime(CONFIRM_ARM_MS);
    fireEvent.click(screen.getByRole('checkbox', { name: /Ne plus demander/ }));
    fireEvent.click(button);
    expect(confirm.mock.calls).toEqual([[true]]);
    expect(cancel).not.toHaveBeenCalled();
  });

  it('shows the comment, and that it shows each one', () => {
    render(<I18nProvider><LivePageGateConfirm
      pending={{ request: { requestId: 'g', runId: 'run-1', decision: 'request_changes', comment: 'not yet' }, run, workflow: 'to-test', project: 'Team A', seen: 's', canRemember: false }}
      confirm={vi.fn()}
      cancel={vi.fn()}
    /></I18nProvider>);
    expect(screen.getByRole('alertdialog')).toHaveTextContent('not yet');
    expect(screen.getByRole('alertdialog')).toHaveTextContent('chaque commentaire');
    expect(screen.queryByRole('checkbox')).toBeNull();
  });

  it('says so when Kronn always asks, and starts unticked for the next request', () => {
    vi.useFakeTimers();
    const confirm = vi.fn();
    const card = (requestId: string, canRemember: boolean) => <I18nProvider><LivePageGateConfirm
      pending={{ request: { requestId, runId: 'run-1', decision: 'approve', comment: null }, run, workflow: 'to-test', project: 'Team A', seen: 's', canRemember }}
      confirm={confirm}
      cancel={vi.fn()}
    /></I18nProvider>;
    const { rerender } = render(card('g1', true));
    fireEvent.click(screen.getByRole('checkbox'));
    rerender(card('g2', true));
    expect(screen.getByRole('checkbox')).not.toBeChecked();
    rerender(card('g3', false));
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(screen.getByRole('alertdialog')).toHaveTextContent('Kronn demandera à chaque fois');
    vi.advanceTimersByTime(CONFIRM_ARM_MS);
    fireEvent.click(screen.getByRole('button', { name: 'Approuver' }));
    expect(confirm.mock.calls).toEqual([[false]]);
  });
});
