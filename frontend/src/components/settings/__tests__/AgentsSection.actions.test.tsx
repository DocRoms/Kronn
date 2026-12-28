// AgentsSection — agent lifecycle + access-control action coverage.
//
// The default-tier / default-summary dropdown surface is already pinned by
// AgentsSection.defaultTier.test.tsx. This file targets the previously
// UNCOVERED per-agent handlers in the agent grid :
//
//   - install (handleInstallAgent) : agentsApi.install + refetch, error toast
//   - install re-entry guard (installingRef) blocks a double-click
//   - uninstall : confirm gate, agentsApi.uninstall + detect, failure toast
//   - enable/disable toggle : agentsApi.toggle + refetch, error toast
//   - access (KT-2103): read-only level line, native « Activé » switch
//   - conditional rendering of Install vs toggle/uninstall per install status
//   - disabled state while an install/uninstall is in flight
//
// Conventions mirror AgentsSection.defaultTier.test.tsx (buildApiMock +
// vi.hoisted mock fns + the inline `t` echo helper). No real person names.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup, act, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { buildApiMock } from '../../../test/apiMock';
import { acceptConfirm, dismissConfirm } from '../../../test/confirmDialog';
import type { AgentDetection, AgentsConfig, AgentType } from '../../../types/generated';

const {
  getServerConfigMock,
  installMock,
  uninstallMock,
  toggleMock,
  detectMock,
  versionCheckMock,
  setAgentAccessMock,
  effectiveAccessMock,
  setAgentMentionColorMock,
  setAgentConcurrencyMock,
  setAgentFallbackMock,
  getAgentFallbackMock,
  clearAgentCooldownMock,
  setAgentToolsMock,
  usageGetMock,
  getModelTiersMock,
  quotaStatesMock,
  rearmQuotaMock,
  catalogListMock,
  trustInstanceMock,
} = vi.hoisted(() => ({
  getServerConfigMock: vi.fn(),
  installMock: vi.fn(),
  uninstallMock: vi.fn(),
  toggleMock: vi.fn(),
  detectMock: vi.fn(),
  versionCheckMock: vi.fn(),
  setAgentAccessMock: vi.fn(),
  effectiveAccessMock: vi.fn(),
  setAgentMentionColorMock: vi.fn(),
  setAgentConcurrencyMock: vi.fn(),
  setAgentFallbackMock: vi.fn(),
  getAgentFallbackMock: vi.fn(),
  clearAgentCooldownMock: vi.fn(),
  setAgentToolsMock: vi.fn(),
  usageGetMock: vi.fn(),
  getModelTiersMock: vi.fn(),
  quotaStatesMock: vi.fn(),
  rearmQuotaMock: vi.fn(),
  catalogListMock: vi.fn(),
  trustInstanceMock: vi.fn(),
}));

vi.mock('../../../lib/api', () => buildApiMock({
  modelCatalogApi: { list: catalogListMock as never },
  config: {
    getServerConfig: getServerConfigMock as never,
    setAgentAccess: setAgentAccessMock as never,
    getAgentAccessEffective: effectiveAccessMock as never,
    setAgentMentionColor: setAgentMentionColorMock as never,
    setAgentConcurrency: setAgentConcurrencyMock as never,
    setAgentFallback: setAgentFallbackMock as never,
    getAgentFallback: getAgentFallbackMock as never,
    clearAgentCooldown: clearAgentCooldownMock as never,
    setAgentTools: setAgentToolsMock as never,
    getModelTiers: getModelTiersMock as never,
  },
  agents: {
    install: installMock as never,
    uninstall: uninstallMock as never,
    toggle: toggleMock as never,
    detect: detectMock as never,
    versionCheck: versionCheckMock as never,
    quotaStates: quotaStatesMock as never,
    rearmQuota: rearmQuotaMock as never,
  },
  usage: {
    get: usageGetMock as never,
  },
  trust: {
    instance: trustInstanceMock as never,
  },
}));

import { AgentsSection } from '../AgentsSection';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../../lib/strongConfirm';
import { chooseCardMenuItem, openCardMenuItem } from '../../../test/cardMenu';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

// Minimal AgentDetection factory — all flags off by default, overridable.
function makeAgent(over: Partial<AgentDetection> & { agent_type: AgentType; name: string }): AgentDetection {
  return {
    installed: false,
    enabled: false,
    path: null,
    version: null,
    latest_version: null,
    origin: 'host',
    install_command: 'npm i -g some-cli',
    host_managed: false,
    host_label: null,
    runtime_available: false,
    rtk_available: false,
    rtk_hook_configured: false,
    ...over,
  };
}

type Props = Parameters<typeof AgentsSection>[0];

function renderSection(over: Partial<Props> = {}) {
  const refetchAgents = vi.fn();
  const refetchAgentAccess = vi.fn();
  const toastFn = vi.fn();
  const result = render(
    <AgentsSection
      agents={[]}
      agentAccess={null}
      configLanguage="fr"
      refetchAgents={refetchAgents}
      refetchAgentAccess={refetchAgentAccess}
      toast={toastFn}
      t={t}
      {...over}
    />,
  );
  return { refetchAgents, refetchAgentAccess, toastFn, ...result };
}

/// KT-586 — an agent's access switch, API keys and model tiers live behind a
/// "Configurer" fold now, so a test that reaches for them opens it first. This
/// is the click a user makes, not a test-only escape hatch.
function openAgentConfig(agentType: string) {
  fireEvent.click(screen.getByTestId(`agent-configure-${agentType}`));
}

beforeEach(() => {
  getServerConfigMock.mockReset();
  getServerConfigMock.mockResolvedValue({
    default_model_tier: 'default',
    default_summary_strategy: 'Off',
    host: 'localhost', port: 3140,
  });
  installMock.mockReset();
  installMock.mockResolvedValue(undefined);
  uninstallMock.mockReset();
  uninstallMock.mockResolvedValue(undefined);
  toggleMock.mockReset();
  toggleMock.mockResolvedValue(undefined);
  detectMock.mockReset();
  detectMock.mockResolvedValue([]);
  versionCheckMock.mockReset().mockResolvedValue([]);
  setAgentConcurrencyMock.mockReset();
  setAgentConcurrencyMock.mockResolvedValue(undefined);
  setAgentToolsMock.mockReset();
  setAgentToolsMock.mockResolvedValue(undefined);
  setAgentAccessMock.mockReset();
  setAgentAccessMock.mockResolvedValue(undefined);
  effectiveAccessMock.mockReset();
  effectiveAccessMock.mockResolvedValue([]);
  trustInstanceMock.mockReset();
  setAgentMentionColorMock.mockReset();
  setAgentMentionColorMock.mockResolvedValue(undefined);
  usageGetMock.mockReset();
  usageGetMock.mockResolvedValue({
    period_kind: 'monthly',
    rows: [],
    totals: {
      input_tokens: 0, output_tokens: 0,
      cache_creation_tokens: 0, cache_read_tokens: 0,
      total_tokens: 0, total_cost: 0,
    },
    agents_detected: [],
  });
  const emptyTier = { economy: null, default: null, reasoning: null };
  getModelTiersMock.mockReset();
  getModelTiersMock.mockResolvedValue({
    claude_code: { economy: 'haiku', default: 'sonnet', reasoning: 'opus' },
    codex: { ...emptyTier },
    open_code: { ...emptyTier },
    gemini_cli: { ...emptyTier },
    kiro: { ...emptyTier },
    vibe: { ...emptyTier },
    copilot_cli: { ...emptyTier },
    ollama: { ...emptyTier },
    lite_llm: { ...emptyTier },
    nvidia: { ...emptyTier },
  });
  quotaStatesMock.mockReset();
  quotaStatesMock.mockResolvedValue([]);
  rearmQuotaMock.mockReset();
  rearmQuotaMock.mockResolvedValue(true);
  getAgentFallbackMock.mockReset().mockResolvedValue({ chains: [], cooldowns: [] });
  clearAgentCooldownMock.mockReset().mockResolvedValue(true);
  catalogListMock.mockReset().mockResolvedValue({ targets: [{
    runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode',
    live_refresh_ok: true, stale: false,
    models: ['haiku', 'sonnet', 'fable', 'opus'].map(model => ({
      id: `agent:claude-code:${model}`, runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode',
      model_id: model, display_name: model, provenance: 'migrated', availability: 'available',
      capabilities: ['chat'], reasoning_modes: [], manual_origin: false,
      tier_assignment: model === 'haiku' ? 'economy' : model === 'sonnet' ? 'default' : model === 'opus' ? 'reasoning' : null,
      first_seen_at: '2026-09-09T00:00:00Z', last_checked_at: '2026-09-09T00:00:00Z',
      created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z',
    })),
  }] });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  cleanup();
});

