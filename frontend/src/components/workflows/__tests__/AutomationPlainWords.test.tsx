// KT-2328 — the run view and a Page's trusted actions read in the UI language:
// no raw field name, no internal button id, no English decimal point.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import type { LivePageActionTrustState, StepResult, Workflow, WorkflowAgentAttempt, WorkflowRun, WorkflowStep } from '../../../types/generated';
import type { UILocale } from '../../../lib/i18n';

const ui = vi.hoisted(() => ({ locale: 'fr' as UILocale }));

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});
vi.mock('../../../lib/I18nContext', async () => {
  const i18n = await import('../../../lib/i18n');
  return {
    useT: () => ({
      locale: ui.locale,
      setLocale: () => {},
      t: (key: string, ...args: (string | number)[]) => i18n.t(ui.locale, key, ...args),
      tp: (key: string, count: number, ...args: (string | number)[]) => i18n.tPlural(ui.locale, key, count, ...args),
    }),
  };
});

import { t as translate } from '../../../lib/i18n';
import { workflows as workflowsApi } from '../../../lib/api';
import { RunDetail } from '../RunDetail';
import { WorkflowDetail } from '../WorkflowDetail';
import { LivePageTrustedActions } from '../../LivePageTrustedActions';

const result = (over: Partial<StepResult>): StepResult => ({
  step_name: 'build', status: 'Success', output: 'done', tokens_used: 0, duration_ms: 1234, is_rollback: false, ...over,
});

const run = (over: Partial<WorkflowRun>): WorkflowRun => ({
  id: 'run-1', workflow_id: 'wf-1', status: 'Success', trigger_context: null, step_results: [], tokens_used: 0,
  shadow_tokens_used: 0, workspace_path: null, started_at: '2026-04-26T12:00:00Z', finished_at: '2026-04-26T12:00:01Z',
  run_type: 'linear', batch_total: 0, batch_completed: 0, batch_failed: 0, batch_no_response: 0,
  batch_name: null, parent_run_id: null, state: {}, produced_branches: [], ...over,
});

const attempt: WorkflowAgentAttempt = {
  id: 1, role: 'Initial', retry: 1, agent: 'ClaudeCode', tier: 'default', connection_id: null, requested_model: null,
  resolved_model: 'sonnet', model_applied: true, observed_models: [], format_fallback: false,
  started_at: '2026-04-26T12:00:00Z', duration_ms: 2345, succeeded: true, session_id: null, cost_usd: null,
};

// A word in capitals is shouted at the reader (« COMPENSATION »).
const SHOUTED = /\b[A-Z]{4,}\b/;
// An English decimal point glued to its unit (« 1.2s »).
const ENGLISH_SECONDS = /\d\.\ds/;

describe.each<UILocale>(['fr', 'zh'])('the run view in %s', locale => {
  beforeEach(() => { ui.locale = locale; });
  const seconds = (text: string) => (locale === 'fr' ? text.replace('.', ',') : text);
  // A non-breaking space keeps « 1,2 » and « s » on one line in a crowded row.
  const unbroken = (text: string) => seconds(text).replace(' ', '\u00a0');

  it('introduces the compensation steps in plain words', () => {
    render(<RunDetail run={run({
      status: 'Failed',
      step_results: [result({ step_name: 'deploy', status: 'Failed' }), result({ step_name: 'alert', is_rollback: true })],
    })} onDelete={() => {}} />);
    const banner = screen.getByTestId('wf-rollback-separator').textContent ?? '';
    expect(banner).not.toContain('on_failure');
    expect(banner).not.toMatch(SHOUTED);
    expect(banner.toLowerCase()).toContain(locale === 'fr' ? 'compensation' : '补偿');
  });

  it('writes a step duration with the decimal separator of the UI language', () => {
    render(<RunDetail run={run({
      step_results: [result({
        step_kind: 'Agent', step_agent: 'ClaudeCode', agent_provenance: { selected_attempt: 1, attempts: [attempt] },
      })],
    })} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /build/ }));
    const text = document.body.textContent ?? '';
    expect(text).not.toMatch(ENGLISH_SECONDS);
    // The step row, its detail line and the attempt chip.
    expect(text).toContain(unbroken('1.2 s'));
    expect(within(screen.getByTestId('wf-agent-provenance')).getByText(new RegExp(seconds('2.3 s')))).toBeInTheDocument();
    const label = translate(locale, 'wf.duration');
    expect(text).toContain(locale === 'fr' ? `${label} : 1,2\u00a0s` : `${label}：`);
    expect(text).not.toContain(`${label}: `);
  });

  it('writes the duration of a completed step while the run goes on', () => {
    const steps = [{ name: 'build' }, { name: 'deploy' }] as WorkflowStep[];
    render(<RunDetail run={run({ status: 'Running', finished_at: null, step_results: [result({})] })} workflowSteps={steps} onDelete={() => {}} />);
    const text = document.body.textContent ?? '';
    expect(text).not.toMatch(ENGLISH_SECONDS);
    expect(text).toContain(unbroken('1.2 s'));
  });
});

