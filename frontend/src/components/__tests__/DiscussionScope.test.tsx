// KT-1270, KT-2103 — a room's projects sit in its « Accès » section: a project
// opens in Lecture or Modification, the grants from before (tasks only, every
// project, the general resources) are plain removable lines, and the header
// shows one chip with the level in force and the requests waiting.
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, render, screen, fireEvent, waitFor, within } from '@testing-library/react';
import { expectOnePrimary } from '../../test/onePrimary';
import type { CodeEdit, DiscussionScope, ReadEdit, DiscussionProjectGrant, DiscussionScopeRequest, LeftOutProject, Project, TrustLevel } from '../../types/generated';
import en from '../../lib/i18n/locales/en';
import es from '../../lib/i18n/locales/es';
import fr from '../../lib/i18n/locales/fr';
import zh from '../../lib/i18n/locales/zh';

const api = vi.hoisted(() => ({
  scope: vi.fn(),
  scopeLeftOut: vi.fn(),
  grantScope: vi.fn(),
  revokeScope: vi.fn(),
  approveScopeRequest: vi.fn(),
  declineScopeRequest: vi.fn(),
}));
const trustApi = vi.hoisted(() => ({ get: vi.fn(), instance: vi.fn() }));
vi.mock('../../lib/api', () => ({ discussions: api, trust: trustApi }));
vi.mock('../../lib/I18nContext', () => {
  const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);
  return { useT: () => ({ t, tp: t, locale: 'fr' }) };
});

import { DiscussionAccessChip, DiscussionAccessPendingBadge, DiscussionScopeSection } from '../DiscussionScope';

const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);
const toast = vi.fn();
const projects = [
  { id: 'p1', name: 'front', path: '/p1' },
  { id: 'p2', name: 'api', path: '/p2' },
  { id: 'p3', name: 'infra', path: '/p3' },
] as unknown as Project[];

function grant(overrides: Partial<DiscussionProjectGrant>): DiscussionProjectGrant {
  return {
    id: 'g1', discussion_id: 'd1', project_id: 'p2', project_name: 'api', access: 'read', source: 'link',
    request_id: null, granted_by: 'romu', granted_at: '2026-10-16T10:00:00Z',
    revoked_by: null, revoked_at: null, revoked_reason: null, ...overrides,
  };
}

function request(overrides: Partial<DiscussionScopeRequest>): DiscussionScopeRequest {
  return {
    id: 'r1', discussion_id: 'd1', project_id: 'p2', project_name: 'api', requested_name: 'api', access: 'read', reason: 'docs',
    requested_by: '@ClaudeCode', status: 'pending', decided_by: null, decided_at: null, granted_access: null,
    created_at: '2026-10-16T10:00:00Z', ...overrides,
  };
}

function scope(overrides: Partial<DiscussionScope> = {}): DiscussionScope {
  return {
    discussion_id: 'd1', primary_project_id: 'p1', grants: [], revoked: [], requests: [], fingerprint: 'fp-1', requestable: [],
    code_access: [], ...overrides,
  };
}

const roomLevel = (level: TrustLevel) => ({
  setting: { scope: 'room', scope_id: 'd1' }, effective: { level, source: 'instance', explicit: true },
});

/** KT-1971 — an action waits for the check of what it would leave closed. */
const enabled = (label: string) => waitFor(() => expect(screen.getByText(label).closest('button')).not.toBeDisabled());

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}

const renderSection = (primaryProjectId: string | null = 'p1', shown: Project[] = projects) => render(
  <DiscussionScopeSection discussionId="d1" primaryProjectId={primaryProjectId} projects={shown} toast={toast} t={t} />,
);

/** KT-1971 — what the left-out check answers: each project by id and name. */
const left = (...ids: string[]): LeftOutProject[] => ids.map(id => ({
  project_id: id,
  name: (projects as unknown as { id: string; name: string }[]).find(project => project.id === id)?.name ?? id,
}));

beforeEach(() => {
  [...Object.values(api), ...Object.values(trustApi)].forEach(fn => fn.mockReset());
  toast.mockReset();
});