describe('AgentsSection — release checks', () => {
  it('guards synchronous clicks and reports a request failure without refreshing away the snapshot', async () => {
    let rejectCheck!: (error: Error) => void;
    versionCheckMock.mockReturnValue(new Promise((_, reject) => { rejectCheck = reject; }));
    const { refetchAgents, toastFn } = renderSection({ agents: [makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode', installed: true })] });
    const buttons = await screen.findAllByRole('button', { name: 'config.recheckVersions' });
    const button = buttons.at(-1)!;
    act(() => { fireEvent.click(button); fireEvent.click(button); });
    expect(versionCheckMock).toHaveBeenCalledTimes(1);
    await act(async () => { rejectCheck(new Error('request unavailable')); });
    expect(toastFn).toHaveBeenCalledWith('config.releaseCheckRequestFailed', 'error');
    expect(refetchAgents).not.toHaveBeenCalled();
    expect(button).not.toBeDisabled();
    versionCheckMock.mockResolvedValue([]);
    fireEvent.click(button);
    await waitFor(() => expect(refetchAgents).toHaveBeenCalledTimes(1));
  });
});

describe('AgentsSection — model-error deep link', () => {
  it('focuses the exact agent and reasoning-tier picker a System CTA arrives for, and acknowledges it', async () => {
    const onModelTierTargetConsumed = vi.fn();
    renderSection({
      agents: [makeAgent({ name: 'Codex', agent_type: 'Codex', installed: true, enabled: true }), makeAgent({
        name: 'AgentClaude',
        agent_type: 'ClaudeCode',
        installed: true,
        enabled: true,
      })],
      modelTierTarget: { agentType: 'ClaudeCode', tier: 'reasoning' },
      onModelTierTargetConsumed,
    });
    expect(screen.getByRole('tab', { name: 'AgentClaude' })).toHaveAttribute('aria-selected', 'true');
    // Acknowledged at once, so a reload or a Back never replays it…
    expect(onModelTierTargetConsumed).toHaveBeenCalledTimes(1);

    await waitFor(() => {
      const select = document.querySelector<HTMLSelectElement>(
        '[data-model-tier-agent="ClaudeCode"][data-model-tier="reasoning"]',
      );
      expect(select).toBeTruthy();
      expect(document.activeElement).toBe(select);
      expect(select?.classList.contains('set-model-tier-focus')).toBe(true);
    });
  });

  it('keeps the target after the acknowledgement, until the picker has loaded', async () => {
    // …yet the picker still appears only once the catalogue is in: the intent
    // going away from the props must not lose the target.
    const view = renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
      modelTierTarget: { agentType: 'ClaudeCode', tier: 'reasoning' },
    });
    view.rerender(
      <AgentsSection
        agents={[makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })]}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={vi.fn()}
        t={t}
        modelTierTarget={null}
      />,
    );
    await waitFor(() => {
      const select = document.querySelector('[data-model-tier-agent="ClaudeCode"][data-model-tier="reasoning"]');
      expect(document.activeElement).toBe(select);
    });
  });

  it('gives up on a target that never appears, and never points at it later', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      renderSection({
        agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
        modelTierTarget: { agentType: 'Vibe', tier: 'reasoning' },
      });
      await act(async () => { await vi.advanceTimersByTimeAsync(7_000); });
      // The arrival is over: a ClaudeCode picker focused later is not this test's doing.
      expect(document.querySelector('.set-model-tier-focus')).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('AgentsSection — provider quota re-arm', () => {
  it('confirms one model, submits once and refreshes the other cooldowns without rearming the provider', async () => {
    const row = { agent: 'ClaudeCode', model: 'Fable', until: '2031-02-01T10:00:00Z', reason: 'rate_limit' };
    const other = { ...row, model: 'Opus' };
    getAgentFallbackMock.mockResolvedValue({ chains: [], cooldowns: [row, other] });
    renderSection({ agents: [makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode', installed: true, enabled: true })] });
    openAgentConfig('ClaudeCode');
    const button = await screen.findByRole('button', { name: /agents.clearCooldown.*Fable/ });
    fireEvent.click(button);
    await dismissConfirm();
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(clearAgentCooldownMock).not.toHaveBeenCalled();
    getAgentFallbackMock.mockResolvedValue({ chains: [], cooldowns: [other] });
    const retry = await screen.findByRole('button', { name: /agents.clearCooldown.*Fable/ });
    fireEvent.click(retry);
    fireEvent.click(retry);
    await acceptConfirm('agents.clearCooldown');
    await waitFor(() => expect(screen.queryByTestId('agent-fallback-cooldown-ClaudeCode-Fable')).toBeNull());
    expect(clearAgentCooldownMock).toHaveBeenCalledTimes(1);
    expect(clearAgentCooldownMock).toHaveBeenCalledWith(row);
    expect(screen.getByTestId('agent-fallback-cooldown-ClaudeCode-Opus')).toBeTruthy();
    expect(rearmQuotaMock).not.toHaveBeenCalled();
  });

  const blockedCodex = () => makeAgent({
    name: 'Codex', agent_type: 'Codex', installed: true, enabled: true,
  });

  it('does not post when the operator cancels confirmation', async () => {
    quotaStatesMock.mockResolvedValue([{ provider: 'Codex', blocked: true }]);
    renderSection({ agents: [blockedCodex()] });
    fireEvent.click(await screen.findByRole('button', { name: 'config.quotaRearm' }));
    await dismissConfirm();
    expect(rearmQuotaMock).not.toHaveBeenCalled();
  });

  it('uses one request for two synchronous clicks and refreshes the displayed state', async () => {
    quotaStatesMock.mockResolvedValue([{ provider: 'Codex', blocked: true }]);
    renderSection({ agents: [blockedCodex()] });
    const rearm = await screen.findByRole('button', { name: 'config.quotaRearm' });
    fireEvent.click(rearm);
    fireEvent.click(rearm);
    await acceptConfirm('config.quotaRearm');
    await waitFor(() => expect(rearmQuotaMock).toHaveBeenCalledTimes(1));
    expect(rearmQuotaMock).toHaveBeenCalledWith('Codex', expect.any(String));
    await waitFor(() => expect(quotaStatesMock.mock.calls.length).toBeGreaterThanOrEqual(2));
  });

  it('shows the reset time the provider announced next to the one-click re-arm (KT-838)', async () => {
    const resetAt = '2026-09-27T14:20:00Z';
    quotaStatesMock.mockResolvedValue([{ provider: 'Codex', blocked: true, reset_at: resetAt }]);
    renderSection({ agents: [blockedCodex()] });
    const expectedTime = new Date(resetAt).toLocaleTimeString('fr', { hour: '2-digit', minute: '2-digit' });
    const announced = await screen.findByTestId('agent-quota-reset-Codex');
    expect(announced.textContent).toBe(`config.quotaRearmableAt:${expectedTime}`);
    expect(screen.getByRole('button', { name: 'config.quotaRearm' })).toBeTruthy();
  });

  it('shows no reset time when the provider announced none', async () => {
    quotaStatesMock.mockResolvedValue([{ provider: 'Codex', blocked: true, reset_at: null }]);
    renderSection({ agents: [blockedCodex()] });
    await screen.findByRole('button', { name: 'config.quotaRearm' });
    expect(screen.queryByTestId('agent-quota-reset-Codex')).toBeNull();
  });

  it('shows an error when the confirmed re-arm is rejected', async () => {
    quotaStatesMock.mockResolvedValue([{ provider: 'Codex', blocked: true }]);
    rearmQuotaMock.mockRejectedValue(new Error('quota re-arm denied'));
    const { toastFn } = renderSection({ agents: [blockedCodex()] });
    fireEvent.click(await screen.findByRole('button', { name: 'config.quotaRearm' }));
    await acceptConfirm('config.quotaRearm');
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith(
      'common.actionFailed:quota re-arm denied',
      'error',
    ));
  });
});

describe('AgentsSection — per-agent concurrency', () => {
  it('renders the control on Ollama, whose dedicated card is not the generic one', () => {
    // Ollama and LiteLLM render through their own cards; a control mounted only
    // in the generic body silently skips exactly the agent that needs it most.
    renderSection({ agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })] });
    const input = screen.getByTestId('agent-concurrency-Ollama') as HTMLInputElement;
    expect(input).toBeTruthy();
    // One inference slot: the placeholder must show the default that applies.
    expect(input.placeholder).toBe('1');
  });

  it('drops NVIDIA from the fleet (it moved to the External API zone) and shows 5 for a CLI', () => {
    // KT-339 \u2014 NVIDIA is now a connection in the unified External API zone,
    // not a standalone fleet row, so it no longer has a fleet concurrency
    // control. A CLI still shows its 5-slot default.
    renderSection({
      agents: [
        makeAgent({ name: 'Nvidia', agent_type: 'Nvidia', installed: true }),
        makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true }),
      ],
    });
    expect(screen.queryByTestId('agent-concurrency-Nvidia')).toBeNull();
    expect((screen.getByTestId('agent-concurrency-ClaudeCode') as HTMLInputElement).placeholder).toBe('5');
  });

  it('persists a new value and refetches', async () => {
    const { refetchAgentAccess } = renderSection({
      agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })],
    });
    fireEvent.change(screen.getByTestId('agent-concurrency-Ollama'), { target: { value: '3' } });
    await waitFor(() =>
      expect(setAgentConcurrencyMock).toHaveBeenCalledWith({ agent: 'Ollama', concurrency: 3 }),
    );
    await waitFor(() => expect(refetchAgentAccess).toHaveBeenCalled());
  });

  it('clearing the field restores the family default rather than unlimiting it', async () => {
    // Start from a set value: clearing an already-empty number input fires no
    // change event, so the real scenario is overridden -> cleared.
    renderSection({
      agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })],
      agentAccess: { ollama: { concurrency: 4 } } as never,
    });
    fireEvent.change(screen.getByTestId('agent-concurrency-Ollama'), { target: { value: '' } });
    await waitFor(() =>
      expect(setAgentConcurrencyMock).toHaveBeenCalledWith({ agent: 'Ollama', concurrency: null }),
    );
  });

  it('never sends 0, which would mean an agent that is enabled but never runs', async () => {
    renderSection({ agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })] });
    fireEvent.change(screen.getByTestId('agent-concurrency-Ollama'), { target: { value: '0' } });
    await waitFor(() =>
      expect(setAgentConcurrencyMock).toHaveBeenCalledWith({ agent: 'Ollama', concurrency: 1 }),
    );
  });
});

