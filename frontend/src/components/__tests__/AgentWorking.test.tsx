import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { AgentWorking } from '../AgentWorking';
import { cssRules } from '../../styles/themeAudit';
import type { AgentRunProgressFrame, LiveRun } from '../../lib/agentRunProgress';

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    locale: 'en',
    t: (key: string, ...args: Array<string | number>) => (args.length > 0 ? `${key} ${args.join(' ')}` : key),
  }),
}));

const run = (progress: Partial<AgentRunProgressFrame['progress']> = {}): LiveRun => ({
  runId: 'run-1',
  dispatchId: null,
  triggerMessageId: null,
  agent: 'ClaudeCode',
  seq: 1,
  startedAt: Date.now(),
  receivedAt: Date.now(),
  firstSeenAt: Date.now(),
  progress: {
    phase: 'thinking',
    phase_ms: 1_000,
    elapsed_ms: 12_000,
    timeline: [],
    mcp_servers: null,
    activity: [],
    tool_calls: 0,
    silent_ms: 0,
    idle_limit_ms: null,
    stopped: null,
    ...progress,
  },
});

beforeEach(() => vi.useFakeTimers({ shouldAdvanceTime: false, now: new Date('2026-12-05T10:00:00Z') }));
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe('AgentWorking', () => {
  it('running: the spinner, the agent, its model and the elapsed time', () => {
    render(<AgentWorking state="running" agentLabel="Codex" model={{ kind: 'id', id: 'gpt-5' }} elapsedSeconds={42} />);
    const block = screen.getByTestId('agent-working');
    expect(block).toHaveAttribute('data-state', 'running');
    expect(block.querySelector('.ui-loading-state[data-size="sm"]')).not.toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent('agentWorking.running Codex');
    expect(screen.getByTestId('agent-working-model')).toHaveTextContent('gpt-5');
    expect(screen.getByTestId('agent-working-elapsed')).toHaveTextContent('42 s');
    // No run report: nothing to unfold.
    expect(screen.queryByTestId('agent-working-details-toggle')).toBeNull();
  });

  it('says since when a running agent shows no activity, and stops once it moves', () => {
    const { rerender } = render(<AgentWorking state="running" agentLabel="Codex" run={run({ silent_ms: 110_000 })} />);
    expect(screen.queryByTestId('agent-working-silent')).toBeNull();
    act(() => { vi.advanceTimersByTime(15_000); });
    expect(screen.getByTestId('agent-working-silent')).toHaveTextContent('agentWorking.silent 2 min');
    rerender(<AgentWorking state="running" agentLabel="Codex" run={run({ silent_ms: 0 })} />);
    expect(screen.queryByTestId('agent-working-silent')).toBeNull();
  });

  it('queued and waiting: their own icon and words, no spinner', () => {
    const { rerender } = render(<AgentWorking state="queued" agentLabel="Ollama" />);
    expect(screen.getByRole('status')).toHaveTextContent('agentWorking.queued Ollama');
    expect(document.querySelector('.ui-loading-state')).toBeNull();
    expect(document.querySelector('.agent-working-icon svg')).not.toBeNull();
    rerender(<AgentWorking state="waiting" agentLabel="Ollama" />);
    expect(screen.getByRole('status')).toHaveTextContent('agentWorking.waiting Ollama');
    expect(document.querySelector('.ui-loading-state')).toBeNull();
  });

  it('a provider default model is not written', () => {
    render(<AgentWorking state="running" agentLabel="Codex" model={{ kind: 'providerDefault' }} />);
    expect(screen.queryByTestId('agent-working-model')).toBeNull();
  });

  it('counts from a start time', () => {
    render(<AgentWorking state="running" agentLabel="Codex" startedAt="2026-12-05T09:59:00Z" />);
    expect(screen.getByTestId('agent-working-elapsed')).toHaveTextContent('1 min 00 s');
    act(() => { vi.advanceTimersByTime(5_000); });
    expect(screen.getByTestId('agent-working-elapsed')).toHaveTextContent('1 min 05 s');
  });

  it('a run names its phase and folds its phases panel under Details', () => {
    render(<AgentWorking state="running" agentLabel="Claude Code" run={run()} />);
    expect(screen.getByRole('status')).toHaveTextContent('Claude Code · runProgress.phase.thinking');
    expect(screen.getByTestId('agent-working-elapsed')).toHaveTextContent('12 s');
    const toggle = screen.getByRole('button', { name: 'agentWorking.details' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    const panel = screen.getByTestId('agent-run-progress');
    expect(panel.parentElement).not.toBeVisible();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(panel.parentElement).toBeVisible();
  });

  it('opens the details on an abnormal stop, so its reason shows', () => {
    render(<AgentWorking state="running" agentLabel="Codex" run={run({ stopped: 'idle', silent_ms: 300_000 })} />);
    expect(screen.getByRole('button', { name: 'agentWorking.details' })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('run-stopped')).toBeVisible();
  });

  it('a label replaces the state sentence', () => {
    render(<AgentWorking state="queued" agentLabel="Codex" label="Preparing" />);
    expect(screen.getByRole('status')).toHaveTextContent('Preparing');
  });

  // The loader writes its text in monospace; the running sentence is prose.
  it('writes the running sentence in the UI font, as the queued one', () => {
    render(<AgentWorking state="running" agentLabel="Claude Code" />);
    expect(screen.getByText('agentWorking.running Claude Code')).toHaveClass('ui-loading-text');
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', 'AgentWorking.css'), 'utf8');
    const body = cssRules(css).filter(r => r.selector === '.agent-working-status .ui-loading-text').map(r => r.body).join(';');
    expect(body).toMatch(/font-family:\s*inherit/);
  });
});
