// KT-1169 — on the project card, an audit launch that stops on an error leaves
// a "Reprendre" that replays exactly that launch, and no launch ignores the
// state it must start from: a run to resume, or a state that could not be read.
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, act, fireEvent, screen, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';
import type * as TemplateUpdateNoticeModule from '../TemplateUpdateNotice';

vi.mock('../../lib/api', () => buildApiMock());
vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) =>
      args.length ? `${key} ${args.map(String).join(' ')}` : key,
  }),
}));
vi.mock('../../hooks/useMediaQuery', () => ({ useIsMobile: () => false }));

// A partial refresh is launched from this notice: a button stands for its run action.
vi.mock('../TemplateUpdateNotice', async (importOriginal) => ({
  ...(await importOriginal<typeof TemplateUpdateNoticeModule>()),
  TemplateUpdateNotice: ({ onRunSteps }: { onRunSteps?: (steps: number[]) => void }) => (
    <button data-testid="run-partial" onClick={() => onRunSteps?.([3])}>partial</button>
  ),
}));

import { ProjectCard } from '../ProjectCard';
import { projects as projectsApi } from '../../lib/api';
import type { Project, AgentDetection } from '../../types/generated';

const noop = () => {};

const PROJECT: Project = {
  id: 'p-r', name: 'reprendre-target', path: '/repos/reprendre-target',
  repo_url: null, token_override: null, ai_config: { detected: false, configs: [] },
  audit_status: 'Audited', briefing_notes: '# Project Briefing', ai_todo_count: 0, tech_debt_count: 0,
  needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
};

const AGENT: AgentDetection = {
  name: 'Claude Code', agent_type: 'ClaudeCode', installed: true, enabled: true,
  path: '/usr/bin/claude', version: '1.0.0', latest_version: null, origin: 'host',
  install_command: null, host_managed: false, host_label: null,
  runtime_available: false, rtk_available: false, rtk_hook_configured: false,
};

const step = (index: number, extra: Record<string, unknown> = {}) => ({
  audit_run_id: 'run-x', step_index: index, file_label: `docs/step-${index}.md`,
  started_at: '2026-10-02T10:00:00Z', ended_at: '2026-10-02T10:01:00Z', duration_ms: 1000,
  step_tokens: 10, cumulative_tokens: 10, cli_success: true, step_warning: null,
  step_repaired_from_template: false, unchanged: false, ...extra,
});

const RESUMABLE = {
  id: 'run-x', kind: 'Full' as const, last_completed_step: 2, steps_to_redo: [3],
  started_at: '2026-10-02T10:00:00Z',
};

const DRIFT = {
  stale_sections: [{ ai_file: 'docs/step-2.md', audit_step: 2, changed_sources: ['src/a.rs'] }],
  fresh_sections: [], total_sections: 1, citation_drift: null,
};

function renderCard(over: Record<string, unknown> = {}) {
  const props = {
    project: PROJECT, isOpen: true, onToggleOpen: noop, discussions: [],
    driftStatus: null, agents: [AGENT], allSkills: [], mcpConfigs: [],
    workflows: [], configLanguage: 'fr',
    toast: vi.fn(), onNavigate: vi.fn(), onSetDiscPrefill: noop,
    onAutoRunDiscussion: vi.fn(), onOpenDiscussion: vi.fn(),
    onRefetch: vi.fn(), onRefetchDiscussions: vi.fn(), onRefetchSkills: noop,
    onRefetchDrift: vi.fn(), ...over,
  };
  return { ...render(<ProjectCard {...(props as any)} />), props };
}

async function openGroups(container: HTMLElement) {
  await waitFor(() => expect(container.querySelector('.audit-tl-group-head')).not.toBeNull());
  container.querySelectorAll<HTMLElement>('.audit-tl-group-head[aria-expanded="false"]').forEach(h => fireEvent.click(h));
}

const launches = () => vi.mocked(projectsApi.fullAuditStream).mock.calls.map(call => call[1]);

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  vi.mocked(projectsApi.auditStatus).mockResolvedValue(null);
  vi.mocked(projectsApi.auditResumable).mockResolvedValue(RESUMABLE);
  vi.mocked(projectsApi.auditTimeline).mockResolvedValue({
    runs: [{ id: 'run-x', kind: 'Full', project_id: 'p-r', agent_type: 'ClaudeCode', started_at: '', status: 'Interrupted', td_total: 0 }],
    steps: [step(1), step(2), step(3, { cli_success: false, step_warning: 'placeholders remain' })],
    recorded_audits: [], recorded_validated_at: null, latest_validation: null, lease_orphaned: false,
  } as never);
  vi.mocked(projectsApi.fullAuditStream).mockImplementation(async (_id, _req, handlers) => {
    handlers.onDone(null, false, 'interrupted');
  });
});
afterEach(() => { vi.restoreAllMocks(); });