describe('AgentsSection — install action', () => {
  it('renders an Install button for a not-installed, no-runtime agent', () => {
    renderSection({ agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode' })] });
    expect(screen.getByText(/setup\.install/)).toBeTruthy();
    // The install_command hint is shown under the name.
    expect(screen.getByText('npm i -g some-cli')).toBeTruthy();
  });

  it('calls agentsApi.install + refetchAgents on click', async () => {
    const { refetchAgents } = renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode' })],
    });
    fireEvent.click(screen.getByText(/setup\.install/));
    await waitFor(() => expect(installMock).toHaveBeenCalledWith('ClaudeCode'));
    await waitFor(() => expect(refetchAgents).toHaveBeenCalled());
  });

  it('surfaces an error toast when install rejects', async () => {
    installMock.mockRejectedValueOnce(new Error('no npm'));
    const { toastFn } = renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode' })],
    });
    fireEvent.click(screen.getByText(/setup\.install/));
    await waitFor(() =>
      expect(toastFn).toHaveBeenCalledWith(
        expect.stringContaining('config.installFailed'),
        'error',
      ),
    );
  });

  // KT-2332 — a missing prerequisite is told on the card, from its code, not in a toast.
  it('tells a missing prerequisite on the agent\'s install row, with no toast', async () => {
    installMock.mockRejectedValueOnce(new ApiRequestError(
      'Node.js is required. Install it from https://nodejs.org',
      'agent_prerequisite_missing',
      { success: false, error: 'Node.js is required.', error_code: 'agent_prerequisite_missing', error_params: { program: 'Node.js', url: 'https://nodejs.org' } },
    ));
    const { toastFn } = renderSection({ agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode' })] });
    fireEvent.click(screen.getByText(/setup\.install/));
    const refusal = await screen.findByTestId('agent-install-refusal-ClaudeCode');
    expect(refusal.textContent).toBe('refusal.agentPrerequisiteMissing:Node.js,https://nodejs.org');
    expect(toastFn).not.toHaveBeenCalled();
  });

  // KT-2674 — what the installer said stays one click away.
  it('tells a failed installer on the row, with its own words as the detail', async () => {
    const said = `Installation failed: ${'npm ERR! at a long path\n'.repeat(20)}`;
    installMock.mockRejectedValueOnce(new ApiRequestError(
      said, 'agent_install_failed', { success: false, error: said, error_code: 'agent_install_failed' },
    ));
    const { toastFn } = renderSection({ agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode' })] });
    fireEvent.click(screen.getByText(/setup\.install/));
    const refusal = await screen.findByTestId('agent-install-refusal-ClaudeCode');
    expect(refusal).toHaveTextContent('refusal.agentInstallFailed');
    expect(refusal.querySelector('details pre')?.textContent).toBe(said);
    expect(toastFn).not.toHaveBeenCalled();
  });

  it('says nothing when the owner closes the code dialog of an install', async () => {
    installMock.mockRejectedValueOnce(new StrongConfirmDeclined(
      new ApiRequestError('this action needs the strong confirmation', 'strong_confirmation_required'),
    ));
    const { toastFn } = renderSection({ agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode' })] });
    fireEvent.click(screen.getByText(/setup\.install/));
    await waitFor(() => expect(installMock).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByText(/setup\.install/).closest('button')).not.toBeDisabled());
    expect(toastFn).not.toHaveBeenCalled();
    expect(screen.queryByTestId('agent-install-refusal-ClaudeCode')).toBeNull();
  });

  it('re-entry guard blocks a second install while the first is in flight', async () => {
    let resolveInstall: () => void = () => {};
    installMock.mockReturnValueOnce(new Promise<void>(r => { resolveInstall = r; }));
    renderSection({ agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode' })] });
    const btn = screen.getByText(/setup\.install/).closest('button') as HTMLButtonElement;
    fireEvent.click(btn);
    // Synchronous double-click — the ref guard must swallow the 2nd.
    fireEvent.click(btn);
    fireEvent.click(btn);
    expect(installMock).toHaveBeenCalledTimes(1);
    await act(async () => { resolveInstall(); });
  });
});

describe('AgentsSection — uninstall action', () => {
  const installed = () => makeAgent({
    name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true,
  });

  it('renders enable + uninstall controls (no Install button) when installed', async () => {
    renderSection({ agents: [installed()] });
    expect(screen.queryByText(/setup\.install/)).toBeNull();
    // KT-1925 (owner) — Configure is the header's one action; the rest is in « … ».
    const header = document.querySelector('[data-agent-type="ClaudeCode"] .ui-card-header')!;
    expect(header.querySelector('[data-testid="agent-configure-ClaudeCode"]')).not.toBeNull();
    expect(header.querySelectorAll('.ui-header-actions button')).toHaveLength(2);
    expect(await openCardMenuItem('agent-toggle-ClaudeCode')).toHaveTextContent('config.toggleDisable');
    const uninstall = screen.getByTestId('agent-uninstall-ClaudeCode');
    expect(uninstall).toHaveTextContent('config.uninstall');
    expect(uninstall).toHaveAttribute('data-destructive', 'true');
  });

  it('aborts when the confirm() dialog is dismissed', async () => {
    renderSection({ agents: [installed()] });
    // KT-1925 — a red action (the menu's destructive entry), confirmed in a
    // ConfirmDialog: cancelling it calls nothing.
    await chooseCardMenuItem('agent-uninstall-ClaudeCode');
    await dismissConfirm();
    expect(uninstallMock).not.toHaveBeenCalled();
  });

  it('calls agentsApi.uninstall + detect + refetch when confirmed', async () => {
    detectMock.mockResolvedValueOnce([]);
    const { refetchAgents } = renderSection({ agents: [installed()] });
    await chooseCardMenuItem('agent-uninstall-ClaudeCode');
    await acceptConfirm('config.uninstall');
    await waitFor(() => expect(uninstallMock).toHaveBeenCalledWith('ClaudeCode'));
    await waitFor(() => expect(detectMock).toHaveBeenCalled());
    await waitFor(() => expect(refetchAgents).toHaveBeenCalled());
  });

  it('shows a failure toast when the agent is still installed+enabled after uninstall', async () => {
    // detect() still reports the agent as installed + enabled → uninstall failed.
    detectMock.mockResolvedValueOnce([
      makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true }),
    ]);
    const { toastFn } = renderSection({ agents: [installed()] });
    await chooseCardMenuItem('agent-uninstall-ClaudeCode');
    await acceptConfirm('config.uninstall');
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith('config.uninstallFailed', 'error'));
  });

  it('shows a failure toast when uninstall rejects', async () => {
    uninstallMock.mockRejectedValueOnce(new Error('boom'));
    const { toastFn } = renderSection({ agents: [installed()] });
    await chooseCardMenuItem('agent-uninstall-ClaudeCode');
    await acceptConfirm('config.uninstall');
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith('config.uninstallFailed', 'error'));
  });
});

describe('AgentsSection — enable/disable toggle', () => {
  it('calls agentsApi.toggle + refetchAgents when the enable button is clicked', async () => {
    const { refetchAgents } = renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: true })],
    });
    // The menu entry says what it does to the current state (KT-1925: in « … »).
    expect(await openCardMenuItem('agent-toggle-Codex')).toHaveTextContent('config.toggleDisable');
    await chooseCardMenuItem('agent-toggle-Codex');
    await waitFor(() => expect(toggleMock).toHaveBeenCalledWith('Codex'));
    await waitFor(() => expect(refetchAgents).toHaveBeenCalled());
  });

  it('surfaces an error toast when toggle rejects', async () => {
    toggleMock.mockRejectedValueOnce('toggle failed');
    const { toastFn } = renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: false })],
    });
    expect(await openCardMenuItem('agent-toggle-Codex')).toHaveTextContent('config.toggleEnable');
    await chooseCardMenuItem('agent-toggle-Codex');
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith('toggle failed', 'error'));
  });
});

