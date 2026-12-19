// 0.8.6 phase 4 — Default model tier dropdown in AgentsSection.
//
// Pins the contract for the new "Niveau de raisonnement par défaut"
// dropdown that lives right under the RTK CompressionSection :
//
//   - reads the value from `configApi.getServerConfig()` on mount
//   - clicking an option calls `setServerConfig({default_model_tier: X})`
//   - dropdown is disabled while the value is loading (avoids saving
//     a wrong tier before the GET response arrives)
//   - optimistic update + revert on save error
//
// The actual `default_model_tier` consumer logic (NewDiscussionForm,
// QuickPromptForm, WorkflowWizard.blankStep) is covered by their own
// existing test suites with the new `getServerConfig` mock returning
// the chosen tier. This file focuses just on the new dropdown surface.

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { AgentDetection } from '../../../types/generated';

const { getServerConfigMock, setServerConfigMock } = vi.hoisted(() => ({
  getServerConfigMock: vi.fn(),
  setServerConfigMock: vi.fn(),
}));

vi.mock('../../../lib/api', () => buildApiMock({
  config: {
    getServerConfig: getServerConfigMock as never,
    setServerConfig: setServerConfigMock as never,
  },
}));

import { AgentsSection } from '../AgentsSection';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

const EMPTY_AGENTS: AgentDetection[] = [];
const HANDOFF_AGENTS = [{
  agent_type: 'Codex',
  name: 'Codex',
  origin: 'openai',
  installed: true,
  runtime_available: false,
  enabled: true,
  auth_ready: true,
} as AgentDetection];
const toastFn = vi.fn();

beforeEach(() => {
  getServerConfigMock.mockReset();
  setServerConfigMock.mockReset();
  toastFn.mockReset();
});

describe('AgentsSection — default model tier dropdown (0.8.6 phase 4)', () => {
  it('renders the dropdown with 3 tier options', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      host: 'localhost', port: 3140,
    });
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    // All 3 tier buttons render.
    await waitFor(() => {
      expect(screen.getByTestId('default-tier-btn-economy')).toBeTruthy();
      expect(screen.getByTestId('default-tier-btn-default')).toBeTruthy();
      expect(screen.getByTestId('default-tier-btn-reasoning')).toBeTruthy();
    });
    expect(screen.getByText('config.defaultTier.economyHint')).toBeTruthy();
    expect(screen.getByText('config.defaultTier.defaultHint')).toBeTruthy();
    expect(screen.getByText('config.defaultTier.reasoningHint')).toBeTruthy();
    expect(screen.getByTestId('default-tier-btn-economy')).toHaveTextContent('⚡');
    expect(screen.getByTestId('default-tier-btn-default')).toHaveTextContent('🎯');
    expect(screen.getByTestId('default-tier-btn-reasoning')).toHaveTextContent('🧠');
  });

  it('marks the saved tier as active on mount', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'reasoning',
      host: 'localhost', port: 3140,
    });
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    await waitFor(() => {
      const reasoningBtn = screen.getByTestId('default-tier-btn-reasoning');
      expect(reasoningBtn.getAttribute('data-active')).toBe('true');
      const defaultBtn = screen.getByTestId('default-tier-btn-default');
      expect(defaultBtn.getAttribute('data-active')).toBe('false');
    });
  });

  it('PATCHes /config/server when a tier button is clicked', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockResolvedValue(undefined);
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    await waitFor(() => {
      expect(screen.getByTestId('default-tier-btn-economy')).toBeEnabled();
    });

    fireEvent.click(screen.getByTestId('default-tier-btn-economy'));

    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({ default_model_tier: 'economy' });
    });
    // Toast confirms the save.
    expect(toastFn).toHaveBeenCalledWith('config.saved', 'success');
  });

  it('optimistically marks the new tier active before the API resolves', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      host: 'localhost', port: 3140,
    });
    // Make the API hang so the optimistic update is visible.
    let resolveSet: () => void = () => {};
    setServerConfigMock.mockReturnValue(new Promise<void>(r => { resolveSet = r; }));
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    await waitFor(() => {
      expect(screen.getByTestId('default-tier-btn-reasoning')).toBeEnabled();
    });

    fireEvent.click(screen.getByTestId('default-tier-btn-reasoning'));

    // BEFORE setServerConfig resolves, the new tier is already
    // displayed as active. Optimistic UX guarantees no perceived lag.
    expect(screen.getByTestId('default-tier-btn-reasoning').getAttribute('data-active')).toBe('true');
    expect(screen.getByTestId('default-tier-btn-default').getAttribute('data-active')).toBe('false');

    resolveSet();
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith('config.saved', 'success'));
  });

  it('reverts the optimistic update when the save fails', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockRejectedValue(new Error('boom'));
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    await waitFor(() => {
      expect(screen.getByTestId('default-tier-btn-default').getAttribute('data-active')).toBe('true');
    });

    fireEvent.click(screen.getByTestId('default-tier-btn-reasoning'));

    await waitFor(() => {
      expect(toastFn).toHaveBeenCalledWith('config.saveError', 'error');
    });
    // Reverted : the previous tier ('default') is active again.
    expect(screen.getByTestId('default-tier-btn-default').getAttribute('data-active')).toBe('true');
    expect(screen.getByTestId('default-tier-btn-reasoning').getAttribute('data-active')).toBe('false');
  });

  it('disables the buttons while the initial value is loading', async () => {
    // Long-pending GET → no value yet → buttons disabled to prevent
    // a save firing with stale 'default' before the real value arrives.
    let resolveGet: (v: { default_model_tier: string; host: string; port: number }) => void = () => {};
    getServerConfigMock.mockReturnValue(new Promise(r => { resolveGet = r; }));
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    const ecoBtn = screen.getByTestId('default-tier-btn-economy') as HTMLButtonElement;
    expect(ecoBtn.disabled).toBe(true);

    // Once the GET resolves, the buttons become clickable.
    resolveGet({ default_model_tier: 'default', host: 'localhost', port: 3140 });
    await waitFor(() => {
      expect((screen.getByTestId('default-tier-btn-economy') as HTMLButtonElement).disabled).toBe(false);
    });
  });
});

