// KT-1657 — "Resume now" reachable without opening the run, and the agent
// of the refused step switched from the paused run.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../../lib/I18nContext';
import { QuotaAgentSwitch, QuotaPauseNotice, QuotaResumeButton } from '../QuotaPauseControls';

const { resumeRunMock, switchMock, requirementsMock, detectMock, fallbackMock } = vi.hoisted(() => ({
  resumeRunMock: vi.fn(),
  switchMock: vi.fn(),
  requirementsMock: vi.fn(),
  detectMock: vi.fn(),
  fallbackMock: vi.fn(),
}));
vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock({
    workflows: {
      resumeRun: resumeRunMock as never,
      switchQuotaAgent: switchMock as never,
      quotaAgentRequirements: requirementsMock as never,
    },
    agents: { detect: detectMock as never },
    config: { getAgentFallback: fallbackMock as never },
  });
});

const detection = (agent_type: string, over: Record<string, unknown> = {}) => ({
  name: agent_type, agent_type, installed: true, enabled: true, runtime_available: true, path: null, ...over,
});

const wrap = async (ui: React.ReactElement) => {
  await act(async () => { render(<I18nProvider>{ui}</I18nProvider>); });
  await act(async () => { await new Promise(r => setTimeout(r, 0)); });
};

beforeEach(() => {
  resumeRunMock.mockReset().mockResolvedValue({ run_id: 'run-1', new_status: 'Running' });
  requirementsMock.mockReset().mockResolvedValue({ current: 'ClaudeCode', requires_room: false });
  switchMock.mockReset().mockResolvedValue({ run_id: 'run-1', step_name: 'Agent', agent: 'Codex' });
  fallbackMock.mockReset().mockResolvedValue({ chains: [], cooldowns: [] });
  detectMock.mockReset().mockResolvedValue([
    detection('ClaudeCode'),
    detection('Codex'),
    detection('Vibe', { installed: false, runtime_available: false }),
    detection('Kiro', { enabled: false }),
    detection('Custom'),
  ]);
});

afterEach(() => {
  cleanup();
});

describe('QuotaPauseNotice', () => {
  it('labels the run paused with its wake time and resumes it from the card, without opening the run', async () => {
    const onResumed = vi.fn();
    const wake = '2026-11-11T02:02:00Z';
    await wrap(<QuotaPauseNotice quota={{ wake_at: wake }} resumeRunId="parent-9" onResumed={onResumed} />);

    const notice = screen.getByTestId('quota-pause-notice');
    expect(notice).toHaveTextContent(`En pause — quota du fournisseur, reprise automatique à ${new Date(wake).toLocaleString('fr')}`);
    expect(notice.dataset['parked']).toBeUndefined();

    await act(async () => { fireEvent.click(screen.getByTestId('quota-resume-now')); });
    expect(resumeRunMock).toHaveBeenCalledWith('parent-9');
    expect(onResumed).toHaveBeenCalledTimes(1);
  });

  it('says a parked run waits for a person', async () => {
    await wrap(<QuotaPauseNotice quota={{ wake_at: null }} resumeRunId="run-1" />);
    const notice = screen.getByTestId('quota-pause-notice');
    expect(notice).toHaveTextContent('En pause — quota du fournisseur, en attente de votre reprise');
    expect(notice.dataset['parked']).toBe('true');
  });
});