describe('AgentsSection — access (KT-2103)', () => {
  function accessConfig(over: Partial<AgentsConfig> = {}): AgentsConfig {
    const blank = { path: null, installed: false, version: null, full_access: false };
    const blankTier = { economy: null, reasoning: null };
    return {
      claude_code: { ...blank },
      codex: { ...blank },
      open_code: { ...blank },
      gemini_cli: { ...blank },
      kiro: { ...blank },
      vibe: { ...blank },
      copilot_cli: { ...blank },
      ollama: { ...blank },
      lite_llm: { ...blank },
      nvidia: { ...blank },
      model_tiers: {
        claude_code: { ...blankTier }, codex: { ...blankTier }, open_code: { ...blankTier }, gemini_cli: { ...blankTier },
        kiro: { ...blankTier }, vibe: { ...blankTier }, copilot_cli: { ...blankTier }, ollama: { ...blankTier },
        lite_llm: { ...blankTier },
        nvidia: { ...blankTier },
      },
      ...over,
    };
  }

  const instanceView = (agents: Record<string, unknown>[] = []) => ({
    setting: { scope: 'instance', level: 'standard' },
    effective: { level: 'standard', source: 'instance', explicit: true },
    agents: agents.map(row => ({ reach_level: 'standard', ...row })),
    instance_level_explicit: true,
    migration_rows: [],
  });

  it('shows the level in force and its origin, read-only, with no switch for Claude Code', async () => {
    trustInstanceMock.mockResolvedValue(instanceView([
      { agent: 'ClaudeCode', level: 'full', source: 'instance', exception: true, migrated: false },
    ]));
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
      agentAccess: accessConfig(),
    });
    const line = await screen.findByTestId('agent-access-line-ClaudeCode');
    expect(line).toHaveTextContent('trust.level.full');
    expect(screen.getByTestId('agent-access-origin-ClaudeCode')).toHaveTextContent('access.agent.origin.instanceException');
    const change = screen.getByTestId('agent-access-change-ClaudeCode');
    expect(change.getAttribute('href')).toContain('settings-trust');
    // A short visible label; the agent's name stays for assistive technology.
    expect(change).toHaveTextContent('access.agent.change');
    expect(change.getAttribute('aria-label')).toBe('access.agent.menu');
    expect(screen.queryByRole('switch')).toBeNull();
  });

  it('reads a migrated row as « not confined (former setting) », never as Full access', async () => {
    trustInstanceMock.mockResolvedValue(instanceView([
      { agent: 'Codex', level: 'full', source: 'instance', exception: true, migrated: true },
    ]));
    renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: true })],
      agentAccess: accessConfig(),
    });
    const line = await screen.findByTestId('agent-access-line-Codex');
    expect(line).toHaveTextContent('access.agent.migrated');
    expect(line).not.toHaveTextContent('trust.level.full');
  });

  it('falls back to the default level for an agent the server lists no row for', async () => {
    trustInstanceMock.mockResolvedValue(instanceView());
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
      agentAccess: accessConfig(),
    });
    const line = await screen.findByTestId('agent-access-line-ClaudeCode');
    expect(line.getAttribute('data-level')).toBe('standard');
    expect(screen.getByTestId('agent-access-origin-ClaudeCode')).toHaveTextContent('access.agent.origin.instance');
  });

  it('says when the container runs Codex unconfined whatever the level', async () => {
    trustInstanceMock.mockResolvedValue(instanceView());
    effectiveAccessMock.mockResolvedValue([{ agent: 'Codex', full_access: true, reason: 'forced_in_container' }]);
    renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: true })],
      agentAccess: accessConfig(),
    });
    expect(await screen.findByTestId('agent-access-forced-Codex')).toHaveTextContent('config.fullAccessForcedInContainer');
  });

  // KT-2451 — a native agent's card says it starts only at Accès complet, below it.
  it.each(['OpenCode', 'GeminiCli'] as const)(
    'says on the %s card that it starts only at Full access while the level is below',
    async agentType => {
      const card = () => renderSection({
        agents: [makeAgent({ name: `Agent${agentType}`, agent_type: agentType, installed: true, enabled: true })],
        agentAccess: accessConfig(),
      });
      trustInstanceMock.mockResolvedValue(instanceView());
      const { unmount } = card();
      const note = await screen.findByTestId(`agent-access-full-only-${agentType}`);
      expect(note).toHaveTextContent('access.agent.fullOnly');
      unmount();
      trustInstanceMock.mockResolvedValue(instanceView([
        { agent: agentType, level: 'full', source: 'instance', exception: true, migrated: false },
      ]));
      card();
      await screen.findByTestId(`agent-access-line-${agentType}`);
      expect(screen.queryByTestId(`agent-access-full-only-${agentType}`)).toBeNull();
    },
  );

  it.each(['ClaudeCode', 'Codex'] as const)('gives the %s card no such note below Full access: it runs confined', async agentType => {
    trustInstanceMock.mockResolvedValue(instanceView());
    renderSection({
      agents: [makeAgent({ name: `Agent${agentType}`, agent_type: agentType, installed: true, enabled: true })],
      agentAccess: accessConfig(),
    });
    expect((await screen.findByTestId(`agent-access-line-${agentType}`)).getAttribute('data-level')).toBe('standard');
    expect(screen.queryByTestId(`agent-access-full-only-${agentType}`)).toBeNull();
  });

  it('gives every native agent an « Activé » switch, and none to Claude Code or Ollama', async () => {
    trustInstanceMock.mockResolvedValue(instanceView());
    renderSection({
      agents: [
        makeAgent({ name: 'AgentCopilot', agent_type: 'CopilotCli', installed: true, enabled: true }),
        makeAgent({ name: 'AgentVibe', agent_type: 'Vibe', installed: true, enabled: true }),
        makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true }),
        makeAgent({ name: 'AgentOllama', agent_type: 'Ollama', installed: true, enabled: true }),
      ],
      agentAccess: accessConfig({ vibe: { path: null, installed: true, version: null, full_access: false, native_enabled: true } as never }),
    });
    expect(screen.getAllByRole('switch')).toHaveLength(1);
    fireEvent.click(screen.getByRole('tab', { name: 'AgentVibe' }));
    expect(screen.getByRole('switch')).toBe(screen.getByTestId('agent-native-enabled-Vibe'));
    expect(screen.getByTestId('agent-native-enabled-CopilotCli')).not.toBeChecked();
    expect(screen.getByTestId('agent-native-enabled-Vibe')).toBeChecked();
    expect(screen.queryByTestId('agent-native-enabled-ClaudeCode')).toBeNull();
    expect(screen.queryByTestId('agent-access-line-Ollama')).toBeNull();
  });

  it('enables a native agent after the confirmation, through the old switch route', async () => {
    trustInstanceMock.mockResolvedValue(instanceView());
    const { refetchAgentAccess } = renderSection({
      agents: [makeAgent({ name: 'AgentOpenCode', agent_type: 'OpenCode', installed: true, enabled: true })],
      agentAccess: accessConfig(),
    });
    fireEvent.click(screen.getByTestId('agent-native-enabled-OpenCode'));
    const dialog = screen.getByRole('alertdialog');
    expect(setAgentAccessMock).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByText('access.native.confirm'));
    await waitFor(() =>
      expect(setAgentAccessMock).toHaveBeenCalledWith({ agent: 'OpenCode', full_access: true, acknowledged_risks: true }),
    );
    await waitFor(() => expect(refetchAgentAccess).toHaveBeenCalled());
  });

  it('turns a native agent off without asking', async () => {
    trustInstanceMock.mockResolvedValue(instanceView());
    renderSection({
      agents: [makeAgent({ name: 'AgentKiro', agent_type: 'Kiro', installed: true, enabled: true })],
      agentAccess: accessConfig({ kiro: { path: null, installed: true, version: null, full_access: true } }),
    });
    fireEvent.click(screen.getByTestId('agent-native-enabled-Kiro'));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    await waitFor(() =>
      expect(setAgentAccessMock).toHaveBeenCalledWith({ agent: 'Kiro', full_access: false, acknowledged_risks: false }),
    );
  });

  it('reports a refused enable and still reloads the setting', async () => {
    trustInstanceMock.mockResolvedValue(instanceView());
    setAgentAccessMock.mockRejectedValueOnce(new Error('net'));
    const { refetchAgentAccess, toastFn } = renderSection({
      agents: [makeAgent({ name: 'AgentVibe', agent_type: 'Vibe', installed: true, enabled: true })],
      agentAccess: accessConfig(),
    });
    fireEvent.click(screen.getByTestId('agent-native-enabled-Vibe'));
    fireEvent.click(within(screen.getByRole('alertdialog')).getByText('access.native.confirm'));
    await waitFor(() => expect(refetchAgentAccess).toHaveBeenCalled());
    expect(toastFn).toHaveBeenCalledWith(expect.any(String), 'error');
  });

  it('no longer shows the full-access card, badge or banner', async () => {
    trustInstanceMock.mockResolvedValue(instanceView());
    effectiveAccessMock.mockResolvedValue([{ agent: 'ClaudeCode', full_access: true }]);
    const { container } = renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
      agentAccess: accessConfig({ claude_code: { path: null, installed: true, version: null, full_access: true } }),
    });
    openAgentConfig('ClaudeCode');
    await act(async () => {});
    expect(container.querySelector('.set-agent-panel-access')).toBeNull();
    expect(screen.queryByTestId('full-access-notice')).toBeNull();
    expect(screen.queryByTestId('agent-access-what-ClaudeCode')).toBeNull();
  });
});

