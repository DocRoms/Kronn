// AuditRecapPanel — 0.8.4 (#298 + #332) regression suite.
//
// The latest run and its steps are visible directly in the Audit tab. A
// compact CTA opens the project's side panel on the past runs (KT-1900:
// `AuditRunHistory`, formerly a drawer of its own).
// Tests below pin both surfaces:
//   - hides itself when auditHistory is empty
//   - shows a "Voir les audits précédents (N)" button when history exists
//   - clicking the button asks the project to open its history panel
//   - the history shows one card per run, most recent first
//   - clicking a card expands its per-step table
//   - default-collapsed: no step table renders until a card is clicked
//   - refetches history when refreshTrigger changes
//   - sorts steps by duration DESC when the column is clicked
//   - filter pills narrow the run list
//   - pagination caps the list at 10 runs

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, act, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { I18nProvider } from '../../lib/I18nContext';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import { projects as projectsApi } from '../../lib/api';
import AuditRecapPanel, { AuditRunHistory } from '../AuditRecapPanel';
import type { ReactElement } from 'react';

const wrap = (ui: ReactElement) => render(<I18nProvider>{ui}</I18nProvider>);

const fullRun = {
  id: 'run-42',
  project_id: 'p1',
  kind: 'Full',
  agent_type: 'ClaudeCode',
  started_at: '2026-05-15T10:00:00Z',
  ended_at: '2026-05-15T10:20:00Z',
  duration_ms: 1_200_000,
  status: 'Completed',
  td_total: 18,
  health_score: 53,
};

const rgaaRun = {
  id: 'run-77',
  project_id: 'p1',
  kind: 'Rgaa',
  agent_type: 'ClaudeCode',
  started_at: '2026-05-15T11:30:00Z',
  ended_at: '2026-05-15T11:33:00Z',
  duration_ms: 180_000,
  status: 'Completed',
  td_total: 4,
  health_score: null,
};

const sampleSteps = [
  {
    audit_run_id: 'run-42', step_index: 1, file_label: 'docs/glossary.md',
    started_at: '2026-05-15T10:00:00Z',
    ended_at: '2026-05-15T10:01:00Z',
    duration_ms: 60_000, step_tokens: 5_000, cumulative_tokens: 5_000,
    cli_success: true, step_warning: null, step_repaired_from_template: false,
  },
  {
    audit_run_id: 'run-42', step_index: 2, file_label: 'docs/repo-map.md',
    started_at: '2026-05-15T10:01:00Z',
    ended_at: '2026-05-15T10:04:00Z',
    duration_ms: 180_000, step_tokens: 20_000, cumulative_tokens: 25_000,
    cli_success: false, step_warning: 'target file is empty — repaired from template',
    step_repaired_from_template: true,
  },
  {
    audit_run_id: 'run-42', step_index: 3, file_label: 'docs/architecture.md',
    started_at: '2026-05-15T10:04:00Z',
    ended_at: '2026-05-15T10:06:30Z',
    duration_ms: 150_000, step_tokens: 12_000, cumulative_tokens: 37_000,
    cli_success: true, step_warning: null, step_repaired_from_template: false,
  },
];

beforeEach(() => {
  vi.clearAllMocks();
});

