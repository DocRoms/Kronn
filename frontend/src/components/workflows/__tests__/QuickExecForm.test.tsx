import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string) => key }),
}));
const api = vi.hoisted(() => ({
  execLineCheck: vi.fn(),
  overview: vi.fn(),
}));
vi.mock('../../../lib/api', () => ({
  workflows: { execLineCheck: api.execLineCheck },
  trust: { overview: api.overview },
}));
api.execLineCheck.mockResolvedValue({ covered: ['main: python3'] });
api.overview.mockResolvedValue({ sandbox: { protected: true } });

import { QuickExecForm } from '../QuickExecForm';
import { ApiRequestError } from '../../../lib/apiRequestError';
import type { QuickExec } from '../../../types/generated';

afterEach(cleanup);

describe('QuickExecForm', () => {
  it('builds literal argv, CSV output and declared variables', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const { container } = render(
      <QuickExecForm
        projects={[{ id: 'project-1', name: 'Kronn' }] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={onSave}
        onCancel={vi.fn()}
      />,
    );

    fireEvent.change(screen.getByLabelText('qe.name *'), { target: { value: 'AWS inventory' } });
    fireEvent.change(screen.getByLabelText('qe.command *'), { target: { value: 'aws' } });
    fireEvent.change(container.querySelector('textarea.qe-args')!, {
      target: { value: 'ec2\ndescribe-instances\n--region\n{{region}}\n--output\ntext' },
    });
    fireEvent.change(screen.getByLabelText('qe.project'), { target: { value: 'project-1' } });
    fireEvent.change(screen.getByLabelText('qe.outputFormat'), { target: { value: 'csv' } });
    fireEvent.click(screen.getByText('qe.addVariable'));
    fireEvent.change(screen.getByLabelText('qe.variableName'), { target: { value: 'region' } });
    fireEvent.change(screen.getByLabelText('qe.variableLabel'), { target: { value: 'AWS region' } });
    fireEvent.click(screen.getByText('qe.save'));

    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
      name: 'AWS inventory',
      project_id: 'project-1',
      command: 'aws',
      args: ['ec2', 'describe-instances', '--region', '{{region}}', '--output', 'text'],
      output_format: 'csv',
      variables: [expect.objectContaining({ name: 'region', label: 'AWS region', required: true })],
    }));
  });

  it('shows the save refusal in place so its fix stays readable', async () => {
    const refusal = 'Action rapide CLI « Ticket » : le script inline de `python3` interpole `{{ticket}}`';
    const onSave = vi.fn().mockRejectedValue(new Error(refusal));
    render(
      <QuickExecForm
        projects={[] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={onSave}
        onCancel={vi.fn()}
      />,
    );
    fireEvent.change(screen.getByLabelText('qe.name *'), { target: { value: 'Ticket' } });
    fireEvent.change(screen.getByLabelText('qe.command *'), { target: { value: 'python3' } });
    fireEvent.click(screen.getByText('qe.save'));

    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('{{ticket}}');
    expect(screen.getByText('qe.save')).toBeDefined();
  });

  // KT-2212 (B-1) — a line a trust level approved is shown as the level's, not
  // as the human's activation. Saving it unchanged (a rename) keeps the
  // level's approval; once what it runs changes, the box starts unticked: the
  // human's own activation is asked for, never inherited from the level.
  it('shows a level approval as the level\'s and never turns it into the human\'s', async () => {
    const levelApproved = {
      id: 'qe-1', name: 'Read', icon: '⌘', description: '', project_id: null,
      command: 'python3', args: ['-c', 'print(1)'], timeout_secs: 60, output_format: 'text',
      variables: [], pinned: false, agent_written: true,
      unmodelled_args_approved: true, approved_by_trust: true,
      created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z',
    } as QuickExec;
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(
      <QuickExecForm
        editExec={levelApproved}
        projects={[] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={onSave}
        onCancel={vi.fn()}
      />,
    );
    expect(screen.getByTestId('qe-level-approved').textContent).toContain('qe.levelApproved');
    expect(screen.queryByTestId('unmodelled-approval')).toBeNull();
    fireEvent.change(screen.getByLabelText('qe.name *'), { target: { value: 'Renamed' } });
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
    // Round 4: the save says what the form read, and never echoes an approval
    // the human was not shown — the level's mark is the server's to keep.
    expect(onSave).toHaveBeenLastCalledWith(expect.objectContaining({
      name: 'Renamed', args: ['-c', 'print(1)'],
      read: {
        updated_at: '2026-12-03T00:00:00Z',
        unmodelled_args_approved: true,
        approved_by_trust: true,
        agent_written: true,
      },
    }));
    expect(onSave.mock.calls[0][0].unmodelled_args_approved).toBeUndefined();

    // What runs changes: the level's note goes, the human's box is unticked.
    fireEvent.change(screen.getByLabelText('qe.timeout'), { target: { value: '30' } });
    expect(screen.queryByTestId('qe-level-approved')).toBeNull();
    const block = await screen.findByTestId('unmodelled-approval');
    expect((block.querySelector('input[type="checkbox"]') as HTMLInputElement).checked).toBe(false);
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(2));
    expect(onSave.mock.calls[1][0].unmodelled_args_approved).toBeUndefined();
  });

  const agentLine = {
    id: 'qe-2', name: 'Read', icon: '⌘', description: '', project_id: null,
    command: 'python3', args: ['-c', 'print(1)'], timeout_secs: 60, output_format: 'text',
    variables: [], pinned: false, agent_written: true,
    created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z',
  } as QuickExec;

  // KT-2212 (round 4, A) — a human's edit of an agent's line keeps it the
  // agent's code: the code-activation box stays, unticked.
  it('keeps the agent-code box on an agent line the human edits', async () => {
    const { container } = render(
      <QuickExecForm
        editExec={agentLine}
        projects={[] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={vi.fn()}
        onCancel={vi.fn()}
      />,
    );
    fireEvent.change(container.querySelector('textarea.qe-args')!, {
      target: { value: '-c\nprint(2)' },
    });
    const block = await screen.findByTestId('unmodelled-approval');
    expect(block.getAttribute('data-agent-code')).toBe('true');
    expect((block.querySelector('input[type="checkbox"]') as HTMLInputElement).checked).toBe(false);
    await waitFor(() => expect(api.execLineCheck).toHaveBeenLastCalledWith(
      expect.objectContaining({ args: ['-c', 'print(2)'], agent_written: true }),
    ));
  });

  // KT-2212 (round 4, A) — on an agent line the human activated, a rename
  // keeps the activation; an edit of what it runs takes the tick back, so the
  // edited code is not activated unless the human ticks the box again.
  it('unticks an activated agent line once the human edits what it runs', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const { container } = render(
      <QuickExecForm
        editExec={{ ...agentLine, unmodelled_args_approved: true }}
        projects={[] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={onSave}
        onCancel={vi.fn()}
      />,
    );
    fireEvent.change(screen.getByLabelText('qe.name *'), { target: { value: 'Renamed' } });
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
    expect(onSave.mock.calls[0][0].unmodelled_args_approved).toBe(true);

    fireEvent.change(container.querySelector('textarea.qe-args')!, {
      target: { value: '-c\nprint(2)' },
    });
    const block = await screen.findByTestId('unmodelled-approval');
    expect((block.querySelector('input[type="checkbox"]') as HTMLInputElement).checked).toBe(false);
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(2));
    expect(onSave.mock.calls[1][0].unmodelled_args_approved).toBeUndefined();
  });

  // KT-2212 (round 4) — the server refused a save of a stale read: the page
  // reloads the line, and the form shows the row as it is now, keeping the
  // refusal and saying it reloaded.
  it('reloads the line after a changed-meanwhile refusal', async () => {
    const onStale = vi.fn();
    const onSave = vi.fn().mockRejectedValue(new ApiRequestError(
      "L'action rapide CLI a changé pendant l'enregistrement (une activation, un retrait ou une autre modification)",
      'changed_meanwhile',
    ));
    const props = {
      projects: [] as Parameters<typeof QuickExecForm>[0]['projects'],
      onSave, onCancel: vi.fn(), onStale,
    };
    const { container, rerender } = render(<QuickExecForm editExec={agentLine} {...props} />);
    fireEvent.change(screen.getByLabelText('qe.name *'), { target: { value: 'Renamed' } });
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onStale).toHaveBeenCalledOnce());

    rerender(<QuickExecForm
      editExec={{ ...agentLine, args: ['/data/recovery.key'], updated_at: '2026-12-03T00:01:00Z' }}
      {...props}
    />);
    expect((container.querySelector('textarea.qe-args') as HTMLTextAreaElement).value)
      .toBe('/data/recovery.key');
    expect((screen.getByLabelText('qe.name *') as HTMLInputElement).value).toBe('Read');
    expect(screen.getByRole('alert').textContent).toContain('refusal.changedMeanwhile');
    expect(screen.getByTestId('qe-reloaded')).toBeDefined();
  });

  // KT-2212 (round 5) — a save refused for any other reason is not a stale
  // read: the form does not reload on a message that merely looks like one.
  it('reloads only on the changed-meanwhile code, not on the message', async () => {
    const onStale = vi.fn();
    const onSave = vi.fn().mockRejectedValue(new Error("L'action rapide CLI a changé pendant l'enregistrement"));
    render(
      <QuickExecForm
        editExec={agentLine}
        projects={[] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={onSave}
        onCancel={vi.fn()}
        onStale={onStale}
      />,
    );
    fireEvent.click(screen.getByText('qe.save'));
    await screen.findByRole('alert');
    expect(onStale).not.toHaveBeenCalled();
  });

  // KT-2212 (round 5) — with no vault sandbox active, a level's approval does
  // not run the line: the form says it waits and shows the box, whose tick is
  // the human's own activation (the server asks the proof for it).
  it('offers the activation box for a level-approved line when no vault sandbox is active', async () => {
    api.overview.mockResolvedValueOnce({ sandbox: { protected: false } });
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(
      <QuickExecForm
        editExec={{ ...agentLine, unmodelled_args_approved: true, approved_by_trust: true }}
        projects={[] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={onSave}
        onCancel={vi.fn()}
      />,
    );
    await waitFor(() => expect(screen.getByTestId('qe-level-no-sandbox').textContent)
      .toContain('qe.levelApprovedNoSandbox'));
    expect(screen.queryByTestId('qe-level-approved')).toBeNull();
    const block = await screen.findByTestId('unmodelled-approval');
    const box = block.querySelector('input[type="checkbox"]') as HTMLInputElement;
    expect(box.checked).toBe(false);
    fireEvent.click(box);
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
    expect(onSave.mock.calls[0][0].unmodelled_args_approved).toBe(true);
  });

  // KT-2212 (round 5) — a level's withdrawal changes the approvals of the row;
  // a refetch that shows it (even at the same save time) reloads the form, so
  // the next save says what is stored now instead of being refused forever.
  it('reloads a line whose approvals changed at the same save time', async () => {
    const levelLine = { ...agentLine, unmodelled_args_approved: true, approved_by_trust: true };
    const onSave = vi.fn().mockResolvedValue(undefined);
    const props = {
      projects: [] as Parameters<typeof QuickExecForm>[0]['projects'],
      onSave, onCancel: vi.fn(),
    };
    const { rerender } = render(<QuickExecForm editExec={levelLine} {...props} />);
    expect(screen.getByTestId('qe-level-approved')).toBeDefined();
    rerender(<QuickExecForm
      editExec={{ ...agentLine, unmodelled_args_approved: false, approved_by_trust: false }}
      {...props}
    />);
    expect(screen.queryByTestId('qe-level-approved')).toBeNull();
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
    expect(onSave.mock.calls[0][0].read).toEqual(expect.objectContaining({
      updated_at: agentLine.updated_at,
      unmodelled_args_approved: false,
      approved_by_trust: false,
    }));
  });

  // KT-2212 (round 5) — the tick covers the run the server stores. An empty
  // argument cannot be kept by the form, so even a rename would save another
  // argv than the one activated: the tick is not sent, the box shows unticked.
  it('drops the tick when the argv the form would save differs from the activated one', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(
      <QuickExecForm
        editExec={{ ...agentLine, args: ['-c', '', 'print(1)'], unmodelled_args_approved: true }}
        projects={[] as Parameters<typeof QuickExecForm>[0]['projects']}
        onSave={onSave}
        onCancel={vi.fn()}
      />,
    );
    const block = await screen.findByTestId('unmodelled-approval');
    expect((block.querySelector('input[type="checkbox"]') as HTMLInputElement).checked).toBe(false);
    fireEvent.change(screen.getByLabelText('qe.name *'), { target: { value: 'Renamed' } });
    fireEvent.click(screen.getByText('qe.save'));
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
    expect(onSave.mock.calls[0][0].args).toEqual(['-c', 'print(1)']);
    expect(onSave.mock.calls[0][0].unmodelled_args_approved).toBeUndefined();
  });
});
