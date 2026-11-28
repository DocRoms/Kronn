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
  to_model: undefined,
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
  const step: StepShadowComparison = {
    step_name: 'analyse', result_index: 0, main: execution,
    shadows: [{ ...execution, shadow_id: 's1', label: 'Shadow', fallbacks: undefined, identity: { ...execution.identity, agent: 'ClaudeCode' } }],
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
    view(main({ fallbacks: undefined }));
    expect(screen.queryByTestId('fallback-hops')).toBeNull();
  });

  it('says that nothing could take over, and that a configured agent never launched', () => {
    const stopped: WorkflowAgentFallback = { ...hop, to_agent: undefined, skipped: false };
    expect(noticeFromHop(stopped, k => k)).toBeNull();
    const skipped = noticeFromHop({ ...hop, skipped: true, until: undefined }, k => k, 'gpt-6.1-sol');
    expect(skipped).toMatchObject({ fromAgent: 'Claude Code', toAgent: 'Codex', toModel: 'gpt-6.1-sol', until: null, toTransport: 'cli' });
    view(main({ fallbacks: [stopped] }));
    expect(screen.getByTestId('fallback-stopped')).toBeTruthy();
  });
});
