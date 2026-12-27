import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { UnsafeExecStep, Workflow, WorkflowBlocker, WorkflowReadiness } from '../../../types/generated';

const unsafeSteps = vi.fn();
const readiness = vi.fn();
const listQuickExecs = vi.fn();
const activateQuickExec = vi.fn();
const activateQuickExecs = vi.fn();
const updateWorkflow = vi.fn();
const reenableWorkflows = vi.fn();
vi.mock('../../../lib/api', () => ({
  workflows: {
    unsafeSteps: (...args: unknown[]) => unsafeSteps(...args),
    readiness: (...args: unknown[]) => readiness(...args),
    update: (...args: unknown[]) => updateWorkflow(...args),
    reenable: (...args: unknown[]) => reenableWorkflows(...args),
  },
  quickExecs: {
    list: (...args: unknown[]) => listQuickExecs(...args),
    activate: (...args: unknown[]) => activateQuickExec(...args),
    activateBatch: (...args: unknown[]) => activateQuickExecs(...args),
  },
}));
// The specs read the keys; one renders with a real locale to read what a human reads.
const i18n = vi.hoisted(() => ({ dict: null as Record<string, string> | null }));
vi.mock('../../../lib/I18nContext', () => {
  const t = (key: string, ...args: unknown[]) => {
    const text = i18n.dict?.[key];
    return text === undefined ? [key, ...args].join('|') : text.replace(/\{(\d+)\}/g, (_, at: string) => String(args[Number(at)]));
  };
  const tp = (key: string, count: number, ...args: (string | number)[]) =>
    t(i18n.dict ? `${key}.${count === 1 ? 'one' : 'other'}` : key, count, ...args);
  return { useT: () => ({ t, tp }) };
});

import { UnsafeStepsPanel } from '../UnsafeStepsPanel';

const workflow = { id: 'wf-1', name: 'PR review' } as Workflow;
const fixable: UnsafeExecStep = {
  step_name: 'greet',
  on_failure: false,
  phase: 'main',
  command: 'bash',
  args: ['-c', 'echo {{issue.title}}'],
  placeholder: '{{issue.title}}',
  reason: 'inline_code_interpolation',
  suggested_args: ['-c', 'echo "$1"', '_', '{{issue.title}}'],
  manual_fix: null,
  agent_written: false,
};
const manual: UnsafeExecStep = {
  ...fixable,
  step_name: 'heredoc',
  args: ['-c', 'cat <<EOF\n{{issue.title}}\nEOF'],
  suggested_args: null,
  manual_fix: 'correction manuelle requise : le script contient un heredoc',
};