describe('AgentsSection — bounded agent handoffs', () => {
  // KT-2374 — the section is drawn before the config is read and its controls
  // wait for it: a click before that is lost.
  const loadedHandoffSection = async () => {
    const section = await screen.findByTestId('agent-handoff-section');
    await waitFor(() => expect(section.querySelector('.set-agent-handoff-toggle')).toBeEnabled());
    return section;
  };

  it('is opt-in and persists both the global toggle and paid budget', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      agent_handoffs_enabled: false,
      agent_handoff_paid_limit: 1,
      agent_handoff_paid_unlimited: false,
      agent_handoff_blocked_agents: [],
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockResolvedValue(undefined);
    const { container } = render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );

    const section = await loadedHandoffSection();
    const toggle = section.querySelector<HTMLButtonElement>('.set-agent-handoff-toggle');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    expect(screen.queryByTestId('agent-handoff-details')).toBeNull();
    expect(section.querySelector('select')).toBeNull();

    fireEvent.click(toggle!);
    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({ agent_handoffs_enabled: true });
      expect(screen.getByTestId('agent-handoff-details')).toBeInTheDocument();
    });
    const select = section.querySelector<HTMLSelectElement>('select')!;
    fireEvent.change(select, { target: { value: '3' } });
    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({
        agent_handoff_paid_limit: 3,
        agent_handoff_paid_unlimited: false,
      });
    });
    expect(container.querySelector('[data-testid="agent-handoff-section"]')).toBe(section);
  });

  it('restores the previous toggle when saving fails', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      agent_handoffs_enabled: true,
      agent_handoff_paid_limit: 1,
      agent_handoff_paid_unlimited: false,
      agent_handoff_blocked_agents: [],
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockRejectedValue(new Error('save failed'));
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );

    const section = await screen.findByTestId('agent-handoff-section');
    const toggle = section.querySelector<HTMLButtonElement>('.set-agent-handoff-toggle')!;
    await waitFor(() => expect(toggle).toHaveAttribute('aria-pressed', 'true'));
    fireEvent.click(toggle);
    await waitFor(() => {
      expect(toastFn).toHaveBeenCalledWith('config.saveError', 'error');
      expect(toggle).toHaveAttribute('aria-pressed', 'true');
    });
  });

  it('keeps every advanced control collapsed while collaboration is disabled', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      agent_handoffs_enabled: false,
      agent_handoff_paid_limit: 1,
      agent_handoff_paid_unlimited: false,
      agent_handoff_blocked_agents: [],
      host: 'localhost', port: 3140,
    });
    render(
      <AgentsSection
        agents={HANDOFF_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );

    const section = await screen.findByTestId('agent-handoff-section');
    expect(section).toHaveTextContent('config.agentHandoffTitle');
    expect(section).toHaveTextContent('config.agentHandoffOff');
    expect(screen.queryByTestId('agent-handoff-details')).toBeNull();
    expect(section.querySelector('.set-agent-handoff-target')).toBeNull();
    expect(screen.queryByText('config.agentHandoffCliTitle')).toBeNull();
  });

  it('keeps the saved choice of an agent it no longer offers when another is toggled (KT-2337)', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default', default_summary_strategy: 'Off',
      agent_handoffs_enabled: true, agent_handoff_paid_limit: 1, agent_handoff_paid_unlimited: false,
      agent_handoff_blocked_agents: ['Kiro'], host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockResolvedValue(undefined);
    const kiro = { ...HANDOFF_AGENTS[0], agent_type: 'Kiro', name: 'Kiro', origin: 'aws', installed: false } as AgentDetection;
    render(
      <AgentsSection
        agents={[...HANDOFF_AGENTS, kiro]}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={vi.fn()}
        t={t}
      />,
    );

    const section = await loadedHandoffSection();
    const targets = section.querySelectorAll<HTMLButtonElement>('.set-agent-handoff-target');
    expect(targets).toHaveLength(1);
    fireEvent.click(targets[0]);
    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({ agent_handoff_blocked_agents: ['Kiro', 'Codex'] });
    });
  });

  it('supports an explicit unlimited warning and per-agent blocking', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      agent_handoffs_enabled: true,
      agent_handoff_paid_limit: 1,
      agent_handoff_paid_unlimited: false,
      agent_handoff_blocked_agents: [],
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockResolvedValue(undefined);
    render(
      <AgentsSection
        agents={HANDOFF_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );

    const section = await loadedHandoffSection();
    const select = section.querySelector<HTMLSelectElement>('select')!;
    fireEvent.change(select, { target: { value: 'unlimited' } });
    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({ agent_handoff_paid_unlimited: true });
      expect(screen.getByRole('alert')).toHaveTextContent('config.agentHandoffUnlimitedWarning');
    });

    fireEvent.click(section.querySelector<HTMLButtonElement>('.set-agent-handoff-target')!);
    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({
        agent_handoff_blocked_agents: ['Codex'],
      });
    });
  });
});

