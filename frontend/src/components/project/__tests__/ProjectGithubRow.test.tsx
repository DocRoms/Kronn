import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { GithubScope, ProjectGithubConnection } from '../../../types/generated';

const { getMock, setMock, refreshMock } = vi.hoisted(() => ({
  getMock: vi.fn(),
  setMock: vi.fn(),
  refreshMock: vi.fn(),
}));

vi.mock('../../../lib/api', () => buildApiMock({
  projects: {
    githubConnection: getMock as never,
    setGithubConnection: setMock as never,
    refreshGithubScope: refreshMock as never,
  },
}));

import { GithubConnectDialog, GithubConnectionChip, ProjectGithubRow } from '../ProjectGithubRow';
import { StrongConfirmDeclined } from '../../../lib/strongConfirm';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { GITHUB_NOTICE_DISMISSED_KEY, githubScopeSummary } from '../githubConnection';

const scope = (over: Partial<GithubScope> = {}): GithubScope => ({
  verified: true, token_kind: 'oauth', login: 'octo', scopes: ['repo', 'workflow'], repositories: [],
  repositories_truncated: false, broad: true, reason: null, checked_at: '2026-10-05T10:00:00Z', ...over,
});

const connection = (over: Partial<ProjectGithubConnection> = {}): ProjectGithubConnection => ({
  project_id: 'p1', mode: 'not_connected', state: 'available_but_off', machine_token_available: true,
  machine_token_source: 'gh_cli', on_github: true, scope: null, connected_on_upgrade: false,
  updated_at: null, ...over,
});

const connected = (over: Partial<ProjectGithubConnection> = {}) =>
  connection({ mode: 'gh_login', state: 'connected_gh_login', scope: scope(), ...over });

beforeEach(() => {
  getMock.mockReset();
  setMock.mockReset();
  refreshMock.mockReset();
  localStorage.clear();
});

