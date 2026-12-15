import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import { clearCachedResources } from '../../../hooks/useCachedResource';

const { gitStatusMock, dependencyUpdatesMock } = vi.hoisted(() => ({
  gitStatusMock: vi.fn(),
  dependencyUpdatesMock: vi.fn(),
}));

vi.mock('../../../lib/api', () => buildApiMock({
  projects: {
    gitStatus: gitStatusMock as never,
    dependencyUpdates: dependencyUpdatesMock as never,
    setDependencyMonitoring: vi.fn() as never,
  },
}));

import { ProjectGitBlock } from '../ProjectGitBlock';
import { ProjectDependenciesBlock } from '../ProjectDependenciesBlock';

const git = (over: Record<string, unknown> = {}) => ({
  branch: 'main', default_branch: 'main', is_default_branch: true, files: [], committed_files: [],
  ahead: 0, behind: 0, has_upstream: true, upstream: 'origin/main', provider: 'github',
  remote_url: 'https://github.com/team/demo', pull_requests_url: null, last_tag: 'v1', pr_url: null,
  languages: [], languages_checked_at: null, languages_cached: false, ...over,
});

const deps = (over: Record<string, unknown> = {}) => ({
  managers: [{ manager: 'npm', manifest: 'package.json', status: 'UpToDate', outdated: 0, major: 0, packages: [] }],
  total_outdated: 0, total_major: 0, checked_at: '2026-10-01T10:00:00Z', cached: true,
  monitoring_interval_days: null, next_check_at: null, ...over,
});

beforeEach(() => {
  clearCachedResources();
  gitStatusMock.mockReset();
  dependencyUpdatesMock.mockReset();
});

