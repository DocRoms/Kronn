import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { UnsafeExecStep, Workflow, WorkflowBlocker, WorkflowReadiness } from '../../../types/generated';

const unsafeSteps = vi.fn();
const readiness = vi.fn();
const listQuickExecs = vi.fn();
const activateQuickExec = vi.fn();
vi.mock('../../../lib/api', () => ({
  workflows: {
    unsafeSteps: (...args: unknown[]) => unsafeSteps(...args),
    readiness: (...args: unknown[]) => readiness(...args),
  },
  quickExecs: {
    list: (...args: unknown[]) => listQuickExecs(...args),
    activate: (...args: unknown[]) => activateQuickExec(...args),
  },
}));
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t: (key: string, ...args: unknown[]) => [key, ...args].join('|') }),
}));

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
    expect(chain.textContent).toContain('wf.readinessChildItem|1|WF3|0');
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
    expect(alert.getAttribute('aria-label')).toBe('wf.approvalTitle');
    const local = screen.getByTestId('readiness-local');
    expect(local.textContent).toContain('run_tool');
    expect(local.textContent).toContain('(script)');
    expect(local.textContent).toContain(script.message);
    expect(local.textContent).toContain(script.action);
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
      message: 'Quick Exec « CloudWatch » : `{{from}}` est passé à `aws`…',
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
    await waitFor(() => expect(activateQuickExec).toHaveBeenCalledWith('qe-cw', {
      command: 'aws', args: ['logs', '{{from}}'],
    }));
    await waitFor(() => expect(readiness).toHaveBeenCalledTimes(2));
  });

  it('shows the line it activates; a line changed between render and click is refused and the new line shown', async () => {
    unsafeSteps.mockResolvedValue([]);
    const blocker: WorkflowBlocker = {
      workflow_id: 'wf-1', workflow_name: 'PR review', step: 'cw-start', on_failure: false,
      kind: 'human_approval', phase: 'source', reason: 'unmodelled_program',
      message: 'Quick Exec « CloudWatch »', action: '', human_only: true,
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
    await waitFor(() => expect(activateQuickExec).toHaveBeenCalledWith('qe-cw', {
      command: 'aws', args: ['logs', '{{from}}'],
    }));
    await waitFor(() => expect(screen.getByTestId('readiness-quick-exec').textContent).toContain('a changé'));
    expect(await screen.findByText('aws iam delete-user {{from}}')).toBeDefined();
    expect(activateQuickExec).toHaveBeenCalledTimes(1);
  });

  // KT-1695 — the owner's CloudWatch case: six steps, four Quick Execs.
  describe('Quick Execs awaiting activation, listed once each', () => {
    const blockerFor = (step: string, id: string, name: string): WorkflowBlocker => ({
      workflow_id: 'wf-1', workflow_name: 'PR review', step, on_failure: false,
      kind: 'human_approval', phase: 'source', reason: 'unmodelled_program',
      message: `Quick Exec « ${name} »`, action: '', human_only: true,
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

    it('opens one confirmation for the four, then activates each through the single activation', async () => {
      await renderPanel();
      fireEvent.click(screen.getByText('qeActivateAll.button|4'));
      const confirmation = screen.getByTestId('qe-activate-all-confirm');
      expect(confirmation.querySelectorAll('details')).toHaveLength(4);
      // One program for the four: one checkbox, with the existing wording.
      expect(screen.getAllByRole('checkbox')).toHaveLength(1);
      expect(screen.getByText('exec.unmodelledApprove|aws')).toBeDefined();
      const confirm = screen.getByText('qeActivateAll.confirm|4') as HTMLButtonElement;
      expect(confirm.disabled).toBe(true);
      expect(activateQuickExec).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole('checkbox'));
      fireEvent.click(confirm);
      await waitFor(() => expect(activateQuickExec).toHaveBeenCalledTimes(4));
      expect(activateQuickExec).toHaveBeenCalledWith('qe-top', {
        command: 'aws', args: ['logs', 'get-query-results', '{{query_id}}'],
      });
      expect(activateQuickExec).toHaveBeenCalledWith('qe-start', {
        command: 'aws', args: ['logs', 'start-query', '{{from}}', '{{to}}'],
      });
      await waitFor(() => expect(readiness).toHaveBeenCalledTimes(2));
    });

    it('keeps the per-card activation', async () => {
      await renderPanel();
      fireEvent.click(screen.getByText('wf.qeApprove|Stop query|aws'));
      await waitFor(() => expect(activateQuickExec).toHaveBeenCalledWith('qe-stop', {
        command: 'aws', args: ['logs', 'stop-query', '--query-id', '{{query_id}}'],
      }));
      expect(activateQuickExec).toHaveBeenCalledTimes(1);
    });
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
