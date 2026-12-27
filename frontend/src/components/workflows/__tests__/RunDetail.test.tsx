// Tests for RunDetail — the panel that surfaces a workflow run's
// step-by-step results.
//
// Coverage focuses on the two recent UX wins:
//  1. Per-step badges built from the StepResult snapshot (`step_kind`,
//     `step_agent`, `step_api_plugin_slug`, `step_api_endpoint_path`)
//     — editing the workflow afterwards must not corrupt the run row.
//  2. LiveStepStatus — when the run is Running, the in-flight step
//     surfaces a step-type-aware activity hint + ticking elapsed
//     counter instead of the static "running…" placeholder.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, act, fireEvent, within, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import { acceptConfirm, dismissConfirm } from '../../../test/confirmDialog';
import type { WorkflowRun, WorkflowStep, StepResult, StepShadowComparison, WorkflowAgentAttempt } from '../../../types/generated';

vi.mock('../../../lib/api', () => buildApiMock());

import { RunDetail } from '../RunDetail';
import { workflows as workflowsApi } from '../../../lib/api';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../../lib/strongConfirm';
import { runStatusTimeline, tryParseTriageManifest } from '../../../lib/workflowUiUtils';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t }),
}));

const mkResult = (over: Partial<StepResult>): StepResult => ({
  step_name: 'main',
  status: 'Success',
  output: 'done',
  tokens_used: 0,
  duration_ms: 600,
  is_rollback: false,
  ...over,
});

const mkRun = (over: Partial<WorkflowRun>): WorkflowRun => ({
  id: 'run-1',
  workflow_id: 'wf-1',
  status: 'Success',
  trigger_context: null,
  step_results: [],
  tokens_used: 0,
  shadow_tokens_used: 0,
  workspace_path: null,
  started_at: '2026-04-26T12:00:00Z',
  finished_at: '2026-04-26T12:00:01Z',
  run_type: 'linear', batch_total: 0, batch_completed: 0, batch_failed: 0, batch_no_response: 0,
  batch_name: null, parent_run_id: null, state: {}, produced_branches: [],
  ...over,
});

const mkStep = (over: Partial<WorkflowStep>): WorkflowStep => ({
  name: 'main',
  step_type: { type: 'Agent' },
  description: null,
  agent: 'ClaudeCode',
  prompt_template: '',
  mode: { type: 'Normal' },
  output_format: { type: 'FreeText' },
  mcp_config_ids: [],
  agent_settings: null,
  on_result: [],
  stall_timeout_secs: null,
  retry: null,
  delay_after_secs: null,
  skill_ids: [],
  profile_ids: [],
  directive_ids: [],
  batch_quick_prompt_id: null,
  batch_items_from: null,
  batch_wait_for_completion: null,
  batch_max_items: null,
  batch_workspace_mode: null,
  batch_chain_prompt_ids: [],
  notify_config: null,
  api_plugin_slug: null,
  api_config_id: null,
  api_endpoint_path: null,
  api_method: null,
  api_query: null,
  api_headers: null,
  api_body: null,
  api_extract: null,
  api_pagination: null,
  api_timeout_ms: null,
  api_max_retries: null,
  api_output_var: null,
  gate_message: null,
  gate_request_changes_target: null,
  gate_notify_url: null,
  exec_command: null,
  exec_args: [],
  exec_timeout_secs: null,
  ...over,
});