describe('AgentsSection — observed model costs', () => {
  it('adds an approximate monthly ccUsage rate only to observed models', async () => {
    usageGetMock.mockResolvedValueOnce({
      period_kind: 'monthly',
      rows: [{
        period: '2026-08',
        agent: 'claude',
        models_used: ['claude-sonnet-4-5', 'claude-opus-4-7'],
        model_breakdowns: [
          {
            model_name: 'claude-sonnet-4-5',
            input_tokens: 500_000,
            output_tokens: 100_000,
            cache_creation_tokens: 100_000,
            cache_read_tokens: 300_000,
            total_tokens: 1_000_000,
            cost: 12.345,
          },
          {
            model_name: 'claude-opus-4-7',
            input_tokens: 250_000,
            output_tokens: 50_000,
            cache_creation_tokens: 50_000,
            cache_read_tokens: 150_000,
            total_tokens: 500_000,
            cost: 12.345,
          },
        ],
        input_tokens: 750_000,
        output_tokens: 150_000,
        cache_creation_tokens: 150_000,
        cache_read_tokens: 450_000,
        total_tokens: 1_500_000,
        total_cost: 24.69,
      }],
      totals: {
        input_tokens: 750_000,
        output_tokens: 150_000,
        cache_creation_tokens: 150_000,
        cache_read_tokens: 450_000,
        total_tokens: 1_500_000,
        total_cost: 24.69,
      },
      agents_detected: ['claude'],
    });

    renderSection({
      agents: [makeAgent({
        name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true,
      })],
    });
    openAgentConfig('ClaudeCode');

    await waitFor(() => expect(usageGetMock).toHaveBeenCalledWith('monthly'));
    for (const tier of ['economy', 'default', 'reasoning']) {
      const picker = await screen.findByLabelText(`disc.modelTier ${tier}`);
      fireEvent.focus(picker);
      await waitFor(() => expect(screen.getByRole('option', { name: 'sonnet' }))
        .toHaveTextContent('config.modelCostObserved:$12.3'));
      expect(screen.getByRole('option', { name: 'fable' })).not.toHaveTextContent('≈');
      fireEvent.keyDown(picker, { key: 'Escape' });
    }
    expect(screen.getByRole('button', { name: 'config.modelCostObservedTitle' })).toBeTruthy();

    expect(screen.getByTestId('model-cost-display')).toBeTruthy();
    expect(screen.getByRole('link', { name: /ccusage/i })).toHaveAttribute(
      'href',
      'https://github.com/ccusage/ccusage',
    );
    fireEvent.click(screen.getByTestId('model-cost-mode-relative'));
    expect(screen.getByTestId('model-cost-reference')).toHaveValue('claude-sonnet-4-5');
    const defaultPicker = screen.getByLabelText('disc.modelTier default');
    fireEvent.focus(defaultPicker);
    expect(screen.getByRole('option', { name: 'sonnet' })).toHaveTextContent('≈ ×1');
    expect(screen.getByRole('option', { name: 'opus' })).toHaveTextContent('≈ ×2');
    fireEvent.keyDown(defaultPicker, { key: 'Escape' });

    fireEvent.change(screen.getByTestId('model-cost-reference'), {
      target: { value: 'claude-opus-4-7' },
    });
    fireEvent.focus(defaultPicker);
    expect(screen.getByRole('option', { name: 'sonnet' })).toHaveTextContent('≈ ×0.5');
  });

  it('offers every known model in every reasoning tier', async () => {
    renderSection({
      agents: [makeAgent({
        name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true,
      })],
    });
    openAgentConfig('ClaudeCode');

    const expectedModels = ['', 'haiku', 'sonnet', 'fable', 'opus'];
    for (const tier of ['economy', 'default', 'reasoning']) {
      const select = await screen.findByLabelText(`disc.modelTier ${tier}`);
      fireEvent.focus(select);
      expect(within(screen.getByRole('listbox')).getAllByRole('option').map(option => option.dataset['value'])).toEqual(expectedModels);
      fireEvent.keyDown(select, { key: 'Escape' });
    }
  });
});

describe('AgentsSection — configurable mention colors', () => {
  it('uses the configured mention color as the matching agent card accent', () => {
    const agentAccess = {
      claude_code: {
        path: null,
        installed: true,
        version: null,
        full_access: true,
        mention_color: '#123abc',
      },
    } as AgentsConfig;
    const { container } = renderSection({
      agents: [makeAgent({
        name: 'AgentClaude',
        agent_type: 'ClaudeCode',
        installed: true,
        runtime_available: true,
        enabled: true,
      })],
      agentAccess,
    });
    openAgentConfig('ClaudeCode');

    const card = container.querySelector<HTMLElement>('[data-agent-type="ClaudeCode"]');
    expect(card?.style.getPropertyValue('--agent-color')).toBe('#123abc');
    expect(card?.querySelector('.set-agent-card-header')).toBeTruthy();
    expect(card?.querySelector('[data-testid="mention-color-ClaudeCode"]')).toBeTruthy();
    expect(card?.querySelector('.set-agent-panel-access')).toBeNull();
    expect(card?.querySelector('.set-agent-panel-auth')).toHaveTextContent('config.apiKeys');
  });

  it('keeps Ollama in the same accented card system', async () => {
    const { container } = renderSection({
      agents: [makeAgent({
        name: 'Ollama',
        agent_type: 'Ollama',
        installed: true,
        runtime_available: true,
        enabled: true,
      })],
    });
    await act(async () => {
      await Promise.resolve();
    });

    const card = container.querySelector<HTMLElement>('[data-agent-type="Ollama"]');
    expect(card).toHaveClass('set-agent-row-ollama');
    expect(card?.style.getPropertyValue('--agent-color').toLowerCase()).toBe('#60a5fa');
    expect(card?.querySelector('.set-ollama-card')).toBeTruthy();
    // KT-586 — the colour picker rides on the name now, not as a chip beside it.
    expect(card?.querySelector('.set-ollama-header [data-testid="mention-color-Ollama"]')).toBeTruthy();
    expect(card?.querySelectorAll('.set-agent-mention-control')).toHaveLength(0);
  });

  it('renders LiteLLM in the unified External API zone, not as its own fleet card', async () => {
    // KT-339 — LiteLLM and NVIDIA are unified into one "External API" zone, so
    // the standalone LiteLLM fleet card no longer renders.
    const { container } = renderSection({
      agents: [makeAgent({
        name: 'LiteLLM',
        agent_type: 'LiteLlm',
        installed: true,
        runtime_available: true,
        enabled: true,
      })],
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(container.querySelector('[data-agent-type="LiteLlm"]')).toBeNull();
    expect(screen.getByTestId('external-api-section')).toBeTruthy();
  });

  it('persists the selected agent color, refreshes config, and notifies renderers', async () => {
    const eventSpy = vi.fn();
    window.addEventListener('kronn:agent-mention-colors-changed', eventSpy);
    const { refetchAgentAccess, toastFn } = renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: true })],
    });

    fireEvent.change(screen.getByTestId('mention-color-Codex'), {
      target: { value: '#123abc' },
    });

    await waitFor(() => {
      expect(setAgentMentionColorMock).toHaveBeenCalledWith({
        agent: 'Codex',
        color: '#123abc',
      });
    });
    expect(refetchAgentAccess).toHaveBeenCalled();
    expect(eventSpy).toHaveBeenCalled();
    expect(toastFn).toHaveBeenCalledWith('config.saved', 'success');
    window.removeEventListener('kronn:agent-mention-colors-changed', eventSpy);
  });

  it('restores the displayed color when persistence fails', async () => {
    setAgentMentionColorMock.mockRejectedValueOnce(new Error('offline'));
    const { toastFn } = renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: true })],
    });
    const input = screen.getByTestId<HTMLInputElement>('mention-color-Codex');
    expect(input.value).toBe('#10a37f');

    fireEvent.change(input, { target: { value: '#123abc' } });

    await waitFor(() => expect(input.value).toBe('#10a37f'));
    expect(toastFn).toHaveBeenCalledWith('config.saveError', 'error');
  });
});