describe('UnsafeStepsPanel', () => {
  beforeEach(() => {
    unsafeSteps.mockReset();
    readiness.mockReset();
    readiness.mockResolvedValue(null);
    // A call recorded by one spec must not satisfy or break the next.
    activateQuickExec.mockReset();
  });

  it('renders nothing when every step is safe', async () => {
    unsafeSteps.mockResolvedValue([]);
    const { container } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    await waitFor(() => expect(unsafeSteps).toHaveBeenCalledWith('wf-1'));
    expect(container).toBeEmptyDOMElement();
  });

  it('approves nothing while the lines shown come from an older version', async () => {
    const line = { ...fixable, suggested_args: null, agent_written: true, reason: 'unmodelled_program' } as UnsafeExecStep;
    unsafeSteps.mockResolvedValueOnce([line]);
    const { rerender } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={vi.fn()} />);
    const approve = await screen.findByRole('button', { name: 'wf.unsafeApprove' });
    expect(approve).toBeEnabled();
    let answer: (lines: UnsafeExecStep[]) => void = () => {};
    unsafeSteps.mockReturnValueOnce(new Promise<UnsafeExecStep[]>(done => { answer = done; }));
    rerender(<UnsafeStepsPanel workflow={{ ...workflow }} onApply={vi.fn()} onApprove={vi.fn()} />);
    expect(approve).toBeDisabled();
    answer([line]);
    await waitFor(() => expect(approve).toBeEnabled());
  });

  it('shows the diff on request and applies only on click', async () => {
    unsafeSteps.mockResolvedValue([fixable]);
    const onApply = vi.fn().mockResolvedValue(undefined);
    render(<UnsafeStepsPanel workflow={workflow} onApply={onApply} />);

    await screen.findByText('{{issue.title}}');
    expect(screen.queryByText('wf.unsafeApply')).toBeNull();
    fireEvent.click(screen.getByText('wf.unsafeSuggest'));
    expect(screen.getByText(/\+ bash \["-c","echo \\"\$1\\"","_","\{\{issue.title\}\}"\]/)).toBeDefined();
    expect(onApply).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText('wf.unsafeApply'));
    await waitFor(() => expect(onApply).toHaveBeenCalledWith(fixable));
  });

  it('shows a line an agent wrote with its approval, and approves on click', async () => {
    const pending: UnsafeExecStep = {
      ...fixable,
      step_name: 'plan',
      args: ['-c', 'terraform plan "$1"', '_', '{{x}}'],
      placeholder: '{{x}}',
      reason: 'unmodelled_program',
      suggested_args: null,
      manual_fix: 'écrite par un agent',
      agent_written: true,
    };
    unsafeSteps.mockResolvedValue([pending]);
    const onApprove = vi.fn().mockResolvedValue(undefined);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={onApprove} />);

    expect(await screen.findByText(/wf\.unsafeAgentWritten/)).toBeDefined();
    // A missing approval is not presented as a value inside code.
    expect(screen.getByRole('heading').textContent).toContain('wf.approvalTitle');
    expect(screen.getByText('wf.approvalIntro')).toBeDefined();
    expect(screen.queryByText('wf.unsafeIntro')).toBeNull();
    expect(screen.queryByText('wf.unsafeHow')).toBeNull();
    expect(screen.queryByLabelText('wf.unsafeAgentPromptLabel')).toBeNull();
    // KT-1490 — the waiting line shows what it runs and its activate button at once.
    expect(screen.queryByText('wf.approvalReview')).toBeNull();
    // It explains the activation, not the manual fix of a line Kronn cannot rewrite.
    expect(screen.getByText('wf.unsafeActivationExplain|bash')).toBeDefined();
    expect(screen.queryByText('wf.unsafeManual')).toBeNull();
    expect(screen.queryByText('écrite par un agent')).toBeNull();
    // The step line reads as a command in the shared code block, not as raw JSON.
    const line = screen.getByText(`bash -c 'terraform plan "$1"' _ {{x}}`);
    expect(line.tagName).toBe('PRE');
    expect(line.classList.contains('qe-command')).toBe(true);
    expect(line.textContent).not.toContain('[');
    // Waiting for an activation is not a failure: neutral frame, not the error one.
    expect(screen.getByRole('alert').getAttribute('data-tone')).toBe('neutral');
    fireEvent.click(screen.getByText('wf.unsafeApprove'));
    await waitFor(() => expect(onApprove).toHaveBeenCalledWith(pending));
  });

  // KT-2713 — one save, so one confirmation, for every waiting step.
  it('activates every waiting step at once, only when there are several', async () => {
    const waiting = (step_name: string, phase = 'main'): UnsafeExecStep => ({
      ...fixable, step_name, phase, placeholder: '', reason: 'unmodelled_program', suggested_args: null, approval_hash: `${step_name}:${phase}`,
    });
    const onApprove = vi.fn().mockResolvedValue(undefined);
    const both = [waiting('setup'), waiting('validate')];
    unsafeSteps.mockResolvedValue(both);
    const { unmount } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={onApprove} />);
    fireEvent.click(await screen.findByText('wf.unsafeApproveAll'));
    await waitFor(() => expect(onApprove).toHaveBeenCalledExactlyOnceWith(...both));
    unmount();

    // Two lines of one step are one approval.
    const lines = [waiting('setup'), waiting('setup', 'setup')];
    unsafeSteps.mockResolvedValue(lines);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={onApprove} />);
    const [button] = await screen.findAllByText('wf.unsafeApprove');
    expect(screen.queryByText('wf.unsafeApproveAll')).toBeNull();
    fireEvent.click(button!);
    await waitFor(() => expect(onApprove).toHaveBeenLastCalledWith(...lines));
  });

  it('offers no automatic rewrite when the fix is manual', async () => {
    unsafeSteps.mockResolvedValue([manual]);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    await screen.findByText('heredoc');
    expect(screen.queryByText('wf.unsafeSuggest')).toBeNull();
    fireEvent.click(screen.getByText('wf.unsafeHow'));
    expect(screen.getByText('wf.unsafeManual')).toBeDefined();
    expect(screen.getByText(manual.manual_fix!)).toBeDefined();
    expect(screen.queryByText('wf.unsafeApply')).toBeNull();
  });

  it('names the CollectApiData source of an inline Quick Exec', async () => {
    unsafeSteps.mockResolvedValue([{ ...fixable, step_name: 'collect', phase: 'source', source_alias: 'ticket' }]);
    const onApply = vi.fn().mockResolvedValue(undefined);
    render(<UnsafeStepsPanel workflow={workflow} onApply={onApply} />);
    await screen.findByText('collect');
    expect(screen.getByText(/wf\.unsafeSource/)).toBeDefined();
    fireEvent.click(screen.getByText('wf.unsafeSuggest'));
    fireEvent.click(screen.getByText('wf.unsafeApply'));
    await waitFor(() => expect(onApply).toHaveBeenCalledWith(expect.objectContaining({ source_alias: 'ticket' })));
  });

  it('offers a prompt for an agent listing every step that needs a manual fix', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    const second = { ...manual, step_name: 'write_ctx', phase: 'stdin' as const, placeholder: '{{steps.whoami.data.login}}' };
    unsafeSteps.mockResolvedValue([fixable, manual, second]);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);

    const prompt = await screen.findByLabelText('wf.unsafeAgentPromptLabel');
    const text = prompt.textContent ?? '';
    expect(text).toContain('wf.unsafeAgentPrompt|2|PR review|wf-1|');
    expect(text).toContain(`- heredoc : {{issue.title}} — ${manual.manual_fix}`);
    expect(text).toContain('- write_ctx (stdin) : {{steps.whoami.data.login}}');
    expect(text).not.toContain('- greet');

    fireEvent.click(screen.getByText('wf.unsafeAgentCopy'));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(text));
    expect(await screen.findByText('wf.unsafeAgentCopied')).toBeDefined();
  });

  it('offers no agent prompt when every step has an automatic fix', async () => {
    unsafeSteps.mockResolvedValue([fixable]);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    await screen.findByText('greet');
    expect(screen.queryByLabelText('wf.unsafeAgentPromptLabel')).toBeNull();
  });

  it('presents a value inside code as an interpolation, not as an approval', async () => {
    unsafeSteps.mockResolvedValue([fixable]);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    await screen.findByText('greet');
    expect(screen.getByRole('heading').textContent).toContain('wf.unsafeTitle');
    // Unsafe code keeps the error frame.
    expect(screen.getByRole('alert').getAttribute('data-tone')).toBe('error');
    expect(screen.getByText('wf.unsafeIntro')).toBeDefined();
    expect(screen.queryByText('wf.approvalIntro')).toBeNull();
  });

  it('names blocked sub-workflows and rollbacks even when this workflow has none', async () => {
    const blocker = (workflow_id: string, workflow_name: string, human_only: boolean): WorkflowBlocker => ({
      workflow_id, workflow_name, step: 's', on_failure: workflow_name === 'WF2', kind: human_only ? 'human_approval' : 'missing_child',
      message: 'm', action: 'a', human_only,
    });
    const verdict: WorkflowReadiness = {
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [blocker('wf-2', 'WF2', true), blocker('wf-2', 'WF2', true), blocker('wf-3', 'WF3', false)],
      human_approval_count: 2, checked_workflow_ids: ['wf-1', 'wf-2', 'wf-3'], summary: 'NOT READY',
    };
    unsafeSteps.mockResolvedValue([]);
    readiness.mockResolvedValue(verdict);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    const chain = await screen.findByTestId('readiness-chain');
    expect(chain.textContent).toContain('wf.readinessChildItem|2|WF2|2');
    expect(chain.textContent).toContain('wf.readinessChildCount|1|WF3');
    expect(chain.textContent).not.toContain('wf.readinessChildItem|1|WF3');
    expect(readiness).toHaveBeenCalledWith('wf-1');
  });

  it('stays hidden when the chain is ready', async () => {
    unsafeSteps.mockResolvedValue([]);
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: true, blockers: [],
      human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: 'READY',
    });
    const { container } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    await waitFor(() => expect(readiness).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it("shows this workflow's own blockers the unsafe list does not cover, once", async () => {
    const script: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'run_tool', on_failure: false,
      kind: 'human_approval', phase: 'script', message: '`tool.py` has no approved hash yet.',
      action: 'Ask a human to open the step and save it.', human_only: true,
    };
    const duplicate: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'greet', on_failure: false,
      kind: 'unsafe_interpolation', phase: 'main', reason: 'inline_code_interpolation',
      message: 'dup', action: 'Rewrite', human_only: false,
    };
    unsafeSteps.mockResolvedValue([]);
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [script], human_approval_count: 1, checked_workflow_ids: ['wf-1'], summary: 'NOT READY',
    });
    const { unmount } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    const alert = await screen.findByRole('alert');
    expect(alert.getAttribute('aria-label')).toBe('wf.approvalTitle|wf.approvalPanelName');
    const local = screen.getByTestId('readiness-local');
    expect(local.textContent).toContain('run_tool');
    expect(local.textContent).toContain('(script)');
    expect(local.textContent).toContain(script.message);
    expect(local.textContent).toContain(script.action);
    // No reason code: the kind, read by a human.
    expect(screen.getByTestId('blocker-reason')).toHaveTextContent('wf.blockerKind.human_approval');
    // A step with no Quick Exec to activate: its action line is the one the
    // neutral tone recolours, inside the neutral frame.
    expect(alert.getAttribute('data-tone')).toBe('neutral');
    const action = screen.getByText(script.action);
    expect(action.classList.contains('wf-unsafe-manual')).toBe(true);
    expect(alert.contains(action)).toBe(true);
    unmount();

    unsafeSteps.mockResolvedValue([fixable]);
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [duplicate], human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: 'NOT READY',
    });
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    await screen.findByText('greet');
    await waitFor(() => expect(readiness).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId('readiness-local')).toBeNull();
    expect(screen.queryByText('dup')).toBeNull();
  });

  it('activates a saved Quick Exec source on the Quick Exec itself, then rechecks', async () => {
    unsafeSteps.mockResolvedValue([]);
    const blocker: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'cw-start', on_failure: false,
      kind: 'human_approval', phase: 'source', reason: 'unmodelled_program',
      message: 'Action rapide CLI « CloudWatch » : `{{from}}` est passé à `aws`…',
      action: 'Ask a human to approve this saved Quick Exec', human_only: true,
      quick_exec: { id: 'qe-cw', name: 'CloudWatch', source_alias: 'q', program: 'aws' },
    };
    readiness
      .mockResolvedValueOnce({ workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false, blockers: [blocker], human_approval_count: 1, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness)
      .mockResolvedValue({ workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: true, blockers: [], human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness);
    listQuickExecs.mockResolvedValue([{
      id: 'qe-cw', name: 'CloudWatch', icon: '🔎', description: '', project_id: 'p1', command: 'aws',
      args: ['logs', '{{from}}'], timeout_secs: 30, output_format: 'json', variables: [], pinned: false,
      created_at: 'now', updated_at: 'now',
    }]);
    activateQuickExec.mockResolvedValue({});
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);

    const approve = await screen.findByText('wf.qeApprove|CloudWatch|aws');
    // The Quick Exec line is the shared code block, and the frame is neutral.
    const line = screen.getByText('aws logs {{from}}');
    expect(line.tagName).toBe('PRE');
    expect(line.classList.contains('qe-command')).toBe(true);
    expect(screen.getByRole('alert').getAttribute('data-tone')).toBe('neutral');
    expect(activateQuickExec).not.toHaveBeenCalled();
    fireEvent.click(approve);
    // KT-1490 — the human's activation names the line they read.
    await waitFor(() => expect(activateQuickExec).toHaveBeenCalledWith('qe-cw', expect.objectContaining({
      command: 'aws', args: ['logs', '{{from}}'], variables: [],
    })));
    await waitFor(() => expect(readiness).toHaveBeenCalledTimes(2));
  });

  it('shows the line it activates; a line changed between render and click is refused and the new line shown', async () => {
    unsafeSteps.mockResolvedValue([]);
    const blocker: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'cw-start', on_failure: false,
      kind: 'human_approval', phase: 'source', reason: 'unmodelled_program',
      message: 'Action rapide CLI « CloudWatch »', action: '', human_only: true,
      quick_exec: { id: 'qe-cw', name: 'CloudWatch', source_alias: 'q', program: 'aws' },
    };
    const blocked = { workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false, blockers: [blocker], human_approval_count: 1, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness;
    readiness.mockResolvedValue(blocked);
    const saved = (args: string[]) => [{
      id: 'qe-cw', name: 'CloudWatch', icon: '🔎', description: '', project_id: 'p1', command: 'aws',
      args, timeout_secs: 30, output_format: 'json', variables: [], pinned: false,
      created_at: 'now', updated_at: 'now',
    }];
    listQuickExecs.mockReset();
    activateQuickExec.mockReset();
    listQuickExecs.mockResolvedValue(saved(['logs', '{{from}}']));
    activateQuickExec.mockRejectedValue(new Error('La ligne a changé'));
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);

    const approve = await screen.findByText('wf.qeApprove|CloudWatch|aws');
    expect(screen.getByText('aws logs {{from}}')).toBeDefined();
    // The agent rewrites the line after the panel rendered.
    listQuickExecs.mockResolvedValue(saved(['iam', 'delete-user', '{{from}}']));
    fireEvent.click(approve);
    await waitFor(() => expect(activateQuickExec).toHaveBeenCalledWith('qe-cw', expect.objectContaining({
      command: 'aws', args: ['logs', '{{from}}'], variables: [],
    })));
    await waitFor(() => expect(screen.getByTestId('readiness-quick-exec').textContent).toContain('a changé'));
    expect(await screen.findByText('aws iam delete-user {{from}}')).toBeDefined();
    expect(activateQuickExec).toHaveBeenCalledTimes(1);
  });

  // KT-2212 round 12 — a saved Quick Exec whose stored command the save rules
  // now refuse is shown with « edit the line »: no approve button, and it is
  // left out of « Tout activer », which counts only the activatable lines.
  it('never offers a stale Quick Exec for activation, alone or in « Tout activer »', async () => {
    unsafeSteps.mockResolvedValue([]);
    const stale: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'collect', on_failure: false,
      kind: 'validation_error', phase: 'source', reason: 'stale_command',
      message: 'Quick Exec « Wrapped » refused: its stored command `nice` is no longer accepted',
      action: 'Edit the Quick Exec line', human_only: false,
      quick_exec: { id: 'qe-stale', name: 'Wrapped', source_alias: 'w', program: 'nice' },
    };
    const waiting: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'cw-start', on_failure: false,
      kind: 'human_approval', phase: 'source', reason: 'unmodelled_program',
      message: 'Action rapide CLI « CloudWatch »', action: '', human_only: true,
      quick_exec: { id: 'qe-cw', name: 'CloudWatch', source_alias: 'q', program: 'aws' },
    };
    const second: WorkflowBlocker = {
      ...waiting, step: 'cw-end',
      quick_exec: { id: 'qe-cw2', name: 'CloudWatch end', source_alias: 'q', program: 'aws' },
    };
    readiness.mockResolvedValue({ workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false, blockers: [stale, waiting, second], human_approval_count: 2, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness);
    const line = (id: string, name: string, command: string, args: string[]) => ({
      id, name, icon: '🔎', description: '', project_id: 'p1', command,
      args, timeout_secs: 30, output_format: 'json', variables: [], pinned: false,
      created_at: 'now', updated_at: 'now',
    });
    listQuickExecs.mockReset();
    listQuickExecs.mockResolvedValue([
      line('qe-stale', 'Wrapped', 'nice', ['curl', 'https://x.test']),
      line('qe-cw', 'CloudWatch', 'aws', ['logs', '{{from}}']),
      line('qe-cw2', 'CloudWatch end', 'aws', ['logs', '{{to}}']),
    ]);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);

    const staleItem = await screen.findByTestId('readiness-quick-exec-stale');
    expect(staleItem.textContent).toContain('qeActivation.staleTitle|Wrapped');
    expect(staleItem.textContent).toContain('qeActivation.staleHint|Wrapped');
    expect(staleItem.textContent).toContain('nice curl https://x.test');
    expect(staleItem.querySelector('button')).toBeNull();
    // The refusal is written for an agent: a tooltip at most, never the text read.
    expect(screen.queryByText(/refused: its stored command/)).toBeNull();
    expect(screen.getByTitle(/refused: its stored command/)).toBeDefined();
    expect(screen.queryAllByTestId('quick-exec-waiting')).toHaveLength(2);
    // Only the two activatable lines get an approve button and the batch.
    expect(screen.getAllByTestId('readiness-quick-exec')).toHaveLength(2);
    expect(screen.queryByText(/wf\.qeApprove.*Wrapped/)).toBeNull();
    expect(screen.getByText('qeActivateAll.button|2')).toBeDefined();
  });

  // KT-2212 round 13 — a stale Exec step (its stored command the save rules
  // now refuse) never runs, so its line is no approval to give: the step shows
  // its stale blocker, with no « Approuver ».
  it('offers no approval for a line of a stale Exec step, only its stale blocker', async () => {
    const pending: UnsafeExecStep = {
      ...fixable,
      step_name: 'touch',
      args: ['touch', '{{x}}'],
      command: 'nice',
      placeholder: '{{x}}',
      reason: 'unmodelled_program',
      suggested_args: null,
      manual_fix: null,
      agent_written: true,
    };
    unsafeSteps.mockResolvedValue([pending]);
    const stale: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'touch', on_failure: false,
      kind: 'validation_error', phase: 'main', reason: 'stale_command',
      message: 'Exec step `touch`: refused — its stored command `nice` is a command wrapper',
      action: 'Edit the step', human_only: false,
    };
    readiness.mockResolvedValue({ workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false, blockers: [stale], human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness);
    const onApprove = vi.fn().mockResolvedValue(undefined);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={onApprove} />);

    expect(await screen.findByText(/its stored command `nice`/)).toBeDefined();
    expect(screen.getByText('Edit the step')).toBeDefined();
    expect(screen.queryByText('wf.unsafeApprove')).toBeNull();
    expect(screen.queryByText(/wf\.unsafeAgentWritten/)).toBeNull();
    expect(onApprove).not.toHaveBeenCalled();
  });

  // KT-2212 round 14 (N3) — a stale blocker hides only the lines of its own
  // phase and inline source: a stale setup hides the setup line, not the
  // step's main one; a stale source `a` hides `a`'s line, not `b`'s.
  it('hides only the lines of the stale phase and source, as the server does', async () => {
    const line = (phase: string, source_alias: string | undefined, placeholder: string): UnsafeExecStep => ({
      ...fixable,
      step_name: 'touch',
      phase,
      ...(source_alias !== undefined && { source_alias }),
      args: ['touch', placeholder],
      command: 'kronn-test-tool',
      placeholder,
      reason: 'unmodelled_program',
      suggested_args: null,
      manual_fix: null,
      agent_written: true,
    });
    unsafeSteps.mockResolvedValue([
      line('main', undefined, '{{main}}'),
      line('setup', undefined, '{{setup}}'),
      line('source', 'a', '{{a}}'),
      line('source', 'b', '{{b}}'),
    ]);
    const staleOf = (phase: string, source_alias?: string): WorkflowBlocker => ({
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'touch', on_failure: false,
      kind: 'validation_error', phase, reason: 'stale_command',
      ...(source_alias !== undefined && { source_alias }),
      message: `stale ${phase} ${source_alias ?? ''}`, action: 'Edit the step', human_only: false,
    });
    readiness.mockResolvedValue({ workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false, blockers: [staleOf('setup'), staleOf('source', 'a')], human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={vi.fn()} />);

    expect(await screen.findByText(/stale setup/)).toBeDefined();
    expect(screen.getAllByText('wf.unsafeApprove')).toHaveLength(2);
  });

  // KT-2212 round 14 (N4) — a step a level approved before the rule gets an
  // « Approuver »: the human's approval replaces the level's.
  it('offers an approval for a legacy level-approved step', async () => {
    unsafeSteps.mockResolvedValue([]);
    const held: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'npm', on_failure: true,
      kind: 'human_approval', reason: 'level_never_approves',
      message: 'Exec step `npm`: a trust level approved it before the rule',
      action: 'Ask a human to approve the step', human_only: true,
    };
    readiness.mockResolvedValue({ workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false, blockers: [held], human_approval_count: 1, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness);
    const onApprove = vi.fn().mockResolvedValue(undefined);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={onApprove} />);

    const button = await screen.findByText('wf.unsafeApprove');
    fireEvent.click(button);
    expect(onApprove).toHaveBeenCalledWith({ step_name: 'npm', on_failure: true });
  });

  // KT-1695 — the owner's CloudWatch case: six steps, four Quick Execs.
  describe('Quick Execs awaiting activation, listed once each', () => {
    const blockerFor = (step: string, id: string, name: string): WorkflowBlocker => ({
      workflow_id: 'wf-1', workflow_name: 'PR review', step, on_failure: false,
      kind: 'human_approval', phase: 'source', reason: 'unmodelled_program',
      message: `Action rapide CLI « ${name} »`, action: '', human_only: true,
      quick_exec: { id, name, source_alias: 'q', program: 'aws' },
    });
    const saved = (id: string, name: string, args: string[]) => ({
      id, name, icon: '🔎', description: '', project_id: 'p1', command: 'aws',
      args, timeout_secs: 30, output_format: 'json', variables: [], pinned: false,
      created_at: 'now', updated_at: 'now',
    });
    const blocked = [
      blockerFor('top-a', 'qe-top', 'Top 5xx'),
      blockerFor('top-b', 'qe-top', 'Top 5xx'),
      blockerFor('top-c', 'qe-top', 'Top 5xx'),
      blockerFor('start', 'qe-start', 'Start query'),
      blockerFor('poll', 'qe-poll', 'Poll query'),
      blockerFor('stop', 'qe-stop', 'Stop query'),
    ];

    const renderPanel = async () => {
      unsafeSteps.mockResolvedValue([]);
      readiness.mockReset();
      readiness
        .mockResolvedValueOnce({
          workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
          blockers: blocked, human_approval_count: 6, checked_workflow_ids: ['wf-1'], summary: '',
        } as WorkflowReadiness)
        .mockResolvedValue({
          workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: true,
          blockers: [], human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '',
        } as WorkflowReadiness);
      listQuickExecs.mockReset();
      listQuickExecs.mockResolvedValue([
        saved('qe-top', 'Top 5xx', ['logs', 'get-query-results', '{{query_id}}']),
        saved('qe-start', 'Start query', ['logs', 'start-query', '{{from}}', '{{to}}']),
        saved('qe-poll', 'Poll query', ['logs', 'describe-queries']),
        saved('qe-stop', 'Stop query', ['logs', 'stop-query', '--query-id', '{{query_id}}']),
      ]);
      activateQuickExec.mockResolvedValue({});
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      await screen.findByText('wf.qeApprove|Top 5xx|aws');
    };

    it('lists four cards for six steps, with the steps that use each', async () => {
      await renderPanel();
      expect(screen.getAllByTestId('readiness-quick-exec')).toHaveLength(4);
      expect(screen.getAllByText(/^wf\.qeApprove\|/)).toHaveLength(4);
      expect(screen.getByText(/qeActivation\.usedBy\|top-a, top-b, top-c/)).toBeDefined();
      expect(screen.getByText(/qeActivation\.usedBy\|start$/)).toBeDefined();
    });

    it('puts "Activate all" on the title row and opens the confirmation under it, above the cards', async () => {
      await renderPanel();
      const head = screen.getByTestId('qe-activate-all-head');
      const button = screen.getByText('qeActivateAll.button|4');
      expect(head.contains(button)).toBe(true);
      // Same row as the panel title, which comes first.
      const title = head.querySelector('h4.wf-unsafe-title') as HTMLElement;
      expect(title).not.toBeNull();
      expect(title.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      // The header is above every card.
      const firstCard = screen.getAllByTestId('readiness-quick-exec')[0];
      expect(head.compareDocumentPosition(firstCard) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      fireEvent.click(button);
      const confirmation = screen.getByTestId('qe-activate-all-confirm');
      // Right under the title, above the cards.
      expect(title.compareDocumentPosition(confirmation) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(confirmation.compareDocumentPosition(firstCard) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });

    it('opens one confirmation for the four, then activates them in one request', async () => {
      activateQuickExecs.mockReset();
      activateQuickExecs.mockResolvedValue([]);
      await renderPanel();
      fireEvent.click(screen.getByText('qeActivateAll.button|4'));
      const confirmation = screen.getByTestId('qe-activate-all-confirm');
      expect(confirmation.querySelectorAll('details')).toHaveLength(4);
      // One program for the four: one checkbox, with the existing wording.
      expect(screen.getAllByRole('checkbox')).toHaveLength(1);
      expect(screen.getByText('exec.unmodelledApprove|aws')).toBeDefined();
      const confirm = screen.getByText('qeActivateAll.confirm|4') as HTMLButtonElement;
      expect(confirm.disabled).toBe(true);
      expect(activateQuickExecs).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole('checkbox'));
      fireEvent.click(confirm);
      // KT-2212 — one request (one strong proof) for the four lines.
      await waitFor(() => expect(activateQuickExecs).toHaveBeenCalledTimes(1));
      expect(activateQuickExec).not.toHaveBeenCalled();
      const lines = activateQuickExecs.mock.calls[0][0] as { id: string; execution: unknown }[];
      expect(lines).toHaveLength(4);
      expect(lines).toContainEqual({ id: 'qe-top', execution: expect.objectContaining({
        command: 'aws', args: ['logs', 'get-query-results', '{{query_id}}'], variables: [],
      }) });
      expect(lines).toContainEqual({ id: 'qe-start', execution: expect.objectContaining({
        command: 'aws', args: ['logs', 'start-query', '{{from}}', '{{to}}'], variables: [],
      }) });
      await waitFor(() => expect(readiness).toHaveBeenCalledTimes(2));
    });

    it('keeps the per-card activation', async () => {
      await renderPanel();
      fireEvent.click(screen.getByText('wf.qeApprove|Stop query|aws'));
      await waitFor(() => expect(activateQuickExec).toHaveBeenCalledWith('qe-stop', expect.objectContaining({
        command: 'aws', args: ['logs', 'stop-query', '--query-id', '{{query_id}}'], variables: [],
      })));
      expect(activateQuickExec).toHaveBeenCalledTimes(1);
    });
  });

  describe('what a pending line says (KT-2212)', () => {
    const qeBlocker = (over: Partial<WorkflowBlocker> = {}): WorkflowBlocker => ({
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'collect', on_failure: false,
      kind: 'human_approval', phase: 'source', reason: 'unmodelled_program',
      message: 'Action rapide CLI « Compter » en attente d’activation', action: '', human_only: true,
      quick_exec: { id: 'qe-count', name: 'Compter', source_alias: 'a', program: 'wc' },
      ...over,
    });
    const waiting = (blockers: WorkflowBlocker[]) => ({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers, human_approval_count: blockers.length, checked_workflow_ids: ['wf-1'], summary: '',
    } as WorkflowReadiness);
    const exec = (id: string, name: string) => ({
      id, name, icon: '⌘', description: '', project_id: null, command: 'wc', args: ['-l', '/etc/hosts'],
      timeout_secs: 30, output_format: 'text', variables: [], pinned: false, agent_written: true,
      created_at: 'now', updated_at: 'now',
    });

    it('gives a readable reason, the code only in its tooltip', async () => {
      unsafeSteps.mockResolvedValue([]);
      const unknownBlocker = qeBlocker({ step: 'later', reason: 'a_reason_this_build_does_not_know', kind: 'validation_error' });
      delete unknownBlocker.quick_exec;
      readiness.mockResolvedValue(waiting([qeBlocker(), unknownBlocker]));
      listQuickExecs.mockResolvedValue([exec('qe-count', 'Compter')]);
      const { container } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const [known, unknown] = await screen.findAllByTestId('blocker-reason');
      expect(known).toHaveTextContent('wf.blockerReason.unmodelled_program');
      expect(known.getAttribute('title')).toBe('unmodelled_program');
      expect(unknown).toHaveTextContent('wf.blockerKind.validation_error');
      expect(container.querySelector('.wf-unsafe-item-head code')).toBeNull();
      expect(container.textContent).not.toContain('a_reason_this_build_does_not_know');
    });

    it('names a step line by its reason when it has no placeholder, and adds nothing to a waiting one', async () => {
      unsafeSteps.mockResolvedValue([
        { ...fixable, step_name: 'pipe', placeholder: '', reason: 'stdin_program', suggested_args: null, manual_fix: 'x' },
        { ...fixable, step_name: 'agent', placeholder: '', reason: 'unmodelled_program', suggested_args: null, manual_fix: 'y', agent_written: true },
      ]);
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onApprove={vi.fn()} />);
      expect(await screen.findByTestId('issue-reason')).toHaveTextContent('wf.blockerReason.stdin_program');
      expect(screen.getAllByTestId('issue-reason')).toHaveLength(1);
      expect(screen.queryByText('stdin_program')).toBeNull();
      expect(screen.queryByText('unmodelled_program')).toBeNull();
    });

    it('tells the page once a Quick Exec is activated, one by one or all at once', async () => {
      unsafeSteps.mockResolvedValue([]);
      readiness.mockResolvedValue(waiting([qeBlocker(), qeBlocker({ step: 'other', quick_exec: { id: 'qe-date', name: 'Dater', source_alias: 'b', program: 'wc' } })]));
      listQuickExecs.mockResolvedValue([exec('qe-count', 'Compter'), exec('qe-date', 'Dater')]);
      activateQuickExec.mockResolvedValue({});
      activateQuickExecs.mockReset();
      activateQuickExecs.mockResolvedValue([]);
      const onActivated = vi.fn();
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onActivated={onActivated} />);

      fireEvent.click(await screen.findByText('wf.qeApproveCode|Compter|wc'));
      await waitFor(() => expect(onActivated).toHaveBeenCalledTimes(1));

      fireEvent.click(await screen.findByText('qeActivateAll.button|2'));
      for (const box of screen.getAllByRole('checkbox')) fireEvent.click(box);
      fireEvent.click(screen.getByText('qeActivateAll.confirm|2'));
      await waitFor(() => expect(onActivated).toHaveBeenCalledTimes(2));
    });

    it('says what a Quick Exec waits for from what the page knows, not the message written for an agent', async () => {
      unsafeSteps.mockResolvedValue([]);
      readiness.mockResolvedValue(waiting([
        qeBlocker(),
        qeBlocker({ step: 'other', quick_exec: { id: 'qe-date', name: 'Dater', source_alias: 'b', program: '' } }),
      ]));
      listQuickExecs.mockResolvedValue([exec('qe-count', 'Compter'), exec('qe-date', 'Dater')]);
      const { container } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const [withProgram, withoutProgram] = await screen.findAllByTestId('quick-exec-waiting');
      expect(withProgram).toHaveTextContent('wf.qeWaitingExplain|wf.blockerReason.unmodelled_program|wc');
      expect(withoutProgram).toHaveTextContent('wf.qeWaitingExplainNoProgram|wf.blockerReason.unmodelled_program');
      expect(container.innerHTML).not.toContain('en attente d’activation');
    });

    it('reads in English with no French sentence from the backend', async () => {
      i18n.dict = (await import('../../../lib/i18n/locales/en')).default;
      try {
        unsafeSteps.mockResolvedValue([]);
        readiness.mockResolvedValue(waiting([qeBlocker({
          message: 'Action rapide CLI « Compter » en attente d’activation : ligne écrite par un agent, elle lance `wc`. '
            + 'Rien ne tourne avant qu’un humain l’active : panneau « En attente d’activation » de la page du workflow.',
        })]));
        listQuickExecs.mockResolvedValue([exec('qe-count', 'Compter')]);
        const { container } = render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
        expect(await screen.findByTestId('quick-exec-waiting')).toHaveTextContent(
          'This quick action runs wc (waiting to be activated): a human activates it here with “Activate”',
        );
        expect(container.innerHTML).not.toMatch(/ligne écrite|Rien ne tourne|panneau|attente/);
        expect(container.textContent).not.toMatch(/\b(wf|qeActivation|qeActivateAll)\.[a-zA-Z]/);
      } finally {
        i18n.dict = null;
      }
    });

    it('keeps the activation panel name in the title when unsafe code sits beside it', async () => {
      unsafeSteps.mockResolvedValue([fixable]);
      readiness.mockResolvedValue(waiting([qeBlocker()]));
      listQuickExecs.mockResolvedValue([exec('qe-count', 'Compter')]);
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      await screen.findByTestId('quick-exec-waiting');
      expect(screen.getByRole('alert').getAttribute('aria-label')).toBe('wf.unsafeAndApprovalTitle|wf.approvalPanelName');
      expect(screen.getByRole('heading').textContent).toContain('wf.unsafeAndApprovalTitle|wf.approvalPanelName');
      // Both intros stay: the code to fix and the lines to activate.
      expect(screen.getByText('wf.unsafeIntro')).toBeDefined();
      expect(screen.getByRole('alert').getAttribute('data-tone')).toBe('error');
    });

    it('is the panel the activation messages send the human to', async () => {
      const fr = (await import('../../../lib/i18n/locales/fr')).default;
      const en = (await import('../../../lib/i18n/locales/en')).default;
      // Room notices use French, command diagnostics use English.
      for (const { locale, files, pattern, minimum } of [
        { locale: fr, files: ['src/api/quick_execs.rs', 'src/api/workflows.rs'], pattern: /panneau « ([^»]+) »/g, minimum: 1 },
        { locale: en, files: ['src/core/inline_code.rs'], pattern: /the “([^”]+)” panel/g, minimum: 4 },
      ]) {
        expect(locale['wf.approvalTitle'].startsWith('{0}')).toBe(true);
        expect(locale['wf.unsafeAndApprovalTitle'].startsWith('{0}')).toBe(true);
        for (const file of files) {
          const source = readFileSync(resolve(process.cwd(), '../backend', file), 'utf8').replace(/\\\n\s*/g, '');
          const named = [...source.matchAll(pattern)].map(match => match[1]);
          expect(named.length, file).toBeGreaterThanOrEqual(minimum);
          expect(new Set(named), file).toEqual(new Set([locale['wf.approvalPanelName']]));
        }
      }
    });
  });

  it('keeps the panel text at the room card size, the title one step above', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    const rule = (selector: string) => {
      const start = css.indexOf(`${selector} {`);
      expect(start, selector).toBeGreaterThanOrEqual(0);
      return css.slice(start, css.indexOf('}', start));
    };
    expect(rule('.wf-unsafe-panel')).toContain('font-size: var(--kr-fs-sm)');
    expect(rule('.wf-unsafe-title')).toContain('font-size: var(--kr-fs-base)');
  });

  it('styles the neutral tone and the command block without the warning colour or a flush block', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/components/QuickExecActivation.css'), 'utf8');
    const rule = (selector: string) => {
      const start = css.indexOf(`${selector} {`);
      expect(start, selector).toBeGreaterThanOrEqual(0);
      return css.slice(start, css.indexOf('}', start));
    };
    // Warning colour only in the error tone: the neutral one uses the accent ink.
    const manual = rule(".wf-unsafe-panel[data-tone='neutral'] .wf-unsafe-manual");
    expect(manual).toContain('color: var(--kr-accent-ink)');
    expect(manual).not.toContain('warning');
    // The command block is spaced from the text above and the button below,
    // like the room card's.
    const block = rule('.wf-unsafe-fix .qe-command');
    expect(block).toContain('margin: var(--kr-sp-3) 0');
    expect(rule('.qe-pending-activation')).toContain('gap: var(--kr-sp-3)');
  });
});