describe('ProjectGithubRow', () => {
  it('shows the state, its meaning and a connect button when the project is off', async () => {
    getMock.mockResolvedValueOnce(connection());
    render(<ProjectGithubRow projectId="p1" enabled />);
    expect(await screen.findByText('github.meaning.available_but_off')).toBeInTheDocument();
    expect(screen.getAllByText('github.state.available_but_off').length).toBeGreaterThan(0);
    expect(screen.getByRole('button', { name: 'github.connect' })).toBeEnabled();
    expect(screen.getByText('github.limit')).toBeInTheDocument();
  });

  it('loads nothing while the overview is not shown', () => {
    render(<ProjectGithubRow projectId="p1" enabled={false} />);
    expect(getMock).not.toHaveBeenCalled();
  });

  it('confirms the risk before connecting with the gh login', async () => {
    getMock.mockResolvedValueOnce(connection());
    refreshMock.mockResolvedValueOnce(connection({ scope: scope() }));
    setMock.mockResolvedValueOnce(connected());
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));

    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent('github.dialog.risk');
    await waitFor(() => expect(screen.getByTestId('github-broad-warning')).toBeInTheDocument());
    expect(refreshMock).toHaveBeenCalledWith('p1');

    fireEvent.click(screen.getByRole('button', { name: 'github.dialog.useGh' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(setMock).toHaveBeenCalledWith('p1', { mode: 'gh_login' });
    expect(screen.getByRole('button', { name: 'github.turnOff' })).toBeInTheDocument();
  });

  it('a double click sends one connect request', async () => {
    getMock.mockResolvedValueOnce(connection({ scope: scope({ broad: false }) }));
    refreshMock.mockResolvedValue(connection({ scope: scope({ broad: false }) }));
    let resolve!: (value: ProjectGithubConnection) => void;
    setMock.mockReturnValueOnce(new Promise(r => { resolve = r; }));
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'github.dialog.useGh' })).toBeEnabled());
    const use = screen.getByRole('button', { name: 'github.dialog.useGh' });
    fireEvent.click(use);
    fireEvent.click(use);
    resolve(connected());
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(setMock).toHaveBeenCalledTimes(1);
  });

  it('pastes a token instead, and keeps the dialog open with the error on refusal', async () => {
    getMock.mockResolvedValueOnce(connection({ machine_token_available: false, state: 'not_connected' }));
    refreshMock.mockResolvedValueOnce(connection({ machine_token_available: false, state: 'not_connected' }));
    setMock.mockRejectedValueOnce(new Error('The GitHub token contains characters a GitHub token never has'));
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));
    await screen.findByText('github.dialog.noMachineToken');
    expect(screen.queryByRole('button', { name: 'github.dialog.useGh' })).toBeNull();

    const use = screen.getByRole('button', { name: 'github.dialog.useToken' });
    expect(use).toBeDisabled();
    const input = screen.getByLabelText('github.dialog.tokenLabel');
    expect(input).toHaveAttribute('type', 'password');
    fireEvent.change(input, { target: { value: 'github_pat_é' } });
    fireEvent.click(use);
    expect(await screen.findByRole('alert')).toHaveTextContent('never has');
    expect(setMock).toHaveBeenCalledWith('p1', { mode: 'stored_token', token: 'github_pat_é' });
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });

  it('closing the code dialog connects nothing and shows no error, not even an earlier one (KT-2332)', async () => {
    getMock.mockResolvedValueOnce(connection({ machine_token_available: false, state: 'not_connected' }));
    refreshMock.mockResolvedValueOnce(connection({ machine_token_available: false, state: 'not_connected' }));
    setMock
      .mockRejectedValueOnce(new Error('The GitHub token contains characters a GitHub token never has'))
      .mockRejectedValueOnce(new StrongConfirmDeclined(
        new ApiRequestError('code required', 'strong_confirmation_required'),
      ));
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));
    await screen.findByText('github.dialog.noMachineToken');
    fireEvent.change(screen.getByLabelText('github.dialog.tokenLabel'), { target: { value: 'github_pat_é' } });
    fireEvent.click(screen.getByRole('button', { name: 'github.dialog.useToken' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('never has');
    // The second try is declined: the first refusal does not stay as its answer.
    fireEvent.change(screen.getByLabelText('github.dialog.tokenLabel'), { target: { value: 'github_pat_x' } });
    fireEvent.click(screen.getByRole('button', { name: 'github.dialog.useToken' }));
    await waitFor(() => expect(setMock).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.getByRole('button', { name: 'github.dialog.useToken' })).toBeEnabled());
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });

  it('turning off says running agents keep their token, then turns off', async () => {
    getMock.mockResolvedValueOnce(connected());
    setMock.mockResolvedValueOnce(connection());
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.turnOff' }));
    const dialog = screen.getByRole('alertdialog');
    expect(dialog).toHaveTextContent('github.turnOffNote');
    fireEvent.click(screen.getByRole('button', { name: 'github.turnOffDialog.confirm' }));
    await screen.findByRole('button', { name: 'github.connect' });
    expect(setMock).toHaveBeenCalledWith('p1', { mode: 'not_connected' });
  });

  it('Escape closes the connect dialog', async () => {
    getMock.mockResolvedValueOnce(connection());
    refreshMock.mockResolvedValueOnce(connection());
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));
    await screen.findByRole('dialog');
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  // KT-2452 — the row passes `onCancel` inline: its renders must not move the focus.
  it('keeps the focus in the connect dialog while the row re-renders', async () => {
    getMock.mockResolvedValueOnce(connection());
    refreshMock.mockResolvedValueOnce(connection());
    const view = render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));
    await screen.findByRole('dialog');
    await waitFor(() => expect(refreshMock).toHaveBeenCalled());
    await act(async () => {});
    const input = screen.getByLabelText('github.dialog.tokenLabel');
    act(() => input.focus());

    view.rerender(<ProjectGithubRow projectId="p1" enabled />);
    expect(document.activeElement).toBe(input);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  // KT-2452 (review) — the dialog opens while the scope refreshes, « Utiliser gh » disabled.
  it('holds the focus on the dialog during the scope refresh, then gives it to « Utiliser gh » unless the user moved', async () => {
    getMock.mockResolvedValueOnce(connection());
    let release: (value: ProjectGithubConnection) => void = () => {};
    const held = () => new Promise<ProjectGithubConnection>(resolve => { release = resolve; });
    refreshMock.mockImplementationOnce(held).mockImplementationOnce(held);
    render(<ProjectGithubRow projectId="p1" enabled />);
    const open = await screen.findByRole('button', { name: 'github.connect' });
    act(() => open.focus());
    fireEvent.click(open);
    const dialog = await screen.findByRole('dialog');
    expect(screen.getByRole('button', { name: 'github.dialog.useGh' })).toBeDisabled();
    expect(document.activeElement).toBe(dialog);
    await act(async () => release(connection()));
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'github.dialog.useGh' }));

    // Reopened, the user goes to the token field before the refresh ends: it keeps the focus.
    fireEvent.keyDown(window, { key: 'Escape' });
    fireEvent.click(screen.getByRole('button', { name: 'github.connect' }));
    const input = await screen.findByLabelText('github.dialog.tokenLabel');
    act(() => input.focus());
    await act(async () => release(connection()));
    expect(document.activeElement).toBe(input);
  });

  it('holds the focus on the dialog while a connect disables the clicked control', async () => {
    getMock.mockResolvedValueOnce(connection());
    refreshMock.mockResolvedValueOnce(connection());
    let refuse: (error: Error) => void = () => {};
    setMock.mockImplementationOnce(() => new Promise((_, reject) => { refuse = reject; }));
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));
    const useGh = await screen.findByRole('button', { name: 'github.dialog.useGh' });
    await waitFor(() => expect(document.activeElement).toBe(useGh));
    fireEvent.click(useGh);
    expect(useGh).toBeDisabled();
    expect(document.activeElement).toBe(screen.getByRole('dialog'));

    await act(async () => refuse(new Error('gh token refused')));
    expect(document.activeElement).toBe(useGh);
  });

  it('brings the focus back into the dialog after a refused connect', async () => {
    getMock.mockResolvedValueOnce(connection());
    refreshMock.mockResolvedValueOnce(connection());
    let refuse: (error: Error) => void = () => {};
    setMock.mockImplementationOnce(() => new Promise((_, reject) => { refuse = reject; }));
    render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.connect' }));
    const useGh = await screen.findByRole('button', { name: 'github.dialog.useGh' });
    await waitFor(() => expect(document.activeElement).toBe(useGh));
    fireEvent.click(useGh);
    expect(useGh).toBeDisabled();
    // A browser drops the focus of a control that turns disabled to the body; happy-dom does not.
    act(() => document.body.focus());
    expect(document.activeElement).toBe(document.body);

    await act(async () => refuse(new Error('gh token refused')));
    expect(screen.getByRole('dialog')).toContainElement(document.activeElement as HTMLElement);
    expect(document.activeElement).toBe(useGh);
  });

  it('keeps the focus in the turn-off dialog while the row re-renders', async () => {
    getMock.mockResolvedValueOnce(connected());
    const view = render(<ProjectGithubRow projectId="p1" enabled />);
    fireEvent.click(await screen.findByRole('button', { name: 'github.turnOff' }));
    const cancel = screen.getByRole('button', { name: 'github.dialog.cancel' });
    act(() => cancel.focus());

    view.rerender(<ProjectGithubRow projectId="p1" enabled />);
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });
});