describe('ProjectDependenciesBlock', () => {
  it('shows the last known result immediately on reopening, never the loading state', async () => {
    dependencyUpdatesMock.mockResolvedValueOnce(deps());
    const first = render(<ProjectDependenciesBlock projectId="p1" enabled />);
    await screen.findByText('projects.master.overview.dependenciesUpToDate', { selector: 'strong' });
    first.unmount();

    dependencyUpdatesMock.mockReturnValueOnce(new Promise(() => {}));
    render(<ProjectDependenciesBlock projectId="p1" enabled />);
    expect(screen.getAllByText('projects.master.overview.dependenciesUpToDate').length).toBeGreaterThan(0);
    expect(screen.queryByText('projects.master.overview.dependenciesChecking')).toBeNull();
    expect(screen.getByText(/dependenciesCheckedAt/)).toBeInTheDocument();
    expect(screen.getByTestId('dependencies-refreshing')).toBeInTheDocument();
  });

  it('keeps the data on screen when the background refresh fails', async () => {
    dependencyUpdatesMock.mockResolvedValueOnce(deps({ total_outdated: 3, total_major: 0, managers: [] }));
    const first = render(<ProjectDependenciesBlock projectId="p2" enabled />);
    await waitFor(() => expect(screen.getAllByText('projects.master.overview.dependenciesNone').length).toBeGreaterThan(0));
    first.unmount();

    dependencyUpdatesMock.mockRejectedValueOnce(new Error('registry down'));
    render(<ProjectDependenciesBlock projectId="p2" enabled />);
    await screen.findByText('projects.master.overview.refreshFailed');
    expect(screen.queryByText('projects.master.overview.dependenciesUnavailable')).toBeNull();
    expect(screen.getByText(/dependenciesCheckedAt/)).toBeInTheDocument();
  });

  it('says unavailable only when nothing was ever known', async () => {
    dependencyUpdatesMock.mockRejectedValueOnce(new Error('down'));
    render(<ProjectDependenciesBlock projectId="p3" enabled />);
    await waitFor(() =>
      expect(screen.getAllByText('projects.master.overview.dependenciesUnavailable').length).toBeGreaterThan(0));
  });

  it('never reads a not-installed manifest as up to date (KT-1279)', async () => {
    dependencyUpdatesMock.mockResolvedValueOnce(deps({
      managers: [{ manager: 'JS / TS', manifest: 'package.json', status: 'NotInstalled', outdated: 0, major: 0, packages: [] }],
    }));
    render(<ProjectDependenciesBlock projectId="p5" enabled />);
    await screen.findByText('projects.master.overview.dependencyNotInstalled');
    expect(screen.queryByText('projects.master.overview.dependenciesUpToDate')).toBeNull();
    expect(screen.queryByText('projects.master.overview.dependencyUpToDate')).toBeNull();
    expect(screen.getAllByText('projects.master.overview.dependenciesPartial').length).toBeGreaterThan(0);
  });

  it('never shows a declared-only package as the version in place (KT-1279)', async () => {
    dependencyUpdatesMock.mockResolvedValueOnce(deps({
      total_outdated: 1,
      total_major: 1,
      managers: [{
        manager: 'JS / TS', manifest: 'package.json', status: 'UpdatesAvailable', outdated: 1, major: 1,
        packages: [{ name: 'joi', current: '', latest: '18.0.0', major: true, declared_only: true }],
      }],
    }));
    render(<ProjectDependenciesBlock projectId="p6" enabled />);
    const row = await screen.findByText(/joi/);
    expect(row.textContent).toContain('projects.master.overview.dependencyDeclaredOnly');
    expect(row.textContent).toContain('18.0.0');
  });

  it('shows why a check failed instead of a bare failure (KT-1325)', async () => {
    dependencyUpdatesMock.mockResolvedValueOnce(deps({
      managers: [{
        manager: 'Composer', manifest: 'composer.json', status: 'Error', outdated: 0, major: 0, packages: [],
        reason: '`composer` failed (exit 1): No composer.lock file present',
      }],
    }));
    render(<ProjectDependenciesBlock projectId="p7" enabled />);
    await screen.findByText('projects.master.overview.dependencyCheckFailed');
    const reason = await screen.findByTestId('dependency-reason');
    expect(reason.textContent).toContain('projects.master.overview.dependencyReason');
    expect(reason.textContent).toContain('No composer.lock file present');
  });

  // KT-2335 — a reason Kronn wrote itself reads in the interface language, never its English sentence.
  it('words a program Kronn could not find from its code', async () => {
    dependencyUpdatesMock.mockResolvedValueOnce(deps({
      managers: [{
        manager: 'JS / TS', manifest: 'package.json', status: 'Unavailable', outdated: 0, major: 0, packages: [],
        reason: '`npm` was not found on this machine',
        reason_code: { kind: 'program_not_found', program: 'npm' },
      }],
    }));
    render(<ProjectDependenciesBlock projectId="p9" enabled />);
    const reason = await screen.findByTestId('dependency-reason');
    expect(reason.textContent).toContain('projects.master.overview.dependencyProgramNotFound');
    expect(reason.textContent).not.toContain('was not found');
  });

  it('marks a version read from a lockfile instead of an install (KT-1325)', async () => {
    dependencyUpdatesMock.mockResolvedValueOnce(deps({
      total_outdated: 1,
      total_major: 1,
      managers: [{
        manager: 'JS / TS', manifest: 'package.json', status: 'UpdatesAvailable', outdated: 1, major: 1,
        packages: [{ name: 'lodash', current: '3.10.1', latest: '4.17.21', major: true, lockfile: 'package-lock.json' }],
      }],
    }));
    render(<ProjectDependenciesBlock projectId="p8" enabled />);
    const row = await screen.findByText(/lodash/);
    expect(row.textContent).toContain('3.10.1');
    expect(row.textContent).toContain('projects.master.overview.dependencyFromLockfile');
    expect(row.textContent).not.toContain('dependencyDeclaredOnly');
  });

  it('fetches nothing while disabled', () => {
    render(<ProjectDependenciesBlock projectId="p4" enabled={false} />);
    expect(dependencyUpdatesMock).not.toHaveBeenCalled();
  });
});

