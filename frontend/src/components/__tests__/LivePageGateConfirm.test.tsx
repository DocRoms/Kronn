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
      pending={{ request: { requestId: 'g', runId: 'run-1', decision: 'reject', comment: 'not yet' }, run }}
      confirm={confirm}
      cancel={cancel}
    /></I18nProvider>);
    expect(screen.getByRole('alertdialog')).toHaveTextContent('deploy');
    expect(screen.getByRole('alertdialog')).toHaveTextContent('not yet');
    // KT-2328 — in French, the step type is « validation humaine » and the page an Artifact.
    expect(screen.getByRole('alertdialog')).toHaveAccessibleName('Statuer sur la validation humaine « deploy » de to-test ?');
    expect(screen.getByRole('alertdialog')).toHaveTextContent('Cet Artifact demande à Kronn de décider cette validation humaine.');
    expect(screen.getByRole('alertdialog').textContent).not.toMatch(/\bGate\b|\bPage\b/);
    const button = screen.getByRole('button', { name: 'Rejeter' });
    // The second click of the double-click that opened the card decides nothing.
    fireEvent.click(button);
    expect(confirm).not.toHaveBeenCalled();
    vi.advanceTimersByTime(CONFIRM_ARM_MS);
    fireEvent.click(button);
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(cancel).not.toHaveBeenCalled();
  });
});
