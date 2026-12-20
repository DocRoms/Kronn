import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';

const readiness = vi.hoisted(() => vi.fn());
vi.mock('../../../lib/api', () => ({ workflows: { readiness } }));
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string, ...args: unknown[]) => [key, ...args].join('|') }),
}));

import { WorkflowReadinessWarnings } from '../ReadinessWarnings';

const warning = {
  workflow_id: 'wf-1', workflow_name: 'Flow', steps: ['check'], kind: 'unreachable_signal',
  message: 'm', action: 'a',
};

describe('WorkflowReadinessWarnings (the editor)', () => {
  beforeEach(() => readiness.mockReset());

  it('shows the warning while editing, and drops it once the saved step is fixed', async () => {
    readiness
      .mockResolvedValueOnce({ warnings: [warning] })
      .mockResolvedValue({ warnings: [] });
    const { rerender } = render(<WorkflowReadinessWarnings workflow={{ id: 'wf-1', updated_at: 't1' }} />);
    expect((await screen.findByTestId('readiness-warnings')).textContent)
      .toContain('wf.warnings.unreachable_signal.title');

    // A save moves `updated_at`: the editor reads the verdict again.
    rerender(<WorkflowReadinessWarnings workflow={{ id: 'wf-1', updated_at: 't2' }} />);
    await waitFor(() => expect(screen.queryByTestId('readiness-warnings')).toBeNull());
    expect(readiness).toHaveBeenCalledTimes(2);
  });
});