describe('DiscussionAccessChip', () => {
  it('names the agent an exception holds below the level of the discussion', async () => {
    const agent = (name: string, level: TrustLevel, exception = true) => ({ agent: name, level, exception });
    api.scope.mockResolvedValue(scope());
    trustApi.get.mockResolvedValue({ ...roomLevel('full'), agents: [agent('ClaudeCode', 'standard'), agent('Codex', 'full', false)] });
    const { unmount } = render(<DiscussionAccessChip discussionId="d1" />);
    expect((await screen.findByTestId('access-chip-below')).textContent)
      .toBe(' · access.chip.agentBelow:Claude Code|trust.level.standard');
    unmount();
    trustApi.get.mockResolvedValue({ ...roomLevel('full'), agents: [agent('ClaudeCode', 'standard'), agent('Codex', 'trusted')] });
    render(<DiscussionAccessChip discussionId="d1" />);
    expect((await screen.findByTestId('access-chip-below')).textContent).toContain('access.chip.agentsBelow');
    expect(screen.getByTestId('access-chip').title.split('\n')).toHaveLength(2);
  });

  it('shows the level in force for a room on its own project', async () => {
    api.scope.mockResolvedValue(scope());
    trustApi.get.mockResolvedValue(roomLevel('standard'));
    render(<DiscussionAccessChip discussionId="d1" />);
    const chip = await screen.findByTestId('access-chip');
    expect(chip.textContent).toBe('access.chip.prefixtrust.level.standard');
    expect(chip.dataset['level']).toBe('standard');
    expect(screen.queryByTestId('access-chip-pending')).toBeNull();
    expect(trustApi.get).toHaveBeenCalledWith('room', 'd1');
  });

  it('counts the waiting requests on the « Accès » rail entry, and shows nothing without one', async () => {
    api.scope.mockResolvedValue(scope({ requests: [request({}), request({ id: 'r2', status: 'approved' })] }));
    const { unmount } = render(<DiscussionAccessPendingBadge discussionId="d1" />);
    expect((await screen.findByTestId('access-rail-pending')).textContent).toBe('1');
    unmount();
    api.scope.mockResolvedValue(scope());
    const { container } = render(<DiscussionAccessPendingBadge discussionId="d1" />);
    await waitFor(() => expect(api.scope).toHaveBeenCalledTimes(2));
    expect(container.textContent).toBe('');
  });

  it('says whether the « Accès » panel it opens is open', async () => {
    api.scope.mockResolvedValue(scope());
    trustApi.get.mockResolvedValue(roomLevel('standard'));
    const { rerender } = render(<DiscussionAccessChip discussionId="d1" />);
    expect((await screen.findByTestId('access-chip')).getAttribute('aria-expanded')).toBe('false');
    rerender(<DiscussionAccessChip discussionId="d1" open />);
    expect(screen.getByTestId('access-chip').getAttribute('aria-expanded')).toBe('true');
  });

  it('keeps the count of the requests waiting, and opens the « Accès » panel', async () => {
    const onOpen = vi.fn();
    api.scope.mockResolvedValue(scope({
      requests: [request({}), request({ id: 'r2', status: 'approved' }), request({ id: 'r3' })],
    }));
    trustApi.get.mockResolvedValue(roomLevel('trusted'));
    render(<DiscussionAccessChip discussionId="d1" onOpen={onOpen} />);
    expect((await screen.findByTestId('access-chip-pending')).textContent).toBe('access.chip.pending:2');
    const chip = screen.getByTestId('access-chip');
    expect(within(chip).getByText('trust.level.trusted')).toBeTruthy();
    fireEvent.click(chip);
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it('writes out a reach to every project, in words and not by colour alone', async () => {
    api.scope.mockResolvedValue(scope({
      grants: [grant({ project_id: null, project_name: null, source: 'all', access: 'plan' })],
    }));
    trustApi.get.mockResolvedValue(roomLevel('standard'));
    render(<DiscussionAccessChip discussionId="d1" />);
    const chip = await screen.findByTestId('access-chip');
    await waitFor(() => expect(chip.dataset['wide']).toBe('true'));
    expect(within(chip).getByText('access.chip.labelWide:trust.level.standard')).toBeTruthy();
  });

  it('shows nothing while the level cannot be read', async () => {
    api.scope.mockResolvedValue(scope());
    trustApi.get.mockRejectedValue(new Error('offline'));
    render(<DiscussionAccessChip discussionId="d1" />);
    await waitFor(() => expect(trustApi.get).toHaveBeenCalled());
    expect(screen.queryByTestId('access-chip')).toBeNull();
  });
});

describe('DiscussionScopeSection', () => {
  it('explains full access without asking to add a project or changing the saved grants', async () => {
    api.scope.mockResolvedValue(scope({
      full_access_projects: { p1: 'front', p2: 'API' }, grants: [grant({ access: 'read' })],
    }));
    renderSection();
    expect(await screen.findByText('access.projects.full')).toBeTruthy();
    expect(screen.getByText('access.projects.saved').closest('details')).toHaveClass('disc-scope-saved');
    expect(screen.queryByLabelText('access.projects.project')).toBeNull();
    api.scope.mockResolvedValue(scope({ grants: [grant({ access: 'read' })] }));
    fireEvent(window, new Event('kronn:trust-changed'));
    expect(await screen.findByLabelText('access.projects.project')).toBeTruthy();
    expect(screen.queryByText('access.projects.full')).toBeNull();
    expect(api.grantScope).not.toHaveBeenCalled();
  });

  it('opens a project in Lecture or Modification, nothing else', async () => {
    api.scope.mockResolvedValue(scope());
    api.grantScope.mockResolvedValue(grant({ access: 'code' }));
    renderSection();
    await waitFor(() => expect(api.scope).toHaveBeenCalled());
    const accessSelect = screen.getByLabelText('access.projects.access') as HTMLSelectElement;
    expect(Array.from(accessSelect.options).map(option => option.value)).toEqual(['read', 'code']);
    expect(within(accessSelect).getAllByRole('option').map(option => option.textContent))
      .toEqual(['access.projects.read', 'access.projects.write']);

    fireEvent.change(screen.getByLabelText('access.projects.project'), { target: { value: 'p2' } });
    fireEvent.change(accessSelect, { target: { value: 'code' } });
    await enabled('access.projects.open');
    fireEvent.click(screen.getByRole('button', { name: 'access.projects.open' }));
    await waitFor(() => expect(api.grantScope).toHaveBeenCalledWith('d1', {
      project_id: 'p2', all: false, general: false, access: 'code', confirm: null, expected_fingerprint: null,
    }));
  });

  it('says what the picked access allows before it is granted', async () => {
    api.scope.mockResolvedValue(scope());
    renderSection();
    await waitFor(() => expect(api.scope).toHaveBeenCalled());
    const allows = () => screen.getByTestId('disc-scope-add-allows');
    expect(allows().textContent).toBe('disc.scopeReadAllows');
    fireEvent.change(screen.getByLabelText('access.projects.access'), { target: { value: 'code' } });
    expect(allows().textContent).toBe('disc.scopeCodeAllows');
    expect(allows().getAttribute('data-access')).toBe('code');
  });

  // KT-1971 — Claude Code's sandbox carries only so many projects: the rest
  // stay closed in its launches, which the panel says, and before a grant.
  it('names the projects Claude Code leaves closed, and those a grant would close before it is saved', async () => {
    api.scope.mockResolvedValue(scope({ grants: [grant({ project_id: 'p2', access: 'code' })] }));
    api.scopeLeftOut.mockImplementation((_id: string, candidate: unknown) =>
      Promise.resolve(candidate ? left('p2', 'p3') : left('p2')));
    renderSection();
    const leftOut = await screen.findByTestId('disc-scope-left-out');
    // « api » is open for editing: moving it to Read is advised too.
    expect(leftOut.textContent).toBe('access.projects.leftOut:1|collection.confirm.itemName:api access.projects.leftOutLowerEdit');
    expect(api.scopeLeftOut).toHaveBeenCalledWith('d1', null);
    expect(screen.queryByTestId('disc-scope-add-left-out')).toBeNull();

    fireEvent.change(screen.getByLabelText('access.projects.project'), { target: { value: 'p3' } });
    fireEvent.change(screen.getByLabelText('access.projects.access'), { target: { value: 'code' } });
    const ifOpened = await screen.findByTestId('disc-scope-add-left-out');
    // Only what the grant adds: « api » is already closed, and « infra » is
    // the picked project itself.
    expect(ifOpened.textContent).toBe('access.projects.leftOutIfOpenedSelf');
    expect(api.scopeLeftOut).toHaveBeenCalledWith('d1', { project_id: 'p3', access: 'code' });
    expect(api.grantScope).not.toHaveBeenCalled();
  });

  // A project left closed is marked on its own row, so the list never reads
  // as open what Claude Code cannot see; Read is advised only for an Edit grant.
  it('marks each granted project Claude Code leaves closed on its own row', async () => {
    api.scope.mockResolvedValue(scope({ grants: [
      grant({ id: 'g1', project_id: 'p1', project_name: 'front' }),
      grant({ id: 'g2', project_id: 'p3', project_name: 'infra' }),
    ] }));
    api.scopeLeftOut.mockResolvedValue(left('p3'));
    renderSection();
    const closed = await screen.findByTestId('disc-scope-closed-g2');
    expect(closed.textContent).toBe('access.projects.closedToClaude');
    expect(closed.getAttribute('title')).toBe('access.projects.closedToClaudeHint');
    expect(within(screen.getByTestId('disc-scope-grant-g2')).getByTestId('disc-scope-closed-g2')).toBeTruthy();
    expect(screen.queryByTestId('disc-scope-closed-g1')).toBeNull();
    // Every grant is in Read already: no advice to open them in Read.
    expect(screen.getByTestId('disc-scope-left-out').textContent)
      .toBe('access.projects.leftOut:1|collection.confirm.itemName:infra');
  });

  // Two projects may share a name (paths are unique, names are not): the
  // marks and the before/after comparison go by project id.
  it('marks only the closed one of two projects with the same name', async () => {
    const twins = [...projects, { id: 'p4', name: 'api', path: '/p4' }] as unknown as Project[];
    api.scope.mockResolvedValue(scope({ grants: [
      grant({ id: 'g2', project_id: 'p2', project_name: 'api' }),
      grant({ id: 'g4', project_id: 'p4', project_name: 'api' }),
    ] }));
    api.scopeLeftOut.mockResolvedValue([{ project_id: 'p4', name: 'api' }]);
    renderSection('p1', twins);
    await screen.findByTestId('disc-scope-closed-g4');
    expect(screen.queryByTestId('disc-scope-closed-g2')).toBeNull();
  });

  it('warns that a picked project stays closed when a namesake already is', async () => {
    const twins = [...projects, { id: 'p4', name: 'api', path: '/p4' }] as unknown as Project[];
    api.scope.mockResolvedValue(scope({ grants: [grant({ id: 'g2', project_id: 'p2', project_name: 'api' })] }));
    api.scopeLeftOut.mockImplementation((_id: string, candidate: unknown) => Promise.resolve(candidate
      ? [{ project_id: 'p2', name: 'api' }, { project_id: 'p4', name: 'api' }]
      : [{ project_id: 'p2', name: 'api' }]));
    renderSection('p1', twins);
    await screen.findByTestId('disc-scope-left-out');
    fireEvent.change(screen.getByLabelText('access.projects.project'), { target: { value: 'p4' } });
    expect((await screen.findByTestId('disc-scope-add-left-out')).textContent).toBe('access.projects.leftOutIfOpenedSelf');
  });

  it('says the requested project itself would stay closed, apart from the others', async () => {
    api.scope.mockResolvedValue(scope({ requests: [request({ access: 'code' })] }));
    api.scopeLeftOut.mockImplementation((_id: string, candidate: unknown) =>
      Promise.resolve(candidate ? left('p2', 'p3') : []));
    renderSection();
    await waitFor(() => expect(screen.getByTestId('disc-scope-request-left-out-r1').textContent)
      .toBe('access.projects.leftOutIfOpenedSelf access.projects.leftOutIfOpened:1|collection.confirm.itemName:infra'));
  });

  it('opens a project only once the check for that very selection answered', async () => {
    api.scope.mockResolvedValue(scope());
    const first = deferred<LeftOutProject[]>();
    const second = deferred<LeftOutProject[]>();
    api.scopeLeftOut.mockImplementation((_id: string, candidate: { project_id: string } | null) => {
      if (!candidate) return Promise.resolve([]);
      return candidate.project_id === 'p2' ? first.promise : second.promise;
    });
    renderSection();
    await waitFor(() => expect(api.scopeLeftOut).toHaveBeenCalledWith('d1', null));
    const open = () => screen.getByRole('button', { name: 'access.projects.open' });
    fireEvent.change(screen.getByLabelText('access.projects.project'), { target: { value: 'p2' } });
    // A slow answer: nothing can be opened before it.
    await waitFor(() => expect(api.scopeLeftOut).toHaveBeenCalledWith('d1', { project_id: 'p2', access: 'read' }));
    expect(open()).toBeDisabled();
    // Another project picked meanwhile: the first answer, late, is dropped.
    fireEvent.change(screen.getByLabelText('access.projects.project'), { target: { value: 'p3' } });
    await waitFor(() => expect(api.scopeLeftOut).toHaveBeenCalledWith('d1', { project_id: 'p3', access: 'read' }));
    await act(async () => first.resolve(left('p1')));
    expect(open()).toBeDisabled();
    expect(screen.queryByTestId('disc-scope-add-left-out')).toBeNull();
    await act(async () => second.resolve([]));
    expect(open()).not.toBeDisabled();
    expect(screen.queryByTestId('disc-scope-add-left-out')).toBeNull();
  });

  it('says the check failed instead of warning of nothing', async () => {
    api.scope.mockResolvedValue(scope());
    api.scopeLeftOut.mockRejectedValue(new Error('down'));
    renderSection();
    expect((await screen.findByTestId('disc-scope-left-out')).textContent).toBe('access.projects.leftOutUnknown');
    fireEvent.change(screen.getByLabelText('access.projects.project'), { target: { value: 'p3' } });
    expect((await screen.findByTestId('disc-scope-add-left-out')).textContent).toBe('access.projects.leftOutUnchecked');
    // Told so, the human may still open it.
    expect(screen.getByRole('button', { name: 'access.projects.open' })).not.toBeDisabled();
  });

  it('warns before approving a request that would leave projects closed', async () => {
    api.scope.mockResolvedValue(scope({ requests: [request({ access: 'code' })] }));
    const answer = deferred<LeftOutProject[]>();
    api.scopeLeftOut.mockImplementation((_id: string, candidate: unknown) => (candidate ? answer.promise : Promise.resolve([])));
    renderSection();
    await screen.findByText('access.requests.approveCode');
    await waitFor(() => expect(api.scopeLeftOut).toHaveBeenCalledWith('d1', { project_id: 'p2', access: 'code' }));
    for (const label of ['access.requests.approveCode', 'access.requests.approveRead']) {
      expect(screen.getByText(label).closest('button')).toBeDisabled();
    }
    expect(screen.getByText('disc.scopeDecline').closest('button')).not.toBeDisabled();
    await act(async () => answer.resolve(left('p3')));
    expect(screen.getByTestId('disc-scope-request-left-out-r1').textContent)
      .toBe('access.projects.leftOutIfOpened:1|collection.confirm.itemName:infra');
    await enabled('access.requests.approveCode');
  });

  it('names six projects left closed and counts the others', async () => {
    api.scope.mockResolvedValue(scope({ grants: [grant({})] }));
    api.scopeLeftOut.mockResolvedValue(['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'].map(name => ({ project_id: `id-${name}`, name })));
    renderSection();
    const text = (await screen.findByTestId('disc-scope-left-out')).textContent ?? '';
    expect(text.startsWith('access.projects.leftOut:8|')).toBe(true);
    expect(text).toContain('collection.confirm.itemName:f');
    expect(text).not.toContain('collection.confirm.itemName:g');
    expect(text).toContain('collection.confirm.more:2');
  });

  it('warns of nothing when Claude Code leaves nothing closed, or nothing is opened to a sandbox', async () => {
    api.scope.mockResolvedValue(scope({ grants: [grant({})] }));
    api.scopeLeftOut.mockResolvedValue([]);
    const { unmount } = renderSection();
    await waitFor(() => expect(api.scopeLeftOut).toHaveBeenCalled());
    fireEvent.change(screen.getByLabelText('access.projects.project'), { target: { value: 'p3' } });
    await waitFor(() => expect(api.scopeLeftOut).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId('disc-scope-left-out')).toBeNull();
    expect(screen.queryByTestId('disc-scope-add-left-out')).toBeNull();
    unmount();

    api.scopeLeftOut.mockReset();
    api.scope.mockResolvedValue(scope({ full_access_projects: { p1: 'front' }, grants: [grant({})] }));
    renderSection();
    await screen.findByText('access.projects.full');
    expect(api.scopeLeftOut).not.toHaveBeenCalled();
  });

  it('has no button for every project and no typed confirmation', async () => {
    api.scope.mockResolvedValue(scope());
    renderSection();
    await waitFor(() => expect(api.scope).toHaveBeenCalled());
    expect(screen.queryByText('disc.scopeAllRead')).toBeNull();
    expect(screen.queryByText('disc.scopeAllWrite')).toBeNull();
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.getByTestId('disc-scope-none').textContent).toBe('access.projects.none');
  });

  it('offers only the projects not opened yet, never the room’s own', async () => {
    api.scope.mockResolvedValue(scope({ grants: [grant({ project_id: 'p2' })] }));
    renderSection();
    await screen.findByTestId('disc-scope-grant-g1');
    const picker = screen.getByLabelText('access.projects.project') as HTMLSelectElement;
    expect(Array.from(picker.options).map(option => option.value)).toEqual(['', 'p3']);
  });

  it('shows the grants from before as plain lines, each one removable', async () => {
    api.scope.mockResolvedValue(scope({
      grants: [
        grant({ id: 'g-read', project_id: 'p2', access: 'read' }),
        grant({ id: 'g-code', project_id: 'p3', project_name: 'infra', access: 'code' }),
        grant({ id: 'g-plan', project_id: 'p2', access: 'plan' }),
        grant({ id: 'g-all', project_id: null, project_name: null, source: 'all', access: 'read' }),
      ],
    }));
    api.revokeScope.mockResolvedValue(scope());
    renderSection();
    const plan = await screen.findByTestId('disc-scope-grant-g-plan');
    expect(within(plan).getByText('access.projects.plan')).toBeTruthy();
    expect(within(screen.getByTestId('disc-scope-grant-g-code')).getByText('access.projects.write')).toBeTruthy();
    expect(within(screen.getByTestId('disc-scope-grant-g-read')).getByText('access.projects.read')).toBeTruthy();
    const all = screen.getByTestId('disc-scope-grant-g-all');
    expect(within(all).getByText('access.projects.all')).toBeTruthy();
    expect(all.dataset['all']).toBe('true');
    // The date as the UI's language writes it, not the browser's.
    const date = new Date('2026-10-16T10:00:00Z').toLocaleString('fr', { dateStyle: 'medium', timeStyle: 'short' });
    expect(within(all).getByText(`disc.scopeGrantedBy:romu|${date}`)).toBeTruthy();

    fireEvent.click(within(all).getByRole('button', { name: 'access.projects.removeNamed:access.projects.all' }));
    await waitFor(() => expect(api.revokeScope).toHaveBeenCalledWith('d1', 'g-all', { reason: null }));
    fireEvent.click(within(plan).getByRole('button', { name: 'access.projects.removeNamed:api' }));
    await waitFor(() => expect(api.revokeScope).toHaveBeenCalledWith('d1', 'g-plan', { reason: null }));
  });

  it('keeps the requests in the section: approves a Modification request, or narrows it to Lecture', async () => {
    api.scope.mockResolvedValue(scope({ requests: [request({ access: 'code', reason: 'infra change' })] }));
    api.approveScopeRequest.mockResolvedValue(scope());
    renderSection();
    expect((await screen.findByTestId('disc-scope-allows')).textContent).toBe('disc.scopeCodeAllows');
    expect(screen.getByText('access.requests.asks.code:api')).toBeTruthy();
    expect(screen.queryByText('access.requests.approvePlan')).toBeNull();
    await enabled('access.requests.approveCode');
    fireEvent.click(screen.getByText('access.requests.approveCode'));
    await waitFor(() => expect(api.approveScopeRequest).toHaveBeenCalledWith('d1', 'r1', { access: 'code' }));
    await enabled('access.requests.approveRead');
    fireEvent.click(screen.getByText('access.requests.approveRead'));
    await waitFor(() => expect(api.approveScopeRequest).toHaveBeenCalledWith('d1', 'r1', { access: 'read' }));
  });

  it('shows one solid action: the first waiting request, else opening a project (KT-1899)', async () => {
    api.scope.mockResolvedValue(scope({ requests: [request({ access: 'code' }), request({ id: 'r2', access: 'plan', project_id: 'p3', project_name: 'infra' })] }));
    const { unmount } = renderSection();
    await screen.findByText('access.requests.approvePlan');
    expectOnePrimary('access.requests.approveCode', screen.getByTestId('disc-scope-section'));
    unmount();
    api.scope.mockResolvedValue(scope());
    renderSection();
    await screen.findByTestId('disc-scope-none');
    expectOnePrimary('access.projects.open', screen.getByTestId('disc-scope-section'));
  });

  it('approves a tasks request as asked, and declines one', async () => {
    api.scope.mockResolvedValue(scope({ requests: [request({ access: 'plan' })] }));
    api.approveScopeRequest.mockResolvedValue(scope());
    api.declineScopeRequest.mockResolvedValue(scope());
    renderSection();
    await screen.findByText('access.requests.approvePlan');
    await enabled('access.requests.approvePlan');
    fireEvent.click(screen.getByText('access.requests.approvePlan'));
    await waitFor(() => expect(api.approveScopeRequest).toHaveBeenCalledWith('d1', 'r1', { access: 'plan' }));
    fireEvent.click(screen.getByText('disc.scopeDecline'));
    await waitFor(() => expect(api.declineScopeRequest).toHaveBeenCalledWith('d1', 'r1', { access: null }));
  });

  it('a room without a project opens no project and keeps a general grant removable', async () => {
    api.scope.mockResolvedValue(scope({
      primary_project_id: null,
      grants: [grant({ id: 'gg', project_id: null, project_name: null, source: 'general', access: 'plan' })],
    }));
    api.revokeScope.mockResolvedValue(scope({ primary_project_id: null }));
    renderSection(null);
    expect(screen.getByText('access.projects.needsProject')).toBeTruthy();
    expect(screen.queryByLabelText('access.projects.project')).toBeNull();
    expect(screen.queryByRole('textbox')).toBeNull();
    const line = await screen.findByTestId('disc-scope-grant-gg');
    expect(within(line).getByText('access.projects.general')).toBeTruthy();
    fireEvent.click(within(line).getByRole('button', { name: 'access.projects.removeNamed:access.projects.general' }));
    await waitFor(() => expect(api.revokeScope).toHaveBeenCalledWith('d1', 'gg', { reason: null }));
  });
  // KT-2102 — a project opened in Modification says which agents of the room
  // really edit it, and for the others why not and where to change it.
  it('says under a Modification line who of the room edits the project, and why the others do not', async () => {
    api.scope.mockResolvedValue(scope({
      grants: [
        grant({ id: 'g-code', project_id: 'p3', project_name: 'infra', access: 'code' }),
        grant({ id: 'g-read', project_id: 'p2', access: 'read' }),
      ],
      code_access: [
        { agent: 'ClaudeCode', edit: 'opened', read: 'reads' },
        { agent: 'Codex', edit: 'codex_sandbox', read: 'reads' },
        { agent: 'GeminiCli', edit: 'full_level_required', read: 'reads' },
        { agent: 'OpenCode', edit: 'full_level_required', read: 'reads' },
      ],
    }));
    renderSection();
    const line = await screen.findByTestId('disc-scope-grant-g-code');
    const agents = within(line).getByTestId('disc-scope-agents') as HTMLDetailsElement;
    expect(within(agents).getByText('access.projects.agents.some:1|4')).toBeTruthy();
    // Someone cannot edit it: the detail is open from the start.
    expect(agents.open).toBe(true);
    expect(within(agents).getByTestId('disc-scope-agent-ClaudeCode').dataset['edit']).toBe('opened');
    const codex = within(agents).getByTestId('disc-scope-agent-Codex');
    expect(codex.textContent).toContain('access.projects.agents.codex_sandbox');
    // KT-2451 — Codex is raised by the room's level, not by a setting.
    const level = within(codex).getByRole('link', { name: 'access.projects.agents.openLevel' });
    expect(level.getAttribute('href')).toBe('#access-panel-level');
    // KT-2451 — a native agent below Accès complet is never launched: its line says so.
    for (const agent of ['GeminiCli', 'OpenCode']) {
      expect(within(agents).getByTestId(`disc-scope-agent-${agent}`).textContent).toContain('access.projects.agents.full_level_required');
    }
    // Every line the server can send is written in every locale.
    const edits: Record<CodeEdit, true> = {
      opened: true, unconfined: true, codex_sandbox: true, http_tools: true, full_level_required: true,
      no_sandbox: true, not_enabled: true, no_file_tools: true,
    };
    const reads: Record<Exclude<ReadEdit, 'reads'>, true> = {
      every_project: true, every_project_tools: true, container: true, unconfined: true,
    };
    for (const locale of [en, es, fr, zh]) {
      for (const edit of Object.keys(edits)) expect(locale[`access.projects.agents.${edit}`], edit).toBeTruthy();
      for (const read of Object.keys(reads)) expect(locale[`access.projects.readEdit.${read}`], read).toBeTruthy();
    }
    // Each agent held below Accès complet points at the level.
    expect(within(agents).getAllByRole('link')).toHaveLength(3);
    // A read line names nobody: no agent edits it.
    expect(within(screen.getByTestId('disc-scope-grant-g-read')).queryByTestId('disc-scope-agents')).toBeNull();
  });

  it('says in red when no agent of the room can edit a Modification project, and stays closed when all can', async () => {
    api.scope.mockResolvedValue(scope({
      grants: [grant({ id: 'g-code', project_id: 'p3', access: 'code' })],
      code_access: [{ agent: 'Ollama', edit: 'http_tools', read: 'reads' }],
    }));
    const { unmount } = renderSection();
    const none = await screen.findByTestId('disc-scope-agents');
    expect(within(none).getByText('access.projects.agents.none').closest('[data-tone]')?.getAttribute('data-tone')).toBe('danger');
    unmount();

    api.scope.mockResolvedValue(scope({
      grants: [grant({ id: 'g-code', project_id: 'p3', access: 'code' })],
      code_access: [{ agent: 'ClaudeCode', edit: 'opened', read: 'reads' }, { agent: 'Codex', edit: 'unconfined', read: 'reads' }],
    }));
    renderSection();
    const all = await screen.findByTestId('disc-scope-agents') as HTMLDetailsElement;
    expect(within(all).getByText('access.projects.agents.some:2|2').closest('[data-tone]')?.getAttribute('data-tone')).toBe('success');
    expect(all.open).toBe(false);
  });
});