describe('AgentsSection — runtime-available rendering', () => {
  it('offers Install (not the enable toggle) for a runtime-only agent, keeping the via-npx hint', () => {
    // npx-reachable but not installed in the container: the user never
    // installed it, so it must be offered for install — never shown as
    // "Activé" with a toggle. The fallback hint stays so the
    // info that it's still usable isn't lost.
    renderSection({
      agents: [makeAgent({
        name: 'AgentCodex', agent_type: 'Codex',
        installed: false, runtime_available: true, enabled: true,
      })],
    });
    expect(screen.getByText(/setup\.install/)).toBeTruthy();
    expect(screen.getByText('config.agentRuntimeAvailable')).toBeTruthy();
    expect(screen.queryByTitle('config.toggleDisable')).toBeNull();
    expect(screen.queryByTitle('config.toggleEnable')).toBeNull();
  });

  it('disables Install + shows the host-CLI note under Docker', () => {
    // Under Docker the backend can't install on the host, so the button is
    // disabled and the note points to the host-side kronn CLI.
    renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: false, runtime_available: true })],
      inDocker: true,
    });
    const installBtn = screen.getByText(/setup\.install/).closest('button') as HTMLButtonElement;
    expect(installBtn.disabled).toBe(true);
    expect(screen.getByText(/config\.dockerInstallNote/)).toBeTruthy();
  });

  it('keeps Install enabled and hides the note when not under Docker', () => {
    renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: false, runtime_available: true })],
      inDocker: false,
    });
    const installBtn = screen.getByText(/setup\.install/).closest('button') as HTMLButtonElement;
    expect(installBtn.disabled).toBe(false);
    expect(screen.queryByText(/config\.dockerInstallNote/)).toBeNull();
  });

  it('surfaces a runtime_warning note when present', () => {
    renderSection({
      agents: [makeAgent({
        name: 'AgentVibe', agent_type: 'Vibe',
        installed: false, runtime_available: true, enabled: true,
        runtime_warning: 'vibe.sdk_fallback',
      })],
    });
    expect(screen.getByText(/agentRuntimeWarning\.vibe\.sdk_fallback/)).toBeTruthy();
  });

  it('shows the resolved installed command and its version', () => {
    renderSection({ agents: [makeAgent({
      name: 'AgentCodex', agent_type: 'Codex', installed: true, path: '/Users/u/.local/bin/codex', version: '0.154.0',
    })] });
    expect(screen.getByText('/Users/u/.local/bin/codex')).toBeTruthy();
    expect(screen.getByText('v0.154.0')).toBeTruthy();
    expect(screen.queryByText('agentRuntimeWarning.npxFallback')).toBeNull();
  });

  it('shows the npx command, measured CLI version and fallback warning', () => {
    renderSection({ agents: [makeAgent({
      name: 'AgentCodex', agent_type: 'Codex', installed: false, runtime_available: true,
      path: null, version: '0.154.0',
      fallback_command: ['/tools with spaces/npx', '--yes', '@openai/codex'],
    })] });
    expect(screen.getByText('"/tools with spaces/npx" --yes @openai/codex')).toBeTruthy();
    expect(screen.getByText('v0.154.0')).toBeTruthy();
    expect(screen.getByText('agentRuntimeWarning.npxFallback')).toBeTruthy();
    expect(screen.queryByText('config.agentFallbackUnavailable')).toBeNull();
  });

  it('lists an agent whose npx check failed to install, not as a card (KT-2337)', () => {
    renderSection({ agents: [makeAgent({
      name: 'AgentCodex', agent_type: 'Codex', installed: false, runtime_available: false,
      path: null, version: null, install_command: 'npm install -g @openai/codex',
      fallback_command: ['npx', '--yes', '@openai/codex'],
    })] });
    expect(screen.getByTestId('agent-install-row-Codex')).toHaveTextContent('npm install -g @openai/codex');
    expect(document.querySelector('.set-agent-row[data-agent-type="Codex"]')).toBeNull();
    expect(screen.queryByText(/agentRuntimeWarning.npxFallback/)).toBeNull();
  });

  // KT-2335 — the npx explanation is said once for the fleet, not on every card.
  it('explains the npx fallback once however many agents use it', () => {
    renderSection({ agents: [
      makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: false, runtime_available: true, path: null, version: null, fallback_command: ['npx', '--yes', '@openai/codex'] }),
      makeAgent({ name: 'AgentGemini', agent_type: 'GeminiCli', installed: false, runtime_available: true, path: null, version: null, fallback_command: ['npx', '--yes', '@google/gemini-cli'] }),
    ] });
    expect(screen.getAllByText('agentRuntimeWarning.npxFallback')).toHaveLength(1);
  });

  it('names the CLI copy Kronn runs and the one it shadows', () => {
    renderSection({
      agents: [makeAgent({
        name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true,
        path: '/opt/homebrew/bin/claude', version: '2.1.207',
        shadowed_installs: [{ path: '/Users/u/.local/bin/claude', version: '2.1.282' }],
      })],
    });
    expect(screen.getByText(
      'agentRuntimeWarning.shadowedInstall:/opt/homebrew/bin/claude,2.1.207,/Users/u/.local/bin/claude,2.1.282',
      { exact: false },
    )).toBeTruthy();
  });

  it('shows no shadowed-install note when there is a single copy', () => {
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
    });
    expect(screen.queryByText(/agentRuntimeWarning\.shadowedInstall/)).toBeNull();
  });

  it('shows authentication required separately from installed and copies the setup command', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    renderSection({
      agents: [makeAgent({
        name: 'AgentVibe',
        agent_type: 'Vibe',
        installed: true,
        runtime_available: true,
        enabled: true,
        auth_ready: false,
        auth_setup_command: 'vibe --setup',
      })],
    });

    expect(screen.getAllByText('config.agentAuthRequired')).toHaveLength(2);
    fireEvent.click(screen.getByText('vibe --setup').closest('button')!);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('vibe --setup'));
  });
});

/// KT-586 — Config > Agents listed seven full-width CLI cards, then Ollama as a
/// special case inside the same loop, then the external connections. Three ways
/// of reaching a model, one undifferentiated list.
describe('AgentsSection — CLI / Local / External zones', () => {
  it('separates the CLI agents from the local one', () => {
    renderSection({
      agents: [
        makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true }),
        makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true, enabled: true }),
      ],
    });

    const cli = screen.getByTestId('agent-mode-cli');
    const local = screen.getByTestId('agent-mode-local');
    expect(cli.querySelector('[data-agent-type="ClaudeCode"]')).not.toBeNull();
    // Ollama is not a CLI: it used to be an `if` in the middle of the CLI loop.
    expect(cli.querySelector('[data-agent-type="Ollama"]')).toBeNull();
    expect(local.querySelector('[data-agent-type="Ollama"]')).not.toBeNull();
  });

  it('keeps an agent settings folded until asked', () => {
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
      agentAccess: null,
    });

    expect(document.querySelector('.set-agent-card-body')).toBeNull();
    const button = screen.getByTestId('agent-configure-ClaudeCode');
    expect(button.getAttribute('aria-expanded')).toBe('false');

    fireEvent.click(button);
    expect(document.querySelector('.set-agent-card-body')).not.toBeNull();
    expect(button.getAttribute('aria-expanded')).toBe('true');

    fireEvent.click(button);
    expect(document.querySelector('.set-agent-card-body')).toBeNull();
  });

  // An Edit button that opens nothing reads as broken: an agent with nothing to
  // set shows none, and every button shown opens a body with content.
  it.each([
    'ClaudeCode', 'Codex', 'OpenCode', 'Vibe', 'GeminiCli', 'Kiro', 'CopilotCli', 'Nvidia', 'Custom',
  ] as AgentType[])('%s: an Edit button is shown only over a body with content', agentType => {
    renderSection({
      agents: [makeAgent({ name: `Agent${agentType}`, agent_type: agentType, installed: true, enabled: true })],
      agentAccess: null,
    });
    const button = screen.queryByTestId(`agent-configure-${agentType}`);
    if (agentType === 'OpenCode' || agentType === 'Kiro') {
      expect(button).toBeNull();
    }
    if (!button) {
      expect(document.querySelector('.set-agent-card-body')).toBeNull();
      return;
    }
    fireEvent.click(button);
    expect(button).toHaveAttribute('aria-expanded', 'true');
    expect(document.querySelector(`[id="agent-config-${agentType}"]`)?.childElementCount).toBeGreaterThan(0);
  });

  it('folds each agent on its own', () => {
    renderSection({
      agents: [
        makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true }),
        makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: true }),
      ],
    });

    fireEvent.click(screen.getByTestId('agent-configure-Codex'));
    expect(document.querySelector('#agent-config-Codex')).not.toBeNull();
    expect(document.querySelector('#agent-config-ClaudeCode')).toBeNull();
  });

  /// A System CTA deep-links straight to one tier picker, which lives in the
  /// fold. Without this the focus effect retries against a card that never
  /// renders, and the user lands on the settings page with nothing selected.
  it('opens the fold the deep link points into, before any effect runs', () => {
    renderSection({
      agents: [makeAgent({ name: 'AgentCodex', agent_type: 'Codex', installed: true, enabled: true })],
      modelTierTarget: { agentType: 'Codex', tier: 'reasoning' },
    });

    expect(document.querySelector('#agent-config-Codex')).not.toBeNull();
    expect(screen.getByTestId('agent-configure-Codex').getAttribute('aria-expanded')).toBe('true');
  });

  /// The card carried its agent's name twice: as the title, and again inside
  /// the colour chip beside it.
  it('says an agent name once, and makes it the colour control', () => {
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
    });

    const card = document.querySelector('[data-agent-type="ClaudeCode"]')!;
    expect(card.querySelector('.set-agent-title-text')?.textContent).toBe('AgentClaude');
    // The old chip repeated the name; the picker rides on the title now.
    expect(card.querySelectorAll('.set-agent-mention-control')).toHaveLength(0);
    expect(card.querySelector('.set-agent-title [data-testid="mention-color-ClaudeCode"]')).not.toBeNull();
  });

  /// Half the width it had, so the card stops being a left side and a right
  /// side and becomes a stack.
  /// KT-1925 (owner) — half a column wide, the header no longer stacks: it holds
  /// one action and the « … » menu, and its badges wrap under the name.
  it('keeps the half-width card header to one action and a menu, its badges wrapping', () => {
    const css = readFileSync('src/pages/SettingsPage.css', 'utf8');
    const rule = css.match(/\.set-agent-card-header \.ui-header-title-row,\s*\.set-agent-card-header \.ui-header-status\s*\{([^}]*)\}/)?.[1] ?? '';
    expect(rule).toContain('flex-wrap: wrap');
    expect(css).not.toContain('.set-agent-mode-grid .set-agent-card-header');
  });

  /// Every card keeps its column: one spanning both leaves a hole beside it.
  it('lets no card span both columns', () => {
    const css = readFileSync('src/pages/SettingsPage.css', 'utf8');
    expect(css).not.toContain('.set-agent-mode-grid > .set-agent-row:has(.set-agent-runtime-state');
  });

  /// The three modes are framed the same way, so they read as three of a kind
  /// rather than as a list with a boxed section under it.
  it('frames a mode like the external API section', () => {
    const css = readFileSync('src/pages/SettingsPage.css', 'utf8');
    const mode = css.match(/\.set-agent-mode\s*\{([^}]*)\}/)?.[1] ?? '';
    const ext = css.match(/\.set-ext-api-section\s*\{([^}]*)\}/)?.[1] ?? '';
    for (const property of ['border:', 'border-radius:', 'background:', 'box-shadow:']) {
      expect(mode).toContain(property);
      expect(ext).toContain(property);
    }
  });

  it('shows one CLI at a time, keeping each agent’s controls in its own panel', () => {
    renderSection({
      agents: [
        makeAgent({ name: 'A1', agent_type: 'ClaudeCode', installed: true, enabled: true }),
        makeAgent({ name: 'A2', agent_type: 'Codex', installed: true, enabled: true }),
        makeAgent({ name: 'A3', agent_type: 'OpenCode', installed: true, enabled: true }),
      ],
    });

    const cli = within(screen.getByTestId('agent-mode-cli'));
    expect(cli.getAllByRole('tab').map(tab => tab.textContent)).toEqual(['A1', 'A2', 'A3']);
    expect(cli.getByRole('tabpanel', { name: 'A1' })).toContainElement(screen.getByTestId('agent-status-ClaudeCode'));
    fireEvent.click(cli.getByRole('tab', { name: 'A2' }));
    expect(cli.getByRole('tabpanel')).toContainElement(screen.getByTestId('agent-status-Codex'));
    expect(screen.getByTestId('agent-status-ClaudeCode')).not.toBeVisible();
  });

  /// KT-1706 — the three tiers live in the card's one « Models and fallbacks » block, as the
  /// model picker of each mode row: no separate preview block repeats them.
  const modelOf = (agent: string, tier: string) =>
    document.querySelector<HTMLInputElement>(`[data-model-tier-agent="${agent}"][data-model-tier="${tier}"]`);

  it('shows the three tiers as the model pickers of the one models-and-fallbacks block', async () => {
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
    });
    // The tiers arrive from configApi.getModelTiers, not from the props.
    await act(async () => { await Promise.resolve(); });

    const block = screen.getByTestId('agent-models-ClaudeCode');
    expect(within(block).getAllByText('agents.modelsAndFallbacks')).toHaveLength(1);
    expect(screen.queryByTestId('agent-tier-preview-ClaudeCode')).not.toBeInTheDocument();
    for (const [mode, tier, model] of [['eco', 'economy', 'haiku'], ['standard', 'default', 'sonnet'], ['advanced', 'reasoning', 'opus']]) {
      const row = within(block).getByTestId(`agent-fallback-ClaudeCode-${mode}`);
      // The picker IS the model of the row, in the row.
      expect(row.contains(modelOf('ClaudeCode', tier))).toBe(true);
      expect(modelOf('ClaudeCode', tier)).toHaveValue(model);
    }
    // No second block on the card repeats them.
    expect(document.querySelectorAll('[data-model-tier-agent="ClaudeCode"][data-model-tier="economy"]')).toHaveLength(1);
  });

  it('shows an override in its row rather than the built-in default', async () => {
    const blankTier = { economy: null, default: null, reasoning: null };
    getModelTiersMock.mockResolvedValue({
      claude_code: { economy: 'fable', default: null, reasoning: 'opus' },
      codex: blankTier, gemini_cli: blankTier, kiro: blankTier,
      vibe: blankTier, copilot_cli: blankTier, ollama: blankTier,
      lite_llm: blankTier, nvidia: blankTier,
    });
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
    });
    await act(async () => { await Promise.resolve(); });

    expect(modelOf('ClaudeCode', 'economy')).toHaveValue('fable');
    expect(modelOf('ClaudeCode', 'reasoning')).toHaveValue('opus');
  });

  /// An agent available through npx is not "installed", but it has settings —
  /// and briefly lost the only way into them.
  it('offers the edit control to a runtime-available agent too', async () => {
    renderSection({
      agents: [makeAgent({
        name: 'AgentGemini', agent_type: 'GeminiCli',
        installed: false, runtime_available: true, enabled: true,
      })],
    });

    // KT-1925 (owner) — not installed: Install is the header's action, Configure is in « … ».
    await chooseCardMenuItem('agent-configure-GeminiCli');
    expect(document.querySelector('#agent-config-GeminiCli')).not.toBeNull();
  });

  /// Edit in the header, delete in the menu, as on an external connection.
  it('pairs edit with delete the way a connection card does', async () => {
    renderSection({
      agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true, enabled: true })],
    });

    const edit = screen.getByTestId('agent-configure-ClaudeCode');
    // KT-1925 (owner) — Configure is the header's IconButton; uninstalling is
    // the « … » menu's last, red entry.
    expect(edit).toHaveClass('ui-icon-button');
    expect(edit.closest('.ui-header-actions')?.querySelector('[data-testid="agent-menu-ClaudeCode"]')).not.toBeNull();
    const uninstall = await openCardMenuItem('agent-uninstall-ClaudeCode');
    expect(uninstall).toHaveAttribute('data-destructive', 'true');
  });

});