describe('AuditRecapPanel (0.8.4 #332, KT-1900 history in the side panel)', () => {
  it('shows the drafted repository profile read-only and copies it', async () => {
    const draft = 'schema_version = 1\n\n[forge]\nbase_branch = "main"\n';
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([
      { ...fullRun, project_profile_draft: draft },
    ]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);

    wrap(<AuditRecapPanel projectId="p1" />);

    const panel = await screen.findByTestId('audit-recap-profile-draft');
    expect(panel).toHaveTextContent('kronn/project.toml');
    expect(panel.querySelector('pre')?.textContent).toBe(draft);
    expect(panel.querySelector('textarea, input')).toBeNull();
    await act(async () => {
      fireEvent.click(screen.getByTestId('audit-recap-profile-draft-copy'));
    });
    expect(writeText).toHaveBeenCalledWith(draft);
    expect(screen.getByTestId('audit-recap-profile-draft-copy')).toHaveTextContent('Copié');
  });

  it('shows no profile draft when the audit drafted none', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);
    wrap(<AuditRecapPanel projectId="p1" />);
    await screen.findByTestId('audit-recap-latest');
    expect(screen.queryByTestId('audit-recap-profile-draft')).toBeNull();
  });

  it('renders nothing when audit history is empty', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([]);
    const { container } = wrap(<AuditRecapPanel projectId="p1" />);
    await waitFor(() => {
      expect(projectsApi.auditHistory).toHaveBeenCalledWith('p1');
    });
    await waitFor(() => {
      expect(container.querySelector('[data-testid="audit-recap-toggle"]')).toBeNull();
    });
  });

  it('shows the compact CTA button when history exists, and it opens the history panel', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun, rgaaRun]);
    const onOpenHistory = vi.fn();
    wrap(<AuditRecapPanel projectId="p1" onOpenHistory={onOpenHistory} />);
    const btn = await screen.findByTestId('audit-recap-toggle');
    expect(btn.textContent).toMatch(/2/);
    // No drawer of its own any more: the past runs are in the project's side panel.
    expect(screen.queryByTestId('audit-recap-chip-run-42')).toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.click(btn);
    expect(onOpenHistory).toHaveBeenCalledTimes(1);
  });

  it('shows no CTA where there is no side panel to open', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);
    wrap(<AuditRecapPanel projectId="p1" />);
    await screen.findByTestId('audit-recap-latest');
    expect(screen.queryByTestId('audit-recap-toggle')).toBeNull();
  });

  it('shows the latest audit details and steps directly without opening history', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);

    wrap(<AuditRecapPanel projectId="p1" />);

    const latest = await screen.findByTestId('audit-recap-latest');
    expect(latest).toHaveTextContent('Claude Code');
    expect(await screen.findByTestId('audit-recap-latest-table')).toBeInTheDocument();
    expect(latest).toHaveTextContent('37.0k');
    expect(screen.getByTestId('audit-recap-latest-row-3')).toHaveTextContent('docs/architecture.md');
  });

  it('shows the explicitly selected terminal run when a newer run is still running', async () => {
    const runningRun = { ...fullRun, id: 'run-running', status: 'Running' };
    const failedRun = { ...fullRun, id: 'run-failed', status: 'Failed' };
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([runningRun, failedRun]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);

    wrap(<AuditRecapPanel projectId="p1" selectedRunId="run-failed" />);

    const latest = await screen.findByTestId('audit-recap-latest');
    expect(latest).toHaveTextContent('Échoué');
    // The status renders before the effect that loads the selected run's steps.
    expect(await screen.findByTestId('audit-recap-latest-table')).toBeInTheDocument();
    expect(projectsApi.auditRunSteps).toHaveBeenCalledExactlyOnceWith('run-failed');
  });

  it.each([
    ['Failed', 'Échoué'],
    ['Cancelled', 'Annulé'],
  ])('localizes the %s status in the direct audit view', async (status, label) => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([{ ...fullRun, status }]);

    wrap(<AuditRecapPanel projectId="p1" />);

    expect(await screen.findByTestId('audit-recap-latest')).toHaveTextContent(label);
  });

  it('lists one card per run in the history, newest first, with the count', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([rgaaRun, fullRun]);
    wrap(<AuditRunHistory projectId="p1" />);

    const cards = await screen.findAllByTestId(/^audit-recap-chip-/);
    expect(cards.map(card => card.dataset['testid'])).toEqual(['audit-recap-chip-run-77', 'audit-recap-chip-run-42']);
    expect(cards[0]).toHaveAttribute('aria-expanded', 'false');

    // No step table rendered yet — cards are collapsed by default.
    expect(screen.queryByTestId('audit-recap-table')).toBeNull();
  });

  it('expands a card to show its per-step table on click', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);

    wrap(<AuditRunHistory projectId="p1" />);

    // Click the Full card → fetches steps and renders the table.
    const card = await screen.findByTestId('audit-recap-chip-run-42');
    fireEvent.click(card);

    await waitFor(() => {
      expect(projectsApi.auditRunSteps).toHaveBeenCalledWith('run-42');
    });
    await screen.findByTestId('audit-recap-table');
    expect(screen.getByTestId('audit-recap-row-1')).toBeInTheDocument();
    expect(screen.getByTestId('audit-recap-row-2')).toBeInTheDocument();
    expect(screen.getByTestId('audit-recap-row-3')).toBeInTheDocument();
  });

  it('says so when the project has no audit yet', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([]);
    wrap(<AuditRunHistory projectId="p1" />);
    expect(await screen.findByTestId('audit-recap-history-empty')).toBeInTheDocument();
  });

  it('shows a failed history read with "Réessayer", which reads it again', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>)
      .mockRejectedValueOnce(new Error('offline'))
      .mockResolvedValueOnce([fullRun]);
    wrap(<AuditRunHistory projectId="p1" />);
    expect(await screen.findByTestId('audit-recap-error')).toHaveTextContent('offline');
    fireEvent.click(screen.getByTestId('audit-recap-retry'));
    expect(await screen.findByTestId('audit-recap-chip-run-42')).toBeInTheDocument();
  });

  it('refetches history when refreshTrigger changes', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValue([fullRun]);

    const { rerender } = wrap(
      <AuditRecapPanel projectId="p1" refreshTrigger={0} />
    );
    await screen.findByTestId('audit-recap-latest');
    expect(projectsApi.auditHistory).toHaveBeenCalledTimes(1);

    rerender(
      <I18nProvider>
        <AuditRecapPanel projectId="p1" refreshTrigger={1} />
      </I18nProvider>
    );

    await waitFor(() => {
      expect(projectsApi.auditHistory).toHaveBeenCalledTimes(2);
    });
  });

  it('shows the empty-state copy when the expanded run has no per-step rows', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce([]);

    wrap(<AuditRunHistory projectId="p1" />);
    fireEvent.click(await screen.findByTestId('audit-recap-chip-run-42'));
    await screen.findByTestId('audit-recap-empty');
  });

  it('sorts by duration DESC when the duration column is clicked', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
    (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);

    wrap(<AuditRunHistory projectId="p1" />);
    fireEvent.click(await screen.findByTestId('audit-recap-chip-run-42'));

    const table = await screen.findByTestId('audit-recap-table');
    const headers = table.querySelectorAll('thead th');
    expect(headers.length).toBe(4);
    const durationHeader = headers[2] as HTMLElement;
    act(() => { fireEvent.click(durationHeader); });

    const rows = table.querySelectorAll('tbody tr');
    expect(rows[0].getAttribute('data-testid')).toBe('audit-recap-row-2');
    expect(rows[1].getAttribute('data-testid')).toBe('audit-recap-row-3');
    expect(rows[2].getAttribute('data-testid')).toBe('audit-recap-row-1');
  });

  it('caps the run list at 10 by default + shows "+ N plus anciens"', async () => {
    const many = Array.from({ length: 13 }, (_, i) => ({
      ...fullRun,
      id: `run-${i}`,
      started_at: `2026-05-${String(13 + i).padStart(2, '0')}T10:00:00Z`,
    }));
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce(many);

    wrap(<AuditRunHistory projectId="p1" />);

    await waitFor(() => {
      const cards = screen.queryAllByTestId(/^audit-recap-chip-run-/);
      expect(cards.length).toBe(10);
    });
    const showMore = screen.getByTestId('audit-recap-chips-show-more');
    expect(showMore.textContent).toMatch(/3/);

    fireEvent.click(showMore);
    await waitFor(() => {
      const cards = screen.queryAllByTestId(/^audit-recap-chip-run-/);
      expect(cards.length).toBe(13);
    });
    expect(screen.getByTestId('audit-recap-chips-show-less')).toBeInTheDocument();
  });

  it('filter pills narrow the run list to one kind', async () => {
    const mixed = [
      { ...fullRun, id: 'f1', kind: 'Full' },
      { ...rgaaRun, id: 'r1', kind: 'Rgaa' },
      { ...rgaaRun, id: 'r2', kind: 'Rgaa' },
      { ...fullRun, id: 's1', kind: 'Security' },
    ];
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce(mixed);

    wrap(<AuditRunHistory projectId="p1" />);

    await screen.findByTestId('audit-recap-kind-filter');
    expect(screen.getByTestId('audit-recap-filter-all')).toBeInTheDocument();
    expect(screen.getByTestId('audit-recap-filter-Full')).toBeInTheDocument();
    expect(screen.getByTestId('audit-recap-filter-Rgaa')).toBeInTheDocument();
    expect(screen.getByTestId('audit-recap-filter-Security')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('audit-recap-filter-Rgaa'));
    await waitFor(() => {
      expect(screen.queryByTestId('audit-recap-chip-r1')).toBeInTheDocument();
      expect(screen.queryByTestId('audit-recap-chip-r2')).toBeInTheDocument();
      expect(screen.queryByTestId('audit-recap-chip-f1')).toBeNull();
      expect(screen.queryByTestId('audit-recap-chip-s1')).toBeNull();
    });
  });

  it('filter row hides when only one kind in history (Full-only project)', async () => {
    (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
    wrap(<AuditRunHistory projectId="p1" />);
    await waitFor(() => {
      expect(screen.queryByTestId('audit-recap-kind-filter')).toBeNull();
    });
  });

  describe('accessibility (KT-1072)', () => {
    it('sortable columns expose aria-sort and sort from the keyboard', async () => {
      (projectsApi.auditHistory as ReturnType<typeof vi.fn>).mockResolvedValueOnce([fullRun]);
      (projectsApi.auditRunSteps as ReturnType<typeof vi.fn>).mockResolvedValueOnce(sampleSteps);
      wrap(<AuditRunHistory projectId="p1" />);
      await userEvent.click(await screen.findByTestId('audit-recap-chip-run-42'));
      const table = await screen.findByTestId('audit-recap-table');
      const headers = Array.from(table.querySelectorAll('thead th'));
      expect(headers.map(h => h.getAttribute('aria-sort'))).toEqual(['ascending', null, 'none', 'none']);

      const durationSort = headers[2].querySelector('button') as HTMLButtonElement;
      durationSort.focus();
      await userEvent.keyboard('{Enter}');
      expect(headers[2]).toHaveAttribute('aria-sort', 'descending');
      expect(headers[0]).toHaveAttribute('aria-sort', 'none');
      expect(table.querySelector('tbody tr')?.getAttribute('data-testid')).toBe('audit-recap-row-2');
      await userEvent.keyboard(' ');
      expect(headers[2]).toHaveAttribute('aria-sort', 'ascending');
    });
  });
});