describe('RunDetail — step_kind snapshot badges (run history honesty)', () => {
  beforeEach(() => {
    // Some tests render a Running run; freeze Date.now so the elapsed
    // counter is deterministic.
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-04-26T12:00:30Z'));
  });

  it('renders the API plugin + endpoint subtitle for an ApiCall step result', () => {
    const run = mkRun({
      step_results: [
        mkResult({
          step_name: 'fetch',
          step_kind: 'ApiCall',
          step_api_plugin_slug: 'mcp-github',
          step_api_endpoint_path: '/repos/anthropics/cookbook/issues',
        }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText('wiz.stepTypeApiCall')).toBeInTheDocument();
    expect(screen.getByText(/mcp-github · \/repos\/anthropics\/cookbook\/issues/)).toBeInTheDocument();
  });

  it('keeps publication output intact behind the localized run summary', () => {
    const data = { page_id: 'guide', data_revision: 3, changed_datasets: ['traffic'], unchanged_datasets: [], points_added: 4 };
    const output = '---STEP_OUTPUT---\n' + JSON.stringify({ status: 'OK', data, summary: 'Artifact published' }) + '\n---END_STEP_OUTPUT---\n[SIGNAL: OK]';
    const run = mkRun({ step_results: [mkResult({ output, step_kind: 'PublishPageData' })] });
    render(<RunDetail run={run} onDelete={() => {}} />);
    const summary = 'run.artifactSummary:guide,3,1,0,4';
    expect(screen.getByText(summary)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    expect(screen.getByText(summary)).toBeVisible();
    const raw = screen.getByText(/changed_datasets/);
    expect(raw).not.toBeVisible();
    fireEvent.click(screen.getByText('run.originalOutput'));
    expect(raw).toBeVisible();
    expect(run.step_results[0].output).toBe(output);
  });

  it('shows the resolved model/tier badge on an Agent step (step_model)', () => {
    const run = mkRun({
      step_results: [mkResult({ step_kind: 'Agent', step_agent: 'ClaudeCode', step_model: 'sonnet · reasoning' })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText('sonnet · reasoning')).toBeInTheDocument();
  });

  it('shows an unknown model for an older run instead of borrowing the current step config', () => {
    const run = mkRun({
      step_results: [mkResult({ step_kind: 'Agent', step_agent: 'Ollama' })],
    });
    const steps = [mkStep({ name: 'main', agent_settings: { tier: 'reasoning' } as WorkflowStep['agent_settings'] })];
    render(<RunDetail run={run} workflowSteps={steps} onDelete={() => {}} />);
    expect(screen.getByText('wf.modelUnknown')).toBeInTheDocument();
    expect(screen.queryByText('reasoning')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    expect(screen.queryByTestId('wf-agent-provenance')).not.toBeInTheDocument();
  });

  const attempt = (over: Partial<WorkflowAgentAttempt>): WorkflowAgentAttempt => ({
    id: 1,
    role: 'Initial',
    retry: 1,
    agent: 'Ollama',
    tier: 'default',
    connection_id: null,
    requested_model: null,
    resolved_model: 'qwen3.8:27b-mlx',
    model_applied: null,
    observed_models: [],
    format_fallback: false,
    started_at: '2026-09-23T15:40:21Z',
    duration_ms: 7_800,
    succeeded: true,
    session_id: null,
    cost_usd: null,
    ...over,
  });

  it('lists every attempt and marks the one whose output was kept', () => {
    const run = mkRun({
      step_results: [mkResult({
        step_kind: 'Agent',
        step_agent: 'ClaudeCode',
        step_model: 'opus · reasoning',
        agent_provenance: {
          selected_attempt: 3,
          attempts: [
            attempt({ id: 1, succeeded: true, format_fallback: true }),
            attempt({ id: 2, role: 'Repair', succeeded: true }),
            attempt({ id: 3, role: 'Escalation', agent: 'ClaudeCode', resolved_model: 'opus',
              observed_models: ['claude-opus-5'], cost_unknown_reason: 'no confirmed rate for the serving model' }),
          ],
        },
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    const list = screen.getByTestId('wf-agent-provenance');
    const chips = within(list).getAllByText(/·/);
    expect(chips).toHaveLength(3);
    expect(chips[0]).toHaveTextContent('wf.attemptRoleInitial · Ollama · qwen3.8:27b-mlx · wf.attemptFormatFallback');
    expect(chips[2]).toHaveTextContent('★ wf.attemptRoleEscalation · Claude Code · claude-opus-5');
    expect(chips[0]).toHaveTextContent('$0 · wf.cost.local');
    expect(chips[2]).toHaveTextContent('wf.cost.noRate');
    expect(chips[2]).toHaveAttribute('data-retained', 'true');
    expect(chips[0]).toHaveAttribute('data-retained', 'false');
  });

  it('warns when catalogue preflight replaced a disappeared model', () => {
    const run = mkRun({
      step_results: [mkResult({
        step_kind: 'Agent',
        step_agent: 'ClaudeCode',
        step_model: 'opus · reasoning',
        agent_provenance: {
          selected_attempt: 1,
          attempts: [attempt({
            agent: 'ClaudeCode',
            tier: 'reasoning',
            requested_model: 'opus[1m]',
            resolved_model: 'opus',
            preflight_warning: {
              requested_model: 'opus[1m]',
              effective_model: 'opus',
              reason: 'disappeared',
              detail: 'absent from the latest successful live catalog',
              replacement_source: 'resolved_model',
              equivalent_tier: 'reasoning',
            },
          })],
        },
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    const warning = within(screen.getByTestId('wf-agent-provenance')).getByRole('status');
    expect(warning).toHaveTextContent('wf.modelFallbackWarning:opus[1m],opus');
  });

  it('says when no attempt was kept and never presents a CLI default as the requested model', () => {
    const run = mkRun({
      step_results: [mkResult({
        status: 'Failed',
        step_kind: 'Agent',
        step_agent: 'Codex',
        step_model: null,
        agent_provenance: {
          selected_attempt: null,
          attempts: [attempt({ agent: 'Codex', resolved_model: 'gpt-x', model_applied: false, succeeded: false })],
        },
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    const list = screen.getByTestId('wf-agent-provenance');
    expect(list).toHaveTextContent('! wf.attemptRoleInitial · Codex · wf.attemptModelCliDefault');
    expect(list).not.toHaveTextContent('gpt-x');
    expect(list).toHaveTextContent('wf.attemptNoneRetained');
    expect(within(list).queryByRole('button')).not.toBeInTheDocument();
  });

  it('shows and copies the saved connection for each attempt after workflow settings change', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.spyOn(navigator.clipboard, 'writeText').mockImplementation(writeText);
    const initialConnection = '12345678-abcd-4def-9012-123456789abc';
    const retainedConnection = '87654321-abcd-4def-9012-123456789abc';
    const currentConnection = '99999999-abcd-4def-9012-123456789abc';
    const run = mkRun({
      step_results: [mkResult({
        step_kind: 'Agent', step_agent: 'Custom',
        agent_provenance: {
          selected_attempt: 2,
          attempts: [
            attempt({ connection_id: initialConnection }),
            attempt({ id: 2, role: 'Escalation', agent: 'Custom', connection_id: retainedConnection }),
          ],
        },
      })],
    });
    const steps = [mkStep({ agent_settings: { connection_id: currentConnection } as WorkflowStep['agent_settings'] })];
    render(<RunDetail run={run} workflowSteps={steps} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    const list = screen.getByTestId('wf-agent-provenance');
    for (const connection of [initialConnection, retainedConnection]) {
      const button = within(list).getByRole('button', { name: `wf.attemptConnectionCopy:${connection}` });
      expect(button).toHaveTextContent(`#${connection.slice(0, 8)}`);
      await act(async () => { fireEvent.click(button); });
      expect(writeText).toHaveBeenLastCalledWith(connection);
    }
    expect(within(list).queryByRole('button', { name: new RegExp(currentConnection) })).not.toBeInTheDocument();
    expect(list).not.toHaveTextContent(currentConnection);
  });

  it('renders the agent label for a snapshotted Agent step', () => {
    const run = mkRun({
      step_results: [mkResult({ step_kind: 'Agent', step_agent: 'Codex' })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText('Codex')).toBeInTheDocument();
  });

  it('shows a secret-free audit of Kronn-native calls made by an HTTP Agent step', async () => {
    const run = mkRun({
      step_results: [mkResult({
        step_kind: 'Agent',
        step_agent: 'LiteLlm',
        native_tool_calls: [
          { name: 'task_list', ok: true },
          { name: 'api_call', ok: false },
        ],
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    const audit = screen.getByTestId('wf-native-tools');
    expect(audit).toHaveTextContent('wf.nativeTools');
    expect(audit).toHaveTextContent('✓ task_list');
    expect(audit).toHaveTextContent('! api_call');
    expect(audit).toHaveTextContent('wf.nativeToolsSafeLog');
  });

  it('makes an HTTP Agent step with no native call explicit and suggests the deterministic fallback', () => {
    const run = mkRun({
      step_results: [mkResult({
        step_kind: 'Agent',
        step_agent: 'Ollama',
        native_tool_calls: [],
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    const notice = screen.getByTestId('wf-native-tools-empty');
    expect(notice).toHaveTextContent('wf.nativeToolsNone');
    expect(notice).toHaveTextContent('wf.nativeToolsNoneHint');
  });

  it('does not imply native-tool support for a CLI Agent step with no calls', () => {
    const run = mkRun({
      step_results: [mkResult({
        step_kind: 'Agent',
        step_agent: 'ClaudeCode',
        native_tool_calls: [],
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /main/ }));
    expect(screen.queryByTestId('wf-native-tools-empty')).not.toBeInTheDocument();
  });

  it('renders a Notify badge for snapshotted Notify steps', () => {
    const run = mkRun({
      step_results: [mkResult({ step_kind: 'Notify' })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText('wiz.stepTypeNotify')).toBeInTheDocument();
  });

  it('surfaces a foreach fan-out: chip on the row, per-task table when expanded', async () => {
    const envelope = JSON.stringify({
      data: {
        mode: 'foreach', total: 3, succeeded: 2, failed: 1,
        items: [
          { item: 0, id: 'scss-tokens', status: 'MechanicalApplied', child_run_id: null, files: 1 },
          { item: 1, id: 'brand-context', status: 'Success', child_run_id: 'aaaabbbb-1111', tokens: 750, duration_ms: 45200 },
          { item: 2, id: 'twig-loader', status: 'Failed', child_run_id: 'ccccdddd-2222' },
        ],
      },
      status: 'OK', summary: 'partial',
    });
    const run = mkRun({
      step_results: [mkResult({
        step_name: 'feasibility_impl',
        step_kind: 'SubWorkflow',
        output: `---STEP_OUTPUT---\n${envelope}\n---END_STEP_OUTPUT---`,
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    // PARTIAL surfacing: the engine keeps the step Success, the chip warns.
    expect(screen.getByTestId('wf-foreach-chip').textContent).toContain('2/3');
    expect(screen.getByTestId('wf-foreach-chip').textContent).toContain('wf.foreachFailedChip:1');
    // expand → per-task table with ids, statuses (0 tk hint) and child runs
    await act(async () => { screen.getByText('feasibility_impl').click(); });
    const table = screen.getByTestId('wf-foreach-table');
    expect(table).toBeInTheDocument();
    expect(screen.getByText('scss-tokens')).toBeInTheDocument();
    expect(screen.getByText('MechanicalApplied · 0 tk')).toBeInTheDocument();
    expect(screen.getByText('run.status.failed')).toBeInTheDocument();
    expect(screen.getByText('aaaabbbb…')).toBeInTheDocument();
    // per-sub-run metrics columns: real values for a child run…
    const brandRow = screen.getByText('brand-context').closest('tr')!;
    expect(within(brandRow).getByText('750')).toBeInTheDocument();
    expect(within(brandRow).getByText(/^45[.,]2 s$/)).toBeInTheDocument();
    // …and an em-dash fallback (tokens + duration) for an item with no child run.
    const scssRow = screen.getByText('scss-tokens').closest('tr')!;
    expect(within(scssRow).getAllByText('—').length).toBeGreaterThanOrEqual(2);
  });

  it('per-task child_run_id links to the child sub-workflow when nav + steps provided', async () => {
    const envelope = JSON.stringify({
      data: { mode: 'foreach', total: 1, succeeded: 1, failed: 0,
        items: [{ item: 0, id: 'brand-enum', status: 'Success', child_run_id: 'aaaabbbb-1111' }] },
      status: 'OK', summary: 'ok',
    });
    const run = mkRun({
      step_results: [mkResult({ step_name: 'feasibility_impl', step_kind: 'SubWorkflow',
        output: `---STEP_OUTPUT---\n${envelope}\n---END_STEP_OUTPUT---` })],
    });
    const steps = [mkStep({ name: 'feasibility_impl', step_type: { type: 'SubWorkflow' }, sub_workflow_id: 'child-wf-99' })];
    const onNav = vi.fn();
    render(<RunDetail run={run} workflowSteps={steps} onNavigateToWorkflow={onNav} onDelete={() => {}} />);
    await act(async () => { screen.getByText('feasibility_impl').click(); });
    const link = screen.getByTitle('wf.openSubRun');
    link.click();
    expect(onNav).toHaveBeenCalledWith('child-wf-99');
  });

  it('#11 — child_run_id link drills to the EXACT child run when onNavigateToRun is provided', async () => {
    const envelope = JSON.stringify({
      data: { mode: 'foreach', total: 1, succeeded: 1, failed: 0,
        items: [{ item: 0, id: 'brand-enum', status: 'Success', child_run_id: 'aaaabbbb-1111' }] },
      status: 'OK', summary: 'ok',
    });
    const run = mkRun({
      step_results: [mkResult({ step_name: 'feasibility_impl', step_kind: 'SubWorkflow',
        output: `---STEP_OUTPUT---\n${envelope}\n---END_STEP_OUTPUT---` })],
    });
    const steps = [mkStep({ name: 'feasibility_impl', step_type: { type: 'SubWorkflow' }, sub_workflow_id: 'child-wf-99' })];
    const onNavRun = vi.fn();
    const onNavWf = vi.fn();
    render(<RunDetail run={run} workflowSteps={steps} onNavigateToWorkflow={onNavWf} onNavigateToRun={onNavRun} onDelete={() => {}} />);
    await act(async () => { screen.getByText('feasibility_impl').click(); });
    screen.getByTitle('wf.openSubRun').click();
    // onNavigateToRun wins over onNavigateToWorkflow and carries the run id.
    expect(onNavRun).toHaveBeenCalledWith('child-wf-99', 'aaaabbbb-1111');
    expect(onNavWf).not.toHaveBeenCalled();
  });

  it('opens the exact child run in a new tab on a Ctrl-click, without navigating in the app', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const envelope = JSON.stringify({
      data: { mode: 'foreach', total: 1, succeeded: 1, failed: 0,
        items: [{ item: 0, id: 'brand-enum', status: 'Success', child_run_id: 'aaaabbbb-1111' }] },
      status: 'OK', summary: 'ok',
    });
    const run = mkRun({
      step_results: [mkResult({ step_name: 'feasibility_impl', step_kind: 'SubWorkflow',
        output: `---STEP_OUTPUT---\n${envelope}\n---END_STEP_OUTPUT---` })],
    });
    const steps = [mkStep({ name: 'feasibility_impl', step_type: { type: 'SubWorkflow' }, sub_workflow_id: 'child-wf-99' })];
    const onNavRun = vi.fn();
    const onNavWf = vi.fn();
    render(<RunDetail run={run} workflowSteps={steps} onNavigateToWorkflow={onNavWf} onNavigateToRun={onNavRun} onDelete={() => {}} />);
    await act(async () => { screen.getByText('feasibility_impl').click(); });
    fireEvent.click(screen.getByTitle('wf.openSubRun'), { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/workflows/child-wf-99/runs/aaaabbbb-1111`, '_blank', 'noopener,noreferrer');
    expect(onNavRun).not.toHaveBeenCalled();
    expect(onNavWf).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('shows no foreach chip for a single-child SubWorkflow envelope', () => {
    const run = mkRun({
      step_results: [mkResult({
        step_kind: 'SubWorkflow',
        output: `---STEP_OUTPUT---\n${JSON.stringify({ data: { child_run_id: 'x', child_status: 'Success' }, status: 'OK', summary: 's' })}\n---END_STEP_OUTPUT---`,
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.queryByTestId('wf-foreach-chip')).not.toBeInTheDocument();
  });

  it('renders nothing extra for legacy rows (step_kind absent) — no crash, graceful fallback', () => {
    const run = mkRun({
      step_results: [mkResult({ step_kind: null })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText('main')).toBeInTheDocument();
    // No badge, no agent label — none of the snapshot fields are set,
    // so the row degrades gracefully to "step name + duration only".
    expect(screen.queryByText('API')).not.toBeInTheDocument();
    expect(screen.queryByText('NOTIFY')).not.toBeInTheDocument();
  });
});

describe('RunDetail — heavy step outputs (KT-1525)', () => {
  it('labels a retained preview and shows it as text without parsing it as a result', () => {
    const preview = '---STEP_OUTPUT---{"data":"cut';
    const run = mkRun({ step_results: [mkResult({
      step_name: 'tickets', output: '', output_truncated: true, output_preview: preview,
    })] });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText('wf.outputPreviewOnly')).toBeInTheDocument();
    fireEvent.click(screen.getByText('tickets'));
    expect(screen.getByText('wf.outputPreviewHint')).toBeInTheDocument();
    expect(screen.getByText(preview)).toBeInTheDocument();
    expect(screen.queryByText('wf.noOutput')).toBeNull();
  });

  const collectOutput = (sources: { alias: string; output_bytes: number }[]) =>
    `---STEP_OUTPUT---\n${JSON.stringify({ data: { sources: {}, meta: { sources } }, status: 'OK', summary: 'collected' })}\n---END_STEP_OUTPUT---`;

  it('shows each step\'s output size, and no warning below the threshold', async () => {
    const run = mkRun({ step_results: [mkResult({ step_name: 'light', output_bytes: 2048 })] });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.queryByTestId('wf-heavy-output-badge')).toBeNull();
    await act(async () => { screen.getByText('light').click(); });
    expect(screen.getByTestId('wf-step-output-size').textContent).toContain('2 KB');
    expect(screen.queryByTestId('wf-heavy-output')).toBeNull();
  });

  it('flags a step above 256 KB with its name, its size and the fix', async () => {
    const run = mkRun({
      step_results: [
        mkResult({ step_name: 'prepare', output_bytes: 300 }),
        mkResult({ step_name: 'collect_jira', output_bytes: 1_153_434 }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    // One badge, on the heavy step's row only.
    const badges = screen.getAllByTestId('wf-heavy-output-badge');
    expect(badges).toHaveLength(1);
    expect(badges[0].textContent).toContain('1.1 MB');
    await act(async () => { screen.getByText('collect_jira').click(); });
    expect(screen.getByTestId('wf-heavy-output').textContent)
      .toContain('wf.heavyOutput.title:collect_jira,1.1 MB');
    expect(screen.getByTestId('wf-heavy-output').textContent).toContain('wf.heavyOutput.fix');
  });

  it('grades a threshold exactly at the limit as fine, one byte above as heavy', () => {
    const limit = 256 * 1024;
    const run = mkRun({
      step_results: [
        mkResult({ step_name: 'at_limit', output_bytes: limit }),
        mkResult({ step_name: 'over_limit', output_bytes: limit + 1 }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getAllByTestId('wf-heavy-output-badge')).toHaveLength(1);
  });

  it('measures a run recorded before the size was stamped from its output', () => {
    const run = mkRun({ step_results: [mkResult({ step_name: 'legacy', output: 'x'.repeat(300 * 1024) })] });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getAllByTestId('wf-heavy-output-badge')).toHaveLength(1);
  });

  it('lists the payload of each CollectApiData source, the heavy one first', async () => {
    const run = mkRun({
      step_results: [mkResult({
        step_name: 'collect',
        step_kind: 'CollectApiData',
        output_bytes: 600 * 1024,
        output: collectOutput([
          { alias: 'usage', output_bytes: 1500 },
          { alias: 'jira', output_bytes: 590 * 1024 },
        ]),
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    await act(async () => { screen.getByText('collect').click(); });
    const items = within(screen.getByTestId('wf-heavy-output-sources')).getAllByRole('listitem');
    expect(items.map(item => item.textContent)).toEqual(['jira · 590 KB', 'usage · 1.5 KB']);
  });

  it('shows the per-source payload of a light CollectApiData step too', async () => {
    const run = mkRun({
      step_results: [mkResult({
        step_name: 'collect',
        step_kind: 'CollectApiData',
        output_bytes: 3000,
        output: collectOutput([{ alias: 'usage', output_bytes: 1500 }, { alias: 'billing', output_bytes: 0 }]),
      })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    await act(async () => { screen.getByText('collect').click(); });
    const weights = screen.getByTestId('wf-source-weights').textContent ?? '';
    expect(weights).toContain('usage: 1.5 KB');
    expect(weights).toContain('billing: 0 B');
    expect(screen.queryByTestId('wf-heavy-output')).toBeNull();
  });
});

describe('RunDetail — status chips and interrupted resume trail', () => {
  // KT-2328 — chips, step statuses and the collapsed preview never show an enum or an engine marker.
  it('names statuses in the UI language and previews a step as plain text', () => {
    const output = `---STEP_OUTPUT---\n${JSON.stringify({ data: {}, status: 'OK', summary: '**Décision** : on garde le plan' })}\n---END_STEP_OUTPUT---\n[SIGNAL: OK]`;
    const run = mkRun({ status: 'Failed', step_results: [mkResult({ step_name: 'decide', output })] });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} />);
    const trail = screen.getByTestId('wf-run-status-trail');
    expect(within(trail).getByText('run.status.failed')).toBeInTheDocument();
    expect(trail.textContent).not.toContain('Failed');
    const preview = container.querySelector('.wf-step-output-preview')!;
    expect(preview.textContent).toBe('Décision : on garde le plan');
    expect(container.textContent).not.toMatch(/STEP_OUTPUT|\[SIGNAL|\*\*/);
  });

  it('keeps the interruption visible after the resumed run succeeds', () => {
    const run = mkRun({
      status: 'Success',
      state: {
        '__kronn.resume_history': JSON.stringify({
          v: 1,
          events: [
            { status: 'Interrupted', at: '2026-04-26T12:00:01Z' },
            { status: 'Running', at: '2026-04-26T12:01:00Z' },
          ],
        }),
      },
    });

    render(<RunDetail run={run} onDelete={() => {}} />);

    const trail = screen.getByTestId('wf-run-status-trail');
    expect(within(trail).getAllByText(/^run\.status\./).map(node => node.textContent))
      .toEqual(['run.status.interrupted', 'run.status.running', 'run.status.success']);
    expect(trail.querySelector('[data-status="Success"]')).toHaveAttribute('data-current', 'true');
  });

  it('falls back to the current status when resume metadata is malformed', () => {
    const run = mkRun({
      status: 'Failed',
      state: { '__kronn.resume_history': '{not-json' },
    });

    expect(runStatusTimeline(run)).toEqual(['Failed']);
    render(<RunDetail run={run} onDelete={() => {}} />);
    const trail = screen.getByTestId('wf-run-status-trail');
    expect(within(trail).getByText('run.status.failed')).toHaveAttribute('data-current', 'true');
  });

  it('requires an explicit confirmation before retrying an uncertain external effect', () => {
    const onResume = vi.fn();
    const confirmRetry = vi.fn(() => true);
    vi.stubGlobal('confirm', confirmRetry);
    const run = mkRun({
      status: 'Interrupted',
      finished_at: null,
      state: {
        '__kronn.uncertain_side_effect': JSON.stringify({
          version: 1,
          step_name: 'publish_webhook',
          step_index: 2,
          step_type: 'Notify',
          started_at: '2026-04-26T12:00:01Z',
        }),
      },
    });

    render(<RunDetail run={run} onDelete={() => {}} onResume={onResume} />);
    fireEvent.click(screen.getByText('wf.resumeUncertain'));

    expect(confirmRetry).toHaveBeenCalledWith(
      'wf.resumeUncertainConfirm:publish_webhook,Notify',
    );
    expect(onResume).toHaveBeenCalledWith(true);
    vi.unstubAllGlobals();
  });

  // KT-2088 — both runs of a relaunch link to each other.
  it('links a run to the one it relaunches and to the one that relaunched it', () => {
    const onNavigateToRun = vi.fn();
    render(
      <RunDetail
        run={mkRun({ status: 'Failed', relaunched_from_run_id: 'before-1', relaunched_as_run_id: 'after--1' })}
        onDelete={() => {}}
        onNavigateToRun={onNavigateToRun}
        onRelaunched={() => {}}
      />,
    );
    fireEvent.click(screen.getByText('wf.relaunch.from:before-1'));
    expect(onNavigateToRun).toHaveBeenLastCalledWith(expect.any(String), 'before-1');
    fireEvent.click(screen.getByText('wf.relaunch.as:after--1'));
    expect(onNavigateToRun).toHaveBeenLastCalledWith(expect.any(String), 'after--1');
    // Relaunched already: the next one starts from that run.
    expect(screen.queryByTestId('relaunch-run')).toBeNull();
  });

  // KT-2088 — a Failed run resumes from its failed step only while it can.
  it('offers to resume a failed run from its failed step only while it is resumable', () => {
    const onResume = vi.fn();
    const failed = mkRun({
      status: 'Failed',
      state: {
        '__kronn.resumable_failure': JSON.stringify({ version: 1, step_name: 'second', step_type: 'JsonData' }),
      },
    });
    const { unmount } = render(<RunDetail run={failed} onDelete={() => {}} onResume={onResume} />);
    const button = screen.getByTestId('resume-failed-run');
    expect(button).toHaveAttribute('title', 'wf.resumeFailedHint:second');
    fireEvent.click(button);
    expect(onResume).toHaveBeenCalledWith(false);
    unmount();

    for (const run of [
      mkRun({ status: 'Failed', state: {} }),
      mkRun({ status: 'Failed', run_type: 'batch', state: failed.state }),
      mkRun({ status: 'Failed', parent_run_id: 'parent', state: failed.state }),
      mkRun({ status: 'Success', state: failed.state }),
    ]) {
      const { unmount: drop } = render(<RunDetail run={run} onDelete={() => {}} onResume={onResume} />);
      expect(screen.queryByTestId('resume-failed-run')).toBeNull();
      drop();
    }
  });

  it('asks before replaying a failed step that may already have had its effect', async () => {
    const onResume = vi.fn();
    const onToggle = vi.fn();
    const run = mkRun({
      status: 'Failed',
      state: {
        '__kronn.resumable_failure': JSON.stringify({ version: 1, step_name: 'notify', step_type: 'Notify' }),
        '__kronn.uncertain_side_effect': JSON.stringify({ step_name: 'notify', step_type: 'Notify' }),
      },
    });
    render(<div onClick={onToggle}><RunDetail run={run} onDelete={() => {}} onResume={onResume} /></div>);
    // This block runs on fake timers: flush the dialog's promise by hand.
    fireEvent.click(screen.getByTestId('resume-failed-run'));
    let dialog = screen.getByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.resumeFailedUncertainTitle:notify');
    expect(dialog).toHaveTextContent('wf.resumeFailedUncertainConfirm:notify,Notify');
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await act(async () => {});
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(onResume).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('resume-failed-run'));
    dialog = screen.getByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.resumeFailedUncertainConfirmLabel' }));
    await act(async () => {});
    expect(onResume).toHaveBeenCalledWith(true);
    // The dialog's clicks never reach the row around the run.
    expect(onToggle).not.toHaveBeenCalled();
  });

  // KT-2088 — replaying a SubWorkflow step says its sub-workflows run again.
  it('says that a sub-workflow runs again when the step to replay is one', async () => {
    const intent = JSON.stringify({ step_name: 'call', step_type: 'SubWorkflow' });
    const confirmRetry = vi.fn(() => false);
    vi.stubGlobal('confirm', confirmRetry);
    const { unmount } = render(
      <RunDetail
        run={mkRun({ status: 'Interrupted', finished_at: null, state: { '__kronn.uncertain_side_effect': intent } })}
        onDelete={() => {}}
        onResume={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByText('wf.resumeUncertain'));
    expect(confirmRetry).toHaveBeenCalledWith(
      'wf.resumeUncertainConfirm:call,SubWorkflow wf.resumeSubWorkflowEffectNote',
    );
    vi.unstubAllGlobals();
    unmount();

    const failed = mkRun({
      status: 'Failed',
      state: {
        '__kronn.resumable_failure': JSON.stringify({ version: 1, step_name: 'call', step_type: 'SubWorkflow' }),
        '__kronn.uncertain_side_effect': intent,
      },
    });
    render(<RunDetail run={failed} onDelete={() => {}} onResume={vi.fn()} />);
    fireEvent.click(screen.getByTestId('resume-failed-run'));
    expect(screen.getByRole('alertdialog')).toHaveTextContent(
      'wf.resumeFailedUncertainConfirm:call,SubWorkflow wf.resumeSubWorkflowEffectNote',
    );
    await act(async () => {});
  });

  it('keeps the ordinary resume path for legacy interrupted runs', () => {
    const onResume = vi.fn();
    const run = mkRun({
      status: 'Interrupted',
      finished_at: null,
      state: {},
    });

    render(<RunDetail run={run} onDelete={() => {}} onResume={onResume} />);
    fireEvent.click(screen.getByText('wf.resumeRun'));

    expect(onResume).toHaveBeenCalledWith(false);
  });
});

describe('RunDetail — LiveStepStatus (in-flight step UX)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-04-26T12:00:30Z'));
  });

  it('shows a per-type activity hint + elapsed counter for the in-flight step', () => {
    // Run started at 12:00:00, no completed steps yet → in-flight step
    // started at run.started_at. Now is 12:00:30 → elapsed = 30s.
    const run = mkRun({
      status: 'Running',
      step_results: [],
      finished_at: null,
    });
    render(
      <RunDetail
        run={run}
        workflowSteps={[mkStep({ name: 'fetch', step_type: { type: 'ApiCall' } })]}
        onDelete={() => {}}
      />,
    );
    // The step-type-aware activity hint replaces the generic "running…".
    expect(screen.getByText(/wf\.liveStep\.api/)).toBeInTheDocument();
    // Elapsed counter shows seconds. Exact value depends on the started_at
    // → now diff (30s here).
    expect(screen.getByText('30s')).toBeInTheDocument();
  });

  it('displays the agent activity hint for an in-flight Agent step', () => {
    const run = mkRun({
      status: 'Running',
      step_results: [],
      finished_at: null,
    });
    render(
      <RunDetail
        run={run}
        workflowSteps={[mkStep({ name: 'analyze', step_type: { type: 'Agent' } })]}
        onDelete={() => {}}
      />,
    );
    expect(screen.getByText(/wf\.liveStep\.agent/)).toBeInTheDocument();
  });

  it('estimates step start = run.started_at + sum(completed durations)', () => {
    // Run started at 12:00:00, step 0 took 10s, step 1 is in-flight.
    // Now 12:00:30 → step 1 elapsed ≈ 20s.
    const run = mkRun({
      status: 'Running',
      step_results: [mkResult({ step_name: 'a', duration_ms: 10000 })],
      finished_at: null,
    });
    render(
      <RunDetail
        run={run}
        workflowSteps={[
          mkStep({ name: 'a', step_type: { type: 'Agent' } }),
          mkStep({ name: 'b', step_type: { type: 'Agent' } }),
        ]}
        onDelete={() => {}}
      />,
    );
    expect(screen.getByText('20s')).toBeInTheDocument();
  });
});

describe('RunDetail — Gate decision panel (0.7.0 Phase 4 — human-in-the-loop)', () => {
  beforeEach(() => {
    // Sibling describes leave fake timers installed; the gate tests
    // rely on synchronous state updates and don't need fakes.
    vi.useRealTimers();
  });

  it('renders the gate panel with the rendered message when run is WaitingApproval', () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({
          step_name: 'pause_pre_merge',
          step_kind: 'Gate',
          status: 'WaitingApproval',
          output: 'Validate the PR for ticket EW-42?',
        }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    // Title and message visible (the message also appears in the step
    // list preview, hence we scope the assertion to the panel itself).
    expect(screen.getByText(/wf\.gate\.title/)).toBeInTheDocument();
    const panel = container.querySelector('.wf-gate-panel');
    expect(panel).not.toBeNull();
    expect(panel!.textContent).toContain('Validate the PR for ticket EW-42?');
    // All three buttons.
    expect(screen.getByText(/wf\.gate\.approve/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.requestChanges/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.reject/)).toBeInTheDocument();
  });

  it('offers only approve or reject for the approval the Security settings require before a run', () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({
          step_name: '__safety_approval__',
          step_kind: 'Gate',
          status: 'WaitingApproval',
          output: 'raw backend text',
        }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    const panel = container.querySelector('.wf-gate-panel');
    expect(panel!.textContent).toContain('wf.gate.safetyApproval');
    expect(screen.getByText(/wf\.gate\.approve/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.reject/)).toBeInTheDocument();
    expect(screen.queryByText(/wf\.gate\.requestChanges/)).not.toBeInTheDocument();
  });

  it('does not render the panel when no onDecide handler is provided', () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({
          step_name: 'pause_pre_merge',
          step_kind: 'Gate',
          status: 'WaitingApproval',
          output: 'Approve?',
        }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.queryByText(/wf\.gate\.title/)).not.toBeInTheDocument();
  });

  it('does not render the panel when status is WaitingApproval but trailing step is not Gate', () => {
    // Defensive: should never happen in practice (only Gate steps emit
    // WaitingApproval), but the render path must guard against it
    // rather than try to read a message off a non-Gate StepResult.
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({
          step_name: 'agent_step',
          step_kind: 'Agent',
          status: 'WaitingApproval',
          output: 'mismatched state',
        }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    expect(screen.queryByText(/wf\.gate\.title/)).not.toBeInTheDocument();
  });

  it('calls onDecide with approve + null comment when Approve is clicked', async () => {
    const onDecide = vi.fn().mockResolvedValue(undefined);
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'gate', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} onDecide={onDecide} />);
    const approveBtn = screen.getByText(/wf\.gate\.approve/).closest('button')!;
    await act(async () => {
      approveBtn.click();
    });
    expect(onDecide).toHaveBeenCalledWith({ decision: 'approve', comment: null });
  });

  it('keeps the fallback choices and feedback when the run refuses a return step', async () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [mkResult({ step_name: 'releve', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' })],
    });
    const steps = [mkStep({ name: 'releve', step_type: { type: 'Gate' }, gate_request_changes_targets: ['recette', 'develop'] })];
    vi.mocked(workflowsApi.runGateChoices).mockRejectedValueOnce(
      new ApiRequestError('DB error', 'internal', { error: 'DB error' }),
    );
    const error = 'Gate does not offer that step';
    const onDecide = vi.fn().mockRejectedValueOnce(
      new ApiRequestError(error, 'validation', { error, error_params: { target: 'develop' } }),
    ).mockResolvedValueOnce(undefined);
    render(<RunDetail run={run} workflowSteps={steps} onDelete={() => {}} onDecide={onDecide} />);
    const picker = await screen.findByRole('combobox', { name: 'wf.gate.requestChangesTarget' });
    expect(screen.getByText('refusal.runGateChoices')).toBeVisible();
    expect(screen.getByText('DB error').closest('details')).not.toHaveAttribute('open');
    fireEvent.change(picker, { target: { value: 'develop' } });
    const comment = screen.getByPlaceholderText('wf.gate.commentPlaceholder');
    const submit = screen.getByRole('button', { name: 'wf.gate.requestChanges' });
    fireEvent.click(submit);
    expect(onDecide).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('refusal.runGateComment');
    fireEvent.change(comment, { target: { value: 'Keep my feedback' } });
    fireEvent.click(submit);
    await screen.findByText('refusal.runGateTarget:develop');
    expect(screen.getByText(error).closest('details')).not.toHaveAttribute('open');
    expect(picker).toHaveValue('develop');
    expect(comment).toHaveValue('Keep my feedback');
    expect(submit).toBeEnabled();
    fireEvent.change(picker, { target: { value: 'recette' } });
    await act(async () => { fireEvent.click(submit); });
    expect(onDecide).toHaveBeenLastCalledWith({
      decision: 'request_changes', target: 'recette', comment: 'Keep my feedback',
    });
  });

  it('sends the picked target with request_changes when the gate offers several', async () => {
    const onDecide = vi.fn().mockResolvedValue(undefined);
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'releve', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' }),
      ],
    });
    const steps = [
      mkStep({ name: 'releve', step_type: { type: 'Gate' }, gate_request_changes_targets: ['recette', 'develop'] }),
    ];
    vi.mocked(workflowsApi.runGateChoices).mockResolvedValueOnce(['recette', 'develop']);
    const { container } = render(
      <RunDetail run={run} workflowSteps={steps} onDelete={() => {}} onDecide={onDecide} />,
    );
    await waitFor(() => expect(container.querySelector('.wf-gate-target select')).not.toBeNull());
    const picker = container.querySelector('.wf-gate-target select') as HTMLSelectElement;
    expect(Array.from(picker.options).map(o => o.value)).toEqual(['recette', 'develop']);
    expect(picker.value).toBe('recette');
    await act(async () => {
      fireEvent.change(picker, { target: { value: 'develop' } });
    });
    await act(async () => {
      fireEvent.change(container.querySelector('textarea')!, { target: { value: 'bug in code' } });
    });
    await act(async () => {
      screen.getByText(/wf\.gate\.requestChanges$/).closest('button')!.click();
    });
    expect(onDecide).toHaveBeenCalledWith({
      decision: 'request_changes',
      comment: 'bug in code',
      target: 'develop',
    });
  });

  it('keeps the feedback typed before the gate choices arrive', async () => {
    const onDecide = vi.fn().mockResolvedValue(undefined);
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'releve', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' }),
      ],
    });
    const steps = [
      mkStep({ name: 'releve', step_type: { type: 'Gate' }, gate_request_changes_targets: ['recette', 'develop'] }),
    ];
    let answer: (targets: string[]) => void = () => {};
    vi.mocked(workflowsApi.runGateChoices).mockReturnValueOnce(new Promise(resolve => { answer = resolve; }));
    const { container } = render(
      <RunDetail run={run} workflowSteps={steps} onDelete={() => {}} onDecide={onDecide} />,
    );
    await act(async () => {
      fireEvent.change(container.querySelector('textarea')!, { target: { value: 'typed while loading' } });
    });
    await act(async () => { answer(['recette', 'develop']); });
    await waitFor(() => expect(container.querySelector('.wf-gate-target select')).not.toBeNull());
    expect((container.querySelector('textarea') as HTMLTextAreaElement).value).toBe('typed while loading');
    expect((container.querySelector('.wf-gate-target select') as HTMLSelectElement).value).toBe('recette');
    await act(async () => {
      screen.getByText(/wf\.gate\.requestChanges$/).closest('button')!.click();
    });
    expect(onDecide).toHaveBeenCalledWith({
      decision: 'request_changes',
      comment: 'typed while loading',
      target: 'recette',
    });
  });

  it('starts the next Gate with a fresh form when the run moves on before refreshing', async () => {
    const onDecide = vi.fn(() => new Promise<void>(() => {}));
    const waitingOn = (gate: string) => mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [mkResult({ step_name: gate, step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' })],
    });
    const steps = [
      mkStep({ name: 'a', step_type: { type: 'Gate' } }),
      mkStep({ name: 'b', step_type: { type: 'Gate' } }),
    ];
    const { container, rerender } = render(
      <RunDetail run={waitingOn('a')} workflowSteps={steps} onDelete={() => {}} onDecide={onDecide} />,
    );
    await act(async () => {
      fireEvent.change(container.querySelector('textarea')!, { target: { value: 'about A' } });
    });
    const approve = () => screen.getByText(/wf\.gate\.approve$/).closest('button') as HTMLButtonElement;
    await act(async () => { approve().click(); });
    expect(approve().disabled).toBe(true);
    rerender(<RunDetail run={waitingOn('b')} workflowSteps={steps} onDelete={() => {}} onDecide={onDecide} />);
    expect(approve().disabled).toBe(false);
    expect((container.querySelector('textarea') as HTMLTextAreaElement).value).toBe('');
  });

  it('offers the targets of the run\'s revision, not those added to the workflow since', async () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'releve', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' }),
      ],
    });
    const edited = [
      mkStep({ name: 'releve', step_type: { type: 'Gate' }, gate_request_changes_targets: ['recette', 'develop', 'added'] }),
    ];
    vi.mocked(workflowsApi.runGateChoices).mockResolvedValueOnce(['recette', 'develop']);
    const { container } = render(
      <RunDetail run={run} workflowSteps={edited} onDelete={() => {}} onDecide={() => {}} />,
    );
    await waitFor(() => expect(container.querySelector('.wf-gate-target select')).not.toBeNull());
    const picker = container.querySelector('.wf-gate-target select') as HTMLSelectElement;
    expect(Array.from(picker.options).map(o => o.value)).toEqual(['recette', 'develop']);
    expect(workflowsApi.runGateChoices).toHaveBeenCalledWith(run.workflow_id, run.id);
  });

  it('shows no target picker for a gate with a single target', () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'releve', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' }),
      ],
    });
    const steps = [mkStep({ name: 'releve', step_type: { type: 'Gate' }, gate_request_changes_target: 'recette' })];
    const { container } = render(
      <RunDetail run={run} workflowSteps={steps} onDelete={() => {}} onDecide={() => {}} />,
    );
    expect(container.querySelector('.wf-gate-target')).toBeNull();
  });

  it('blocks request_changes when comment is empty (UX guard before API)', async () => {
    const onDecide = vi.fn().mockResolvedValue(undefined);
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'gate', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} onDecide={onDecide} />);
    const changesBtn = screen.getByText(/wf\.gate\.requestChanges/).closest('button')!;
    await act(async () => {
      changesBtn.click();
    });
    expect(onDecide).not.toHaveBeenCalled();
    // Inline error visible to operator after the React state flush.
    expect(screen.getByText('refusal.runGateComment')).toBeInTheDocument();
  });

  // 0.8.3 — Feasibility-Gated triage manifest rendering. When the
  // review_triage Gate's message wraps a triage manifest, the raw
  // JSON dump is replaced by a structured panel with one collapsible
  // section per category. Non-triage Gates fall back to the raw text.
  it('renders the structured triage panel when message wraps a manifest', () => {
    const manifest = {
      clear: [
        { id: 'brand-enum', what: 'Create Brand backed enum', where: 'src/Enum/Brand.php' },
      ],
      decided: [
        {
          id: 'brand-context-impl',
          what: 'How to inject brand context',
          chosen: 'Stateful service',
          why: 'Matches existing LocaleService pattern',
          options_considered: ['Request attribute', 'Compiler pass'],
        },
      ],
      mocked: [
        {
          id: 'adobe-dtm',
          what: 'Adobe DTM URLs',
          placeholder: 'legacy values lifted from front_acme',
          strategy: 'Replace with Data team confirmation',
          revisit_when: 'Data team responds',
        },
      ],
      blocked: [
        {
          id: 'visitor-ns',
          what: 'Acme News visitorNamespace',
          why: 'Not present in legacy codebase',
          needed_from: 'Data team',
          workaround: 'Empty-string KRONN-MOCKED placeholder',
        },
      ],
      files_touched: ['src/Enum/Brand.php', 'src/Listener/BrandListener.php'],
    };
    const message = `Triage manifest produced. Review the four categories below before approving:\n\n${JSON.stringify(manifest)}\n\n- Approve\n- Request changes`;
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'review_triage', step_kind: 'Gate', status: 'WaitingApproval', output: message }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    // Structured panel mounts (vs. .wf-gate-message that holds raw text on non-triage gates)
    expect(container.querySelector('.wf-triage-manifest')).not.toBeNull();
    // Each of the four section headers is rendered with its count badge
    expect(screen.getByText(/wf\.gate\.triage\.clear/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.triage\.decided/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.triage\.mocked/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.triage\.blocked/)).toBeInTheDocument();
    // Per-entry surface: id + chosen line for the `decided` entry
    expect(screen.getByText('brand-context-impl')).toBeInTheDocument();
    expect(screen.getByText('Stateful service')).toBeInTheDocument();
    // Per-entry surface for `blocked`: needed_from is the killer field the
    // user reads to know which team to ping
    expect(screen.getByText('Data team')).toBeInTheDocument();
    // files_touched collapsible footer summarizes the count
    expect(screen.getByText(/wf\.gate\.triage\.filesTouched:2/)).toBeInTheDocument();
    // Decision buttons still wired below the manifest panel
    expect(screen.getByText(/wf\.gate\.approve/)).toBeInTheDocument();
  });

  it('falls back to the raw message when the gate is not a triage gate', () => {
    // A plain "approve to deploy?" Gate with no embedded JSON must NOT
    // trigger the structured panel — defensive against false positives.
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({
          step_name: 'pause_pre_merge',
          step_kind: 'Gate',
          status: 'WaitingApproval',
          output: 'Approve the merge to main?',
        }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    expect(container.querySelector('.wf-triage-manifest')).toBeNull();
    expect(container.querySelector('.wf-gate-message')!.textContent)
      .toContain('Approve the merge to main?');
  });

  // ── TriageManifestPanel edge cases (0.8.3, TD-270) ─────────────────
  //
  // Beyond the "happy path" + "fallback to raw text" tests above, the
  // panel has its own rendering branches: empty categories, missing
  // files_touched, options_considered absent, and the toggle behavior
  // (sections collapse + expand). These tests pin them so a future
  // refactor of the panel doesn't silently break the empty-state UX.

  const buildTriageMsg = (manifest: object) =>
    `Review:\n\n${JSON.stringify(manifest)}\n\n- Approve`;

  it('renders all 4 section headers even when categories are empty', () => {
    // An empty manifest is degenerate but valid — the agent classified
    // everything as clear and one category happened to be empty. The
    // panel must still render the headers with count=0 (silently
    // hiding them would mask "the agent found nothing here", which
    // IS the operator's signal that the run is over-confident).
    const msg = buildTriageMsg({ clear: [], decided: [], mocked: [], blocked: [] });
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'review_triage', step_kind: 'Gate', status: 'WaitingApproval', output: msg }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    expect(container.querySelector('.wf-triage-manifest')).not.toBeNull();
    // All 4 section headers present
    expect(screen.getByText(/wf\.gate\.triage\.clear/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.triage\.decided/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.triage\.mocked/)).toBeInTheDocument();
    expect(screen.getByText(/wf\.gate\.triage\.blocked/)).toBeInTheDocument();
    // 4 count badges showing 0
    const counts = container.querySelectorAll('.wf-triage-cat-count');
    expect(counts).toHaveLength(4);
    counts.forEach(el => expect(el.textContent).toBe('0'));
  });

  it('omits the files_touched footer when manifest has no files', () => {
    // files_touched is optional; when absent (or empty) the footer
    // must be hidden so it doesn't bait the operator into expanding
    // an empty list.
    const msg = buildTriageMsg({
      clear: [{ id: 'a', what: 'A' }], decided: [], mocked: [], blocked: [],
    });
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'review_triage', step_kind: 'Gate', status: 'WaitingApproval', output: msg }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    expect(container.querySelector('.wf-triage-files')).toBeNull();
    expect(screen.queryByText(/wf\.gate\.triage\.filesTouched/)).not.toBeInTheDocument();
  });

  it('renders the files_touched footer with count when present', () => {
    const msg = buildTriageMsg({
      clear: [], decided: [], mocked: [], blocked: [],
      files_touched: ['src/a.rs', 'src/b.rs', 'src/c.rs'],
    });
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'review_triage', step_kind: 'Gate', status: 'WaitingApproval', output: msg }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    expect(container.querySelector('.wf-triage-files')).not.toBeNull();
    // Count interpolated via i18n placeholder
    expect(screen.getByText(/wf\.gate\.triage\.filesTouched:3/)).toBeInTheDocument();
  });

  it('omits options_considered sub-collapsible when the decided entry has none', () => {
    // `options_considered` is optional — a decided entry without it
    // is fine (some decisions have no rejected alternatives worth
    // listing). The collapsible must NOT render in that case so
    // the empty UI doesn't bait the operator.
    const msg = buildTriageMsg({
      clear: [], mocked: [], blocked: [],
      decided: [{
        id: 'no-opts', what: 'simple decision', chosen: 'X', why: 'Y',
        // no options_considered
      }],
    });
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'review_triage', step_kind: 'Gate', status: 'WaitingApproval', output: msg }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    expect(container.querySelector('.wf-triage-entry-considered')).toBeNull();
    expect(screen.queryByText(/wf\.gate\.triage\.optionsConsidered/)).not.toBeInTheDocument();
  });

  it('toggles a section open ↔ closed when the summary is clicked', async () => {
    // Sections start with decided/mocked/blocked OPEN (most decisions
    // to review) and clear CLOSED (mechanical, less urgent). Clicking
    // the summary must flip the state — a regression here would
    // freeze the panel in its initial layout.
    const msg = buildTriageMsg({
      clear: [{ id: 'c1', what: 'clear entry' }],
      decided: [], mocked: [], blocked: [],
    });
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'review_triage', step_kind: 'Gate', status: 'WaitingApproval', output: msg }),
      ],
    });
    const { container } = render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    const clearSection = container.querySelector('.wf-triage-section[data-cat="clear"]') as HTMLDetailsElement;
    expect(clearSection).not.toBeNull();
    // Initial: clear is closed (mechanical, lower priority)
    expect(clearSection.open).toBe(false);
    // Click summary → opens
    const summary = clearSection.querySelector('summary')!;
    await act(async () => {
      summary.click();
    });
    expect(clearSection.open).toBe(true);
    // Click again → closes
    await act(async () => {
      summary.click();
    });
    expect(clearSection.open).toBe(false);
  });
});

describe('tryParseTriageManifest — JSON extraction from Gate message (0.8.3)', () => {
  // The parser scans the Gate message for the first `{`, brace-counts
  // to the matching `}`, parses, then validates the manifest shape.
  // These tests lock in the edge cases the brace-counter has to handle
  // — every one of them was a real risk of false-negative (manifest
  // present but parser bails) or false-positive (random JSON
  // accidentally accepted as a triage manifest).

  const validManifest = {
    clear: [{ id: 'a', what: 'A' }],
    decided: [{ id: 'b', what: 'B', chosen: 'X', why: 'Y' }],
    mocked: [],
    blocked: [],
  };

  it('returns null on empty message (defensive)', () => {
    expect(tryParseTriageManifest('')).toBeNull();
  });

  it('returns null when there is no JSON object at all', () => {
    expect(tryParseTriageManifest('Approve the merge to main?')).toBeNull();
  });

  it('returns null on malformed JSON (unclosed brace)', () => {
    // Brace-counter walks to end of string without depth=0 — must
    // return null rather than throw.
    const msg = 'prose {"clear": [{ "id": "a", "what": "A" }';
    expect(tryParseTriageManifest(msg)).toBeNull();
  });

  it('returns null when JSON is valid but not a manifest shape', () => {
    // {"foo": 1} parses fine but has no `clear/decided/mocked/blocked`
    // arrays — defensive guard against random JSON in a non-triage Gate
    // message accidentally matching the panel.
    expect(tryParseTriageManifest('Approve? {"foo": 1}')).toBeNull();
  });

  it('returns null when ANY of the 4 categories is not an array', () => {
    // All 4 array-checks must pass — missing or wrong-typed category
    // bails. Without this guard we would render `.map()` on undefined
    // and crash the panel.
    const m = { ...validManifest, blocked: 'not an array' };
    expect(tryParseTriageManifest(`x ${JSON.stringify(m)}`)).toBeNull();
  });

  it('returns null when ONE of the 4 categories is missing entirely', () => {
    const m: Record<string, unknown> = { ...validManifest };
    delete m['blocked'];
    expect(tryParseTriageManifest(`x ${JSON.stringify(m)}`)).toBeNull();
  });

  it('parses a manifest preceded by prose preamble (the real shape)', () => {
    // This is what the runner actually emits — prose + JSON on its
    // own paragraph. The parser must skip the prose and pick the
    // first `{`.
    const msg = `Triage manifest produced. Review the categories:\n\n${JSON.stringify(validManifest)}\n\n- Approve...`;
    const m = tryParseTriageManifest(msg);
    expect(m).not.toBeNull();
    expect(m!.decided[0].id).toBe('b');
  });

  it('handles braces inside string values without mis-counting', () => {
    // The brace-counter must respect strings: a `{` or `}` inside a
    // quoted value must NOT change depth, otherwise the parser stops
    // at the wrong character and trims valid JSON.
    const m = {
      clear: [{ id: 'a', what: 'String with {} braces inside' }],
      decided: [], mocked: [], blocked: [],
    };
    const parsed = tryParseTriageManifest(`x ${JSON.stringify(m)} y`);
    expect(parsed).not.toBeNull();
    expect(parsed!.clear[0].what).toContain('{}');
  });

  it('handles escaped quotes inside strings without mis-counting', () => {
    // `\"` inside a string must not terminate the string for the
    // brace-counter's string-mode tracking. JSON.stringify produces
    // this for any value containing a `"`.
    const m = {
      clear: [{ id: 'a', what: 'value with "embedded" quotes' }],
      decided: [], mocked: [], blocked: [],
    };
    const parsed = tryParseTriageManifest(`prose ${JSON.stringify(m)}`);
    expect(parsed).not.toBeNull();
    expect(parsed!.clear[0].what).toContain('embedded');
  });

  it('handles deeply nested objects inside entries', () => {
    // `decided` entries carry `options_considered` (array of strings)
    // but downstream features may push richer nested structures.
    // Parser must brace-count through all depths.
    const m = {
      clear: [], mocked: [], blocked: [],
      decided: [{
        id: 'x', what: 'y', chosen: 'z', why: 'w',
        options_considered: ['opt1', 'opt2', 'opt3'],
      }],
    };
    const parsed = tryParseTriageManifest(`x ${JSON.stringify(m)}`);
    expect(parsed).not.toBeNull();
    expect(parsed!.decided[0].options_considered).toHaveLength(3);
  });

  it('returns null when all categories are present but empty arrays — wait, this is valid', () => {
    // Empty manifest is a degenerate but VALID shape (every entry
    // classifies as clear and the agent emitted nothing).
    // Important: parser accepts; panel handles count=0 gracefully.
    const m = { clear: [], decided: [], mocked: [], blocked: [] };
    expect(tryParseTriageManifest(`x ${JSON.stringify(m)}`)).not.toBeNull();
  });
});

describe('RunDetail — B5 (0.6.0 UX pass) WaitingApproval badge + PausedSince', () => {
  afterEach(() => { vi.useRealTimers(); });

  beforeEach(() => {
    // Freeze the clock so PausedSince is deterministic. Run started at
    // 12:00:00 + 1 step took 60s (gate enters at 12:01:00). "Now" is
    // 12:31:00 → expected pause = 30 min.
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-04-26T12:31:00Z'));
  });

  it('renders the À VALIDER badge instead of generic status when WaitingApproval', () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkResult({ step_name: 'prep', step_kind: 'Agent', duration_ms: 60000 }),
        mkResult({ step_name: 'gate', step_kind: 'Gate', status: 'WaitingApproval', output: 'OK?' }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    // The badge replaces the raw status text — explicit translation key.
    expect(screen.getByText(/wf\.runStatusToReview/)).toBeInTheDocument();
  });

  it('shows "paused for 30 min" counter using completed step durations', () => {
    const run = mkRun({
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        // Step duration: 1 minute. Pause start = run.started_at + 60s.
        mkResult({ step_name: 'prep', step_kind: 'Agent', duration_ms: 60000 }),
        mkResult({ step_name: 'gate', step_kind: 'Gate', status: 'WaitingApproval', duration_ms: 0, output: 'OK?' }),
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} onDecide={() => {}} />);
    // Translation key carries `{0}` — i18n stub `t(key, ...args)` renders
    // it as `wf.pausedMinutes:30`. Substring match is enough.
    expect(screen.getByText(/wf\.pausedMinutes:30/)).toBeInTheDocument();
    // The "0 token" badge sits next to the counter — argument commercial
    // qu'Antony a flaggé comme killer feature à mettre en avant.
    expect(screen.getByText(/wf\.pausedZeroTokens/)).toBeInTheDocument();
  });

  it('does NOT show the pause counter when run is not WaitingApproval', () => {
    const run = mkRun({
      status: 'Success',
      step_results: [mkResult({ step_name: 'main', step_kind: 'Agent' })],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.queryByText(/wf\.pausedMinutes/)).not.toBeInTheDocument();
    expect(screen.queryByText(/wf\.runStatusToReview/)).not.toBeInTheDocument();
  });
});

// ─── ProducedBranches panel (0.7.0 — surfaces commits the agent committed
//    in its worktree but couldn't push) ────────────────────────────────
describe('RunDetail — ProducedBranches panel', () => {
  it('renders when the run carries non-empty produced_branches', () => {
    const run = mkRun({
      status: 'Success',
      produced_branches: [
        {
          branch_name: 'kronn/Autobot/abcdef12',
          head_sha: 'b71d816b77f04670d6e07a937530e20d83f76010',
          ahead: 1,
          pushed_upstream: false,
        },
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    // The localized title carries the count; we use the i18n stub which
    // renders `wf.produced.title:1`.
    expect(screen.getByText(/wf\.produced\.title/)).toBeInTheDocument();
    expect(screen.getByText('kronn/Autobot/abcdef12')).toBeInTheDocument();
    // Short SHA shown (8 chars).
    expect(screen.getByText('b71d816b')).toBeInTheDocument();
    // "Local only" pill for unpushed branches.
    expect(screen.getByText(/wf\.produced\.localOnly/)).toBeInTheDocument();
  });

  it('shows the "pushed" pill when pushed_upstream=true', () => {
    const run = mkRun({
      status: 'Success',
      produced_branches: [
        {
          branch_name: 'kronn/Autobot/pushed',
          head_sha: 'aaaaaaaa11112222333344445555666677778888',
          ahead: 0,
          pushed_upstream: true,
        },
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText(/wf\.produced\.pushed/)).toBeInTheDocument();
    expect(screen.queryByText(/wf\.produced\.localOnly/)).not.toBeInTheDocument();
  });

  it('does NOT render the panel when produced_branches is empty/undefined', () => {
    const runEmpty = mkRun({ status: 'Success', produced_branches: [] });
    const { rerender } = render(<RunDetail run={runEmpty} onDelete={() => {}} />);
    expect(screen.queryByText(/wf\.produced\.title/)).not.toBeInTheDocument();
    // Same for missing field (legacy run row).
    rerender(<RunDetail run={mkRun({ status: 'Success' })} onDelete={() => {}} />);
    expect(screen.queryByText(/wf\.produced\.title/)).not.toBeInTheDocument();
  });

  const savedBranch = { branch_name: 'kronn/A/11111111', head_sha: '1'.repeat(40), ahead: 1, pushed_upstream: false };
  const showBranch = () => render(<RunDetail run={mkRun({ produced_branches: [savedBranch] })} onDelete={() => {}} />);
  const clickBranch = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

  it('translates a failed checkout, keeps Git detail folded and allows retry', async () => {
    const error = 'git worktree add failed: ' + 'branch'.repeat(30);
    vi.mocked(workflowsApi.createTestWorktree)
      .mockRejectedValueOnce(new ApiRequestError(error, 'test_worktree_create', { error }))
      .mockResolvedValueOnce({ ...savedBranch, worktree_path: '/work/test' });
    showBranch();
    clickBranch('wf.produced.test');
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('refusal.testWorktreeCreate');
    const detail = within(alert).getByText(error).closest('details');
    expect(detail).not.toBeNull();
    expect(detail).not.toHaveAttribute('open');
    clickBranch('wf.produced.test');
    expect(await screen.findByText('/work/test')).toBeVisible();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('keeps the path after cleanup fails, respects cancellation and clears the error after retry', async () => {
    vi.mocked(workflowsApi.createTestWorktree).mockResolvedValueOnce({ ...savedBranch, worktree_path: '/work/test' });
    const error = 'the test worktree was not removed: busy';
    vi.mocked(workflowsApi.deleteTestWorktree)
      .mockRejectedValueOnce(new StrongConfirmDeclined(new ApiRequestError('Confirm')))
      .mockRejectedValueOnce(new ApiRequestError(error, 'test_worktree_cleanup', { error }))
      .mockResolvedValueOnce(undefined);
    showBranch();
    clickBranch('wf.produced.test');
    await screen.findByText('/work/test');
    clickBranch('wf.produced.cleanup');
    await acceptConfirm('wf.produced.confirmCleanupAction');
    await waitFor(() => expect(screen.getByRole('button', { name: 'wf.produced.cleanup' })).toBeEnabled());
    expect(screen.queryByRole('alert')).toBeNull();
    clickBranch('wf.produced.cleanup');
    await acceptConfirm('wf.produced.confirmCleanupAction');
    expect(await screen.findByRole('alert')).toHaveTextContent('refusal.testWorktreeCleanup');
    expect(screen.getByText('/work/test')).toBeVisible();
    clickBranch('wf.produced.cleanup');
    await acceptConfirm('wf.produced.confirmCleanupAction');
    await screen.findByRole('button', { name: 'wf.produced.test' });
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByText('/work/test')).toBeNull();
  });

  it('shows the actual commit and path after reopening a run, and cleans only on confirmation', async () => {
    const cleanup = vi.mocked(workflowsApi.deleteTestWorktree).mockClear().mockResolvedValueOnce(undefined);
    const error = 'Server detail';
    const mismatch = new ApiRequestError(error, 'test_worktree_mismatch', {
      error, error_params: { head: 'abcd1234', path: '/test/checkout' },
    });
    vi.mocked(workflowsApi.createTestWorktree).mockRejectedValueOnce(mismatch);
    showBranch();
    clickBranch('wf.produced.test');
    const notice = await screen.findByRole('alert');
    expect(notice).toHaveTextContent('refusal.testWorktreeMismatch:abcd1234');
    expect(notice).toHaveTextContent('/test/checkout');
    expect(screen.queryByText('wf.produced.cdLabel')).toBeNull();
    clickBranch('wf.produced.cleanup');
    expect(await dismissConfirm()).toHaveTextContent('wf.produced.confirmCleanup:/test/checkout');
    expect(cleanup).not.toHaveBeenCalled();
    expect(notice).toBeVisible();
    clickBranch('wf.produced.cleanup');
    await acceptConfirm('wf.produced.confirmCleanupAction');
    await waitFor(() => expect(notice).not.toBeInTheDocument());
    expect(cleanup).toHaveBeenCalledWith('wf-1', 'run-1');
  });

  it('does not present the same checkout as ready on two branches', async () => {
    const error = 'Different commit';
    vi.mocked(workflowsApi.createTestWorktree)
      .mockResolvedValueOnce({ ...savedBranch, worktree_path: '/test/checkout' })
      .mockRejectedValueOnce(new ApiRequestError(error, 'test_worktree_mismatch', {
        error, error_params: { head: savedBranch.head_sha, path: '/test/checkout' },
      }));
    const other = { ...savedBranch, branch_name: 'other', head_sha: '2'.repeat(40) };
    render(<RunDetail run={mkRun({ produced_branches: [savedBranch, other] })} onDelete={() => {}} />);
    fireEvent.click(screen.getAllByRole('button', { name: 'wf.produced.test' })[0]);
    await screen.findByText('wf.produced.cdLabel');
    clickBranch('wf.produced.test');
    expect(await screen.findByRole('alert')).toHaveTextContent(savedBranch.head_sha);
    expect(screen.queryByText('wf.produced.cdLabel')).toBeNull();
    expect(screen.getAllByText('wf.produced.cleanup')).toHaveLength(1);
  });

  it('offers no cleanup when the checkout cannot be verified', async () => {
    const error = 'Cannot read HEAD';
    vi.mocked(workflowsApi.createTestWorktree)
      .mockRejectedValueOnce(new ApiRequestError(error, 'test_worktree_unverified', { error }));
    showBranch();
    clickBranch('wf.produced.test');
    expect(await screen.findByRole('alert')).toHaveTextContent('refusal.testWorktreeUnverified');
    expect(screen.queryByText('wf.produced.cleanup')).toBeNull();
  });

  it.each([
    ['not_found', 'refusal.testWorktreeNotFound'],
    ['internal', 'refusal.testWorktreeInternal'],
    [undefined, 'Old server detail'],
  ])('keeps the existing %s lookup contract and older servers readable', async (code, message) => {
    const error = 'Old server detail';
    vi.mocked(workflowsApi.createTestWorktree).mockRejectedValueOnce(new ApiRequestError(error, code, { error }));
    showBranch();
    clickBranch('wf.produced.test');
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(message);
    expect(alert.querySelectorAll('details')).toHaveLength(code ? 1 : 0);
  });

  it('forgets a checkout when opening another run with the same branch', async () => {
    vi.mocked(workflowsApi.createTestWorktree).mockResolvedValueOnce({ ...savedBranch, worktree_path: '/work/test' });
    const { rerender } = showBranch();
    clickBranch('wf.produced.test');
    await screen.findByText('/work/test');
    rerender(<RunDetail run={mkRun({ id: 'run-2', produced_branches: [savedBranch] })} onDelete={() => {}} />);
    expect(screen.queryByText('/work/test')).toBeNull();
    expect(screen.getByRole('button', { name: 'wf.produced.test' })).toBeEnabled();
  });

  it('renders one row per branch when there are several', () => {
    const run = mkRun({
      status: 'Success',
      produced_branches: [
        { branch_name: 'kronn/A/11111111', head_sha: '1'.repeat(40), ahead: 1, pushed_upstream: false },
        { branch_name: 'kronn/A/22222222', head_sha: '2'.repeat(40), ahead: 2, pushed_upstream: true },
      ],
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.getByText('kronn/A/11111111')).toBeInTheDocument();
    expect(screen.getByText('kronn/A/22222222')).toBeInTheDocument();
  });
});

describe('RunDetail — sub-workflow provenance', () => {
  it('shows a clickable provenance pill resolving to the parent workflow', () => {
    const onNav = vi.fn();
    const run = mkRun({
      run_type: 'subworkflow',
      parent_run_id: 'parent-run-9',
      parent_workflow_id: 'cron-wf',
      parent_workflow_name: 'PR Review cron v2',
      parent_run_started_at: '2026-07-06T06:13:00Z',
    });
    render(<RunDetail run={run} onDelete={() => {}} onNavigateToWorkflow={onNav} />);
    const pill = screen.getByText('PR Review cron v2');
    expect(pill).toBeInTheDocument();
    fireEvent.click(pill);
    expect(onNav).toHaveBeenCalledWith('cron-wf');
  });

  it('opens the parent workflow in a new tab on a Ctrl-click, without navigating in the app', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onNav = vi.fn();
    const run = mkRun({
      run_type: 'subworkflow',
      parent_run_id: 'parent-run-9',
      parent_workflow_id: 'cron-wf',
      parent_workflow_name: 'PR Review cron v2',
    });
    render(<RunDetail run={run} onDelete={() => {}} onNavigateToWorkflow={onNav} />);
    fireEvent.click(screen.getByText('PR Review cron v2'), { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/workflows/cron-wf`, '_blank', 'noopener,noreferrer');
    expect(onNav).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('renders no provenance pill for a top-level run', () => {
    const run = mkRun({ run_type: 'linear' });
    render(<RunDetail run={run} onDelete={() => {}} onNavigateToWorkflow={() => {}} />);
    expect(screen.queryByText(/PR Review cron/)).not.toBeInTheDocument();
  });

  it('shows the pill but disables navigation when parent workflow id is absent', () => {
    const onNav = vi.fn();
    const run = mkRun({
      run_type: 'subworkflow',
      parent_workflow_name: 'Orphan Parent',
      parent_workflow_id: null,
    });
    render(<RunDetail run={run} onDelete={() => {}} onNavigateToWorkflow={onNav} />);
    const pill = screen.getByText('Orphan Parent');
    fireEvent.click(pill);
    expect(onNav).not.toHaveBeenCalled();
  });
});

describe('RunDetail — the run total counts every execution', () => {
  const reason = mkResult({
    step_name: 'reason', tokens_used: 17635,
    agent_provenance: { attempts: [{ cost_usd: 1.4 }], selected_attempt: 1 } as unknown as StepResult['agent_provenance'],
  });
  const run = mkRun({ tokens_used: 17635, step_results: [reason] });

  it('shows the steps alone when no step ran a shadow', () => {
    render(<RunDetail run={run} onDelete={vi.fn()} />);
    const total = screen.getByTestId('wf-run-total');
    expect(total.textContent).toContain(`${(17635).toLocaleString()} wf.tokensTotal`);
    expect(total.textContent).toContain('$1.40');
    expect(total.getAttribute('title')).toBe('wf.tokensTotalHint');
  });

  it('adds the shadows and the merge, tokens and cost', () => {
    const shadowSteps = [{
      step_name: 'reason', result_index: 0,
      shadows: [{ tokens_used: 39799, cost_usd: 0 }, { tokens_used: 58717, cost_usd: 0.15 }],
      merge: { tokens_used: 7876, cost_usd: 1.42 },
    }] as unknown as StepShadowComparison[];
    render(<RunDetail run={run} shadowSteps={shadowSteps} onDelete={vi.fn()} />);
    const total = screen.getByTestId('wf-run-total');
    expect(total.textContent).toContain(`${(17635 + 39799 + 58717).toLocaleString()} wf.tokensTotal`);
    expect(total.textContent).toContain('$2.97');
    expect(total.textContent).not.toContain('\u2265');
    expect(total.getAttribute('title')).toContain('wf.tokensTotalShadows:');
  });

  it('marks the cost as a floor when a shadow gave none', () => {
    const shadowSteps = [{ step_name: 'reason', result_index: 0, shadows: [{ tokens_used: 900, cost_usd: null }] }] as unknown as StepShadowComparison[];
    render(<RunDetail run={run} shadowSteps={shadowSteps} onDelete={vi.fn()} />);
    expect(screen.getByTestId('wf-run-total').textContent).toContain('\u2265 $1.40');
  });
});

describe('Artifact publication after failure', () => {
  it('distinguishes published, missing and rejected datasets while retaining the original failure', () => {
    const report = [{ step: 'send', published: ['pages'], missing: ['advice'], refused: ['metrics'] }];
    const run = mkRun({
      status: 'Failed',
      step_results: [mkResult({ step_name: 'advise', status: 'Failed', output: 'Model unavailable' })],
      state: { '__kronn.artifact_publication': JSON.stringify(report) },
    });
    render(<RunDetail run={run} onDelete={() => {}} />);
    const notice = screen.getByTestId('wf-publication');
    expect(notice).toHaveTextContent('wf.publishAfterFailure.step:send');
    expect(notice).toHaveTextContent('wf.publishAfterFailure.published:pages');
    expect(notice).toHaveTextContent('wf.publishAfterFailure.missing:advice');
    expect(notice).toHaveTextContent('wf.publishAfterFailure.refused:metrics');
    expect(screen.getByText('Model unavailable')).toBeInTheDocument();
  });

  it('does not claim publication from an unreadable record', () => {
    const run = mkRun({ status: 'Failed', state: { '__kronn.artifact_publication': '[{"published":"bad"}]' } });
    render(<RunDetail run={run} onDelete={() => {}} />);
    expect(screen.queryByTestId('wf-publication')).toBeNull();
  });
});