describe('AgentsSection — Kronn tools switch (KT-1600)', () => {
  it('shows the switch on by default for Ollama, with the hint', () => {
    renderSection({ agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })] });
    const toggle = screen.getByTestId('agent-tools-Ollama') as HTMLInputElement;
    expect(toggle.checked).toBe(true);
    expect(toggle.closest('label')?.getAttribute('title')).toBe('agents.toolsHint');
  });

  it('turning it off stores false, and turning it back on clears the setting', async () => {
    const { refetchAgentAccess } = renderSection({
      agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })],
    });
    fireEvent.click(screen.getByTestId('agent-tools-Ollama'));
    await waitFor(() =>
      expect(setAgentToolsMock).toHaveBeenCalledWith({ agent: 'Ollama', enabled: false }),
    );
    await waitFor(() => expect(refetchAgentAccess).toHaveBeenCalled());
  });

  it('reflects a stored off switch and clears it when switched on again', async () => {
    renderSection({
      agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })],
      agentAccess: { ollama: { tools_enabled: false } } as never,
    });
    const toggle = screen.getByTestId('agent-tools-Ollama') as HTMLInputElement;
    expect(toggle.checked).toBe(false);
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(setAgentToolsMock).toHaveBeenCalledWith({ agent: 'Ollama', enabled: null }),
    );
  });

  it('keeps the Ollama switch inside its card, with the plain help printed under it', () => {
    renderSection({ agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })] });
    const toggle = screen.getByTestId('agent-tools-Ollama');
    expect(toggle.closest('.set-ollama-card')).not.toBeNull();
    expect(screen.getByTestId('ollama-tools')).toHaveTextContent('agents.toolsHint');
  });

  it('leaves no Kronn-tools control outside a card: LiteLLM and NVIDIA live on their connection', () => {
    renderSection({ agents: [] });
    expect(screen.queryByTestId('external-agent-tools')).toBeNull();
    expect(screen.queryByTestId('agent-tools-LiteLlm')).toBeNull();
    expect(screen.queryByTestId('agent-tools-Nvidia')).toBeNull();
    expect(document.querySelector('.set-agent-tools-defaults')).toBeNull();
    document.querySelectorAll('.set-tools-switch').forEach(node => {
      expect(node.closest('.set-ollama-card, .set-ext-api-form')).not.toBeNull();
    });
  });

  it('gives a CLI agent no tools switch: it brings its own tools', () => {
    renderSection({ agents: [makeAgent({ name: 'AgentClaude', agent_type: 'ClaudeCode', installed: true })] });
    expect(screen.queryByTestId('agent-tools-ClaudeCode')).toBeNull();
  });

  it('reports a failed save instead of swallowing it', async () => {
    setAgentToolsMock.mockRejectedValueOnce(new Error('disk full'));
    const { toastFn } = renderSection({
      agents: [makeAgent({ name: 'Ollama', agent_type: 'Ollama', installed: true })],
    });
    fireEvent.click(screen.getByTestId('agent-tools-Ollama'));
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith('common.actionFailed:disk full', 'error'));
  });
});

// KT-1693 — the fallback of each mode row of an agent card, persisted through the
// backend, which refuses a loop (or a wrong kind of mode) with its reason.
describe('AgentsSection — per-mode fallback rows', () => {
  const installed = (name: string, agent_type: AgentType) => makeAgent({ name, agent_type, installed: true, enabled: true });
  const row = (agent: string, mode: string) => `agent-fallback-${agent}-${mode}`;

  it('gives an agent one row per mode, offers the other installed agents and persists the row, then refetches', async () => {
    setAgentFallbackMock.mockResolvedValue({ chains: [], cooldowns: [] });
    const { refetchAgentAccess } = renderSection({
      agents: [installed('Claude Code', 'ClaudeCode'), installed('Codex', 'Codex')],
    });
    for (const mode of ['eco', 'standard', 'advanced']) {
      expect(await screen.findByTestId(row('ClaudeCode', mode))).toBeInTheDocument();
    }
    expect(within(screen.getByTestId(`${row('ClaudeCode', 'standard')}-model`)).getByRole('combobox')).toHaveValue('sonnet');
    fireEvent.click(screen.getByTestId(`${row('ClaudeCode', 'standard')}-add`));
    const menu = screen.getByTestId(`${row('ClaudeCode', 'standard')}-menu`);
    expect(within(menu).getAllByRole('group').map(group => group.getAttribute('aria-label'))).toEqual(['Codex']);
    fireEvent.click(screen.getByTestId(`${row('ClaudeCode', 'standard')}-menu-Codex-standard`));
    await waitFor(() =>
      expect(setAgentFallbackMock).toHaveBeenCalledWith({
        agent: 'ClaudeCode',
        mode: 'standard',
        fallback: { agent: 'Codex', model: null },
      }),
    );
    await waitFor(() => expect(refetchAgentAccess).toHaveBeenCalled());
  });

  it('gives OpenCode its own rows, and offers it as a fallback of the other agents', async () => {
    renderSection({
      agents: [installed('Claude Code', 'ClaudeCode'), installed('OpenCode', 'OpenCode')],
    });
    expect(await screen.findByTestId(row('OpenCode', 'standard'))).toBeInTheDocument();
    fireEvent.click(screen.getByTestId(`${row('ClaudeCode', 'standard')}-add`));
    const menu = screen.getByTestId(`${row('ClaudeCode', 'standard')}-menu`);
    expect(within(menu).getByRole('group', { name: 'OpenCode' })).toBeInTheDocument();
  });

  it('shows the refusal of the backend and does not refetch as if it had been stored', async () => {
    setAgentFallbackMock.mockRejectedValue(new Error('Codex has full access and Claude Code does not.'));
    const { refetchAgentAccess } = renderSection({
      agents: [installed('Claude Code', 'ClaudeCode'), installed('Codex', 'Codex')],
    });
    fireEvent.click(await screen.findByTestId(`${row('ClaudeCode', 'standard')}-add`));
    fireEvent.click(screen.getByTestId(`${row('ClaudeCode', 'standard')}-menu-Codex-standard`));
    expect(await screen.findByTestId(`${row('ClaudeCode', 'standard')}-refused`)).toHaveTextContent('fallback.refused');
    expect(refetchAgentAccess).not.toHaveBeenCalled();
  });
});