describe.each<UILocale>(['fr', 'zh'])('the trusted actions of a Page in %s', locale => {
  beforeEach(() => { ui.locale = locale; localStorage.clear(); });

  it('names an action by its workflow, never by the internal id of its button', () => {
    const state: LivePageActionTrustState = {
      action_id: 'page-action:p:todo-move', action_ref: 'todo-move', target_name: 'Déplacer la carte',
      also_runs: [], fingerprint: 'fp-1', refusal: null, trust: null, active: false,
    };
    render(<LivePageTrustedActions pageId="page-1" approvals={[]} trusts={[state]} onChanged={vi.fn()} />);
    fireEvent.click(screen.getByTestId('page-trusted-actions-toggle'));
    const row = screen.getByTestId('page-trust-todo-move');
    expect(row).toHaveTextContent('Déplacer la carte');
    expect(row.textContent).not.toContain('todo-move');
  });
});

describe('the compensation labels of the dictionaries', () => {
  it('introduce the compensation steps without a raw field name or a shouted word, in every locale', () => {
    for (const locale of ['fr', 'en', 'es', 'zh'] as const) {
      const label = translate(locale, 'wf.rollbackSection');
      expect(label, locale).not.toContain('on_failure');
      expect(label, locale).not.toMatch(SHOUTED);
    }
  });

  it('title the wizard section in plain words in French and Spanish', () => {
    for (const locale of ['fr', 'es'] as const) {
      const label = translate(locale, 'wiz.rollbackTitle');
      expect(label, locale).not.toMatch(/rollback|\//i);
    }
  });
});

// The labels of the steps that run after a failure use the wizard's word.
const COMPENSATION_KEYS = [
  'wiz.addRollbackStep', 'wiz.removeRollbackStep', 'wiz.undeclaredFailedOutsideRollback',
  'exp.keep.rollbackStep', 'wf.readinessChildren', 'wf.readinessRollback', 'wf.kindBadge.rollback',
];

describe('the labels of the compensation steps', () => {
  it('say compensation, never rollback, in French and Spanish', () => {
    for (const [locale, word] of [['fr', 'compensation'], ['es', 'compensaci']] as const) {
      for (const key of COMPENSATION_KEYS) {
        const label = translate(locale, key);
        expect(label, `${locale} ${key}`).not.toMatch(/rollback/i);
        expect(label.toLowerCase(), `${locale} ${key}`).toContain(word);
      }
    }
  });
});

describe.each<[UILocale, string]>([['fr', '12 tokens — 1,2 s'], ['es', '12 tokens — 1,2 s'], ['zh', '12 token — 1.2 秒']])(
  'the result of a step test in %s', (locale, expected) => {
    beforeEach(() => { ui.locale = locale; });

    it('writes its duration with the decimal separator of the UI language', async () => {
      vi.mocked(workflowsApi.testStepStream).mockImplementation(async (_req, _start, onStepDone, onRunDone) => {
        onStepDone(result({ step_name: 'analyze', tokens_used: 12, duration_ms: 1234 }));
        onRunDone({ status: 'Success' });
      });
      const step = { name: 'analyze', step_type: { type: 'Agent' }, agent: 'ClaudeCode', prompt_template: 'do', mode: { type: 'Normal' },
        output_format: { type: 'FreeText' }, mcp_config_ids: [], on_result: [], skill_ids: [], directive_ids: [], profile_ids: [] } as unknown as WorkflowStep;
      const workflow = { id: `wf-test-${locale}`, name: 'Ticket Autopilot', project_id: null, trigger: { type: 'Manual' }, steps: [step], actions: [],
        safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false }, workspace_config: null, concurrency_limit: null,
        enabled: true, created_at: '2026-04-26T12:00:00Z', updated_at: '2026-04-26T12:00:00Z' } as unknown as Workflow;
      render(<WorkflowDetail workflow={workflow} runs={[]} liveRun={null} onTrigger={() => {}} onRefresh={() => {}} onEdit={() => {}}
        onDeleteRun={() => {}} onDeleteAllRuns={() => {}} triggering={false} />);
      fireEvent.click(screen.getByTitle(translate(locale, 'wiz.testStep')));
      await act(async () => { fireEvent.click(screen.getByText(translate(locale, 'wiz.testRun'))); });
      expect(screen.getByText(expected)).toBeInTheDocument();
    });
  },
);