describe('GithubConnectDialog', () => {
  it('closes with the latest onCancel after a re-render', () => {
    const first = vi.fn();
    const latest = vi.fn();
    const props = { connection: connection(), busy: false, error: null, onConnectGhLogin: vi.fn(), onConnectToken: vi.fn() };
    const view = render(<GithubConnectDialog {...props} onCancel={first} />);
    view.rerender(<GithubConnectDialog {...props} onCancel={latest} />);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(latest).toHaveBeenCalledTimes(1);
    expect(first).not.toHaveBeenCalled();
  });
});

describe('upgrade notice', () => {
  it('shows once for a project kept connected by the upgrade, and Keep dismisses it for good', async () => {
    getMock.mockResolvedValue(connected({ connected_on_upgrade: true }));
    const first = render(<ProjectGithubRow projectId="p1" enabled />);
    expect(await screen.findByTestId('github-upgrade-notice')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'github.notice.keep' }));
    expect(screen.queryByTestId('github-upgrade-notice')).toBeNull();
    expect(JSON.parse(localStorage.getItem(GITHUB_NOTICE_DISMISSED_KEY) ?? '[]')).toEqual(['p1']);
    first.unmount();

    render(<ProjectGithubRow projectId="p1" enabled />);
    await screen.findByText('github.meaning.connected_gh_login');
    expect(screen.queryByTestId('github-upgrade-notice')).toBeNull();
  });

  it('Turn off from the notice turns the project off and dismisses the notice', async () => {
    getMock.mockResolvedValueOnce(connected({ connected_on_upgrade: true }));
    setMock.mockResolvedValueOnce(connection());
    render(<ProjectGithubRow projectId="p2" enabled />);
    const notice = await screen.findByTestId('github-upgrade-notice');
    fireEvent.click(notice.querySelector('button') as HTMLButtonElement);
    fireEvent.click(screen.getByRole('button', { name: 'github.turnOffDialog.confirm' }));
    await waitFor(() => expect(screen.queryByTestId('github-upgrade-notice')).toBeNull());
    expect(setMock).toHaveBeenCalledWith('p2', { mode: 'not_connected' });
    expect(localStorage.getItem(GITHUB_NOTICE_DISMISSED_KEY)).toContain('p2');
  });

  it('never shows for a project the user connected', async () => {
    getMock.mockResolvedValueOnce(connected({ connected_on_upgrade: false }));
    render(<ProjectGithubRow projectId="p3" enabled />);
    await screen.findByText('github.meaning.connected_gh_login');
    expect(screen.queryByTestId('github-upgrade-notice')).toBeNull();
  });
});