describe('ProjectCard — KT-1169 "Reprendre" after every audit error', () => {
  it('a stream error leaves an inline "Reprendre" that replays the same resume', async () => {
    vi.mocked(projectsApi.fullAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError('agent crashed');
    });
    const { container } = renderCard();
    await openGroups(container);
    await act(async () => { fireEvent.click(await screen.findByTestId('audit-timeline-step-retry-3')); });
    const alert = await screen.findByTestId('audit-timeline-launch-error');
    expect(alert).toHaveTextContent('agent crashed');

    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    await waitFor(() => expect(launches()).toHaveLength(2));
    expect(launches()[1]).toMatchObject({ resume_run_id: 'run-x', retry_steps: [3] });
    expect(launches()[1].fresh).toBeUndefined();
    await waitFor(() => expect(screen.queryByTestId('audit-timeline-launch-error')).toBeNull());
  });

  // KT-1324 — the way out of a process table Kronn could not read is a human
  // confirm on the timeline, never the plain "Reprendre" and never for a
  // process that was seen.
  it('a refusal for an unreadable process table offers a confirm that resends with the flag; a plain retry never does', async () => {
    const blind = 'Kronn could not read the process table to check that no agent is still running. If you are sure none is running, launch again with `accept_unverified_agents: true`.';
    vi.mocked(projectsApi.fullAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError(blind, 'agents_unverified');
    });
    renderCard();
    const launch = await screen.findByTestId('audit-timeline-launch');
    await waitFor(() => expect(launch).toBeEnabled());
    await act(async () => { fireEvent.click(launch); });
    expect(await screen.findByTestId('audit-timeline-launch-error-unverified')).toBeInTheDocument();
    expect(launches()[0].accept_unverified_agents).toBeUndefined();

    // The plain retry replays the launch as it was: no override.
    vi.mocked(projectsApi.fullAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError(blind, 'agents_unverified');
    });
    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    await waitFor(() => expect(launches()).toHaveLength(2));
    expect(launches()[1].accept_unverified_agents).toBeUndefined();

    // The confirmed launch fails again (here, for another reason): the retry
    // that follows is a plain one — the word was given for one launch only.
    vi.mocked(projectsApi.fullAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError('agent crashed');
    });
    await act(async () => { fireEvent.click(await screen.findByTestId('audit-timeline-launch-error-confirm-unverified')); });
    await waitFor(() => expect(launches()).toHaveLength(3));
    expect(launches()[2]).toMatchObject({ resume_run_id: 'run-x', accept_unverified_agents: true });
    expect(await screen.findByTestId('audit-timeline-launch-error')).toHaveTextContent('agent crashed');
    expect(screen.queryByTestId('audit-timeline-launch-error-confirm-unverified')).toBeNull();

    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    await waitFor(() => expect(launches()).toHaveLength(4));
    expect(launches()[3]).toMatchObject({ resume_run_id: 'run-x' });
    expect(launches()[3].accept_unverified_agents).toBeUndefined();
    await waitFor(() => expect(screen.queryByTestId('audit-timeline-launch-error')).toBeNull());
  });

  it('a confirmed launch refused again for the same reason asks again; its retry still carries no flag', async () => {
    const blind = 'Kronn could not read the process table to check that no agent is still running.';
    vi.mocked(projectsApi.fullAuditStream).mockImplementation(async (_id, _req, handlers) => {
      handlers.onError(blind, 'agents_unverified');
    });
    renderCard();
    const launch = await screen.findByTestId('audit-timeline-launch');
    await waitFor(() => expect(launch).toBeEnabled());
    await act(async () => { fireEvent.click(launch); });
    await act(async () => { fireEvent.click(await screen.findByTestId('audit-timeline-launch-error-confirm-unverified')); });
    await waitFor(() => expect(launches()).toHaveLength(2));
    expect(launches()[1].accept_unverified_agents).toBe(true);

    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    await waitFor(() => expect(launches()).toHaveLength(3));
    expect(launches()[2].accept_unverified_agents).toBeUndefined();
  });

  it('the confirm is read off the typed error code, never off the message text', async () => {
    // The text names the flag, but the backend sent no code: no confirm.
    vi.mocked(projectsApi.fullAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError('Launch again with `accept_unverified_agents: true`.');
    });
    renderCard();
    const launch = await screen.findByTestId('audit-timeline-launch');
    await waitFor(() => expect(launch).toBeEnabled());
    await act(async () => { fireEvent.click(launch); });
    expect(await screen.findByTestId('audit-timeline-launch-error')).toBeInTheDocument();
    expect(screen.queryByTestId('audit-timeline-launch-error-confirm-unverified')).toBeNull();
  });

  // The partial refresh has the same way out, and the same one-launch rule.
  it('a partial refresh refused for an unreadable process table: the confirm resends with the flag, a retry never does', async () => {
    const blind = 'Kronn could not read the process table to check that no agent is still running.';
    const partial = () => vi.mocked(projectsApi.partialAuditStream).mock.calls.map(call => call[1]);
    vi.mocked(projectsApi.partialAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError(blind, 'agents_unverified');
    });
    renderCard();
    await act(async () => { fireEvent.click(await screen.findByTestId('run-partial')); });
    expect(await screen.findByTestId('audit-timeline-launch-error-unverified')).toBeInTheDocument();
    expect(partial()[0]).toMatchObject({ steps: [3] });
    expect(partial()[0].accept_unverified_agents).toBeUndefined();

    // The confirmed launch fails again: the retry that follows carries no flag.
    vi.mocked(projectsApi.partialAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError('agent crashed');
    });
    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-confirm-unverified')); });
    await waitFor(() => expect(partial()).toHaveLength(2));
    expect(partial()[1]).toMatchObject({ steps: [3], accept_unverified_agents: true });
    expect(await screen.findByTestId('audit-timeline-launch-error')).toHaveTextContent('agent crashed');

    vi.mocked(projectsApi.partialAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError(blind, 'agents_unverified');
    });
    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    await waitFor(() => expect(partial()).toHaveLength(3));
    expect(partial()[2]).toMatchObject({ steps: [3] });
    expect(partial()[2].accept_unverified_agents).toBeUndefined();
  });

  it('a partial refresh refused for a surviving process offers no confirm', async () => {
    vi.mocked(projectsApi.partialAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError('An agent of the previous audit run r1 is still running (process 4242). Stop it (`kill -9 4242`), then launch again.', 'agents_still_running');
    });
    renderCard();
    await act(async () => { fireEvent.click(await screen.findByTestId('run-partial')); });
    expect(await screen.findByTestId('audit-timeline-launch-error')).toHaveTextContent('kill -9 4242');
    expect(screen.queryByTestId('audit-timeline-launch-error-confirm-unverified')).toBeNull();
  });

  it('a refusal naming a surviving process has no confirm: it is stopped by hand', async () => {
    vi.mocked(projectsApi.fullAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError('An agent of the previous audit run r1 is still running (process 4242). Stop it (`kill -9 4242`), then launch again.', 'agents_still_running');
    });
    renderCard();
    const launch = await screen.findByTestId('audit-timeline-launch');
    await waitFor(() => expect(launch).toBeEnabled());
    await act(async () => { fireEvent.click(launch); });
    expect(await screen.findByTestId('audit-timeline-launch-error')).toHaveTextContent('kill -9 4242');
    expect(screen.queryByTestId('audit-timeline-launch-error-confirm-unverified')).toBeNull();
    expect(screen.getByTestId('audit-timeline-launch-error-retry')).toBeInTheDocument();
  });

  it('a launch that throws before any event still leaves "Reprendre"', async () => {
    vi.mocked(projectsApi.fullAuditStream).mockRejectedValueOnce(new Error('network down'));
    renderCard();
    const launch = await screen.findByTestId('audit-timeline-launch');
    await waitFor(() => expect(launch).toBeEnabled());
    await act(async () => { fireEvent.click(launch); });
    expect(await screen.findByTestId('audit-timeline-launch-error')).toHaveTextContent('network down');
    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    await waitFor(() => expect(launches()).toHaveLength(2));
    expect(launches()[1].resume_run_id).toBe('run-x');
  });

  it('a confirmed fresh audit says so to the server; a resume never does', async () => {
    renderCard();
    fireEvent.click(await screen.findByTestId('audit-timeline-relaunch-full'));
    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-relaunch-confirm-full')); });
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0]).toMatchObject({ resume_run_id: null, kind: 'Full', fresh: true });

    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch')); });
    await waitFor(() => expect(launches()).toHaveLength(2));
    expect(launches()[1]).toMatchObject({ resume_run_id: 'run-x' });
    expect(launches()[1].fresh).toBeUndefined();
  });

  it('resuming a run a colleague committed adopts it: the launch sends the repository run id', async () => {
    vi.mocked(projectsApi.auditResumable).mockResolvedValue({
      id: 'run-elsewhere', kind: 'Full', last_completed_step: 9, steps_to_redo: [10, 11, 12],
      started_at: '2026-10-11T09:00:00Z', from_repository: true,
    });
    renderCard();
    const launch = await screen.findByTestId('audit-timeline-launch');
    await waitFor(() => expect(launch).toBeEnabled());
    expect(launch).toHaveTextContent('audit.resumeRedoSteps');
    await act(async () => { fireEvent.click(launch); });
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0]).toMatchObject({ resume_run_id: 'run-elsewhere' });
    expect(launches()[0].fresh).toBeUndefined();
    expect(launches()[0].retry_steps).toBeUndefined();
  });

  it('when the run to resume cannot be read, nothing launches until it is', async () => {
    vi.mocked(projectsApi.auditResumable).mockRejectedValueOnce(new Error('offline'));
    renderCard();
    const unknown = await screen.findByTestId('audit-timeline-resumable-unknown');
    expect(unknown).toBeInTheDocument();
    expect(screen.getByTestId('audit-timeline-launch')).toBeDisabled();
    expect(screen.queryByTestId('audit-timeline-reverify-hint')).toBeNull();

    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-resumable-reload')); });
    await waitFor(() => expect(screen.queryByTestId('audit-timeline-resumable-unknown')).toBeNull());
    const launch = screen.getByTestId('audit-timeline-launch');
    expect(launch).toBeEnabled();
    expect(launch).toHaveTextContent('audit.resumeRedoSteps');
    await act(async () => { fireEvent.click(launch); });
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0].resume_run_id).toBe('run-x');
  });

  it('a step retried after its run stopped being resumable never launches a whole audit', async () => {
    const { container } = renderCard();
    await openGroups(container);
    const retry = await screen.findByTestId('audit-timeline-step-retry-3');
    // The first launch fails and the run is superseded meanwhile.
    vi.mocked(projectsApi.fullAuditStream).mockImplementationOnce(async (_id, _req, handlers) => {
      handlers.onError('resume_run_id run-x is not the project\'s most recent run');
    });
    vi.mocked(projectsApi.auditResumable).mockResolvedValue(null);
    await act(async () => { fireEvent.click(retry); });
    await screen.findByTestId('audit-timeline-launch-error');
    await waitFor(() => expect(screen.queryByTestId('audit-timeline-step-retry-3')).toBeNull());

    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    expect(launches()).toHaveLength(1);
    expect(await screen.findByTestId('audit-timeline-launch-error')).toHaveTextContent('audit.retryNeedsRun');
    // Its "Reprendre" reads the state again, and still launches nothing.
    const reads = vi.mocked(projectsApi.auditResumable).mock.calls.length;
    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-launch-error-retry')); });
    await waitFor(() => expect(vi.mocked(projectsApi.auditResumable).mock.calls.length).toBeGreaterThan(reads));
    expect(launches()).toHaveLength(1);
  });

  it('a refused acceptance keeps the form open with its error and reason', async () => {
    vi.mocked(projectsApi.acceptAuditStep).mockRejectedValueOnce(new Error('`docs/step-3.md` still holds template placeholders'));
    const { container } = renderCard();
    await openGroups(container);
    fireEvent.click(await screen.findByTestId('audit-timeline-step-accept-3'));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'kept by hand' } });
    await act(async () => { fireEvent.click(screen.getByTestId('audit-timeline-accept-confirm-3')); });
    expect(await screen.findByTestId('audit-timeline-accept-error-3')).toHaveTextContent('template placeholders');
    expect(screen.getByRole('textbox')).toHaveValue('kept by hand');
    expect(screen.getByTestId('audit-timeline-accept-confirm-3')).toBeEnabled();
  });

  it('no stale-sections refresh is offered while a run waits to be resumed', async () => {
    const { rerender, props } = renderCard({ driftStatus: DRIFT });
    await screen.findByTestId('audit-timeline-launch');
    await waitFor(() => expect(projectsApi.auditResumable).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByTestId('project-revalidate')).toHaveTextContent('audit.resumeFromStep'));
    expect(screen.queryByTestId('revalidate-stale-update')).toBeNull();

    vi.mocked(projectsApi.auditResumable).mockResolvedValue(null);
    rerender(<ProjectCard {...(props as any)} project={{ ...PROJECT, audit_status: 'Validated' }} />);
    const verify = await screen.findByTestId('project-revalidate');
    await waitFor(() => expect(verify).toHaveTextContent('audit.revalidate.button'));
    await act(async () => { fireEvent.click(verify); await Promise.resolve(); });
    expect(await screen.findByTestId('revalidate-stale-update')).toBeInTheDocument();
  });
});
