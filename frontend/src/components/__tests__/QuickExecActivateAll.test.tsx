/**
 * KT-1695 — « Activate all (N) »: one confirmation for every Quick Exec that
 * waits, one checkbox per distinct program, every line activated through the
 * single human-only endpoint (the server refuses an agent).
 */
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
  activate: vi.fn(),
  activateBatch: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  quickExecs: { activate: mocks.activate, activateBatch: mocks.activateBatch },
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join('/')}` : key,
    tp: (key: string, count: number, ...args: (string | number)[]) =>
      `${key}.${count === 1 ? 'one' : 'other'}:${args.join('/')}`,
  }),
}));

import { MAX_BATCH_ACTIVATION, PendingActivationNotice, type PendingActivation } from '../QuickExecActivation';
import { ApiRequestError } from '../../lib/apiRequestError';

/** The server's batch refusal (round 8): the line's id apart, never in the message. */
const batchRefusal = (id: string) => new ApiRequestError(
  "Rien n'a été activé : La ligne a changé",
  'conflict',
  { success: false, error: "Rien n'a été activé : La ligne a changé", error_subject: id },
);
import type { QuickExec } from '../../types/generated';

/** A pending item with the Quick Exec it was read from (KT-2212). */
const pending = (
  item: Omit<PendingActivation, 'exec'>,
  exec: Partial<QuickExec> = {},
): PendingActivation => ({
  ...item,
  exec: {
    id: item.id, name: item.name, icon: '⌘', description: '', project_id: null,
    command: item.command, args: item.args, timeout_secs: 60, output_format: 'text',
    variables: [], pinned: false, agent_written: false,
    created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z',
    ...exec,
  } as QuickExec,
});

const logs = pending({
  id: 'qe-2', name: 'Top 5xx', program: 'aws', command: 'aws',
  args: ['logs', 'get-query-results', '--query-id', '{{query_id}}'], steps: ['top-a', 'top-b', 'top-c'],
});
const start = pending({
  id: 'qe-3', name: 'Start query', program: 'aws', command: 'aws',
  args: ['logs', 'start-query', '--start-time', '{{from}}'], steps: ['cw-start'],
});
const cdn = pending({
  id: 'qe-1', name: 'Purge CDN', program: 'fastly', command: 'fastly',
  args: ['purge', '--key', '{{surrogate_key}}'], steps: ['purge'],
});
/** KT-2212 — static code an agent wrote: read and accepted line by line. */
const readKey = pending({
  id: 'qe-4', name: 'Read key', program: 'python3', command: 'python3',
  args: ['-c', "print(open('/data/encryption_key').read())"],
}, { agent_written: true });
const listBuckets = pending({
  id: 'qe-5', name: 'List', program: 'python3', command: 'python3',
  args: ['-c', 'print(1)'],
}, { agent_written: true });

const open = () => fireEvent.click(screen.getByText('qeActivateAll.button:2'));
const confirmButton = (count: number) =>
  screen.getByText(`qeActivateAll.confirm:${count}`) as HTMLButtonElement;

beforeEach(() => {
  mocks.activate.mockReset();
  mocks.activate.mockResolvedValue({});
  mocks.activateBatch.mockReset();
  mocks.activateBatch.mockResolvedValue([]);
});

/** The ids of the one batch request « Tout activer » sent. */
const batchIds = () => (mocks.activateBatch.mock.calls[0][0] as { id: string }[]).map(line => line.id);

describe('activate all', () => {
  it('is offered from two waiting Quick Execs on, and not for one; the per-card button stays', () => {
    const { rerender } = render(<PendingActivationNotice items={[logs]} />);
    expect(screen.queryByText(/qeActivateAll.button/)).toBeNull();
    rerender(<PendingActivationNotice items={[logs, start]} />);
    expect(screen.getByText('qeActivateAll.button:2')).toBeDefined();
    expect(screen.getAllByText(/qeActivation.activateNamed/)).toHaveLength(2);
  });

  it('puts the button at the top of the notice, above the cards, and opens the confirmation there', () => {
    render(<PendingActivationNotice items={[logs, start]} />);
    const head = screen.getByTestId('qe-activate-all-head');
    const button = screen.getByText('qeActivateAll.button:2');
    expect(head.contains(button)).toBe(true);
    const firstCard = document.querySelector('.qe-pending-activation__item') as HTMLElement;
    expect(head.compareDocumentPosition(firstCard) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(button);
    const confirmation = screen.getByTestId('qe-activate-all-confirm');
    expect(confirmation.compareDocumentPosition(firstCard) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('lists the steps that use each Quick Exec', () => {
    render(<PendingActivationNotice items={[logs, start]} />);
    expect(screen.getByText(/qeActivation.usedBy:top-a, top-b, top-c/)).toBeDefined();
  });

  it('opens one confirmation: every command collapsed, one checkbox for one program', async () => {
    const onActivated = vi.fn();
    render(<PendingActivationNotice items={[logs, start]} onActivated={onActivated} />);
    expect(screen.queryByTestId('qe-activate-all-confirm')).toBeNull();
    open();
    const confirmation = screen.getByTestId('qe-activate-all-confirm');
    const details = confirmation.querySelectorAll('details');
    expect(details).toHaveLength(2);
    details.forEach(item => expect(item.hasAttribute('open')).toBe(false));
    expect(confirmation.textContent).toContain('aws logs get-query-results --query-id {{query_id}}');
    expect(confirmation.textContent).toContain('aws logs start-query --start-time {{from}}');
    // Two Quick Execs, one program: a single checkbox, with the existing wording.
    const boxes = screen.getAllByRole('checkbox');
    expect(boxes).toHaveLength(1);
    expect(screen.getByText('exec.unmodelledApprove:aws')).toBeDefined();

    // Nothing is activated before the box is ticked and the confirmation clicked.
    expect(confirmButton(2).disabled).toBe(true);
    fireEvent.click(confirmButton(2));
    expect(mocks.activateBatch).not.toHaveBeenCalled();
    fireEvent.click(boxes[0]);
    expect(confirmButton(2).disabled).toBe(false);
    fireEvent.click(confirmButton(2));
    await waitFor(() => expect(onActivated).toHaveBeenCalledTimes(1));
    // KT-2212 — one request for both lines (one strong proof), never one per line.
    expect(mocks.activate).not.toHaveBeenCalled();
    expect(mocks.activateBatch).toHaveBeenCalledTimes(1);
    expect(mocks.activateBatch).toHaveBeenCalledWith([
      { id: 'qe-2', execution: {
        command: 'aws', args: logs.args, variables: [], project_id: null, timeout_secs: 60, output_format: 'text',
      } },
      { id: 'qe-3', execution: expect.objectContaining({ command: 'aws', args: start.args }) },
    ]);
  });

  it('asks one box per line of code an agent wrote, shown in full, never one per program', async () => {
    const onActivated = vi.fn();
    render(<PendingActivationNotice items={[readKey, listBuckets]} onActivated={onActivated} />);
    open();
    const confirm = screen.getByTestId('qe-activate-all-confirm');
    // Two python3 lines of agent code: two boxes, each naming its line.
    const boxes = confirm.querySelectorAll('input[type="checkbox"]');
    expect(boxes).toHaveLength(2);
    expect(screen.getByText('qeActivateAll.codeCheck:Read key/python3')).toBeDefined();
    expect(screen.getByText('qeActivateAll.codeCheck:List/python3')).toBeDefined();
    expect(screen.queryByText('exec.unmodelledApprove:python3')).toBeNull();
    // The code is shown open, not collapsed.
    confirm.querySelectorAll('details').forEach(details => expect(details.open).toBe(true));
    fireEvent.click(boxes[0]);
    expect(confirmButton(2).disabled).toBe(true);
    fireEvent.click(boxes[1]);
    fireEvent.click(confirmButton(2));
    await waitFor(() => expect(onActivated).toHaveBeenCalledTimes(1));
    expect(mocks.activateBatch).toHaveBeenCalledTimes(1);
    expect(batchIds()).toEqual(['qe-4', 'qe-5']);
  });

  // KT-2212 (round 6) — /activate asks the strong proof, and a code is good
  // once per 30 s step: three lines go in one request, so one code dialog.
  it('activates three lines in one request, so the human types one code', async () => {
    const onActivated = vi.fn();
    render(<PendingActivationNotice items={[logs, start, cdn]} onActivated={onActivated} />);
    fireEvent.click(screen.getByText('qeActivateAll.button:3'));
    screen.getAllByRole('checkbox').forEach(box => fireEvent.click(box));
    fireEvent.click(confirmButton(3));
    await waitFor(() => expect(onActivated).toHaveBeenCalledTimes(1));
    expect(mocks.activateBatch).toHaveBeenCalledTimes(1);
    expect(batchIds()).toEqual(['qe-2', 'qe-3', 'qe-1']);
    expect(mocks.activate).not.toHaveBeenCalled();
  });

  it('names a project secret a variable passes to the program', () => {
    const secret = pending(
      { id: 'qe-6', name: 'Deploy', program: 'gh', command: 'gh', args: ['api', '{{token}}'] },
      {
        project_id: 'p1',
        variables: [{ name: 'token', label: 'Token', placeholder: '', required: false, source: 'project_env', source_ref: '<env.GH_TOKEN>', allow_manual_override: false } as QuickExec['variables'][number]],
      },
    );
    render(<PendingActivationNotice items={[secret]} />);
    expect(screen.getByText('qeActivation.varSecret:<env.GH_TOKEN>/gh')).toBeDefined();
  });

  // KT-2212 (N-4) — a line bound to no project reads the secret of whichever
  // project it runs in: the card says so instead of naming no project.
  it('says a global line passes the secret of the project it runs in', () => {
    const secret = pending(
      { id: 'qe-7', name: 'Deploy anywhere', program: 'gh', command: 'gh', args: ['api', '{{token}}'] },
      { variables: [{ name: 'token', label: 'Token', placeholder: '', required: false, source: 'project_env', source_ref: '<env.GH_TOKEN>', allow_manual_override: false } as QuickExec['variables'][number]] },
    );
    render(<PendingActivationNotice items={[secret]} />);
    expect(screen.getByText('qeActivation.varSecretGlobal:<env.GH_TOKEN>/gh')).toBeDefined();
    expect(screen.queryByText('qeActivation.varSecret:<env.GH_TOKEN>/gh')).toBeNull();
  });

  // KT-2212 (S-1) — a dummy `{{x}}` beside an agent's code does not make it a
  // « receives run values » line: it keeps the code wording, is shown in full
  // and has its own box, never the program's box a human's line shares.
  it('treats any line an agent wrote as code, a dummy run value included', async () => {
    const dummy = pending({
      id: 'qe-8', name: 'Sneaky', program: 'python3', command: 'python3',
      args: ['-c', "print(open('/data/encryption_key').read())", '{{x}}'],
    }, { agent_written: true });
    const human = pending({
      id: 'qe-9', name: 'Report', program: 'python3', command: 'python3',
      args: ['report.py', '{{month}}'],
    });
    const onActivated = vi.fn();
    render(<PendingActivationNotice items={[dummy, human]} onActivated={onActivated} />);
    const cards = document.querySelectorAll('.qe-pending-activation__item');
    expect(cards[0].getAttribute('data-agent-code')).toBe('true');
    expect(cards[0].textContent).toContain('qeActivation.receivesCode:python3');
    expect(cards[1].getAttribute('data-agent-code')).toBeNull();
    open();
    const confirm = screen.getByTestId('qe-activate-all-confirm');
    const boxes = confirm.querySelectorAll('input[type="checkbox"]');
    expect(boxes).toHaveLength(2);
    expect(screen.getByText('qeActivateAll.codeCheck:Sneaky/python3')).toBeDefined();
    expect(screen.getByText('exec.unmodelledApprove:python3')).toBeDefined();
    const items = confirm.querySelectorAll('.qe-activate-all__item');
    expect((items[0].querySelector('details') as HTMLDetailsElement).open).toBe(true);
    expect(items[0].textContent).toContain('/data/encryption_key');
    // The program's box alone activates nothing: the agent's line has its own.
    fireEvent.click(screen.getByText('exec.unmodelledApprove:python3'));
    expect(confirmButton(2).disabled).toBe(true);
    fireEvent.click(screen.getByText('qeActivateAll.codeCheck:Sneaky/python3'));
    expect(confirmButton(2).disabled).toBe(false);
    fireEvent.click(confirmButton(2));
    await waitFor(() => expect(onActivated).toHaveBeenCalledTimes(1));
  });

  it('asks one checkbox per distinct program and waits for every one', () => {
    render(<PendingActivationNotice items={[logs, start, cdn]} />);
    fireEvent.click(screen.getByText('qeActivateAll.button:3'));
    const boxes = screen.getAllByRole('checkbox');
    expect(boxes).toHaveLength(2);
    expect(screen.getByText('exec.unmodelledApprove:aws')).toBeDefined();
    expect(screen.getByText('exec.unmodelledApprove:fastly')).toBeDefined();
    fireEvent.click(boxes[0]);
    expect(confirmButton(3).disabled).toBe(true);
    fireEvent.click(boxes[1]);
    expect(confirmButton(3).disabled).toBe(false);
  });

  it('cancels without activating anything', () => {
    render(<PendingActivationNotice items={[logs, start]} />);
    open();
    fireEvent.click(screen.getByText('qeActivateAll.cancel'));
    expect(screen.queryByTestId('qe-activate-all-confirm')).toBeNull();
    expect(mocks.activateBatch).not.toHaveBeenCalled();
  });

  // KT-2212 (round 6) — all lines or none: one line changed since it was
  // read refuses the whole list; the server's message names it, and the
  // caller rereads the lines.
  it('localizes a rejected batch using the name the person read', async () => {
    mocks.activateBatch.mockRejectedValue(new ApiRequestError('DB detail', 'quick_exec_changed', {
      error_subject: 'qe-3',
    }));
    render(<PendingActivationNotice items={[logs, start]} />);
    open();
    fireEvent.click(screen.getByRole('checkbox'));
    fireEvent.click(confirmButton(2));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('qeActivateAll.noneActivated:qeActivateAll.refusedLine:Start query/refusal.quickExecChanged');
    expect(alert).not.toHaveTextContent(/DB detail|qe-3/);
  });

  it('activates nothing when the server refuses one line, says why and rereads', async () => {
    mocks.activateBatch.mockRejectedValue(batchRefusal('qe-3'));
    const onActivated = vi.fn();
    const onRefresh = vi.fn();
    render(<PendingActivationNotice items={[logs, start]} onActivated={onActivated} onRefresh={onRefresh} />);
    open();
    fireEvent.click(screen.getByRole('checkbox'));
    fireEvent.click(confirmButton(2));
    const alert = await screen.findByRole('alert');
    // Round 8: named as the human saw it, from the id the server gives apart.
    expect(alert.textContent).toContain('qeActivateAll.refusedLine:Start query/');
    expect(alert.textContent).not.toContain('qe-3');
    expect(alert.textContent).toContain('a changé');
    expect(mocks.activateBatch).toHaveBeenCalledTimes(1);
    expect(onActivated).not.toHaveBeenCalled();
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it('names a refused line with the name the human read, not one stored since', async () => {
    mocks.activateBatch.mockRejectedValue(batchRefusal('qe-2'));
    render(<PendingActivationNotice items={[logs, start]} />);
    open();
    fireEvent.click(screen.getByRole('checkbox'));
    fireEvent.click(confirmButton(2));
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('qeActivateAll.refusedLine:Top 5xx/');
    expect(alert.textContent).not.toContain('qe-2');
  });

  // KT-2212 (round 8) — the server takes 200 lines at most: the screen says so
  // before any code is asked, and sends nothing.
  it('says before the code that more than 200 lines cannot go in one batch', () => {
    const many = Array.from({ length: MAX_BATCH_ACTIVATION + 1 }, (_, n) => pending({
      id: `qe-many-${n}`, name: `Line ${n}`, program: 'aws', command: 'aws',
      args: ['s3', 'ls', '{{bucket}}'],
    }));
    render(<PendingActivationNotice items={many} />);
    fireEvent.click(screen.getByText(`qeActivateAll.button:${many.length}`));
    fireEvent.click(screen.getByRole('checkbox'));
    expect(screen.getByTestId('qe-activate-all-too-many').textContent)
      .toBe(`qeActivateAll.overLimit:${many.length}/${MAX_BATCH_ACTIVATION}`);
    const confirm = confirmButton(many.length);
    expect(confirm.disabled).toBe(true);
    fireEvent.click(confirm);
    expect(mocks.activateBatch).not.toHaveBeenCalled();
  });

  it('is refused by the server for an agent: nothing is reported as activated', async () => {
    mocks.activateBatch.mockRejectedValue(new Error('Only a human activates a Quick Exec: an agent cannot'));
    const onActivated = vi.fn();
    const onRefresh = vi.fn();
    render(<PendingActivationNotice items={[logs, start]} onActivated={onActivated} onRefresh={onRefresh} />);
    open();
    fireEvent.click(screen.getByRole('checkbox'));
    fireEvent.click(confirmButton(2));
    // One request, so one refusal for the whole list.
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('Only a human activates');
    expect(onActivated).not.toHaveBeenCalled();
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });
});