describe('GithubConnectionChip', () => {
  it('shows the project state in the discussion header', async () => {
    getMock.mockResolvedValueOnce(connected());
    render(<GithubConnectionChip projectId="p1" />);
    const chip = await screen.findByTestId('github-connection-chip');
    expect(chip).toHaveAttribute('data-tone', 'success');
    expect(chip).toHaveTextContent('github.chip.label');
  });

  it('renders nothing when the state cannot be read', async () => {
    getMock.mockRejectedValueOnce(new Error('down'));
    const { container } = render(<GithubConnectionChip projectId="p1" />);
    await waitFor(() => expect(getMock).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });
});

describe('githubScopeSummary', () => {
  const t = (key: string, ...args: (string | number)[]) => [key, ...args].join('|');
  const tp = (key: string, count: number, ...args: (string | number)[]) => t(key, count, ...args);
  it('names scopes, repositories or why the scope is unknown', () => {
    expect(githubScopeSummary(null, t, tp)).toBe('github.scope.notChecked');
    expect(githubScopeSummary(scope(), t, tp)).toBe('github.scope.scopes|repo, workflow');
    expect(githubScopeSummary(scope({ scopes: [] }), t, tp)).toBe('github.scope.noScopes');
    expect(githubScopeSummary(scope({ token_kind: 'fine_grained', scopes: [], repositories: ['o/a', 'o/b', 'o/c', 'o/d'] }), t, tp))
      .toBe('github.scope.repositories|4|o/a, o/b, o/c…');
    expect(githubScopeSummary(scope({ token_kind: 'fine_grained', repositories: ['o/réseau'], repositories_truncated: true }), t, tp))
      .toBe('github.scope.repositoriesMore|1|o/réseau');
    expect(githubScopeSummary(scope({ verified: false, reason: 'GitHub refused the token (401)' }), t, tp))
      .toBe('github.scope.notVerified|GitHub refused the token (401)');
  });
});