describe('ProjectGitBlock', () => {
  it('renders the local status before the PR lookup finishes, then completes it', async () => {
    let finish!: (value: unknown) => void;
    gitStatusMock
      .mockResolvedValueOnce(git({ branch: 'feature', is_default_branch: false }))
      .mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    render(<ProjectGitBlock projectId="g1" repoUrl={null} enabled />);

    expect(await screen.findByText('feature')).toBeInTheDocument();
    expect(gitStatusMock).toHaveBeenNthCalledWith(1, 'g1', false, undefined, undefined, true);
    expect(screen.queryByRole('link', { name: /pullRequests/ })).toBeNull();
    expect(screen.getByTestId('git-refreshing')).toBeInTheDocument();

    await act(async () => {
      finish(git({ branch: 'feature', is_default_branch: false, pull_requests_url: 'https://github.com/team/demo/pulls' }));
    });
    expect(gitStatusMock).toHaveBeenNthCalledWith(2, 'g1');
    expect(screen.getByRole('link', { name: /pullRequests/ })).toHaveAttribute('href', 'https://github.com/team/demo/pulls');
    expect(screen.queryByTestId('git-refreshing')).toBeNull();
  });

  it('keeps the last status when a later refresh fails', async () => {
    gitStatusMock.mockResolvedValueOnce(git({ branch: 'kept' })).mockResolvedValueOnce(git({ branch: 'kept' }));
    const first = render(<ProjectGitBlock projectId="g2" repoUrl={null} enabled />);
    await screen.findByText('kept');
    await waitFor(() => expect(screen.queryByTestId('git-refreshing')).toBeNull());
    first.unmount();

    gitStatusMock.mockRejectedValue(new Error('gh missing'));
    render(<ProjectGitBlock projectId="g2" repoUrl={null} enabled />);
    expect(screen.getByText('kept')).toBeInTheDocument();
    await screen.findByText('projects.master.overview.refreshFailed');
    expect(screen.getByText('kept')).toBeInTheDocument();
    expect(screen.queryByText('projects.master.overview.gitUnavailable')).toBeNull();
  });

  it('KT-2321 — says no language was found once a scan found none, never a perpetual « computing »', async () => {
    // A README-only repository: scanned, cached, and nothing to count.
    gitStatusMock.mockResolvedValue(git({ languages: [], languages_checked_at: '2026-12-10T06:25:00Z', languages_cached: true }));
    render(<ProjectGitBlock projectId="g4" repoUrl={null} enabled />);
    expect(await screen.findByText('projects.master.overview.languagesNone')).toBeInTheDocument();
    expect(screen.getByTestId('project-languages-none')).toHaveTextContent('projects.master.overview.languages');
    expect(screen.queryByText('projects.master.overview.languagesPending')).toBeNull();
    expect(document.querySelector('.project-overview-language-bar--pending')).toBeNull();
  });

  it('keeps the pending shimmer only while no scan has finished', async () => {
    gitStatusMock.mockResolvedValue(git({ languages: [], languages_checked_at: null }));
    render(<ProjectGitBlock projectId="g5" repoUrl={null} enabled />);
    await waitFor(() => expect(gitStatusMock).toHaveBeenCalledTimes(2));
    expect(screen.getByText('projects.master.overview.languagesPending')).toBeInTheDocument();
    expect(screen.queryByText('projects.master.overview.languagesNone')).toBeNull();
  });

  it('claims no computation when Git could not be read at all', async () => {
    gitStatusMock.mockRejectedValue(new Error('not a repository'));
    render(<ProjectGitBlock projectId="g6" repoUrl={null} enabled />);
    await screen.findByText('projects.master.overview.gitUnavailable');
    expect(screen.queryByText('projects.master.overview.languagesPending')).toBeNull();
  });

  it('forces a language refresh from the button and ignores a double click', async () => {
    gitStatusMock.mockResolvedValue(git({ languages_checked_at: '2026-10-01T10:00:00Z' }));
    render(<ProjectGitBlock projectId="g3" repoUrl={null} enabled />);
    const button = await screen.findByRole('button', { name: 'projects.master.overview.languagesRefresh' });
    await waitFor(() => expect(button).not.toBeDisabled());
    gitStatusMock.mockClear();
    fireEvent.click(button);
    fireEvent.click(button);
    await waitFor(() => expect(gitStatusMock).toHaveBeenCalledWith('g3', true));
    expect(gitStatusMock).toHaveBeenCalledTimes(1);
  });
});