// KT-2337 — a fresh install must not read as if every agent were there.
describe('AgentsSection — ready, to finish and to install', () => {
  const missing = (agent_type: AgentType, name: string) => makeAgent({
    agent_type, name, enabled: true, install_command: `install ${name}`,
  });

  it('lists every missing CLI as one line to install, open, with no card and no ready agent', () => {
    // A local model that answers does not fold the list: no command-line agent is there yet.
    renderSection({ agents: [
      missing('ClaudeCode', 'Claude Code'), missing('Codex', 'Codex'), missing('Kiro', 'Kiro'),
      makeAgent({ agent_type: 'Ollama', name: 'Ollama', runtime_available: true, enabled: true }),
    ] });

    expect(screen.getByTestId('agent-install-list')).toBeVisible();
    for (const type of ['ClaudeCode', 'Codex', 'Kiro']) {
      expect(screen.getByTestId(`agent-install-row-${type}`)).toHaveTextContent(`config.agentPitch.${type}`);
      expect(document.querySelector(`.set-agent-row[data-agent-type="${type}"]`)).toBeNull();
    }
    expect(screen.getByTestId('agent-install-row-Kiro')).toHaveTextContent('install Kiro');
    expect(screen.getByTestId('agent-cli-none-ready')).toHaveTextContent('config.agentsNoneReady');
    expect(screen.getByTestId('agent-ready-count')).toHaveTextContent(/^config\.agentReadyCount\.(one|other):1$/);
  });

  it('gives a ready agent its full card, one awaiting sign-in only its step, and folds the install list', () => {
    renderSection({ agents: [
      makeAgent({ agent_type: 'Codex', name: 'Codex', installed: true, enabled: true }),
      makeAgent({ agent_type: 'GeminiCli', name: 'Gemini CLI', installed: true, enabled: true, auth_ready: false }),
      missing('Kiro', 'Kiro'),
    ] });

    expect(screen.getByTestId('agent-models-Codex')).toBeTruthy();
    expect(screen.getByTestId('agent-status-GeminiCli')).toHaveAttribute('data-state', 'auth-required');
    expect(screen.queryByTestId('agent-models-GeminiCli')).toBeNull();
    expect(screen.getByTestId('agent-install-list')).not.toBeVisible();
    expect(screen.queryByTestId('agent-install-row-Codex')).toBeNull();
    expect(screen.queryByTestId('agent-cli-none-ready')).toBeNull();
    expect(screen.getByTestId('agent-ready-count')).toHaveTextContent('config.agentReadyCount.one:1');
  });

  it('keeps both missing steps visible and the native switch reachable', () => {
    renderSection({ agents: [makeAgent({
      name: 'Gemini CLI', agent_type: 'GeminiCli', installed: true, enabled: true,
      native_enabled: false, auth_ready: false, auth_setup_command: 'gemini',
    })] });
    expect(screen.getByTestId('agent-status-GeminiCli')).toHaveAttribute('data-state', 'native-required');
    expect(screen.getByTestId('agent-setup-GeminiCli')).toHaveTextContent('config.agentInstalled');
    expect(screen.getByTestId('agent-native-enabled-GeminiCli')).not.toBeChecked();
    expect(screen.getByText('gemini')).toBeTruthy();
    expect(screen.queryByTestId('agent-models-GeminiCli')).toBeNull();
  });

  it('lets the CLI check an unknown login but never marks a blocked Copilot ready', () => {
    const agent = makeAgent({ name: 'GitHub Copilot', agent_type: 'CopilotCli', installed: true, enabled: true });
    renderSection({ agents: [{ ...agent, native_enabled: false }] });
    expect(screen.getByTestId('agent-status-CopilotCli')).toHaveAttribute('data-state', 'native-required');
    expect(screen.queryByTestId('agent-models-CopilotCli')).toBeNull();
    cleanup();
    renderSection({ agents: [{ ...agent, native_enabled: true }] });
    expect(screen.getByTestId('agent-status-CopilotCli')).toHaveAttribute('data-state', 'ready');
    expect(screen.getByTestId('agent-setup-CopilotCli')).toHaveTextContent('config.authUnknown');
    expect(screen.getByTestId('agent-native-enabled-CopilotCli')).toBeChecked();
    expect(screen.getByTestId('agent-models-CopilotCli')).toBeTruthy();
  });

  it('keeps a paused CLI compact, then shows the sign-in step before its models', () => {
    const kiro = makeAgent({
      name: 'Kiro', agent_type: 'Kiro', installed: true, runtime_available: true, enabled: false,
      auth_ready: true, auth_setup_command: 'kiro-cli login',
    });
    renderSection({ agents: [kiro] });
    expect(screen.getByTestId('agent-status-Kiro')).toHaveAttribute('data-state', 'disabled');
    expect(screen.queryByTestId('agent-install-row-Kiro')).toBeNull();
    expect(screen.queryByTestId('agent-models-Kiro')).toBeNull();
    expect(document.querySelector('.set-agent-header-fields')).toBeNull();
    expect(screen.queryByText('kiro-cli login')).toBeNull();
    cleanup();

    renderSection({ agents: [{ ...kiro, enabled: true, auth_ready: false }] });
    expect(screen.getByTestId('agent-status-Kiro')).toHaveAttribute('data-state', 'auth-required');
    expect(screen.getByText('kiro-cli login')).toBeTruthy();
    expect(screen.queryByTestId('agent-models-Kiro')).toBeNull();
    cleanup();

    renderSection({ agents: [{ ...kiro, enabled: true }] });
    expect(screen.getByTestId('agent-models-Kiro')).toBeTruthy();
  });

  it('keeps the way to finish an agent awaiting its sign-in: its configure button and its command', () => {
    renderSection({ agents: [makeAgent({
      agent_type: 'GeminiCli', name: 'Gemini CLI', installed: true, enabled: true, auth_ready: false,
      auth_setup_command: 'gemini',
    })] });
    expect(screen.getByTestId('agent-configure-GeminiCli')).toBeTruthy();
    expect(screen.getByText('gemini')).toBeTruthy();
  });

  it('disables Install on a line to install under Docker', () => {
    renderSection({ agents: [missing('Kiro', 'Kiro')], inDocker: true });
    expect(screen.getByTestId('agent-install-Kiro')).toBeDisabled();
  });

  it('keeps the list open when the first agent lands, and opens it on a line an address names', () => {
    const { rerender } = renderSection({ agents: [missing('Codex', 'Codex'), missing('Kiro', 'Kiro')] });
    expect(screen.getByTestId('agent-install-list')).toBeVisible();
    const props = {
      agentAccess: null, configLanguage: 'fr', refetchAgents: vi.fn(), refetchAgentAccess: vi.fn(), toast: vi.fn(), t,
    };
    rerender(<AgentsSection {...props} agents={[
      makeAgent({ agent_type: 'Codex', name: 'Codex', installed: true, enabled: true }), missing('Kiro', 'Kiro'),
    ]} />);
    expect(screen.getByTestId('agent-install-list')).toBeVisible();
    cleanup();

    renderSection({
      agents: [makeAgent({ agent_type: 'Codex', name: 'Codex', installed: true, enabled: true }), missing('Kiro', 'Kiro')],
      revealAgent: { agentType: 'Kiro', token: 1 },
    });
    expect(screen.getByTestId('agent-install-list')).toBeVisible();
    expect(document.getElementById('agent-config-Kiro')).toBe(screen.getByTestId('agent-install-row-Kiro'));
  });

  it('says why the collaboration grid is empty when no agent can run', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default', default_summary_strategy: 'Off',
      agent_handoffs_enabled: true, agent_handoff_paid_limit: 1, agent_handoff_paid_unlimited: false,
      agent_handoff_blocked_agents: [], host: 'localhost', port: 3140,
    });
    renderSection({ agents: [missing('Kiro', 'Kiro')] });
    expect(await screen.findByTestId('agent-handoff-targets-none')).toHaveTextContent('config.agentHandoffTargetsNone');
  });

  it('offers only the agents that can run for collaboration, keeping the saved choice of the others', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default', default_summary_strategy: 'Off',
      agent_handoffs_enabled: true, agent_handoff_paid_limit: 1, agent_handoff_paid_unlimited: false,
      agent_handoff_blocked_agents: [], host: 'localhost', port: 3140,
    });
    renderSection({ agents: [
      makeAgent({ agent_type: 'Codex', name: 'Codex', installed: true, enabled: true }),
      makeAgent({ agent_type: 'GeminiCli', name: 'Gemini CLI', installed: true, enabled: true, auth_ready: false }),
      missing('Kiro', 'Kiro'),
    ] });

    const section = await screen.findByTestId('agent-handoff-section');
    await waitFor(() => {
      const targets = section.querySelectorAll('.set-agent-handoff-target');
      expect(Array.from(targets, target => target.textContent)).toEqual([expect.stringContaining('Codex')]);
    });
  });
});
