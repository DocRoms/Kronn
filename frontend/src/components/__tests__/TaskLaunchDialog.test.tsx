import { codex, ollama, openCode, workerRow } from './taskWorkerFixtures';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ApiRequestError } from '../../lib/apiRequestError';
import { buildApiMock } from '../../test/apiMock';

const mocks = vi.hoisted(() => ({
  workerCatalogue: vi.fn(),
  profiles: vi.fn(),
  createCampaign: vi.fn(),
  launch: vi.fn(),
  campaign: vi.fn(),
  catalog: vi.fn(),
  refreshCatalog: vi.fn(),
  workers: vi.fn(),
  gitBranches: vi.fn(),
  rustRoots: vi.fn(),
}));

vi.mock('../../lib/api', () => buildApiMock({
  profiles: { list: mocks.profiles as never },
  orchestration: {
    workerCatalogue: mocks.workerCatalogue as never,
    createCampaign: mocks.createCampaign as never,
    launch: mocks.launch as never,
    campaign: mocks.campaign as never,
  },
  modelCatalogApi: { list: mocks.catalog as never, refresh: mocks.refreshCatalog as never },
  config: { getWorkers: mocks.workers as never },
  projects: { gitBranches: mocks.gitBranches as never, laneWarmRustRoots: mocks.rustRoots as never },
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string) => key }),
}));

import { TaskLaunchDialog } from '../TaskLaunchDialog';
import { orchestrationResolution } from '../taskLaunchResolution';
import { expectPopoverAboveOverlay } from '../../test/zIndexLayers';
import type { CampaignView } from '../../lib/api';

const campaign = {
  run: {
    id: 'campaign-1',
    allowed_agents: ['Codex'],
    validations: [],
  },
  candidates: [],
  principal_attention: {},
} as unknown as CampaignView;