describe('ProjectGitBlock — KT-2321: the language scan that lands after the answer', () => {
  const unscanned = () => git({ languages: [], languages_checked_at: null });
  const scanned = () => git({ languages: [{ language: 'Rust', bytes: 700 }], languages_checked_at: '2026-12-10T06:25:00Z' });
  // One act lets the timers fire, a second one lets the re-read's promises and renders settle.
  const advance = async (ms: number) => {
    await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
  };

  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it('asks again until the background scan answers, and draws the bar without navigating', async () => {
    gitStatusMock.mockResolvedValueOnce(unscanned()).mockResolvedValueOnce(unscanned()).mockResolvedValue(scanned());
    render(<ProjectGitBlock projectId="g7" repoUrl={null} enabled />);
    await advance(0);
    expect(screen.getByText('projects.master.overview.languagesPending')).toBeInTheDocument();
    expect(gitStatusMock).toHaveBeenCalledTimes(2);

    await advance(5_000);
    expect(screen.getByRole('img', { name: 'projects.master.overview.languages' })).toBeInTheDocument();
    expect(screen.queryByText('projects.master.overview.languagesPending')).toBeNull();
    // A plain re-read of the server's cache, never a forced inline scan.
    expect(gitStatusMock).not.toHaveBeenCalledWith('g7', true);

    const calls = gitStatusMock.mock.calls.length;
    await advance(120_000);
    expect(gitStatusMock).toHaveBeenCalledTimes(calls);
  });

  it('stops after its last try and offers the scan instead of a perpetual shimmer', async () => {
    gitStatusMock.mockResolvedValue(unscanned());
    render(<ProjectGitBlock projectId="g8" repoUrl={null} enabled />);
    await advance(0);
    for (const delay of [5_000, 10_000, 15_000]) {
      await advance(delay);
      expect(screen.getByText('projects.master.overview.languagesPending')).toBeInTheDocument();
    }
    await advance(30_000);
    expect(screen.getByTestId('project-languages-not-computed'))
      .toHaveTextContent('projects.master.overview.languagesNotComputed');
    expect(screen.queryByText('projects.master.overview.languagesPending')).toBeNull();
    // The first answer and four re-reads, two requests each; then nothing more.
    expect(gitStatusMock).toHaveBeenCalledTimes(10);
    await advance(120_000);
    expect(gitStatusMock).toHaveBeenCalledTimes(10);

    gitStatusMock.mockResolvedValue(scanned());
    fireEvent.click(screen.getByRole('button', { name: 'projects.master.overview.languagesComputeNow' }));
    await advance(0);
    expect(gitStatusMock).toHaveBeenLastCalledWith('g8', true);
    expect(screen.getByRole('img', { name: 'projects.master.overview.languages' })).toBeInTheDocument();
  });

  it('stops asking once the overview is closed', async () => {
    gitStatusMock.mockResolvedValue(unscanned());
    const view = render(<ProjectGitBlock projectId="g9" repoUrl={null} enabled />);
    await advance(0);
    view.unmount();
    await advance(120_000);
    expect(gitStatusMock).toHaveBeenCalledTimes(2);
  });
});