// 0.8.6 phase 4 — Default summary strategy dropdown (gap from #1.15).
// Same surface contract as the tier picker : Off by default, 3
// options, optimistic update, revert on error.
describe('AgentsSection — default summary strategy (0.8.6 phase 4)', () => {
  it('explains when kronn-internal makes automatic summaries unnecessary', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      host: 'localhost', port: 3140,
    });
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'config.defaultSummaryInfoTitle' }));

    expect(screen.getByText('config.defaultSummaryInfoHistory')).toBeTruthy();
    expect(screen.getByText('config.defaultSummaryInfoMcp')).toBeTruthy();
  });

  it('renders the two remaining strategies with Off active by default', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      host: 'localhost', port: 3140,
    });
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    await waitFor(() => {
      expect(screen.getByTestId('default-summary-btn-off')).toBeTruthy();
      expect(screen.getByTestId('default-summary-btn-ondemand')).toBeTruthy();
    });
    // 0.13.0 — the automatic strategy is gone, so it must not be offered.
    expect(screen.queryByTestId('default-summary-btn-auto')).toBeNull();
    await waitFor(() => {
      expect(screen.getByTestId('default-summary-btn-off').getAttribute('data-active')).toBe('true');
      expect(screen.getByTestId('default-summary-btn-ondemand').getAttribute('data-active')).toBe('false');
    });
    expect(screen.getByText('config.defaultSummary.offHint')).toBeTruthy();
    expect(screen.getByText('config.defaultSummary.ondemandHint')).toBeTruthy();
    // On demand is the real mode now, not a planned one.
    expect(screen.queryByText('config.comingSoon')).toBeNull();
    expect(screen.getByTestId('default-summary-btn-ondemand')).not.toBeDisabled();
  });

  it('saves the OnDemand strategy, which is no longer planned', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockResolvedValue(undefined);
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    const onDemand = await screen.findByTestId('default-summary-btn-ondemand');
    await waitFor(() => expect(onDemand).toBeEnabled());

    fireEvent.click(onDemand);

    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({ default_summary_strategy: 'OnDemand' });
    });
  });

  it('PATCHes /config/server with default_summary_strategy on click', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockResolvedValue(undefined);
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    await waitFor(() => expect(screen.getByTestId('default-summary-btn-ondemand')).toBeEnabled());

    fireEvent.click(screen.getByTestId('default-summary-btn-ondemand'));

    await waitFor(() => {
      expect(setServerConfigMock).toHaveBeenCalledWith({ default_summary_strategy: 'OnDemand' });
    });
    expect(toastFn).toHaveBeenCalledWith('config.saved', 'success');
  });

  it('reverts on save error', async () => {
    getServerConfigMock.mockResolvedValue({
      default_model_tier: 'default',
      default_summary_strategy: 'Off',
      host: 'localhost', port: 3140,
    });
    setServerConfigMock.mockRejectedValue(new Error('boom'));
    render(
      <AgentsSection
        agents={EMPTY_AGENTS}
        agentAccess={null}
        configLanguage="fr"
        refetchAgents={vi.fn()}
        refetchAgentAccess={vi.fn()}
        toast={toastFn}
        t={t}
      />,
    );
    await waitFor(() => expect(screen.getByTestId('default-summary-btn-ondemand')).toBeEnabled());

    fireEvent.click(screen.getByTestId('default-summary-btn-ondemand'));

    await waitFor(() => expect(toastFn).toHaveBeenCalledWith('config.saveError', 'error'));
    // Reverted to Off.
    expect(screen.getByTestId('default-summary-btn-off').getAttribute('data-active')).toBe('true');
    expect(screen.getByTestId('default-summary-btn-ondemand').getAttribute('data-active')).toBe('false');
  });
});