describe('QuotaResumeButton', () => {
  it('shows why a resume was refused, and can be tried again', async () => {
    resumeRunMock.mockRejectedValueOnce(new Error('Concurrency limit reached (1/1).'));
    await wrap(<QuotaResumeButton runId="run-1" />);
    await act(async () => { fireEvent.click(screen.getByTestId('quota-resume-now')); });
    expect(screen.getByRole('alert')).toHaveTextContent('Concurrency limit reached (1/1).');
    expect(screen.getByTestId('quota-resume-now')).not.toBeDisabled();

    await act(async () => { fireEvent.click(screen.getByTestId('quota-resume-now')); });
    expect(resumeRunMock).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('ignores a second click while a resume is in flight', async () => {
    let finish: (value: unknown) => void = () => {};
    resumeRunMock.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    await wrap(<QuotaResumeButton runId="run-1" />);
    await act(async () => { fireEvent.click(screen.getByTestId('quota-resume-now')); });
    expect(screen.getByTestId('quota-resume-now')).toBeDisabled();
    await act(async () => { fireEvent.click(screen.getByTestId('quota-resume-now')); });
    expect(resumeRunMock).toHaveBeenCalledTimes(1);
    await act(async () => { finish({}); });
  });
});

describe('QuotaAgentSwitch', () => {
  it('offers the installed, enabled agents other than the current one, and switches the refused step', async () => {
    const onSwitched = vi.fn();
    await wrap(<QuotaAgentSwitch runId="run-1" onSwitched={onSwitched} />);

    const select = screen.getByRole('combobox', { name: 'Changer d\'agent' });
    const offered = Array.from(select.querySelectorAll('option')).map(o => o.value).filter(Boolean);
    // Not the current agent, not an uninstalled or disabled one, not a named HTTP connection.
    expect(offered).toEqual(['Codex']);

    const apply = screen.getByTestId('quota-switch-apply');
    expect(apply).toBeDisabled();
    fireEvent.change(select, { target: { value: 'Codex' } });
    await act(async () => { fireEvent.click(apply); });

    expect(switchMock).toHaveBeenCalledWith('run-1', { agent: 'Codex' });
    expect(onSwitched).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('status')).toHaveTextContent('L\'étape s\'exécutera sur Codex');
  });

  it('filters the waiting child’s choices before preselecting a fallback', async () => {
    requirementsMock.mockResolvedValue({ current: 'Codex', requires_room: true });
    detectMock.mockResolvedValue(['ClaudeCode', 'Codex', 'OpenCode', 'LiteLlm'].map(agent => detection(agent)));
    fallbackMock.mockResolvedValue({
      chains: [{ agent: 'Codex', mode: 'standard', links: [{ agent: 'OpenCode' }] }],
    });
    await wrap(<QuotaAgentSwitch runId="parent" />);
    expect(requirementsMock).toHaveBeenCalledWith('parent');
    const select = screen.getByRole('combobox') as HTMLSelectElement;
    expect(Array.from(select.options, o => o.value)).toEqual(['', 'ClaudeCode', 'LiteLlm']);
    expect(screen.getByTestId('quota-switch-apply')).toBeDisabled();
  });

  it('offers no switch away from the only browser adapter', async () => {
    requirementsMock.mockResolvedValue({ current: 'ClaudeCode', requires_claude: true });
    await wrap(<QuotaAgentSwitch runId="browser" />);
    expect(screen.queryByTestId('quota-agent-switch')).toBeNull();
  });

  it('keeps the switch hidden when the waiting step cannot be resolved', async () => {
    requirementsMock.mockRejectedValue(new Error('Run already resumed'));
    await wrap(<QuotaAgentSwitch runId="parent" />);
    expect(screen.queryByTestId('quota-agent-switch')).toBeNull();
  });

  // KT-1518 — the agent's own fallback chain is the alternative to waiting.
  it('offers the configured fallback first and preselects it, so one click moves the step', async () => {
    detectMock.mockResolvedValue([detection('ClaudeCode'), detection('Codex'), detection('GeminiCli')]);
    fallbackMock.mockResolvedValue({
      chains: [{ agent: 'ClaudeCode', mode: 'standard', links: [{ agent: 'GeminiCli', model: null, mode: 'standard', transport: 'cli', gaps: [] }], inherited: [] }],
      cooldowns: [],
    });
    await wrap(<QuotaAgentSwitch runId="run-1" />);

    const select = screen.getByRole('combobox', { name: 'Changer d\'agent' }) as HTMLSelectElement;
    const options = Array.from(select.querySelectorAll('option')).filter(o => o.value);
    expect(options.map(o => o.value)).toEqual(['GeminiCli', 'Codex']);
    expect(options[0]).toHaveTextContent('repli configuré');
    expect(options[1]).not.toHaveTextContent('repli configuré');
    expect(select.value).toBe('GeminiCli');

    await act(async () => { fireEvent.click(screen.getByTestId('quota-switch-apply')); });
    expect(switchMock).toHaveBeenCalledWith('run-1', { agent: 'GeminiCli' });
  });

  it('keeps the plain list when the agent has no fallback or the chain cannot be read', async () => {
    fallbackMock.mockRejectedValue(new Error('offline'));
    await wrap(<QuotaAgentSwitch runId="run-1" />);
    const select = screen.getByRole('combobox') as HTMLSelectElement;
    expect(select.value).toBe('');
    expect(screen.getByTestId('quota-switch-apply')).toBeDisabled();
  });

  it('shows the refusal when the switch is refused', async () => {
    switchMock.mockRejectedValueOnce(new Error('agent(s) not installed or not enabled'));
    await wrap(<QuotaAgentSwitch runId="run-1" />);
    fireEvent.change(screen.getByRole('combobox'), { target: { value: 'Codex' } });
    await act(async () => { fireEvent.click(screen.getByTestId('quota-switch-apply')); });
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('not installed or not enabled'));
  });

  it('renders nothing when no other agent is available', async () => {
    detectMock.mockResolvedValue([detection('ClaudeCode')]);
    await wrap(<QuotaAgentSwitch runId="run-1" />);
    expect(screen.queryByTestId('quota-agent-switch')).toBeNull();
  });
});
