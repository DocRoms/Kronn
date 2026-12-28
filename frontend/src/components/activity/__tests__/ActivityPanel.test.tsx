import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { activity, discussions, projects } from '../../../lib/api';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { I18nProvider } from '../../../lib/I18nContext';
import { getNotifications, markNotificationsSeen, recordServerError, resetNotifications, setNotices } from '../../../lib/notifications';
import type { ActivityOverview, ActivityRow } from '../../../types/generated';
import { ActivityPanel, type ActivityPanelProps } from '../ActivityPanel';

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});

const NOW = Date.parse('2026-11-10T12:00:00Z');
const ago = (minutes: number) => new Date(NOW - minutes * 60_000).toISOString();

function row(overrides: Partial<ActivityRow> & Pick<ActivityRow, 'id' | 'type'>): ActivityRow {
  return {
    compartment: 'running',
    state: 'running',
    source: 'test',
    title: overrides.id,
    started_at: ago(4),
    stalled: false,
    actions: [],
    ...overrides,
  };
}

const overview = (rows: ActivityRow[], extra: Partial<ActivityOverview> = {}): ActivityOverview => ({
  rows, stall_after_secs: 900, generated_at: new Date(NOW).toISOString(), unavailable_sources: [], ...extra,
});

function renderPanel(rows: ActivityRow[] | null, props: Partial<ActivityPanelProps> = {}, extra: Partial<ActivityOverview> = {}) {
  const onOpenLink = vi.fn();
  const onClose = vi.fn();
  render(
    <I18nProvider>
      <ActivityPanel
        overview={rows ? overview(rows, extra) : null}
        onClose={onClose}
        onOpenLink={onOpenLink}
        {...props}
      />
    </I18nProvider>,
  );
  return { onOpenLink, onClose };
}

const FOUR_KINDS: ActivityRow[] = [
  row({
    id: 'agent_dispatch_jobs:j1', type: 'agent_turn', title: 'Fix the login', project_name: 'Kronn',
    link: { target: 'discussion', id: 'd1' },
    actions: [{ id: 'stop_dispatch', kind: 'stop', args: { discussion_id: 'd1', dispatch_id: 'j1' } }],
  }),
  row({
    id: 'workflow_runs:r1', type: 'workflow_run', title: 'Nightly review',
    link: { target: 'workflow', id: 'wf-1', run_id: 'r1' },
    actions: [{ id: 'cancel_workflow_run', kind: 'stop', args: { workflow_id: 'wf-1', run_id: 'r1' } }],
  }),
  row({
    id: 'audit_tracker:p1', type: 'audit', title: 'Kronn', detail: '3/10 · repo-map.md',
    link: { target: 'project', id: 'p1' },
    actions: [{ id: 'cancel_audit', kind: 'stop', args: { project_id: 'p1' } }],
  }),
  row({
    id: 'task_executions:e1', type: 'task_worker', title: 'KT-12 · Ship the bell', state: 'queued',
    link: { target: 'planning_task', id: 't1' },
    actions: [{ id: 'cancel_task_execution', kind: 'cancel', args: { execution_id: 'e1' } }],
  }),
];

