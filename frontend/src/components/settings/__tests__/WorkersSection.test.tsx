import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import { ApiRequestError } from '../../../lib/apiRequestError';

const { getMock, saveMock, getServerMock } = vi.hoisted(() => ({ getMock: vi.fn(), saveMock: vi.fn(), getServerMock: vi.fn() }));

vi.mock('../../../lib/api', () => buildApiMock({
  config: { getWorkers: getMock as never, saveWorkers: saveMock as never, getServerConfig: getServerMock as never },
}));

import { WorkersSection } from '../WorkersSection';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join(',')})` : key;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('WorkersSection (KT-1345)', () => {
  it('saves the host build limit separately and can return to automatic sizing', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, max_concurrent_builds: 3 });
    saveMock.mockImplementation(async value => value);
    render(<WorkersSection t={t} />);
    const builds = await screen.findByTestId('workers-build-cap-input');
    await waitFor(() => expect(builds).toHaveValue(3));
    const save = screen.getByTestId('workers-save');
    fireEvent.change(builds, { target: { value: '0' } });
    expect(save).toBeDisabled();
    fireEvent.change(builds, { target: { value: '1' } });
    fireEvent.click(save);
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith(expect.objectContaining({
      max_concurrent_task_workers: 2, max_concurrent_builds: 1,
    })));
    await waitFor(() => expect(save).toBeDisabled());
    fireEvent.change(builds, { target: { value: '' } });
    fireEvent.click(save);
    await waitFor(() => expect(saveMock).toHaveBeenCalledTimes(2));
    expect(saveMock.mock.calls[1][0]).not.toHaveProperty('max_concurrent_builds');
  });

  it('shows the saved value and where it applies, without a warning for a number', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-rounds-input');
    await waitFor(() => expect(input).toHaveValue(5));
    expect(screen.getByTestId('workers-current')).toHaveTextContent('config.workers.currentRounds.other(5)');
    expect(screen.getByTestId('workers-applies')).toHaveTextContent('config.workers.appliesTo');
    expect(screen.queryByTestId('workers-unlimited-warning')).not.toBeInTheDocument();
    expect(screen.getByTestId('workers-save')).toBeDisabled();
  });

  it('saves a new integer', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    saveMock.mockResolvedValue({ default_max_review_rounds: 8, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-rounds-input');
    await waitFor(() => expect(input).toHaveValue(5));

    fireEvent.change(input, { target: { value: '8' } });
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({
      default_max_review_rounds: 8,
      review_rounds_unlimited: false,
      max_concurrent_task_workers: 2,
      background_priority: true, agents_read_user_config: true,
      heavy_output_kb: 256, validation_max_timeout_secs: 1800,
      bash_default_timeout_min: 15,
      bash_max_timeout_min: 20, rate_limit_wait_max_min: 15, pull_request_ci_poll_min: 3,
      os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'],
      managed_worktree_roots: [],
      lane_warm: {},
    }));
    await waitFor(() => expect(screen.getByTestId('workers-current'))
      .toHaveTextContent('config.workers.currentRounds.other(8)'));
  });

  it('warns about token burn as soon as Unlimited is ticked, and saves it keeping the integer', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 6, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    saveMock.mockResolvedValue({ default_max_review_rounds: 6, review_rounds_unlimited: true, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-rounds-input');
    await waitFor(() => expect(input).toHaveValue(6));

    fireEvent.click(screen.getByTestId('workers-unlimited'));
    expect(screen.getByTestId('workers-unlimited-warning'))
      .toHaveTextContent('config.workers.unlimitedWarning');
    expect(input).toBeDisabled();

    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({
      default_max_review_rounds: 6,
      review_rounds_unlimited: true,
      max_concurrent_task_workers: 2,
      background_priority: true, agents_read_user_config: true,
      heavy_output_kb: 256, validation_max_timeout_secs: 1800,
      bash_default_timeout_min: 15,
      bash_max_timeout_min: 20, rate_limit_wait_max_min: 15, pull_request_ci_poll_min: 3,
      os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'],
      managed_worktree_roots: [],
      lane_warm: {},
    }));
    await waitFor(() => expect(screen.getByTestId('workers-current'))
      .toHaveTextContent('config.workers.currentUnlimited'));
    // Still unlimited after the save: the warning stays.
    expect(screen.getByTestId('workers-unlimited-warning')).toBeInTheDocument();
  });

  it('opens on an unlimited setting with the warning visible', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: true, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    expect(await screen.findByTestId('workers-unlimited-warning')).toBeInTheDocument();
    expect(screen.getByTestId('workers-current')).toHaveTextContent('config.workers.currentUnlimited');
  });

  it('refuses 0 and out-of-range values before calling the API', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-rounds-input');
    await waitFor(() => expect(input).toHaveValue(5));

    for (const bad of ['0', '', '1001', '2.5']) {
      fireEvent.change(input, { target: { value: bad } });
      expect(screen.getByTestId('workers-invalid')).toBeInTheDocument();
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }
    expect(saveMock).not.toHaveBeenCalled();
  });

  it('KT-1632 — shows the task-worker cap, saves a new one and refuses 0 or too many', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    saveMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 3, background_priority: true, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    const cap = await screen.findByTestId('workers-cap-input');
    await waitFor(() => expect(cap).toHaveValue(2));
    expect(screen.getByTestId('workers-cap-current')).toHaveTextContent('config.workers.maxConcurrentCurrent(2)');
    expect(screen.getByTestId('workers-cap-hint')).toHaveTextContent('config.workers.maxConcurrentHint');
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    for (const bad of ['0', '', '65', '1.5']) {
      fireEvent.change(cap, { target: { value: bad } });
      expect(screen.getByTestId('workers-cap-invalid')).toBeInTheDocument();
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }
    expect(saveMock).not.toHaveBeenCalled();

    fireEvent.change(cap, { target: { value: '3' } });
    expect(screen.queryByTestId('workers-cap-invalid')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({
      default_max_review_rounds: 5,
      review_rounds_unlimited: false,
      max_concurrent_task_workers: 3,
      background_priority: true, agents_read_user_config: true,
      heavy_output_kb: 256, validation_max_timeout_secs: 1800,
      bash_default_timeout_min: 15,
      bash_max_timeout_min: 20, rate_limit_wait_max_min: 15, pull_request_ci_poll_min: 3,
      os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'],
      managed_worktree_roots: [],
      lane_warm: {},
    }));
    await waitFor(() => expect(screen.getByTestId('workers-cap-current'))
      .toHaveTextContent('config.workers.maxConcurrentCurrent(3)'));
  });

  it('shows the server refusal and keeps the field editable', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    saveMock.mockRejectedValue(new ApiRequestError('default_max_review_rounds must be between 1 and 1000', 'validation'));
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-rounds-input');
    await waitFor(() => expect(input).toHaveValue(5));

    fireEvent.change(input, { target: { value: '9' } });
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(screen.getByTestId('workers-error')).toHaveTextContent('between 1 and 1000'));
    expect(input).not.toBeDisabled();
  });

  // KT-1633 — the background-priority switch shares the card and the save button.
  it('shows the background-priority switch on by default and explains it', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    const box = await screen.findByTestId('workers-background-priority');
    await waitFor(() => expect(box).toBeChecked());
    expect(screen.getByTestId('workers-background-hint')).toHaveTextContent('config.workers.backgroundPriorityHint');
    expect(screen.getByTestId('workers-save')).toBeDisabled();
  });

  it('saves the switch turned off, keeping the review-round values', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    saveMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: false, agents_read_user_config: true });
    render(<WorkersSection t={t} />);
    const box = await screen.findByTestId('workers-background-priority');
    await waitFor(() => expect(box).toBeChecked());

    fireEvent.click(box);
    expect(screen.getByTestId('workers-save')).toBeEnabled();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({
      default_max_review_rounds: 5,
      review_rounds_unlimited: false,
      max_concurrent_task_workers: 2,
      background_priority: false, agents_read_user_config: true,
      heavy_output_kb: 256, validation_max_timeout_secs: 1800,
      bash_default_timeout_min: 15,
      bash_max_timeout_min: 20, rate_limit_wait_max_min: 15, pull_request_ci_poll_min: 3,
      os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'],
      managed_worktree_roots: [],
      lane_warm: {},
    }));
    await waitFor(() => expect(box).not.toBeChecked());
    expect(screen.getByTestId('workers-save')).toBeDisabled();
  });

  it('opens with the switch off when the server says so, and leaves it on for a server that predates it', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: false, agents_read_user_config: true });
    const { unmount } = render(<WorkersSection t={t} />);
    const off = await screen.findByTestId('workers-background-priority');
    await waitFor(() => expect(screen.getByTestId('workers-rounds-input')).toHaveValue(5));
    expect(off).not.toBeChecked();
    unmount();

    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2 });
    render(<WorkersSection t={t} />);
    const legacy = await screen.findByTestId('workers-background-priority');
    await waitFor(() => expect(screen.getByTestId('workers-rounds-input')).toHaveValue(5));
    expect(legacy).toBeChecked();
  });

  // The agents' personal configuration: on by default, saved with the card.
  it('shows the personal-configuration switch on by default, names the agents without a switch, and saves it off', async () => {
    const base = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true };
    getMock.mockResolvedValue(base);
    saveMock.mockResolvedValue({ ...base, agents_read_user_config: false });
    render(<WorkersSection t={t} />);
    const box = await screen.findByTestId('workers-user-config');
    await waitFor(() => expect(box).toBeChecked());
    expect(screen.getByTestId('workers-user-config-hint')).toHaveTextContent('config.workers.userConfigHint');

    fireEvent.click(box);
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith(expect.objectContaining({ agents_read_user_config: false })));
    await waitFor(() => expect(box).not.toBeChecked());
  });

  it('KT-1525 — shows the heavy-output threshold, saves a new one and refuses 0 or too many', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [] };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, heavy_output_kb: 512 });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-heavy-input');
    await waitFor(() => expect(input).toHaveValue(256));
    expect(screen.getByTestId('workers-heavy-current')).toHaveTextContent('config.workers.heavyOutputCurrent(256)');
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    for (const bad of ['0', '102401']) {
      fireEvent.change(input, { target: { value: bad } });
      expect(screen.getByTestId('workers-heavy-invalid')).toHaveTextContent('config.workers.heavyOutputInvalid(1,102400)');
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }

    fireEvent.change(input, { target: { value: '512' } });
    expect(screen.queryByTestId('workers-heavy-invalid')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...saved, heavy_output_kb: 512, lane_warm: {} }));
    await waitFor(() => expect(screen.getByTestId('workers-heavy-current'))
      .toHaveTextContent('config.workers.heavyOutputCurrent(512)'));
  });

  it('KT-2129 — shows the validation ceiling, saves a new one and refuses values outside 60-14400', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [] };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, validation_max_timeout_secs: 5400 });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-ceiling-input');
    await waitFor(() => expect(input).toHaveValue(1800));
    expect(screen.getByTestId('workers-ceiling-current')).toHaveTextContent('config.workers.validationCeilingCurrent(1800)');
    expect(screen.getByTestId('workers-ceiling-hint')).toHaveTextContent('config.workers.validationCeilingHint(14400)');
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    for (const bad of ['59', '14401', '0', '']) {
      fireEvent.change(input, { target: { value: bad } });
      expect(screen.getByTestId('workers-ceiling-invalid')).toHaveTextContent('config.workers.validationCeilingInvalid(60,14400)');
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }

    fireEvent.change(input, { target: { value: '5400' } });
    expect(screen.queryByTestId('workers-ceiling-invalid')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...saved, validation_max_timeout_secs: 5400, lane_warm: {} }));
    await waitFor(() => expect(screen.getByTestId('workers-ceiling-current'))
      .toHaveTextContent('config.workers.validationCeilingCurrent(5400)'));
  });

  it('KT-1748 — lists the managed worktree folders, refuses relative or root paths, saves one per line', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: ['/srv/lanes'] };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, managed_worktree_roots: ['/srv/lanes', '/Users/me/wt'] });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-roots-input');
    await waitFor(() => expect(input).toHaveValue('/srv/lanes'));
    expect(screen.getByTestId('workers-roots-hint')).toHaveTextContent('config.workers.managedRootsHint');
    expect(screen.getByTestId('workers-save')).toBeDisabled();
    expect(screen.queryByTestId('workers-roots-invalid')).not.toBeInTheDocument();

    for (const bad of ['relative/lane', '/', '/srv/../etc']) {
      fireEvent.change(input, { target: { value: `/srv/lanes\n${bad}` } });
      expect(screen.getByTestId('workers-roots-invalid')).toHaveTextContent('config.workers.managedRootsInvalid(32)');
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }

    fireEvent.change(input, { target: { value: '/srv/lanes\n\n  /Users/me/wt  \n' } });
    expect(screen.queryByTestId('workers-roots-invalid')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...saved, managed_worktree_roots: ['/srv/lanes', '/Users/me/wt'], lane_warm: {} }));
    await waitFor(() => expect(input).toHaveValue('/srv/lanes\n/Users/me/wt'));
  });

  it('KT-1718 — shows the per-command cap next to the generation limit, saves new limits and refuses a default above the maximum', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [] };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, bash_max_timeout_min: 90 });
    getServerMock.mockResolvedValue({ agent_global_timeout_min: 120 });
    render(<WorkersSection t={t} />);
    const max = await screen.findByTestId('workers-bash-max-input');
    await waitFor(() => expect(max).toHaveValue(60));
    expect(screen.getByTestId('workers-bash-default-input')).toHaveValue(15);
    await waitFor(() => expect(screen.getByTestId('workers-generation-limit')).toHaveTextContent('120'));
    expect(screen.getByTestId('workers-shell-current'))
      .toHaveTextContent('config.workers.shellTimeoutsSummary(15,60,120)');
    expect(screen.getByTestId('workers-save')).toBeDisabled();
    expect(screen.queryByTestId('workers-shell-outlive-warning')).not.toBeInTheDocument();

    for (const bad of ['0', '241', '1.5']) {
      fireEvent.change(max, { target: { value: bad } });
      expect(screen.getByTestId('workers-shell-invalid')).toHaveTextContent('config.workers.shellTimeoutsInvalid(1,240)');
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }
    fireEvent.change(max, { target: { value: '10' } });
    expect(screen.getByTestId('workers-shell-invalid')).toBeInTheDocument();
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    // A command allowed as long as the generation would be cut with it.
    fireEvent.change(max, { target: { value: '120' } });
    expect(screen.queryByTestId('workers-shell-invalid')).not.toBeInTheDocument();
    expect(screen.getByTestId('workers-shell-outlive-warning')).toHaveTextContent('config.workers.shellTimeoutsOutlive');

    fireEvent.change(max, { target: { value: '90' } });
    expect(screen.queryByTestId('workers-shell-outlive-warning')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...saved, bash_max_timeout_min: 90, lane_warm: {} }));
    await waitFor(() => expect(screen.getByTestId('workers-shell-current'))
      .toHaveTextContent('config.workers.shellTimeoutsSummary(15,90,120)'));
  });
  // KT-2335 — out of the box, a command may not outlive the default 30-minute generation.
  it('raises no shell warning on the defaults with the default generation limit', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true });
    getServerMock.mockResolvedValue({ agent_global_timeout_min: 30 });
    render(<WorkersSection t={t} />);
    const max = await screen.findByTestId('workers-bash-max-input');
    await waitFor(() => expect(screen.getByTestId('workers-generation-limit')).toHaveTextContent('30'));
    expect(max).toHaveValue(20);
    expect(screen.queryByTestId('workers-shell-outlive-warning')).not.toBeInTheDocument();
  });

  it('words a refused commit identity in the interface language', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true };
    getMock.mockResolvedValue(saved);
    saveMock.mockRejectedValue(new ApiRequestError('commit: the commit e-mail is not a valid address', 'commit_email_invalid'));
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-rounds-input');
    await waitFor(() => expect(input).toHaveValue(5));
    fireEvent.change(input, { target: { value: '6' } });
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(screen.getByTestId('workers-error')).toHaveTextContent('refusal.commitEmailInvalid'));
  });

  it('KT-1737 — lays each shell limit out as a label above its own input, and the generation limit as a read-only line', async () => {
    getMock.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, bash_default_timeout_min: 15, bash_max_timeout_min: 60 });
    getServerMock.mockResolvedValue({ agent_global_timeout_min: 240 });
    render(<WorkersSection t={t} />);
    await waitFor(() => expect(screen.getByTestId('workers-bash-max-input')).toHaveValue(60));
    for (const [label, testId] of [['config.workers.bashDefault', 'workers-bash-default-input'], ['config.workers.bashMax', 'workers-bash-max-input']]) {
      const input = screen.getByLabelText(label);
      expect(input).toBe(screen.getByTestId(testId));
      const field = input.parentElement as HTMLElement;
      expect(field).toHaveClass('flex-col');
      expect(field.firstElementChild?.tagName).toBe('LABEL');
      expect(field.firstElementChild).toHaveTextContent(label);
      // The label is a row of its own, not wrapped around the input beside it.
      expect(field.firstElementChild?.contains(input)).toBe(false);
    }
    const generation = screen.getByTestId('workers-generation-limit');
    await waitFor(() => expect(generation).toHaveTextContent('240'));
    expect(generation.querySelector('input')).toBeNull();
  });

  it('KT-2117 — edits the rate-limit wait, refuses a value outside 0-60 and keeps a saved value on any other save', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [] };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, rate_limit_wait_max_min: 0 });
    render(<WorkersSection t={t} />);
    const wait = await screen.findByTestId('workers-rate-wait-input');
    await waitFor(() => expect(wait).toHaveValue(20));
    expect(screen.getByTestId('workers-rate-wait-current')).toHaveTextContent('config.workers.rateLimitWaitCurrent(20)');
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    for (const bad of ['61', '-1', '1.5', '']) {
      fireEvent.change(wait, { target: { value: bad } });
      expect(screen.getByTestId('workers-rate-wait-invalid')).toHaveTextContent('config.workers.rateLimitWaitInvalid(0,60)');
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }
    // 0 is a value (the wait is off), not an empty field.
    fireEvent.change(wait, { target: { value: '0' } });
    expect(screen.queryByTestId('workers-rate-wait-invalid')).not.toBeInTheDocument();
    // The badge shows the saved value, not the draft.
    expect(screen.getByTestId('workers-rate-wait-current')).toHaveTextContent('config.workers.rateLimitWaitCurrent(20)');
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...saved, rate_limit_wait_max_min: 0, lane_warm: {} }));
    await waitFor(() => expect(screen.getByTestId('workers-rate-wait-current'))
      .toHaveTextContent('config.workers.rateLimitWaitCurrent(0)'));
  });

  it('KT-2569 — sets how often the CI of linked pull requests is read, and 0 turns it off', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 10, os_junk_patterns: [], managed_worktree_roots: [] };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, pull_request_ci_poll_min: 0 });
    render(<WorkersSection t={t} />);
    const period = await screen.findByTestId('workers-ci-poll-input');
    await waitFor(() => expect(period).toHaveValue(10));
    for (const bad of ['61', '-1', '1.5', '']) {
      fireEvent.change(period, { target: { value: bad } });
      expect(screen.getByTestId('workers-ci-poll-invalid')).toHaveTextContent('config.workers.ciPollInvalid(0,60)');
      expect(screen.getByTestId('workers-save')).toBeDisabled();
    }
    fireEvent.change(period, { target: { value: '0' } });
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith(expect.objectContaining({ pull_request_ci_poll_min: 0 })));
    await waitFor(() => expect(screen.getByTestId('workers-ci-poll-current'))
      .toHaveTextContent('config.workers.ciPollCurrent(0)'));
  });

  it('KT-1750 — edits the OS junk list, refuses what git would read as something else, and resets it', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [], lane_warm: {} };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, os_junk_patterns: ['.DS_Store', '*.swp'] });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-junk-input');
    await waitFor(() => expect(input).toHaveValue('.DS_Store, Thumbs.db, desktop.ini, ._*'));
    expect(screen.getByTestId('workers-junk-reset')).toBeDisabled();
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    fireEvent.change(input, { target: { value: '.DS_Store, sub/dir' } });
    expect(screen.getByTestId('workers-junk-invalid')).toHaveTextContent('config.workers.osJunkInvalid(sub/dir)');
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    fireEvent.change(input, { target: { value: ' .DS_Store , *.swp,, ' } });
    expect(screen.queryByTestId('workers-junk-invalid')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...saved, os_junk_patterns: ['.DS_Store', '*.swp'] }));
    await waitFor(() => expect(input).toHaveValue('.DS_Store, *.swp'));

    fireEvent.click(screen.getByTestId('workers-junk-reset'));
    expect(input).toHaveValue('.DS_Store, Thumbs.db, desktop.ini, ._*');
  });

  it('KT-1750 — an empty OS junk field saves an empty list (no pattern)', async () => {
    const saved = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store'], managed_worktree_roots: [], lane_warm: {} };
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue({ ...saved, os_junk_patterns: [] });
    render(<WorkersSection t={t} />);
    const input = await screen.findByTestId('workers-junk-input');
    await waitFor(() => expect(input).toHaveValue('.DS_Store'));
    fireEvent.change(input, { target: { value: '' } });
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...saved, os_junk_patterns: [] }));
  });

  const withCommit = (commit?: Record<string, unknown>) => ({
    default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true,
    heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3,
    os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'],
    managed_worktree_roots: [],
    lane_warm: {},
    ...(commit ? { commit } : {}),
  });

  it('KT-1750 — the Kronn commit block starts unset, says projects can override it, and saves the identity and sign-off', async () => {
    const saved = withCommit();
    getMock.mockResolvedValue(saved);
    const next = withCommit({ name: 'Kronn Bot', email: 'bot@corp.example', signoff: 'always' });
    saveMock.mockResolvedValue(next);
    render(<WorkersSection t={t} />);
    const name = await screen.findByTestId('workers-commit-name');
    await waitFor(() => expect(name).not.toBeDisabled());
    expect(name).toHaveValue('');
    expect(screen.getByTestId('workers-commit-email')).toHaveValue('');
    expect(screen.getByTestId('workers-commit-signoff-auto')).toBeChecked();
    expect(screen.getByTestId('workers-commit-hint')).toHaveTextContent('config.workers.commitHint');
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    fireEvent.change(name, { target: { value: ' Kronn Bot ' } });
    fireEvent.change(screen.getByTestId('workers-commit-email'), { target: { value: 'bot@corp.example' } });
    fireEvent.click(screen.getByTestId('workers-commit-signoff-always'));
    fireEvent.click(screen.getByTestId('workers-save'));

    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({
      ...saved,
      commit: { name: 'Kronn Bot', email: 'bot@corp.example', signoff: 'always' },
    }));
    await waitFor(() => expect(name).toHaveValue('Kronn Bot'));
    expect(screen.getByTestId('workers-commit-signoff-always')).toBeChecked();
    expect(screen.getByTestId('workers-save')).toBeDisabled();
  });

  it('KT-1750 — half a commit identity blocks the save; emptying it saves no commit setting at all', async () => {
    const saved = withCommit({ name: 'Kronn Bot', email: 'bot@corp.example', signoff: 'never' });
    getMock.mockResolvedValue(saved);
    saveMock.mockResolvedValue(withCommit());
    render(<WorkersSection t={t} />);
    const email = await screen.findByTestId('workers-commit-email');
    await waitFor(() => expect(email).toHaveValue('bot@corp.example'));
    expect(screen.getByTestId('workers-commit-signoff-never')).toBeChecked();

    fireEvent.change(email, { target: { value: '' } });
    expect(screen.getByTestId('workers-commit-incomplete')).toHaveTextContent('config.workers.commitIncomplete');
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    fireEvent.change(screen.getByTestId('workers-commit-name'), { target: { value: '' } });
    fireEvent.click(screen.getByTestId('workers-commit-signoff-auto'));
    expect(screen.queryByTestId('workers-commit-incomplete')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith(withCommit()));
  });
});

describe('WorkersSection lane warm-up (KT-1742)', () => {
  const base = { default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, validation_max_timeout_secs: 1800, bash_default_timeout_min: 15, bash_max_timeout_min: 60, rate_limit_wait_max_min: 20, pull_request_ci_poll_min: 3, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [] };

  it('shows what is saved and starts on the detected defaults', async () => {
    getMock.mockResolvedValue({ ...base, lane_warm: { seed_alignment: false, first_build_command: 'npm ci', first_build_timeout_min: 90 } });
    render(<WorkersSection t={t} />);
    await waitFor(() => expect(screen.getByTestId('workers-lane-warm-alignment')).toHaveValue('off'));
    expect(screen.getByTestId('workers-lane-warm-command')).toHaveValue('npm ci');
    expect(screen.getByTestId('workers-lane-warm-timeout')).toHaveValue(90);
    expect(screen.getByTestId('workers-lane-warm-env-mode')).toHaveValue('inherit');
  });

  it('saves the global entry: a custom environment, a command and a bound', async () => {
    getMock.mockResolvedValue({ ...base, lane_warm: {} });
    saveMock.mockImplementation(async (value: unknown) => value);
    render(<WorkersSection t={t} />);
    await waitFor(() => expect(screen.getByTestId('workers-lane-warm-env-mode')).not.toBeDisabled());

    fireEvent.change(screen.getByTestId('workers-lane-warm-env-mode'), { target: { value: 'custom' } });
    fireEvent.change(screen.getByTestId('workers-lane-warm-env-text'), { target: { value: 'CC=clang\nCFLAGS=-O1' } });
    fireEvent.change(screen.getByTestId('workers-lane-warm-command'), { target: { value: 'composer install' } });
    fireEvent.change(screen.getByTestId('workers-lane-warm-timeout'), { target: { value: '45' } });
    fireEvent.change(screen.getByTestId('workers-lane-warm-alignment'), { target: { value: 'on' } });
    fireEvent.click(screen.getByTestId('workers-save'));

    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({
      ...base,
      lane_warm: {
        seed_alignment: true,
        compiler_env: ['CC=clang', 'CFLAGS=-O1'],
        first_build_command: 'composer install',
        first_build_timeout_min: 45,
      },
    }));
  });

  it('refuses a malformed environment line or an out-of-range bound before saving', async () => {
    getMock.mockResolvedValue({ ...base, lane_warm: {} });
    render(<WorkersSection t={t} />);
    await waitFor(() => expect(screen.getByTestId('workers-lane-warm-env-mode')).not.toBeDisabled());

    fireEvent.change(screen.getByTestId('workers-lane-warm-env-mode'), { target: { value: 'custom' } });
    fireEvent.change(screen.getByTestId('workers-lane-warm-env-text'), { target: { value: 'NOT_AN_ASSIGNMENT' } });
    expect(screen.getByTestId('workers-lane-warm-env-invalid')).toBeInTheDocument();
    expect(screen.getByTestId('workers-save')).toBeDisabled();

    fireEvent.change(screen.getByTestId('workers-lane-warm-env-mode'), { target: { value: 'none' } });
    fireEvent.change(screen.getByTestId('workers-lane-warm-timeout'), { target: { value: '0' } });
    expect(screen.getByTestId('workers-lane-warm-timeout-invalid')).toBeInTheDocument();
    expect(screen.getByTestId('workers-save')).toBeDisabled();
  });

  it('an empty list means no compiler environment at all, saved as such', async () => {
    getMock.mockResolvedValue({ ...base, lane_warm: {} });
    saveMock.mockImplementation(async (value: unknown) => value);
    render(<WorkersSection t={t} />);
    await waitFor(() => expect(screen.getByTestId('workers-lane-warm-env-mode')).not.toBeDisabled());

    fireEvent.change(screen.getByTestId('workers-lane-warm-env-mode'), { target: { value: 'none' } });
    fireEvent.click(screen.getByTestId('workers-save'));
    await waitFor(() => expect(saveMock).toHaveBeenCalledWith({ ...base, lane_warm: { compiler_env: [] } }));
  });
});