// KT-2339 — a foreach in a workflow that runs in no worktree: the panel names the
// setting in the interface's words and sets it in one click.
describe('a SubWorkflow foreach without a worktree', () => {
  const foreach: WorkflowBlocker = {
    workflow_id: 'wf-1', workflow_name: 'PR review', step: 'review_each', on_failure: false,
    kind: 'misconfigured_step', reason: 'sub_workflow_foreach_needs_worktree',
    message: 'Step "review_each" runs a sub-workflow for each item…', action: 'Set workspace_config.require_isolation…',
    human_only: false,
  };
  beforeEach(() => {
    unsafeSteps.mockReset();
    unsafeSteps.mockResolvedValue([]);
    updateWorkflow.mockReset();
    readiness.mockReset();
    readiness.mockResolvedValue({ workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false, blockers: [foreach], human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '' } as WorkflowReadiness);
  });

  it('explains it without the English of the server, and requires isolation on click', async () => {
    updateWorkflow.mockResolvedValue({});
    const onActivated = vi.fn();
    const hooked = { ...workflow, workspace_config: { hooks: { after_create: 'npm ci' }, require_isolation: false, main_tree_read_only: true } } as Workflow;
    render(<UnsafeStepsPanel workflow={hooked} onApply={vi.fn()} onActivated={onActivated} />);
    expect(await screen.findByText('wf.foreachWorktree.explain')).toBeInTheDocument();
    expect(screen.getByTestId('blocker-reason')).toHaveTextContent('wf.blockerReason.sub_workflow_foreach_needs_worktree');
    expect(screen.queryByText(/runs a sub-workflow/)).toBeNull();
    expect(screen.queryByText(/require_isolation/)).toBeNull();
    fireEvent.click(screen.getByText('wiz.requireIsolationAction'));
    await waitFor(() => expect(updateWorkflow).toHaveBeenCalledWith('wf-1', {
      workspace_config: { hooks: { after_create: 'npm ci' }, require_isolation: true, main_tree_read_only: true },
    }));
    await waitFor(() => expect(onActivated).toHaveBeenCalled());
  });

  it('shows why the save was refused', async () => {
    updateWorkflow.mockRejectedValue(new Error('refused'));
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    fireEvent.click(await screen.findByText('wiz.requireIsolationAction'));
    expect(await screen.findByRole('alert')).toHaveTextContent('refused');
  });

  // S5 — with no project no run gets a worktree: the panel asks for a project, never isolation.
  it('asks a project-less workflow for its project, without the isolation fix', async () => {
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [{ ...foreach, reason: 'sub_workflow_foreach_needs_project', action: 'Attach the workflow to a project' }],
      human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '',
    } as WorkflowReadiness);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    expect(await screen.findByText('wf.foreachWorktree.explainNoProject')).toBeInTheDocument();
    expect(screen.getByTestId('blocker-reason')).toHaveTextContent('wf.blockerReason.sub_workflow_foreach_needs_project');
    expect(screen.queryByText('wiz.requireIsolationAction')).toBeNull();
    expect(screen.queryByText(/Attach the workflow/)).toBeNull();
  });

  // KT-2652 — the server words it for an agent, in French.
  it('names the run folder setting when an approved script has nowhere safe to run', async () => {
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [{ ...foreach, step: 'collect', reason: 'scripts_need_run_folder', phase: 'script', message: 'server message', action: 'server action' }],
      human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '',
    } as WorkflowReadiness);
    i18n.dict = (await import('../../../lib/i18n/locales/fr')).default;
    try {
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      expect(await screen.findByText(/KRONN_RUN_ARTIFACTS_DIR/)).toHaveTextContent('sans lien ni jonction');
      expect(screen.getByTestId('blocker-reason')).toHaveTextContent('dossier du run indisponible');
      expect(screen.queryByText(/server (message|action)/)).toBeNull();
    } finally {
      i18n.dict = null;
    }
  });

  // S2 — a disabled sub-workflow: the human reads it in the interface's words.
  it('words a disabled sub-workflow for the human', async () => {
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [{ ...foreach, reason: 'sub_workflow_child_disabled', human_only: true, message: 'Step « review_each » runs the sub-workflow « Revue », which is disabled' }],
      human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '',
    } as WorkflowReadiness);
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
    expect(await screen.findByText('wf.childDisabled.explain')).toBeInTheDocument();
    expect(screen.getByTestId('blocker-reason')).toHaveTextContent('wf.blockerReason.sub_workflow_child_disabled');
    expect(screen.queryByText(/which is disabled/)).toBeNull();
    expect(screen.queryByText('wiz.requireIsolationAction')).toBeNull();
  });

  // Round 3 (B1) — the row names the disabled sub-workflow and enables it once confirmed.
  it('names the disabled sub-workflow and enables it once the person confirms', async () => {
    reenableWorkflows.mockReset();
    reenableWorkflows.mockResolvedValue([]);
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [{
        ...foreach, reason: 'sub_workflow_child_disabled', human_only: true,
        message: 'Step « review_each » runs the sub-workflow « Revue », which is disabled',
        disabled_sub_workflow: { id: 'child', name: 'Revue', step: 'review_each' },
      }],
      human_approval_count: 0, disabled_child_count: 1, checked_workflow_ids: ['wf-1'], summary: '',
    } as WorkflowReadiness);
    const onActivated = vi.fn();
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onActivated={onActivated} />);
    expect(await screen.findByText('wf.childDisabled.explainNamed|Revue')).toBeInTheDocument();
    fireEvent.click(screen.getByText('wf.childDisabled.enable'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.childDisabled.confirm|Revue');
    expect(reenableWorkflows).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.childDisabled.enable' }));
    await waitFor(() => expect(reenableWorkflows).toHaveBeenCalledWith(['child']));
    await waitFor(() => expect(onActivated).toHaveBeenCalled());
  });

  // Round 5 (NIT 7) — a disabled sub-workflow deeper in the chain is one of its blockers:
  // named once, never counted again nor as a line to activate.
  it('names a disabled sub-workflow of the chain once, as one of its blockers', async () => {
    const approval: WorkflowBlocker = {
      workflow_id: 'wf-2', workflow_name: 'WF2', step: 's', on_failure: false, kind: 'human_approval',
      message: 'm', action: 'a', human_only: true,
    };
    const disabledChild: WorkflowBlocker = {
      ...approval, step: 'call', kind: 'misconfigured_step', reason: 'sub_workflow_child_disabled',
      disabled_sub_workflow: { id: 'wf-4', name: 'Revue', step: 'call' },
    };
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [
        approval, disabledChild, { ...disabledChild, workflow_id: 'wf-3', workflow_name: 'WF3' },
        { ...disabledChild, workflow_id: 'wf-5', workflow_name: 'WF5' },
        { ...approval, workflow_id: 'wf-5', workflow_name: 'WF5', kind: 'misconfigured_step', human_only: false },
      ],
      human_approval_count: 1, checked_workflow_ids: ['wf-1', 'wf-2', 'wf-3', 'wf-5'], summary: '',
    } as WorkflowReadiness);
    unsafeSteps.mockResolvedValue([]);
    i18n.dict = (await import('../../../lib/i18n/locales/fr')).default;
    try {
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const chain = await screen.findByTestId('readiness-chain');
      expect(chain.textContent).toContain('WF2 : 2 blocages, dont 1 à activer et 1 sous-workflow désactivé');
      // A chain whose only blocker is a disabled sub-workflow: one blocker, said once.
      expect(chain.textContent).toContain('WF3 : 1 blocage (sous-workflow désactivé)');
      expect(chain.textContent).toContain('WF5 : 2 blocages, dont 1 sous-workflow désactivé');
      expect(chain.textContent).not.toContain('dont 0');
      expect(chain.textContent).not.toContain('blocage, 1 sous-workflow');
    } finally {
      i18n.dict = null;
    }
  });

  // Round 4 (NIT) — only the recovery after a failure runs a rollback step: a run without one goes on.
  it('says a disabled sub-workflow of the rollback stops the recovery, not every run', async () => {
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [{
        ...foreach, on_failure: true, reason: 'sub_workflow_child_disabled', human_only: true,
        message: 'Step « review_each » runs the sub-workflow « Revue », which is disabled',
        disabled_sub_workflow: { id: 'child', name: 'Revue', step: 'review_each' },
      }, { ...foreach, step: 'undo', on_failure: true, reason: 'sub_workflow_child_disabled', human_only: true }],
      human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '',
    } as WorkflowReadiness);
    unsafeSteps.mockResolvedValue([]);
    i18n.dict = (await import('../../../lib/i18n/locales/fr')).default;
    try {
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const said = await screen.findAllByTestId('readiness-own-explanation');
      expect(said).toHaveLength(2);
      for (const sentence of said) {
        expect(sentence.textContent).toContain('la reprise après échec s’arrêtera là');
        expect(sentence.textContent).not.toContain('chaque run');
      }
      expect(said[0].textContent).toContain('« Revue »');
    } finally {
      i18n.dict = null;
    }
  });

  // Round 3 (NIT) — a project-less foreach opens the workflow's project setting.
  it('opens the project setting of a project-less foreach', async () => {
    readiness.mockResolvedValue({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: false,
      blockers: [{ ...foreach, reason: 'sub_workflow_foreach_needs_project' }],
      human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '',
    } as WorkflowReadiness);
    const onAttachProject = vi.fn();
    render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} onAttachProject={onAttachProject} />);
    fireEvent.click(await screen.findByText('wf.autoDisabled.attachProject'));
    expect(onAttachProject).toHaveBeenCalledTimes(1);
  });

  // KT-2559 — a design warning is shown with no blocker at all, apart from the
  // blockers' alert, with the step it names and a localised remedy.
  describe('readiness warnings', () => {
    const warning = {
      workflow_id: 'wf-1', workflow_name: 'PR review', steps: ['check', 'recheck'],
      kind: 'unreachable_signal', message: 'Step `check` branches on DONE', action: 'Branch on a signal the step emits',
    };
    const verdict = (blockers: WorkflowBlocker[], warnings = [warning]) => ({
      workflow_id: 'wf-1', workflow_name: 'PR review', enabled: true, ready: blockers.length === 0,
      blockers, warnings, human_approval_count: 0, checked_workflow_ids: ['wf-1'], summary: '',
    }) as unknown as WorkflowReadiness;

    it('shows a warning alone, as a status and not as an alert', async () => {
      unsafeSteps.mockResolvedValue([]);
      readiness.mockResolvedValue(verdict([]));
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const panel = await screen.findByTestId('readiness-warnings');
      expect(panel.getAttribute('role')).toBe('status');
      expect(screen.queryByRole('alert')).toBeNull();
      expect(panel.textContent).toContain('wf.warnings.unreachable_signal.title');
      expect(panel.textContent).toContain('wf.warnings.steps|check, recheck');
      expect(panel.textContent).toContain('wf.warnings.unreachable_signal.fix');
    });

    it('shows the risky route and variable with a localised fallback hint', async () => {
      unsafeSteps.mockResolvedValue([]);
      const message = 'Step write_ctx reads steps.fetch_ticket.data_json. Route ERROR → Goto → write_ctx.';
      readiness.mockResolvedValue(verdict([], [{
        ...warning, kind: 'missing_step_data', steps: ['fetch_ticket', 'write_ctx'], message,
      }]));
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const panel = await screen.findByTestId('readiness-warnings');
      expect(panel.textContent).toContain('wf.warnings.missing_step_data.title');
      expect(panel.textContent).toContain('wf.warnings.missing_step_data.fix');
      expect(panel.querySelector('details[open]')?.textContent).toContain(message);
      expect(screen.queryByRole('alert')).toBeNull();
    });

    it('names the workflow that raised a warning when it is not the one shown', async () => {
      unsafeSteps.mockResolvedValue([]);
      readiness.mockResolvedValue(verdict([], [{ ...warning, workflow_id: 'wf-parent', workflow_name: 'Parent' }]));
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      expect((await screen.findByTestId('readiness-warnings')).textContent).toContain('wf.warnings.inWorkflow|Parent');
    });

    it('keeps the blockers in their alert and the warnings beside it', async () => {
      unsafeSteps.mockResolvedValue([fixable]);
      readiness.mockResolvedValue(verdict([]));
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const alert = await screen.findByRole('alert');
      const warnings = await screen.findByTestId('readiness-warnings');
      expect(alert.contains(warnings)).toBe(false);
    });

    it('falls back to the server text for a kind this version does not know', async () => {
      unsafeSteps.mockResolvedValue([]);
      readiness.mockResolvedValue(verdict([], [{ ...warning, kind: 'future_kind' }]));
      render(<UnsafeStepsPanel workflow={workflow} onApply={vi.fn()} />);
      const panel = await screen.findByTestId('readiness-warnings');
      expect(panel.textContent).toContain('Step `check` branches on DONE');
      expect(panel.textContent).toContain('Branch on a signal the step emits');
    });
  });
});