beforeEach(() => { localStorage.clear(); resetNotifications(); });
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('ActivityPanel — « En cours »', () => {
  it('resumes one refused room target and keeps its quota out of recent notifications', async () => {
    recordServerError({ status: 500, method: 'GET', path: '/projects', message: 'db locked' });
    const dispatch = '51592bc1-3976-4d03-bec4-e12062b8c20a';
    renderPanel([row({
      id: 'j', title: 'Billing discussion', type: 'agent_turn', state: 'paused',
      quota: { provider: 'Codex', model: 'model-a', rechecking: false },
      actions: [{ id: 'resume_agent_turn', kind: 'resume', args: { discussion_id: 'd', dispatch_id: dispatch, tool_rounds: '0' } }],
    })]);
    expect(screen.getByTestId('activity-quota')).toHaveTextContent('Codex · model-a · Heure de rétablissement inconnue');
    expect(screen.getByTestId('activity-wake')).toHaveTextContent('En attente de votre reprise');
    expect(screen.getByTestId('notifications-tab')).not.toHaveTextContent('Billing discussion');
    expect(screen.getAllByText('Billing discussion')).toHaveLength(1);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Reprendre.*Billing discussion/ })); });
    expect(discussions.retryAgentDispatch).toHaveBeenCalledWith('d', dispatch, dispatch);
  });

  it.each(['2', undefined])('asks before repeating a turn with %s tool rounds', async rounds => {
    const retry = vi.fn();
    const args: Record<string, string> = { discussion_id: 'd', dispatch_id: 'j' };
    if (rounds) args['tool_rounds'] = rounds;
    renderPanel([row({
      id: 'j', title: 'Billing', type: 'agent_turn', state: 'paused',
      quota: { provider: 'LiteLLM', rechecking: false },
      actions: [{ id: 'resume_agent_turn', kind: 'resume', args }],
    })], { handlers: { resume_agent_turn: retry } });
    const resume = screen.getByRole('button', { name: /Reprendre.*Billing/ });
    fireEvent.click(resume);
    expect(screen.getByText(rounds ? /déjà utilisé des outils.*action déjà effectuée/ : /peut-être déjà utilisé/)).toBeVisible();
    expect(retry).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Annuler' })); });
    expect(retry).not.toHaveBeenCalled();
    fireEvent.click(resume);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Relancer le tour' })); });
    expect(retry).toHaveBeenCalledExactlyOnceWith(args);
  });

  it('distinguishes a worker probe from a scheduled wake and targets its current dispatch', async () => {
    renderPanel([row({
      id: 'e', type: 'task_worker', title: 'Ship it', state: 'paused',
      quota: { provider: 'Codex', rechecking: true },
      actions: [{ id: 'resume_worker', kind: 'resume_now', args: { execution_id: 'e', dispatch_id: 'j' } }],
    })]);
    expect(screen.getByTestId('activity-wake')).toHaveTextContent('revérifiera le quota');
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Reprendre maintenant.*Ship it/ })); });
    expect(activity.resumeWorker).toHaveBeenCalledWith('e', 'j');
  });

  it('resumes the interrupted audit checkpoint and shows any terminal refusal', async () => {
    vi.mocked(projects.fullAuditStream).mockImplementationOnce(async (_project, _request, handlers) => {
      handlers.onError('Checkpoint expired');
    });
    renderPanel([row({
      id: 'a', title: 'Audit docs', type: 'audit', state: 'paused',
      quota: { provider: 'Claude Code', reset_at: ago(-15), rechecking: false },
      actions: [{ id: 'resume_audit', kind: 'resume', args: { project_id: 'p', run_id: 'a', agent: 'ClaudeCode' } }],
    })]);
    expect(screen.getByTestId('activity-quota')).toHaveTextContent(/Quota rétabli le .*nov/);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Reprendre.*Audit docs/ })); });
    expect(projects.fullAuditStream).toHaveBeenCalledWith('p', { agent: 'ClaudeCode', resume_run_id: 'a' }, expect.anything());
    expect(screen.getByText(/Checkpoint expired/)).toBeInTheDocument();
  });

  it('lists discussions, workflow runs, audits and task workers with their state, project and elapsed time', () => {
    vi.useFakeTimers({ now: NOW, toFake: ['Date', 'setInterval', 'clearInterval'] });
    renderPanel(FOUR_KINDS);

    // "Tout" groups « En cours » into one titled group per category (KT-1684).
    const groups = Array.from(document.querySelectorAll('.activity-category'));
    expect(groups.map(group => group.getAttribute('data-category'))).toEqual(['discussions', 'automations', 'kronn']);
    expect(screen.getByRole('region', { name: /Discussions/ })).toHaveTextContent('Fix the login');
    expect(screen.getByRole('region', { name: /Automatisations/ })).toHaveTextContent('Nightly review');
    expect(screen.getByRole('region', { name: /^Kronn/ })).toHaveTextContent('KT-12 · Ship the bell');
    const rows = screen.getAllByTestId('activity-row');
    expect(rows.map(r => r.getAttribute('data-row-type'))).toEqual(['agent_turn', 'workflow_run', 'audit', 'task_worker']);

    const turn = rows[0];
    expect(turn).toHaveTextContent('Fix the login');
    expect(turn).toHaveTextContent('Réponse d\'agent');
    expect(turn).toHaveTextContent('Kronn');
    expect(within(turn).getByTestId('activity-row-elapsed')).toHaveTextContent('depuis 4m 00s');
    expect(within(turn).getByTestId('activity-row-elapsed')).toHaveAccessibleName('Temps écoulé : 4m 00s');
    expect(rows[2]).toHaveTextContent('3/10 · repo-map.md');
    expect(within(rows[3]).getByTestId('activity-row-state')).toHaveTextContent('En file');
  });

  it('counts elapsed time live', () => {
    vi.useFakeTimers({ now: NOW, toFake: ['Date', 'setInterval', 'clearInterval'] });
    renderPanel(FOUR_KINDS.slice(0, 1));
    expect(screen.getByTestId('activity-row-elapsed')).toHaveTextContent('depuis 4m 00s');
    act(() => { vi.advanceTimersByTime(5_000); });
    expect(screen.getByTestId('activity-row-elapsed')).toHaveTextContent('depuis 4m 05s');
  });

  it('shows a paused workflow run as paused with its wake time and a Resume now, never as running', () => {
    const handler = vi.fn().mockResolvedValue(undefined);
    renderPanel([
      row({
        id: 'workflow_runs:paused', type: 'workflow_run', title: 'PR Review v3.4', state: 'paused',
        detail: 'Agent', wake_at: '2026-11-11T02:02:00Z',
        link: { target: 'workflow', id: 'wf-review', run_id: 'paused' },
        actions: [{ id: 'resume_workflow_run', kind: 'resume_now', args: { run_id: 'paused' } }],
      }),
    ], { handlers: { resume_workflow_run: handler } });

    const item = screen.getByTestId('activity-row');
    expect(item).toHaveAttribute('data-state', 'paused');
    expect(within(item).getByTestId('activity-row-state')).toHaveTextContent('En pause');
    expect(within(item).getByTestId('activity-wake')).toHaveTextContent('Reprise automatique le');
    // In the UI's language, not the browser's.
    expect(within(item).getByTestId('activity-wake')).toHaveTextContent(/nov\. 2026/);
    expect(within(item).getByTestId('activity-wake')).not.toHaveTextContent(/AM|PM/);
    fireEvent.click(within(item).getByRole('button', { name: /Reprendre maintenant/ }));
    expect(handler).toHaveBeenCalledWith({ run_id: 'paused' });
  });

  it('words a refused resume in the interface language', async () => {
    vi.useRealTimers();
    const handler = vi.fn().mockRejectedValue(new ApiRequestError('Server detail', 'run_resume_limit_reached', { error_params: { running: '1', max: '1' } }));
    renderPanel([
      row({
        id: 'workflow_runs:paused', type: 'workflow_run', state: 'paused',
        actions: [{ id: 'resume_workflow_run', kind: 'resume_now', args: { run_id: 'paused' } }],
      }),
    ], { handlers: { resume_workflow_run: handler } });
    fireEvent.click(screen.getByRole('button', { name: /Reprendre maintenant/ }));
    expect(await screen.findByText(/nombre de runs simultanés \(1\/1\)/)).toBeInTheDocument();
    expect(screen.queryByText(/Server detail/)).toBeNull();
  });

  it('says a parked run waits for a person when no wake time is scheduled', () => {
    renderPanel([row({ id: 'workflow_runs:parked', type: 'workflow_run', state: 'paused' })]);
    expect(screen.getByTestId('activity-wake')).toHaveTextContent('En attente de votre reprise');
  });

  it('flags a stalled row with how long it has been silent, and not a fresh one', () => {
    vi.useFakeTimers({ now: NOW, toFake: ['Date', 'setInterval', 'clearInterval'] });
    renderPanel([
      row({ id: 'a', type: 'agent_turn', title: 'Quiet one', stalled: true, last_activity_at: ago(21) }),
      row({ id: 'b', type: 'agent_turn', title: 'Fresh one', last_activity_at: ago(1) }),
    ]);
    const [quiet, fresh] = screen.getAllByTestId('activity-row');
    expect(quiet).toHaveAttribute('data-stalled', 'true');
    expect(within(quiet).getByTestId('activity-stalled')).toHaveTextContent('Aucune activité depuis 21m 00s');
    expect(fresh).not.toHaveAttribute('data-stalled');
    expect(within(fresh).queryByTestId('activity-stalled')).toBeNull();
  });

  it('opens the deep link of a row, and leaves a modified click to the browser (new tab)', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const { onOpenLink } = renderPanel(FOUR_KINDS);
    const link = screen.getByRole('button', { name: 'Ouvrir Nightly review' });
    fireEvent.click(link);
    expect(onOpenLink).toHaveBeenCalledWith({ target: 'workflow', id: 'wf-1', run_id: 'r1' });

    fireEvent.click(link, { ctrlKey: true });
    expect(onOpenLink).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/workflows/wf-1/runs/r1`, '_blank', 'noopener,noreferrer');
  });

  it('runs the existing action of each kind with its own arguments', async () => {
    const handlers = {
      stop_dispatch: vi.fn().mockResolvedValue(undefined),
      cancel_workflow_run: vi.fn().mockResolvedValue(undefined),
      cancel_audit: vi.fn().mockResolvedValue(undefined),
      cancel_task_execution: vi.fn().mockResolvedValue(undefined),
    };
    const onActionSettled = vi.fn();
    renderPanel(FOUR_KINDS, { handlers, onActionSettled });

    for (const name of [/Arrêter : Fix the login/, /Arrêter : Nightly review/, /Arrêter : Kronn/, /Annuler : KT-12/]) {
      await act(async () => { fireEvent.click(screen.getByRole('button', { name })); });
    }
    expect(handlers.stop_dispatch).toHaveBeenCalledWith({ discussion_id: 'd1', dispatch_id: 'j1' });
    expect(handlers.cancel_workflow_run).toHaveBeenCalledWith({ workflow_id: 'wf-1', run_id: 'r1' });
    expect(handlers.cancel_audit).toHaveBeenCalledWith({ project_id: 'p1' });
    expect(handlers.cancel_task_execution).toHaveBeenCalledWith({ execution_id: 'e1' });
    expect(onActionSettled).toHaveBeenCalledTimes(4);
  });

  it('never fires an action twice for a double click, and shows a failure with an explicit retry', async () => {
    let fail = true;
    let release: () => void = () => {};
    const handler = vi.fn(() => new Promise<void>((resolve, reject) => {
      release = () => (fail ? reject(new Error('backend down')) : resolve());
    }));
    renderPanel(FOUR_KINDS.slice(0, 1), { handlers: { stop_dispatch: handler } });
    const stop = screen.getByRole('button', { name: /Arrêter : Fix the login/ });

    fireEvent.click(stop);
    fireEvent.click(stop);
    expect(handler).toHaveBeenCalledTimes(1);
    expect(stop).toBeDisabled();

    await act(async () => { release(); });
    expect(await screen.findByRole('alert')).toHaveTextContent('L\'action a échoué : backend down');
    expect(stop).toBeEnabled();

    fail = false;
    fireEvent.click(stop);
    expect(handler).toHaveBeenCalledTimes(2);
    await act(async () => { release(); });
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('says there is nothing to report when every section is empty, and shows a loading hint before the first answer', () => {
    renderPanel([]);
    expect(screen.queryByTestId('progress-tab')).toBeNull();
    expect(screen.getByTestId('activity-empty')).toHaveTextContent('Rien à signaler.');
    cleanup();
    renderPanel(null);
    expect(screen.getByTestId('progress-tab')).toHaveTextContent('Chargement…');
    expect(screen.queryByTestId('activity-empty')).toBeNull();
  });

  it('says when the list may be incomplete or out of date', () => {
    renderPanel([], { failed: true }, { unavailable_sources: ['task_executions'] });
    expect(screen.getByText(/Lecture impossible : task_executions/)).toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent('Ce qui s\'affiche peut être périmé');
  });

  it('is the shared side panel, a labelled non-modal dialog whose rows are reachable by keyboard', () => {
    renderPanel(FOUR_KINDS);
    const dialog = screen.getByRole('dialog', { name: 'Activité' });
    expect(dialog).toHaveClass('side-panel-shell');
    expect(dialog).toHaveAttribute('id', 'activity-panel');
    expect(dialog).not.toHaveAttribute('aria-modal');
    for (const control of within(dialog).getAllByRole('button')) {
      expect(control).not.toHaveAttribute('tabindex', '-1');
      expect(control).toHaveAccessibleName();
    }
  });

  it('opens narrow and widens only when asked, like the Git panel', () => {
    renderPanel(FOUR_KINDS);
    const dialog = screen.getByRole('dialog', { name: 'Activité' });
    const toggle = screen.getByTestId('activity-expand');
    expect(dialog).not.toHaveClass('is-expanded');
    expect(toggle).toHaveAccessibleName('Agrandir le panneau');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(toggle);
    expect(dialog).toHaveClass('is-expanded');
    expect(toggle).toHaveAccessibleName('Réduire le panneau');
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(toggle);
    expect(dialog).not.toHaveClass('is-expanded');
  });
});

describe('ActivityPanel — a row it has never seen (DoD 1)', () => {
  it('renders an injected row type with its own title, state and elapsed time, without any change to the panel', () => {
    renderPanel([
      row({
        id: 'media_jobs:42', type: 'media_job', title: 'Render the clip', source: 'media_jobs', detail: '2/5 frames',
        link: { target: 'project', id: 'p9' },
      }),
    ]);
    const item = screen.getByTestId('activity-row');
    expect(item).toHaveAttribute('data-row-type', 'media_job');
    expect(item).toHaveTextContent('Render the clip');
    expect(item).toHaveTextContent('Media job');
    expect(item).toHaveTextContent('2/5 frames');
    expect(within(item).getByTestId('activity-row-elapsed')).toBeInTheDocument();
    expect(within(item).getByRole('button', { name: 'Ouvrir Render the clip' })).toBeInTheDocument();
  });

  it('hides an action whose handler this build does not know, instead of showing a dead button', () => {
    renderPanel([
      row({
        id: 'x:1', type: 'media_job', title: 'Render',
        actions: [{ id: 'cancel_media_job', kind: 'cancel', args: { job: '1' } }],
      }),
    ]);
    expect(screen.queryByRole('button', { name: /Annuler/ })).toBeNull();
  });
});

describe('ActivityPanel — the KT-334 compartments', () => {
  it('puts a row needing a decision in « Vous attend », and tags a finished, unseen one in « En cours »', () => {
    renderPanel([
      row({ id: 'run:1', type: 'agent_turn', title: 'Working now' }),
      row({ id: 'done:1', type: 'agent_turn', title: 'Finished earlier', compartment: 'unseen_done', state: 'running' }),
      row({ id: 'ask:1', type: 'agent_turn', title: 'Needs you', compartment: 'needs_decision' }),
    ]);
    const titles = screen.getAllByTestId('activity-row').map(r => within(r).getByText(/Working now|Finished earlier|Needs you/).textContent);
    expect(titles).toEqual(['Needs you', 'Working now', 'Finished earlier']);
    expect(screen.getByTestId('activity-waiting')).toHaveTextContent('Needs you');
    // The section names the decision: the row carries no tag of its own.
    const tags = screen.getAllByTestId('activity-row-compartment').map(tag => tag.textContent);
    expect(tags).toEqual(['Terminé non-vu']);
  });

  it('orders a section working first, then queued, then paused, oldest first', () => {
    renderPanel([
      row({ id: 'p', type: 'agent_turn', title: 'Paused', state: 'paused', started_at: ago(50) }),
      row({ id: 'q', type: 'agent_turn', title: 'Queued', state: 'queued', started_at: ago(40) }),
      row({ id: 'r2', type: 'agent_turn', title: 'Newer', started_at: ago(3) }),
      row({ id: 'r1', type: 'agent_turn', title: 'Older', started_at: ago(30) }),
    ]);
    const titles = screen.getAllByTestId('activity-row').map(r => within(r).getByText(/Paused|Queued|Newer|Older/).textContent);
    expect(titles).toEqual(['Older', 'Newer', 'Queued', 'Paused']);
  });
});

describe('ActivityPanel — three sections by urgency (KT-2247)', () => {
  const APPROVAL = row({
    id: 'workflow_approvals:wf-1', type: 'workflow_approval', compartment: 'needs_decision', state: 'paused',
    title: 'PR Review v3.4', detail: '2', link: { target: 'workflow_review', id: 'wf-1' },
  });
  const RUN = FOUR_KINDS[1];
  const sectionIds = () => Array.from(document.querySelectorAll('.activity-panel-scroll > section'))
    .map(section => section.getAttribute('data-section'));

  it('shows what waits, then what runs, then what happened, in one scroll and without tabs', () => {
    recordServerError({ status: 500, method: 'GET', path: '/projects', message: 'db locked' });
    renderPanel([RUN, APPROVAL]);
    expect(sectionIds()).toEqual(['waiting', 'progress', 'recent']);
    expect(screen.queryByRole('tablist')).toBeNull();
    expect(screen.getByRole('heading', { name: /Vous attend/ })).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: /^En cours/ })).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: /Récemment/ })).toBeInTheDocument();
    expect(screen.getByTestId('activity-waiting')).toHaveTextContent('PR Review v3.4');
    expect(screen.getByTestId('progress-tab')).toHaveTextContent('Nightly review');
    expect(screen.getByTestId('notifications-tab')).toHaveTextContent('db locked');
    // The chips are drawn once, above the three sections.
    expect(screen.getAllByRole('group', { name: 'Filtrer par catégorie' })).toHaveLength(1);
  });

  it('says what a finished audit waits for, and opens it', () => {
    const audit = (detail?: string) => row({
      id: 'audit_validations:p1', type: 'audit_validation', compartment: 'needs_decision', state: 'paused', title: 'Site',
      link: detail === undefined ? { target: 'project_audit', id: 'p1' } : { target: 'discussion', id: 'val' },
      ...(detail === undefined ? {} : { detail }),
    });
    renderPanel([audit('11')]);
    expect(screen.getByTestId('activity-waiting')).toHaveTextContent(/Site.*Validation de l'audit.*11 questions à trancher/);
    cleanup();
    renderPanel([audit('0')]);
    expect(screen.getByTestId('activity-row-detail')).toHaveTextContent('Discussion de validation à poursuivre');
    cleanup();
    const { onOpenLink } = renderPanel([audit()]);
    expect(screen.getByTestId('activity-row-detail')).toHaveTextContent("Discussion terminée, voir l'audit");
    fireEvent.click(screen.getByText('Site'));
    expect(onOpenLink).toHaveBeenCalledWith({ target: 'project_audit', id: 'p1' });
  });

  it('words a paused schedule in the interface language (KT-2339)', () => {
    renderPanel([row({
      id: 'workflow_approvals:wf-2', type: 'workflow_paused', compartment: 'needs_decision', state: 'paused',
      title: 'Nightly fan-out', detail: 'paused after 3 scheduled runs failed: sub_workflow_foreach_needs_worktree',
      link: { target: 'workflow_review', id: 'wf-2' },
    })]);
    const item = screen.getByTestId('activity-row');
    expect(item).toHaveTextContent('Workflow en pause');
    expect(item).toHaveTextContent(/3 derniers runs/);
    expect(item).toHaveTextContent(/worktree/);
    expect(item).not.toHaveTextContent('scheduled runs failed');
  });

  it('says why an agent edit turned a workflow off and reviews it inside the row (KT-2089)', () => {
    renderPanel([row({
      id: 'workflow_approvals:wf-3', type: 'workflow_approval', compartment: 'needs_decision', state: 'paused',
      title: 'Nightly fetch', detail: '0', cause: 'Quick API « Fetch » edited by Codex',
      link: { target: 'workflow_review', id: 'wf-3' },
      actions: [{ id: 'review_workflow_changes', kind: 'review_changes', args: { workflow_id: 'wf-3' } }],
    })]);
    const item = screen.getByTestId('activity-row');
    expect(item).toHaveTextContent('Action rapide API « Fetch » modifiée par Codex');
    expect(within(item).queryByTestId('activity-decision-review')).toBeNull();
    const toggle = within(item).getByTestId('activity-review-changes');
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(within(item).getByTestId('workflow-changes')).toBeInTheDocument();
  });

  it('hides each section while it is empty', () => {
    renderPanel([RUN]);
    expect(sectionIds()).toEqual(['progress']);
    cleanup();
    renderPanel([APPROVAL]);
    expect(sectionIds()).toEqual(['waiting']);
    cleanup();
    recordServerError({ status: 500, method: 'GET', path: '/projects' });
    renderPanel([]);
    expect(sectionIds()).toEqual(['recent']);
  });

  it('tints a decision and gives it a primary action that opens where it is taken', () => {
    const { onOpenLink } = renderPanel([APPROVAL]);
    const item = screen.getByTestId('activity-row');
    expect(item).toHaveAttribute('data-decision', 'true');
    const review = within(item).getByRole('button', { name: 'Examiner : PR Review v3.4' });
    expect(review).toHaveAttribute('data-variant', 'primary');
    fireEvent.click(review);
    expect(onOpenLink).toHaveBeenCalledWith({ target: 'workflow_review', id: 'wf-1' });
  });

  it('applies the one row of chips to every section', () => {
    recordServerError({ status: 500, method: 'GET', path: '/discussions/1/messages' });
    renderPanel([FOUR_KINDS[0], RUN, APPROVAL]);
    expect(screen.getByTestId('activity-chip-count-all')).toHaveTextContent('4');
    expect(screen.getByTestId('activity-chip-count-discussions')).toHaveTextContent('2');
    expect(screen.getByTestId('activity-chip-count-automations')).toHaveTextContent('2');

    fireEvent.click(screen.getByTestId('activity-chip-automations'));
    expect(sectionIds()).toEqual(['waiting', 'progress']);
    expect(screen.getByTestId('progress-tab')).not.toHaveTextContent('Fix the login');

    fireEvent.click(screen.getByTestId('activity-chip-discussions'));
    expect(sectionIds()).toEqual(['progress', 'recent']);
    expect(screen.queryByTestId('activity-waiting')).toBeNull();
  });

  it('lists the unread notifications first, marked, and reads them by being shown', () => {
    recordServerError({ status: 500, method: 'GET', path: '/projects' });
    // The error was read in an earlier opening; the update arrives after.
    markNotificationsSeen();
    setNotices('update', [{ id: '0.15.4', kind: 'update_available', args: ['0.15.3', '0.15.4'], category: 'kronn' }]);
    renderPanel([]);
    const entries = within(screen.getByTestId('notifications-tab')).getAllByRole('listitem');
    expect(entries.map(entry => entry.getAttribute('data-testid'))).toEqual(['notif-notice', 'notif-error']);
    expect(entries[0]).toHaveAttribute('data-unread', 'true');
    expect(within(entries[0]).getByText('Non lu')).toBeInTheDocument();
    expect(entries[1]).not.toHaveAttribute('data-unread');
    // Shown is read: the bell's dot goes, the order stays while the panel is open.
    expect(getNotifications().notices[0].seen).toBe(true);
    expect(within(screen.getByTestId('notifications-tab')).getAllByRole('listitem')[0]).toHaveAttribute('data-unread', 'true');
  });
});

describe('ActivityPanel — nothing of the popover is lost (KT-2247 inventory)', () => {
  it('keeps every row action, filter, note and notice reachable in the side panel', async () => {
    vi.useFakeTimers({ now: NOW, toFake: ['Date', 'setInterval', 'clearInterval'] });
    recordServerError({ status: 500, method: 'GET', path: '/projects', message: 'db locked' });
    setNotices('key', [
      { id: 'beside-data', kind: 'key_beside_data', link: '/config#settings-recovery', category: 'kronn', dismiss: () => {} },
      { id: 'locked', kind: 'key_locked', args: ['Anthropic'], link: '/config#settings-recovery', category: 'kronn' },
    ]);
    setNotices('token', [{ id: 'cfg-1', kind: 'token_refused', label: 'GitHub', link: '/plugins/cfg-1', category: 'automations' }]);
    setNotices('update', [{ id: '0.15.4', kind: 'update_available', args: ['0.15.3', '0.15.4'], link: 'https://example.test/r', external: true, category: 'kronn', dismiss: () => {} }]);
    renderPanel([
      ...FOUR_KINDS,
      row({
        id: 'workflow_runs:paused', type: 'workflow_run', title: 'Paused run', state: 'paused', wake_at: '2026-11-11T02:02:00Z',
        actions: [{ id: 'resume_workflow_run', kind: 'resume_now', args: { run_id: 'paused' } }],
      }),
      row({ id: 'quiet', type: 'agent_turn', title: 'Quiet one', stalled: true, last_activity_at: ago(21) }),
      row({
        id: 'workflow_runs:gate', type: 'workflow_gate', compartment: 'needs_decision', state: 'paused',
        title: 'Gate run', link: { target: 'workflow', id: 'wf-2', run_id: 'gate' },
      }),
    ], { failed: true }, { unavailable_sources: ['task_executions'] });

    // In-progress actions, flags and the decision's action.
    for (const name of [/Arrêter : Fix the login/, /Arrêter : Nightly review/, /Arrêter : Kronn/, /Annuler : KT-12/, /Reprendre maintenant : Paused run/, /Examiner : Gate run/]) {
      expect(screen.getByRole('button', { name })).toBeInTheDocument();
    }
    expect(screen.getByTestId('activity-stalled')).toBeInTheDocument();
    expect(screen.getByTestId('activity-wake')).toBeInTheDocument();
    // The four chips and the two notes about the read.
    for (const chip of ['all', 'discussions', 'automations', 'kronn']) expect(screen.getByTestId(`activity-chip-${chip}`)).toBeInTheDocument();
    expect(screen.getByText(/Lecture impossible : task_executions/)).toBeInTheDocument();
    expect(screen.getByText(/Ce qui s'affiche peut être périmé/)).toBeInTheDocument();
    // Every notice kind, with its link or its way to put it away, and the error's two actions.
    const kinds = screen.getAllByTestId('notif-notice').map(el => el.getAttribute('data-kind'));
    expect(kinds).toEqual(expect.arrayContaining(['key_beside_data', 'key_locked', 'token_refused', 'update_available']));
    expect(screen.getByTestId('notif-notice-link-token:cfg-1')).toBeInTheDocument();
    expect(screen.getByTestId('notif-notice-dismiss-key:beside-data')).toHaveTextContent('Plus tard');
    expect(screen.getByTestId('notif-notice-link-update:0.15.4')).toHaveAttribute('target', '_blank');
    expect(screen.getByTestId('notif-error-copy')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('notif-error-ack'));
    // Acknowledged, it goes to the history, which can be cleared.
    expect(screen.getByTestId('notif-history')).toBeInTheDocument();
    expect(screen.getByTestId('notif-clear')).toBeInTheDocument();
  });
});