describe('TaskLaunchDialog', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex] });
    mocks.profiles.mockResolvedValue([]);
    mocks.createCampaign.mockResolvedValue(campaign);
    mocks.launch.mockResolvedValue({ execution: { id: 'exec-1' } });
    mocks.catalog.mockResolvedValue({ targets: [] });
    mocks.workers.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: false });
    mocks.rustRoots.mockResolvedValue([]);
  });

  const renderDialog = (overrides: Partial<React.ComponentProps<typeof TaskLaunchDialog>> = {}) => {
    const props: React.ComponentProps<typeof TaskLaunchDialog> = {
      open: true,
      discussionId: 'disc-1',
      projectId: 'project-1',
      taskReference: 'KT-323',
      defaultAgent: 'Codex',
      defaultBranch: 'main',
      workspaces: [],
      campaign: null,
      onClose: vi.fn(),
      onLaunched: vi.fn(),
      ...overrides,
    };
    const { rerender } = render(<TaskLaunchDialog {...props} />);
    return {
      ...props,
      refreshCampaign: (updated: CampaignView) => rerender(<TaskLaunchDialog {...props} campaign={updated} />),
      /** The parent's next render: callers pass their callbacks inline. */
      rerenderParent: (onClose: () => void) => rerender(<TaskLaunchDialog {...props} onClose={onClose} />),
    };
  };

  it('says so, and guesses no branch, when another project\'s default branch cannot be read (KT-2354)', async () => {
    mocks.gitBranches.mockRejectedValue(new Error('not a git repository'));
    renderDialog({ projectId: 'proj-b', projectName: 'docs-sdk', defaultBranch: null });

    expect(await screen.findByTestId('launch-branch-unknown')).toHaveTextContent('orch.config.branchUnknown');
    expect(screen.getByTestId('launch-target-branch')).toHaveValue('');
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeDisabled();
    fireEvent.change(screen.getByTestId('launch-target-branch'), { target: { value: 'develop' } });
    expect(screen.queryByTestId('launch-branch-unknown')).toBeNull();
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeEnabled();
  });

  it('says so too when the project names no default branch', async () => {
    mocks.gitBranches.mockResolvedValue({ current_branch: '', default_branch: '', branches: [] });
    renderDialog({ projectId: 'proj-b', projectName: 'docs-sdk', defaultBranch: null });

    expect(await screen.findByTestId('launch-branch-unknown')).toHaveTextContent('orch.config.branchUnknown');
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeDisabled();
  });

  it('explains a room-wide CLI limit for this task and retries the saved campaign', async () => {
    const props = renderDialog();
    const launch = screen.getByRole('button', { name: 'orch.launch' });
    await waitFor(() => expect(launch).toBeEnabled());
    mocks.launch.mockRejectedValueOnce(new Error('requested task is not launchable under the campaign policy'));
    mocks.campaign.mockResolvedValueOnce({
      ...campaign,
      run: { ...campaign.run, max_cli_concurrent_executions: 1 },
      candidates: [
        { task: { reference: 'KT-1' }, launchable: true, reasons: [] },
        { task: { reference: 'KT-323' }, launchable: false, reasons: [{ code: 'cli_concurrency_limit' }] },
      ],
    });
    fireEvent.click(launch);
    expect(await screen.findByRole('alert')).toHaveTextContent('orch.config.cliLimit');
    expect(mocks.campaign).toHaveBeenCalledWith('campaign-1');
    // The discussion plan polls every five seconds, including while the form is open.
    props.refreshCampaign(campaign);
    expect(screen.getByRole('alert')).toHaveTextContent('orch.config.cliLimit');
    expect(screen.getByTestId('launch-target-branch')).toBeDisabled();
    fireEvent.click(launch);
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalledTimes(1));
    expect(mocks.createCampaign).toHaveBeenCalledTimes(1);
    expect(mocks.launch).toHaveBeenCalledTimes(2);
  });

  it('lets a manual launch try cleanup and keeps a refusal visible without announcing success', async () => {
    const worker = workerRow({ kind: 'agent', agent_type: 'ClaudeCode' });
    const detail = 'Over the worktree limit. Run git worktree list to inspect the remaining checkouts.';
    mocks.workerCatalogue.mockResolvedValue({ workers: [{
      ...worker, available: false, reasons: [{ code: 'claude_sandbox_catalogue_unsafe', detail }],
    }] });
    const refused = 'git_worktree_count=65. review (not created by Kronn). Run git worktree list.';
    mocks.launch.mockRejectedValueOnce(new ApiRequestError(refused, 'validation', { error: refused }));
    const props = renderDialog({ defaultAgent: 'ClaudeCode' });
    expect(await screen.findByText(detail)).toBeVisible();
    const launch = screen.getByRole('button', { name: 'orch.launch' });
    expect(launch).toBeEnabled();
    fireEvent.click(launch);
    expect(await screen.findByRole('alert')).toHaveTextContent(refused);
    expect(props.onLaunched).not.toHaveBeenCalled();
    expect(mocks.launch).toHaveBeenCalledOnce();
  });

  it('keeps an unreadable catalogue blocked', async () => {
    const worker = workerRow({ kind: 'agent', agent_type: 'ClaudeCode' });
    const detail = 'Repository unavailable';
    mocks.workerCatalogue.mockResolvedValue({ workers: [{
      ...worker, available: false, reasons: [{ code: 'claude_sandbox_catalogue_unreadable', detail }],
    }] });
    renderDialog({ defaultAgent: 'ClaudeCode' });
    expect(await screen.findByText(detail)).toBeVisible();
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeDisabled();
    expect(mocks.launch).not.toHaveBeenCalled();
  });

  it('creates one campaign and launches once even after a double click', async () => {
    const props = renderDialog();
    await waitFor(() => expect(screen.getByRole('button', { name: 'orch.launch' })).toBeEnabled());

    const launch = screen.getByRole('button', { name: 'orch.launch' });
    fireEvent.click(launch);
    fireEvent.click(launch);

    await waitFor(() => expect(props.onLaunched).toHaveBeenCalledWith('exec-1', campaign));
    expect(mocks.createCampaign).toHaveBeenCalledTimes(1);
    expect(mocks.createCampaign).toHaveBeenCalledWith(expect.objectContaining({
      discussion_id: 'disc-1',
      target_branch: 'main',
      integration_strategy: 'two_phase_ff_only',
      require_launchable_target: true,
      allowed_agents: ['Codex'],
    }));
    expect(mocks.launch).toHaveBeenCalledTimes(1);
    expect(mocks.launch).toHaveBeenCalledWith('campaign-1', 'KT-323', expect.objectContaining({
      worker: expect.objectContaining({ target: expect.objectContaining({ agent_type: 'Codex' }) }),
    }));
  });

  it('searches the saved catalogue controls and clears an old model only after an explicit target change', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama, openCode] });
    mocks.catalog.mockResolvedValue({ targets: [{
      runtime_target_id: 'agent:ollama', agent_type: 'Ollama', stale: false, live_refresh_ok: true,
      models: [{ id: 'open-model', runtime_target_id: 'agent:ollama', agent_type: 'Ollama',
        model_id: 'open-model', display_name: 'Open model', tier_assignment: null, provenance: 'live',
        availability: 'available', capabilities: ['chat'], reasoning_modes: [], manual_origin: false,
        first_seen_at: '2026-09-09T00:00:00Z', last_checked_at: '2026-09-09T00:00:00Z',
        created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z' }],
    }] });
    const props = renderDialog();
    await waitFor(() => expect(screen.getByRole('button', { name: 'orch.launch' })).toBeEnabled());

    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    fireEvent.focus(model);
    fireEvent.change(model, { target: { value: 'legacy-override' } });
    fireEvent.keyDown(model, { key: 'Enter' });
    expect(model).toHaveValue('⚠ legacy-override');

    fireEvent.click(screen.getByRole('button', { name: 'orch.config.agent' }));
    const search = screen.getByRole('searchbox', { name: 'agentPicker.search' });
    fireEvent.change(search, { target: { value: 'ollama' } });
    fireEvent.click(screen.getByRole('menuitem', { name: 'Ollama' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'orch.config.agent' })).toHaveTextContent('Ollama'));
    expect(screen.getByRole('combobox', { name: 'wiz.model' })).toHaveValue('');

    fireEvent.focus(screen.getByRole('combobox', { name: 'wiz.model' }));
    fireEvent.change(screen.getByRole('combobox', { name: 'wiz.model' }), { target: { value: 'Open' } });
    fireEvent.click(screen.getByRole('option', { name: 'Open model' }));
    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));

    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenCalledWith(expect.objectContaining({
      allowed_agents: expect.arrayContaining(['Ollama']),
      default_worker: expect.objectContaining({
        target: expect.objectContaining({
          kind: 'discussion_agent', agent_type: 'Ollama', cli_session_id: null,
        }),
        model: 'open-model',
      }),
    }));
    expect(mocks.launch).toHaveBeenCalledWith('campaign-1', 'KT-323', expect.objectContaining({
      worker: expect.objectContaining({
        target: expect.objectContaining({
          kind: 'discussion_agent', agent_type: 'Ollama', cli_session_id: null,
        }),
      }),
    }));
  });

  it('distinguishes an installed ACP from a joined session and never auto-picks a peer', async () => {
    const peer = (id: number) => workerRow({ kind: 'cli', agent_type: 'OpenCode', cli_session_id: id });
    mocks.workerCatalogue.mockResolvedValueOnce({ workers: [codex, ollama, openCode] })
      .mockResolvedValue({ workers: [codex, ollama, openCode, peer(7), peer(8)] });
    renderDialog({ defaultAgent: 'OpenCode' });
    expect(await screen.findByText('orch.config.joinCli')).toBeInTheDocument();
    expect(mocks.workerCatalogue).toHaveBeenCalledWith('disc-1', 'project-1');
    const launch = screen.getByRole('button', { name: 'orch.launch' });
    expect(launch).toBeDisabled();
    expect(screen.queryByRole('checkbox', { name: 'OpenCode' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'orch.config.refreshWorkers' }));
    const picker = await screen.findByRole('combobox', { name: 'orch.config.session' });
    expect(launch).toBeDisabled();
    fireEvent.change(picker, { target: { value: '8' } });
    expect(screen.queryByRole('combobox', { name: 'wiz.model' })).toBeNull();
    fireEvent.click(launch);
    await waitFor(() => expect(mocks.launch).toHaveBeenCalledWith('campaign-1', 'KT-323', expect.objectContaining({
      worker: { target: peer(8).worker, model: null, profile_id: null },
    })));
  });

  it('does not silently replace a departed CLI with a native worker or another session', async () => {
    const target = { kind: 'cli' as const, agent_type: 'Codex' as const, cli_session_id: 7 };
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, workerRow({ ...target, cli_session_id: 9 })] });
    renderDialog({ campaign: { ...campaign, run: { ...campaign.run, target_branch: 'main', default_worker: { target } } } });
    expect(await screen.findByText('orch.config.sessionGone')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeDisabled();
    expect(mocks.launch).not.toHaveBeenCalled();
  });

  it('lets the user replace a refused default model without offering it as a fallback', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, {
      ...ollama, available: false, reasons: [{ code: 'model_unavailable', detail: 'default unavailable' }],
    }] });
    renderDialog({ defaultAgent: 'Ollama' });
    expect(await screen.findByText('orch.config.chooseModel')).toBeInTheDocument();
    const launch = screen.getByRole('button', { name: 'orch.launch' });
    expect(launch).toBeDisabled();
    expect(screen.queryByRole('checkbox', { name: 'Ollama' })).toBeNull();
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    fireEvent.focus(model);
    fireEvent.change(model, { target: { value: 'another-model' } });
    fireEvent.keyDown(model, { key: 'Enter' });
    expect(launch).toBeEnabled();
  });

  // KT-2508 — a historical seed Ollama does not have: the default is to replace, never offered.
  const ollamaCatalogue = (...models: Array<{ id: string; tier: 'default' | null; available: boolean }>) => ({
    targets: [{
      runtime_target_id: 'agent:ollama', agent_type: 'Ollama', stale: false, live_refresh_ok: true,
      models: models.map(({ id, tier, available }) => ({
        id, model_id: id, display_name: id, runtime_target_id: 'agent:ollama', agent_type: 'Ollama',
        tier_assignment: tier, provenance: available ? 'live' : 'migrated',
        availability: available ? 'available' : 'unavailable', capabilities: ['chat'], reasoning_modes: [],
        manual_origin: false, first_seen_at: '2026-09-09T00:00:00Z', last_checked_at: '2026-09-09T00:00:00Z',
        created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z',
      })),
    }],
  });

  it('marks an absent Default-tier model to replace and waits for an explicit model', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama] });
    mocks.catalog.mockResolvedValue(ollamaCatalogue(
      { id: 'qwen3:8b', tier: 'default', available: false },
      { id: 'installed-model', tier: null, available: true },
    ));
    const props = renderDialog({ defaultAgent: 'Ollama' });
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    await waitFor(() => expect(model).toHaveAttribute('placeholder', 'qwen3:8b — modelCatalog.unavailable'));
    expect(await screen.findByText('orch.config.chooseModel')).toBeInTheDocument();
    const launch = screen.getByRole('button', { name: 'orch.launch' });
    expect(launch).toBeDisabled();

    fireEvent.focus(model);
    fireEvent.change(model, { target: { value: 'installed' } });
    fireEvent.click(screen.getByRole('option', { name: 'installed-model' }));
    expect(launch).toBeEnabled();
    fireEvent.click(launch);
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.launch).toHaveBeenCalledWith('campaign-1', 'KT-323', expect.objectContaining({
      worker: expect.objectContaining({ model: 'installed-model' }),
    }));
  });

  // KT-2508 — a fresh install: nothing refreshed the Ollama catalogue yet, its seeded default still reads as listed.
  it('refreshes a never-refreshed Ollama catalogue on opening and marks a default Ollama lacks', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama] });
    const seeded = ollamaCatalogue({ id: 'qwen3:8b', tier: 'default', available: true });
    seeded.targets[0] = { ...seeded.targets[0], stale: true, live_refresh_ok: false };
    mocks.catalog.mockResolvedValue(seeded);
    mocks.refreshCatalog.mockResolvedValue(ollamaCatalogue(
      { id: 'qwen3:8b', tier: 'default', available: false },
      { id: 'installed-model', tier: null, available: true },
    ).targets[0]);
    renderDialog({ defaultAgent: 'Ollama' });
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    await waitFor(() => expect(model).toHaveAttribute('placeholder', 'qwen3:8b — modelCatalog.unavailable'));
    expect(mocks.refreshCatalog).toHaveBeenCalledWith({ runtime_target_id: 'agent:ollama', agent_type: 'Ollama', force: false });
    expect(await screen.findByText('orch.config.chooseModel')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeDisabled();
  });

  // KT-2328 — an agent neither installed nor reachable over HTTP: the reason in the interface language.
  it('words a worker with no runtime itself, never the server\'s English detail', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, {
      ...workerRow({ kind: 'agent', agent_type: 'ClaudeCode' }, false),
      reasons: [{ code: 'not_configured', detail: 'No runnable host runtime or configured HTTP transport is available.' }],
    }] });
    renderDialog({ defaultAgent: 'ClaudeCode' });
    expect(await screen.findByText('orch.workerReason.notConfigured')).toBeInTheDocument();
    expect(screen.queryByText(/No runnable host runtime/)).toBeNull();
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeDisabled();
  });

  it('defaults an Ollama worker to the Ollama room\'s own model and launches that model', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama] });
    mocks.catalog.mockResolvedValue(ollamaCatalogue(
      { id: 'qwen3:8b', tier: 'default', available: false },
      { id: 'room-model', tier: null, available: true },
    ));
    const props = renderDialog({ defaultAgent: 'Ollama', room: { agent: 'Ollama', model: 'room-model', connection_id: null } });
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    await waitFor(() => expect(model).toHaveAttribute('placeholder', 'room-model'));
    const launch = screen.getByRole('button', { name: 'orch.launch' });
    await waitFor(() => expect(launch).toBeEnabled());
    expect(screen.queryByText('orch.config.chooseModel')).toBeNull();

    fireEvent.click(launch);
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenCalledWith(expect.objectContaining({
      default_worker: expect.objectContaining({ model: 'room-model' }),
    }));
    expect(mocks.launch).toHaveBeenCalledWith('campaign-1', 'KT-323', expect.objectContaining({
      worker: expect.objectContaining({ model: 'room-model' }),
    }));
  });

  it('keeps the form locked on a catalogue failure and retries in the same discussion', async () => {
    mocks.workerCatalogue.mockRejectedValueOnce(new Error('offline'));
    renderDialog();
    const retry = await screen.findByRole('button', { name: 'orch.config.refreshWorkers' });
    expect(screen.getByRole('button', { name: 'orch.launch' })).toBeDisabled();
    fireEvent.click(retry);
    await waitFor(() => expect(screen.getByRole('button', { name: 'orch.launch' })).toBeEnabled());
    expect(mocks.workerCatalogue).toHaveBeenLastCalledWith('disc-1', 'project-1');
  });

  it('explains a long ownership refusal and lets the user correct the branch in place', async () => {
    const reason = 'integration_target_owner_checkout: main at /tmp/test-project/' + 'a'.repeat(220);
    mocks.createCampaign.mockRejectedValueOnce(new ApiRequestError(reason, 'validation', { error: reason }));
    renderDialog();
    const launch = screen.getByRole('button', { name: 'orch.launch' });
    await waitFor(() => expect(launch).toBeEnabled());
    fireEvent.click(launch);
    expect(await screen.findByRole('alert')).toHaveTextContent('orch.resolution.integration_branch');
    expect(mocks.launch).not.toHaveBeenCalled();
    fireEvent.change(screen.getByTestId('launch-target-branch'), { target: { value: 'integration' } });
    fireEvent.click(launch);
    await waitFor(() => expect(mocks.launch).toHaveBeenCalledTimes(1));
    expect(mocks.createCampaign).toHaveBeenLastCalledWith(expect.objectContaining({ target_branch: 'integration' }));
  });

  // KT-1564 — a provider fallback on quota is its own opt-in, never implied by
  // the allowed agents; with no alternative to fall back to it cannot be set.
  it('keeps the quota fallback off and unavailable while no other agent is allowed', async () => {
    const props = renderDialog();
    await waitFor(() => expect(screen.getByRole('button', { name: 'orch.launch' })).toBeEnabled());
    const toggle = screen.getByRole('checkbox', { name: 'orch.config.quotaFallback' });
    expect(toggle).not.toBeChecked();
    expect(toggle).toBeDisabled();

    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenLastCalledWith(
      expect.objectContaining({ quota_fallback: false }),
    );
  });

  it('sends quota_fallback: true once another agent is allowed and the toggle is turned on', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama, openCode] });
    const props = renderDialog();
    const toggle = await screen.findByRole('checkbox', { name: 'orch.config.quotaFallback' });
    expect(toggle).toBeDisabled();

    // Allowing Ollama gives the fallback somewhere to go: only then can it be set.
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Ollama' }));
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);
    expect(toggle).toBeChecked();

    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenLastCalledWith(expect.objectContaining({
      quota_fallback: true,
      allowed_agents: expect.arrayContaining(['Codex', 'Ollama']),
    }));
  });

  // KT-2328 — the allowed agents showed their internal id (« GeminiCli »), not their name.
  it('names each allowed agent the way the rest of the interface does', async () => {
    const gemini = workerRow({ kind: 'agent', agent_type: 'GeminiCli' });
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, gemini] });
    renderDialog();
    expect(await screen.findByRole('checkbox', { name: 'Gemini CLI' })).toBeInTheDocument();
    expect(screen.queryByText('GeminiCli')).toBeNull();
  });

  // KT-1345 — the review-round limit starts from Settings > Workers.
  it('pre-fills the review rounds from Settings > Workers and still lets the run override it', async () => {
    mocks.workers.mockResolvedValue({ default_max_review_rounds: 9, review_rounds_unlimited: false });
    const props = renderDialog();
    const rounds = screen.getByTestId('launch-review-rounds');
    await waitFor(() => expect(rounds).toHaveValue(9));
    expect(screen.queryByTestId('launch-review-warning')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenLastCalledWith(expect.objectContaining({ max_review_rounds: 9 }));

    fireEvent.change(rounds, { target: { value: '2' } });
    expect(rounds).toHaveValue(2);
  });

  // KT-1636 — fmt + clippy + targeted lib tests by default; the full suite is the PR's CI's.
  it('names the default gates and flags a full-suite validation as CI-owned', async () => {
    mocks.rustRoots.mockResolvedValue(['.']);
    renderDialog();
    await waitFor(() => expect(screen.getByTestId('launch-validations-default')).toHaveTextContent(/^orch\.config\.validationsDefaultCargo$/));
    expect(screen.queryByTestId('launch-full-suite-warning')).not.toBeInTheDocument();
    const field = screen.getByPlaceholderText('orch.config.validationsHint');
    fireEvent.change(field, { target: { value: 'cargo fmt --check\ncargo test --lib orchestration' } });
    expect(screen.queryByTestId('launch-full-suite-warning')).not.toBeInTheDocument();
    fireEvent.change(field, { target: { value: 'cargo fmt --check\ncargo test' } });
    expect(screen.getByTestId('launch-full-suite-warning')).toHaveTextContent('orch.config.validationsFullSuite');
  });

  // KT-2452 — the brief names the cargo gate only for a Cargo project.
  it('names no stack in the default validations of a project without Rust', async () => {
    renderDialog({ projectId: 'node-app' });
    await waitFor(() => expect(mocks.rustRoots).toHaveBeenCalledWith('node-app'));
    const hint = await screen.findByTestId('launch-validations-default');
    expect(hint).toHaveTextContent(/^orch\.config\.validationsDefaultGeneric$/);
    expect(screen.getByRole('textbox', { name: 'orch.config.validations' })).not.toHaveAttribute('placeholder');
  });

  it('shows no text while the project is read, then the cargo gate and example for a Cargo root', async () => {
    let answer: (roots: string[]) => void = () => {};
    mocks.rustRoots.mockReturnValue(new Promise<string[]>(resolve => { answer = resolve; }));
    renderDialog();
    await waitFor(() => expect(mocks.rustRoots).toHaveBeenCalled());
    expect(screen.queryByTestId('launch-validations-default')).toBeNull();

    await act(async () => answer(['backend']));
    expect(screen.getByTestId('launch-validations-default')).toHaveTextContent(/^orch\.config\.validationsDefaultCargo$/);
    expect(screen.getByRole('textbox', { name: 'orch.config.validations' })).toHaveAttribute('placeholder', 'orch.config.validationsHint');
  });

  it('names no stack when the project cannot be read', async () => {
    mocks.rustRoots.mockRejectedValue(new Error('Project not found'));
    renderDialog();
    expect(await screen.findByTestId('launch-validations-default')).toHaveTextContent(/^orch\.config\.validationsDefaultGeneric$/);
  });

  it('sends the per-run override instead of the default', async () => {
    mocks.workers.mockResolvedValue({ default_max_review_rounds: 9, review_rounds_unlimited: false });
    const props = renderDialog();
    const rounds = screen.getByTestId('launch-review-rounds');
    await waitFor(() => expect(rounds).toHaveValue(9));
    fireEvent.change(rounds, { target: { value: '2' } });
    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenLastCalledWith(expect.objectContaining({ max_review_rounds: 2 }));
  });

  it('opens unlimited with the token-burn warning when that is the Workers default', async () => {
    mocks.workers.mockResolvedValue({ default_max_review_rounds: 5, review_rounds_unlimited: true });
    const props = renderDialog();
    expect(await screen.findByTestId('launch-review-warning')).toHaveTextContent('config.workers.unlimitedWarning');
    expect(screen.getByTestId('launch-review-unlimited')).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenLastCalledWith(expect.objectContaining({ max_review_rounds: 'unlimited' }));
  });

  it('does not let a late Workers default overwrite what the user already typed', async () => {
    let resolveWorkers: (value: unknown) => void = () => {};
    mocks.workers.mockReturnValue(new Promise(resolve => { resolveWorkers = resolve; }));
    renderDialog();
    const rounds = screen.getByTestId('launch-review-rounds');
    fireEvent.change(rounds, { target: { value: '4' } });
    resolveWorkers({ default_max_review_rounds: 9, review_rounds_unlimited: false });
    await waitFor(() => expect(mocks.workers).toHaveBeenCalled());
    await Promise.resolve();
    expect(rounds).toHaveValue(4);
  });

  it('leaves the limit out while the Workers default is still loading, so the server applies it', async () => {
    mocks.workers.mockReturnValue(new Promise(() => {}));
    const props = renderDialog();
    await waitFor(() => expect(screen.getByRole('button', { name: 'orch.launch' })).toBeEnabled());
    expect(screen.getByTestId('launch-review-rounds')).toHaveValue(null);
    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign.mock.calls[0][0]).not.toHaveProperty('max_review_rounds');
  });

  it('never substitutes a built-in figure when the Workers default cannot be read', async () => {
    mocks.workers.mockRejectedValue(new Error('boom'));
    const props = renderDialog();
    expect(await screen.findByTestId('launch-review-unavailable')).toHaveTextContent(
      'orch.config.reviewRoundsUnavailable',
    );
    expect(screen.getByTestId('launch-review-rounds')).toHaveValue(null);
    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign.mock.calls[0][0]).not.toHaveProperty('max_review_rounds');
  });

  it('still sends what the human typed when the Workers default could not be read', async () => {
    mocks.workers.mockRejectedValue(new Error('boom'));
    const props = renderDialog();
    await screen.findByTestId('launch-review-unavailable');
    fireEvent.change(screen.getByTestId('launch-review-rounds'), { target: { value: '7' } });
    expect(screen.queryByTestId('launch-review-unavailable')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.createCampaign).toHaveBeenLastCalledWith(expect.objectContaining({ max_review_rounds: 7 }));
  });

  it('closes with Escape without starting work', () => {
    const props = renderDialog();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(props.onClose).toHaveBeenCalledTimes(1);
    expect(mocks.launch).not.toHaveBeenCalled();
  });

  // KT-2452 — the plan panel passes `onClose` inline and re-renders while the form is open.
  it('keeps the focus and the open model list when the parent re-renders', async () => {
    const props = renderDialog();
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    act(() => model.focus());
    expect(model).toHaveAttribute('aria-expanded', 'true');

    const latestClose = vi.fn();
    props.rerenderParent(latestClose);
    expect(document.activeElement).toBe(model);
    expect(model).toHaveAttribute('aria-expanded', 'true');

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(latestClose).toHaveBeenCalledTimes(1);
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it('keeps the dialog open when Escape closes the model picker, then closes and restores focus outside a picker', async () => {
    const trigger = document.createElement('button');
    document.body.appendChild(trigger);
    trigger.focus();
    const props = renderDialog();
    const model = screen.getByRole('combobox', { name: 'wiz.model' });

    fireEvent.focus(model);
    fireEvent.keyDown(model, { key: 'Escape' });
    expect(props.onClose).not.toHaveBeenCalled();
    expect(mocks.launch).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(props.onClose).toHaveBeenCalledTimes(1);
    cleanup();
    expect(document.activeElement).toBe(trigger);
    trigger.remove();
  });

  it('keeps the dialog open when Escape closes the agent picker portal and restores focus to its trigger', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama, openCode] });
    const props = renderDialog();
    const agent = await screen.findByRole('button', { name: 'orch.config.agent' });
    fireEvent.click(agent);
    const search = screen.getByRole('searchbox', { name: 'agentPicker.search' });
    fireEvent.keyDown(search, { key: 'Escape' });

    await waitFor(() => expect(screen.queryByRole('searchbox', { name: 'agentPicker.search' })).not.toBeInTheDocument());
    expect(props.onClose).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(agent);
    expect(mocks.launch).not.toHaveBeenCalled();
  });

  // KT-1701 — the picker popover is portaled to <body>; it must outrank the dialog backdrop.
  it('opens the agent picker above the launch dialog backdrop', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama, openCode] });
    renderDialog();
    const trigger = await screen.findByRole('button', { name: 'orch.config.agent' });
    fireEvent.click(trigger);

    const popover = document.querySelector('.kr-agent-switch-popover')!;
    expect(popover).not.toBeNull();
    expectPopoverAboveOverlay(trigger, popover, 'orch-launch-backdrop');
  });

  it('does not nest catalogue picker labels', () => {
    renderDialog();
    const dialog = screen.getByRole('dialog');
    expect(dialog.querySelector('label label')).toBeNull();
    expect(screen.getByText('Codex')).toBeInTheDocument();
    expect(screen.getByRole('combobox', { name: 'wiz.model' })).toBeInTheDocument();
  });

  it('shows a known unavailable model as non-selectable', async () => {
    mocks.catalog.mockResolvedValue({ targets: [{
      runtime_target_id: 'agent:codex', agent_type: 'Codex', stale: false, live_refresh_ok: true,
      models: [{ id: 'offline-model', runtime_target_id: 'agent:codex', agent_type: 'Codex',
        model_id: 'offline-model', display_name: 'Offline model', tier_assignment: null, provenance: 'live',
        availability: 'unavailable', capabilities: ['chat'], reasoning_modes: [], manual_origin: false,
        first_seen_at: '2026-09-09T00:00:00Z', last_checked_at: '2026-09-09T00:00:00Z',
        created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z' }],
    }] });
    renderDialog();
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    fireEvent.focus(model);
    expect(await screen.findByRole('option', { name: '❌ Offline model — modelCatalog.unavailable' })).toBeDisabled();
  });

  it('keeps and submits a historical model override when the saved catalogue is unavailable', async () => {
    mocks.catalog.mockRejectedValue(new Error('catalogue unavailable'));
    const historicalCampaign = {
      ...campaign,
      run: {
        ...campaign.run,
        default_worker: {
          target: { kind: 'agent', agent_type: 'Codex', cli_session_id: null, tier: null },
          model: 'historical-override', profile_id: null,
        },
      },
    } as CampaignView;
    const props = renderDialog({ campaign: historicalCampaign });
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('modelCatalog.loadError'));
    expect(model).toHaveValue('⚠ historical-override');

    fireEvent.click(screen.getByRole('button', { name: 'orch.launch' }));
    await waitFor(() => expect(props.onLaunched).toHaveBeenCalled());
    expect(mocks.catalog).toHaveBeenCalledTimes(1);
    expect(mocks.createCampaign).not.toHaveBeenCalled();
    expect(mocks.launch).toHaveBeenCalledWith('campaign-1', 'KT-323', expect.objectContaining({
      worker: expect.objectContaining({ model: 'historical-override' }),
    }));
  });

  it('does not offer agents outside a locked campaign policy', async () => {
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama, openCode] });
    renderDialog({ campaign });
    await waitFor(() => expect(screen.getByRole('button', { name: 'orch.launch' })).toBeEnabled());
    expect(screen.queryByRole('button', { name: 'orch.config.agent' })).not.toBeInTheDocument();
    expect(screen.queryByText('Ollama')).not.toBeInTheDocument();
  });

  // A built-in profile reads in the UI language, as everywhere else (KT-2328).
  it('names a built-in profile in the UI language, a custom one as written', async () => {
    mocks.profiles.mockResolvedValue([
      { id: 'qa-engineer', name: 'QA Engineer', role: 'Tests', is_builtin: true },
      { id: 'custom-1', name: 'Relecteur maison', role: '', is_builtin: false },
    ]);
    renderDialog();
    const select = await screen.findByRole('combobox', { name: 'orch.config.profile' });
    await waitFor(() => expect(select.querySelectorAll('option')).toHaveLength(3));
    expect([...select.querySelectorAll('option')].map(option => option.textContent))
      .toEqual(['orch.config.noProfile', 'builtin.profile.qa-engineer.name', 'Relecteur maison']);
  });

  it('maps runtime failures to an actionable recovery instead of raw prose', () => {
    expect(orchestrationResolution('integration_target_owner_checkout: main at /tmp/test-project')).toBe('integration_branch');
    expect(orchestrationResolution('Fast-forward conflict')).toBe('resolve_git');
    expect(orchestrationResolution('Validation command failed')).toBe('fix_tests');
    expect(orchestrationResolution('Provider quota expired')).toBe('reassign_agent');
    expect(orchestrationResolution('Workspace is missing')).toBe('restore_workspace');
    expect(orchestrationResolution('Unexpected response')).toBe('retry');
  });
});
