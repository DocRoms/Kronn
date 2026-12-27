// KT-2124 — a main execution served by a fallback: its card names the agent and
// model that ran the step, and says why the configured agent did not.
import { describe, it, expect, vi } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import { I18nProvider } from '../../../lib/I18nContext';
import type { ShadowExecution, StepShadowComparison, WorkflowAgentFallback } from '../../../types/generated';

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});

import { StepShadowCompareView } from '../StepShadowCompare';
import { noticeFromHop } from '../../../lib/fallbackNotice';

const hop: WorkflowAgentFallback = {
  from_agent: 'ClaudeCode',
  from_model: 'claude-opus-4',
  to_agent: 'Codex',
  reason: 'rate_limit',
  until: '2026-11-28T14:00:00Z',
  skipped: false,
  notice: 'Claude Code · claude-opus-4: rate limited until 14:00 UTC → continued with Codex · eco mode [CLI]',
};

const main = (extra: Partial<ShadowExecution> = {}): ShadowExecution => ({
  label: '',
  status: 'success',
  identity: { agent: 'Codex', model: 'gpt-6.1-sol', prompt: 'inline:ab', skills: [] },
  output: 'answer',
  tokens_used: 100,
  duration_ms: 1000,
  model: 'gpt-6.1-sol',
  html: 'none',
  fallbacks: [hop],
  ...extra,
});

const view = (execution: ShadowExecution) => {
  const shadow = { ...execution };
  delete shadow.fallbacks;
  const step: StepShadowComparison = {
    step_name: 'analyse', result_index: 0, main: execution,
    shadows: [{ ...shadow, shadow_id: 's1', label: 'Shadow', identity: { ...execution.identity, agent: 'ClaudeCode' } }],
  };
  return render(<I18nProvider><StepShadowCompareView steps={[step]} /></I18nProvider>);
};

describe('a main execution served by a fallback', () => {
  it('says who ran it, who was configured, why, and until when', () => {
    view(main());
    const card = screen.getByTestId('wf-shadow-exec-analyse-main');
    expect(within(card).getByTestId('wf-shadow-exec-analyse-main-fallback')).toBeTruthy();
    const note = within(card).getByTestId('fallback-notice');
    expect(note.textContent).toContain('Claude Code');
    expect(note.textContent).toContain('claude-opus-4');
    expect(note.textContent).toContain('Codex');
    expect(note.textContent).toContain('gpt-6.1-sol');
    expect(note.textContent).toContain('14:00 UTC');
  });

  it('shows no fallback line on an execution that ran as configured', () => {
    const configured = main();
    delete configured.fallbacks;
    view(configured);
    expect(screen.queryByTestId('fallback-hops')).toBeNull();
  });

  it('says that nothing could take over, and that a configured agent never launched', () => {
    const stopped = { ...hop };
    delete stopped.to_agent;
    expect(noticeFromHop(stopped, k => k)).toBeNull();
    const bypassed = { ...hop, skipped: true };
    delete bypassed.until;
    const skipped = noticeFromHop(bypassed, k => k, 'gpt-6.1-sol');
    expect(skipped).toMatchObject({ fromAgent: 'Claude Code', toAgent: 'Codex', toModel: 'gpt-6.1-sol', until: null, toTransport: 'cli' });
    view(main({ fallbacks: [stopped] }));
    expect(screen.getByTestId('fallback-stopped')).toBeTruthy();
  });
});
