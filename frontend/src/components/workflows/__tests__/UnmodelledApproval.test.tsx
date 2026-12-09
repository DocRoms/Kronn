import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';

const execLineCheck = vi.fn();
vi.mock('../../../lib/api', () => ({
  workflows: { execLineCheck: (...args: unknown[]) => execLineCheck(...args) },
}));
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string, arg?: string) => `${key}:${arg ?? ''}` }),
}));

import { UnmodelledApproval } from '../UnmodelledApproval';

describe('UnmodelledApproval', () => {
  beforeEach(() => execLineCheck.mockReset());

  it('stays hidden when the line needs no approval', async () => {
    execLineCheck.mockResolvedValue({ unmodelled_program: null, covered: [] });
    const { container } = render(
      <UnmodelledApproval command="echo" args={['{{x}}']} approved={false} onChange={vi.fn()} />,
    );
    await waitFor(() => expect(execLineCheck).toHaveBeenCalledWith({ command: 'echo', args: ['{{x}}'] }));
    expect(container).toBeEmptyDOMElement();
  });

  it('names the program and reports the human approval', async () => {
    execLineCheck.mockResolvedValue({ unmodelled_program: 'terraform', covered: ['main: terraform'] });
    const onChange = vi.fn();
    render(<UnmodelledApproval command="terraform" args={['plan', '{{x}}']} approved={false} onChange={onChange} />);
    const box = await screen.findByRole('checkbox');
    expect(screen.getByText('exec.unmodelledApprove:terraform')).toBeDefined();
    fireEvent.click(box);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it('lists every line the approval covers and sends the setup line and the writer', async () => {
    execLineCheck.mockResolvedValue({
      unmodelled_program: 'aws',
      covered: ['main: aws', 'setup: terraform'],
    });
    render(
      <UnmodelledApproval
        command="aws" args={['s3', 'ls', '{{b}}']}
        setupCommand="terraform" setupArgs={['init', '{{x}}']} agentWritten
        approved={false} onChange={vi.fn()}
      />,
    );
    await waitFor(() => expect(execLineCheck).toHaveBeenCalledWith({
      command: 'aws', args: ['s3', 'ls', '{{b}}'],
      setup_command: 'terraform', setup_args: ['init', '{{x}}'], agent_written: true,
    }));
    expect(await screen.findByText(/exec\.agentWrittenApprove:? exec\.unmodelledApprove:aws, terraform/)).toBeDefined();
    expect(screen.getByText('exec.unmodelledCovers:main: aws · setup: terraform')).toBeDefined();
  });

  it('asks the check for a Quick Exec line, so an agent\'s static line can be activated (KT-2212)', async () => {
    execLineCheck.mockResolvedValue({ unmodelled_program: 'python3', covered: ['main: python3'] });
    render(
      <UnmodelledApproval
        command="python3" args={['-c', 'print(1)']} agentWritten quickExec
        approved={false} onChange={vi.fn()}
      />,
    );
    await waitFor(() => expect(execLineCheck).toHaveBeenCalledWith({
      command: 'python3', args: ['-c', 'print(1)'], agent_written: true, quick_exec: true,
    }));
    expect(await screen.findByRole('checkbox')).toBeDefined();
    // The decision is about running this code, not about run values (C3).
    expect(screen.getByText('exec.approvalNeededCode:python3')).toBeDefined();
    expect(screen.getByText('exec.codeApprove:python3')).toBeDefined();
    expect(screen.queryByText('exec.unmodelledApprove:python3')).toBeNull();
  });

  // KT-2212 (S-1) — a run value in an agent's line changes nothing: it is the
  // agent's code all the same, a dummy `{{x}}` beside it included.
  it('keeps the code wording for an agent Quick Exec line that takes run values', async () => {
    execLineCheck.mockResolvedValue({ unmodelled_program: 'python3', covered: ['main: python3'] });
    render(
      <UnmodelledApproval
        command="python3" args={['-c', 'print(1)', '{{x}}']} agentWritten quickExec
        approved onChange={vi.fn()}
      />,
    );
    expect(await screen.findByText('exec.approvalGivenCode:python3')).toBeDefined();
    expect(screen.getByText('exec.codeApprove:python3')).toBeDefined();
    expect(screen.queryByText('exec.approvalGiven:python3')).toBeNull();
  });

  it('keeps the run-values wording for a human\'s Quick Exec line that takes run values', async () => {
    execLineCheck.mockResolvedValue({ unmodelled_program: 'aws', covered: ['main: aws'] });
    render(
      <UnmodelledApproval
        command="aws" args={['logs', '{{query_id}}']} quickExec
        approved onChange={vi.fn()}
      />,
    );
    expect(await screen.findByText('exec.approvalGiven:aws')).toBeDefined();
    expect(screen.queryByText('exec.codeApprove:aws')).toBeNull();
  });

  it('drops a stored approval once no line needs it', async () => {
    execLineCheck.mockResolvedValue({ unmodelled_program: null, covered: [] });
    const onChange = vi.fn();
    render(<UnmodelledApproval command="echo" args={['{{x}}']} approved onChange={onChange} />);
    await waitFor(() => expect(onChange).toHaveBeenCalledWith(false));
  });

  it('sends the stdin template so a stdin-only line can be approved', async () => {
    execLineCheck.mockResolvedValue({ unmodelled_program: 'duckdb', covered: ['stdin: duckdb'] });
    render(
      <UnmodelledApproval command="duckdb" args={['db.duckdb']} stdin="{{issue.title}}" approved={false} onChange={vi.fn()} />,
    );
    await waitFor(() => expect(execLineCheck).toHaveBeenCalledWith({
      command: 'duckdb', args: ['db.duckdb'], stdin: '{{issue.title}}',
    }));
    expect(await screen.findByText('exec.unmodelledApprove:duckdb')).toBeDefined();
  });
});
