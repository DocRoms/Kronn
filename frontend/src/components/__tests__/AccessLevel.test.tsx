/**
 * KT-2103 — the one "Accès" control: where the level comes from (inherited or
 * set here), a per-agent list with its own exceptions, and a raise that asks
 * for a confirmation, and for the authenticator code only when one is enrolled.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { AgentAccessView, TrustLevel, TrustOverview, TrustScope, TrustScopeView } from '../../types/generated';

const { trustMock, agentsMock } = vi.hoisted(() => ({
  trustMock: {
    overview: vi.fn(),
    instance: vi.fn(),
    setInstance: vi.fn(),
    get: vi.fn(),
    set: vi.fn(),
    clear: vi.fn(),
  },
  agentsMock: { set: vi.fn(), clear: vi.fn() },
}));
vi.mock('../../lib/api', () => ({ trust: trustMock, trustAgents: agentsMock }));
vi.mock('../../lib/I18nContext', () => {
  const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);
  return { useT: () => ({ t, tp: t, locale: 'fr' }) };
});

import { AccessLevelControl, NewRoomAccessGate } from '../AccessLevel';
import { ApiRequestError } from '../../lib/apiRequestError';

/** The refusals of the trust routes, as `gate_raise` and `changed_meanwhile` word them. */
const raiseRefusal = () => new ApiRequestError(
  "choosing Trusted or Full access needs acknowledged_risks: true — the risk panel's confirmation", 'raise_confirmation_required',
);
const conflict = () => new ApiRequestError(
  "the access levels changed while this was being confirmed: it would now raise an agent's access. Try again", 'access_changed',
);
/** A write the server measures as a raise: refused until the gates come (the last argument). */
const gated = (result: TrustScopeView) => (...args: unknown[]) => {
  const body = args[args.length - 1] as { acknowledged_risks?: boolean } | undefined;
  return typeof body === 'object' && body?.acknowledged_risks ? Promise.resolve(result) : Promise.reject(raiseRefusal());
};
const GATES = (proof?: string) => ({ acknowledged_risks: true, acknowledged_vault_unprotected: false, proof });

function overview(enrolled: boolean, sandboxProtected = true): TrustOverview {
  return {
    instance: { scope: 'instance', level: 'standard', grants: true },
    effects: [
      { approval: 'quick_exec_line', from_level: 'trusted', enforced: true },
      { approval: 'host_access', from_level: 'full', enforced: false },
    ],
    never_covered: ['credentials', 'trust_settings', 'destructive_confirmations', 'peer_inheritance'],
    sandbox: { available: true, protect_vault: true, protected: sandboxProtected },
    proof: {
      enrolled, pending: false, recovery_codes_left: 10, locked_for_secs: 0,
      admin_secret_path: '', data_dir: '', in_docker: false,
    },
  };
}

function view(
  own: TrustLevel | null,
  effective: TrustLevel,
  source: TrustScope,
  agents?: AgentAccessView[],
): TrustScopeView {
  return {
    setting: own ? { scope: 'room', scope_id: 'r1', level: own, grants: true } : { scope: 'room', scope_id: 'r1', grants: true },
    effective: { level: effective, source, explicit: true },
    agents: agents ?? [],
    instance_level_explicit: true,
    migration_rows: [],
  };
}

const row = (over: Partial<AgentAccessView>): AgentAccessView => ({
  agent: 'ClaudeCode', level: 'standard', source: 'room', exception: false, migrated: false, reach_level: 'standard', grants: true, ...over,
});

const ROOM = { scope: 'room', id: 'r1' } as const;

beforeEach(() => {
  [...Object.values(trustMock), ...Object.values(agentsMock)].forEach(mock => mock.mockReset());
  trustMock.overview.mockResolvedValue(overview(true));
  trustMock.set.mockResolvedValue(view('full', 'full', 'room'));
  trustMock.clear.mockResolvedValue(view(null, 'standard', 'instance'));
  agentsMock.set.mockResolvedValue(view(null, 'standard', 'instance'));
  agentsMock.clear.mockResolvedValue(view(null, 'standard', 'instance'));
});
afterEach(cleanup);

const select = () => screen.getByTestId('access-level-select') as HTMLSelectElement;
/** The approvals the raise dialog lists as what the level changes. */
const approvals = (dialog: HTMLElement) => within(within(dialog).getByTestId('access-raise-effects'))
  .getAllByRole('listitem').map(item => item.getAttribute('data-approval'));
/** The lines of one folded list of the raise dialog (a closed <details> keeps them in the DOM). */
const limitLines = (dialog: HTMLElement, id: string) => Array.from(
  within(dialog).getByTestId(`access-raise-${id}`).querySelectorAll('li'), item => item.textContent,
);

describe('AccessLevelControl', () => {
  it('says an inherited level comes from the default access, and follows it in the select', async () => {
    trustMock.get.mockResolvedValue(view(null, 'trusted', 'instance'));
    render(<AccessLevelControl target={ROOM} />);
    const origin = await screen.findByTestId('access-origin');
    expect(origin.textContent).toBe('access.origin.inherited.instance');
    expect(origin.dataset['state']).toBe('inherited');
    expect(select().value).toBe('inherit');
    expect(within(select()).getByRole('option', { name: 'access.inheritWith:trust.level.trusted|access.source.instance' }))
      .toBeTruthy();
    expect(screen.getByText('access.inForce:trust.level.trusted')).toBeTruthy();
    expect(trustMock.get).toHaveBeenCalledWith('room', 'r1');
  });

  it('says a level set here belongs to the room, and goes back to the wider one', async () => {
    trustMock.get.mockResolvedValue(view('trusted', 'trusted', 'room'));
    render(<AccessLevelControl target={ROOM} />);
    const origin = await screen.findByTestId('access-origin');
    expect(origin.textContent).toBe('access.origin.own.room');
    expect(origin.dataset['state']).toBe('own');
    expect(select().value).toBe('trusted');
    fireEvent.change(select(), { target: { value: 'inherit' } });
    await waitFor(() => expect(trustMock.clear).toHaveBeenCalledWith('room', 'r1', undefined));
    expect(trustMock.set).not.toHaveBeenCalled();
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  // KT-2335 — under the default access control the caption only repeated the
  // section's title (« Accès par défaut »), alone under the badge.
  it('names no origin for the default access itself', async () => {
    trustMock.instance.mockResolvedValue({ ...view('standard', 'standard', 'instance'), setting: { scope: 'instance', level: 'standard', grants: true } });
    render(<AccessLevelControl target={{ scope: 'instance' }} />);
    await screen.findByTestId('access-level-select');
    expect(screen.getByText('access.inForce:trust.level.standard')).toBeTruthy();
    expect(screen.queryByTestId('access-origin')).toBeNull();
  });

  it('names a workflow as the source a room inherits from', async () => {
    trustMock.get.mockResolvedValue(view(null, 'full', 'workflow'));
    render(<AccessLevelControl target={ROOM} />);
    expect((await screen.findByTestId('access-origin')).textContent).toBe('access.origin.inherited.workflow');
  });

  it('lowers at once, with no confirmation and no code', async () => {
    trustMock.get.mockResolvedValue(view('full', 'full', 'room'));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'standard' } });
    await waitFor(() => expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', {
      level: 'standard', acknowledged_risks: false, acknowledged_vault_unprotected: false,
    }));
    expect(trustMock.set.mock.calls.at(-1)?.[2]).not.toHaveProperty('proof');
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('asks for the confirmation and the code before a raise when an authenticator is enrolled', async () => {
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('full', 'full', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'full' } });

    const dialog = await screen.findByRole('alertdialog', { name: 'trust.panel.title:trust.level.full' });
    // The server judged the raise: the first write went without the gates and was refused.
    expect(trustMock.set).toHaveBeenCalledTimes(1);
    expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', expect.objectContaining({ level: 'full', acknowledged_risks: false }));
    // What Full changes: the Confiance effects and its own.
    expect(approvals(dialog)).toEqual(['quick_exec_line', 'host_access']);
    // Each with its risk; the one with no gate yet says so.
    const quick = within(dialog).getByTestId('access-raise-effects').querySelector('[data-approval="quick_exec_line"]') as HTMLElement;
    const host = within(dialog).getByTestId('access-raise-effects').querySelector('[data-approval="host_access"]') as HTMLElement;
    expect(within(quick).getByText('trust.risk.quick_exec_line')).toBeTruthy();
    expect(within(quick).queryByText('trust.notEnforced')).toBeNull();
    expect(within(host).getByText('trust.risk.host_access')).toBeTruthy();
    expect(within(host).getByText('trust.notEnforced')).toBeTruthy();

    const confirm = within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.full' });
    fireEvent.click(confirm);
    expect(await within(dialog).findByText('access.raise.codeRequired')).toBeTruthy();
    expect(trustMock.set).toHaveBeenCalledTimes(1);

    fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: ' 123456 ' } });
    fireEvent.click(confirm);
    await waitFor(() => expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', {
      level: 'full', acknowledged_risks: true, acknowledged_vault_unprotected: false, proof: '123456',
    }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
  });

  it('puts the focus in the code field, confirms on Enter once a code is typed, and comes back after a refused code', async () => {
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementationOnce(gated(view('full', 'full', 'room')))
      .mockRejectedValueOnce(new ApiRequestError('refused: strong_confirmation_required', 'strong_confirmation_required'))
      .mockResolvedValue(view('full', 'full', 'room'));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'full' } });
    const dialog = await screen.findByRole('alertdialog');
    const input = within(dialog).getByTestId('access-proof-input');
    await waitFor(() => expect(document.activeElement).toBe(input));
    // Enter with no code confirms nothing.
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(trustMock.set).toHaveBeenCalledTimes(1);
    // A refused code: the field takes the focus back, its text selected.
    fireEvent.change(input, { target: { value: '000000' } });
    within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }).focus();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(await within(dialog).findByText('access.raise.codeRequired')).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(input));
    fireEvent.change(input, { target: { value: '123456' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(trustMock.set).toHaveBeenLastCalledWith('room', 'r1', expect.objectContaining({ proof: '123456' })));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
  });

  it('asks for the confirmation alone when no authenticator is enrolled', async () => {
    trustMock.overview.mockResolvedValue(overview(false));
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'trusted' } });

    const dialog = await screen.findByRole('alertdialog');
    // What Confiance changes, without the Full access effects.
    expect(approvals(dialog)).toEqual(['quick_exec_line']);
    expect(screen.queryByTestId('access-proof-input')).toBeNull();
    // No code to type: Cancel keeps the focus, so Enter answers no.
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' })));
    const note = within(dialog).getByTestId('access-no-authenticator');
    expect(within(note).getByRole('link', { name: 'trust.panel.proofEnrolLink' }).getAttribute('href'))
      .toBe('/config/security#settings-authenticator');
    fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
    await waitFor(() => expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', {
      level: 'trusted', acknowledged_risks: true, acknowledged_vault_unprotected: false,
    }));
    expect(trustMock.set.mock.calls.at(-1)?.[2]).not.toHaveProperty('proof');
  });

  it('follows the enrolment link to the authenticator card on the page, closing the dialog and writing nothing', async () => {
    trustMock.overview.mockResolvedValue(overview(false));
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    const card = document.createElement('div');
    card.id = 'settings-authenticator';
    card.scrollIntoView = vi.fn();
    document.body.appendChild(card);
    try {
      render(<AccessLevelControl target={ROOM} />);
      await screen.findByTestId('access-origin');
      fireEvent.change(select(), { target: { value: 'trusted' } });
      fireEvent.click(await screen.findByTestId('access-raise-enrol-link'));
      expect(card.scrollIntoView).toHaveBeenCalled();
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
      expect(trustMock.set).toHaveBeenCalledTimes(1);
    } finally {
      card.remove();
    }
  });

  it('cancelling a raise writes nothing and leaves the level as it was', async () => {
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    // Only the refused attempt, without the gates.
    expect(trustMock.set).toHaveBeenCalledTimes(1);
    expect(select().value).toBe('inherit');
  });

  it('keeps the warning about exposed data when Docker cannot isolate an agent', async () => {
    const docker = overview(false, false);
    docker.proof.in_docker = true;
    docker.sandbox.available = false;
    docker.sandbox.reason = 'namespace probe failed';
    trustMock.overview.mockResolvedValue(docker);
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    expect(await screen.findByText('trust.control.containerUnavailable')).toBeTruthy();
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = within(await screen.findByRole('alertdialog'));
    expect(dialog.getByText('trust.vault.containerUnavailable')).toBeTruthy();
    expect(dialog.getByText('access.raise.unconfined')).toBeTruthy();
  });

  it('names an unprotected vault, and the raise acknowledges it', async () => {
    trustMock.overview.mockResolvedValue(overview(false, false));
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    expect(await screen.findByText('trust.control.vaultUnavailable')).toBeTruthy();
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');
    expect(within(dialog).getByText('trust.panel.vaultUnavailable:')).toBeTruthy();
    expect(within(dialog).getByText('access.raise.unconfined')).toBeTruthy();
    fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
    await waitFor(() => expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', expect.objectContaining({
      acknowledged_risks: true, acknowledged_vault_unprotected: true,
    })));
  });

  it('lists what stays reachable, what the OS sandbox keeps closed and what no level approves, folded before the code', async () => {
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');

    expect(limitLines(dialog, 'reachable')).toEqual([
      'trust.panel.reachable.projectDatabases', 'trust.panel.reachable.network', 'trust.panel.reachable.kronnApi',
      'trust.panel.reachable.otherRepositories', 'trust.panel.reachable.cliCredentials',
    ]);
    // KT-2295: the container and VM runtimes are closed too.
    expect(limitLines(dialog, 'closed')).toEqual(['trust.panel.closed.kronnData', 'trust.panel.closed.runtimes']);
    expect(limitLines(dialog, 'never')).toEqual([
      'trust.never.credentials', 'trust.never.trust_settings', 'trust.never.destructive_confirmations', 'trust.never.peer_inheritance',
    ]);
    const titles = { reachable: 'trust.panel.reachableTitle', closed: 'trust.panel.closedTitle', never: 'trust.panel.neverTitle' };
    for (const [id, title] of Object.entries(titles)) {
      const list = within(dialog).getByTestId(`access-raise-${id}`) as HTMLDetailsElement;
      expect(list.tagName, id).toBe('DETAILS');
      expect(list.open, id).toBe(false);
      expect(list.querySelector('summary')?.textContent, id).toBe(title);
    }
    // After what the level changes, before the code field.
    const limits = within(dialog).getByTestId('access-raise-limits');
    expect(within(dialog).getByTestId('access-raise-effects').compareDocumentPosition(limits) & Node.DOCUMENT_POSITION_FOLLOWING)
      .toBeTruthy();
    expect(limits.compareDocumentPosition(screen.getByTestId('access-proof-input')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it.each([
    ['protected', { available: true, protect_vault: true, protected: true }],
    ['unavailable', { available: false, reason: 'bwrap is not installed', protect_vault: true, protected: false }],
    ['turned off', { available: true, protect_vault: false, protected: false }],
  ] as const)('claims what the sandbox closes only while it holds (vault %s)', async (state, sandbox) => {
    trustMock.overview.mockResolvedValue({ ...overview(true), sandbox });
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');
    expect(limitLines(dialog, 'reachable')).toHaveLength(5);
    if (state === 'protected') {
      expect(limitLines(dialog, 'closed')).toEqual(['trust.panel.closed.kronnData', 'trust.panel.closed.runtimes']);
      expect(limitLines(dialog, 'never')).toHaveLength(4);
      expect(within(dialog).queryByTestId('access-raise-vault-gap')).toBeNull();
    } else {
      // Nothing is closed and Kronn's secrets and authenticator seed are readable: the warning says so instead.
      expect(within(dialog).queryByTestId('access-raise-closed')).toBeNull();
      expect(limitLines(dialog, 'never')).toEqual(['trust.never.destructive_confirmations', 'trust.never.peer_inheritance']);
      expect(within(within(dialog).getByTestId('access-raise-vault-gap')).getByText('access.raise.unconfined')).toBeTruthy();
    }
  });

  it('names the setting when the owner turned the vault protection off', async () => {
    trustMock.overview.mockResolvedValue({ ...overview(true), sandbox: { available: true, protect_vault: false, protected: false } });
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    expect(await screen.findByText('trust.control.vaultOff')).toBeTruthy();
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');
    expect(within(dialog).getByText('trust.panel.vaultOff')).toBeTruthy();
  });

  it('says how long a locked confirmation stays locked, and still takes a recovery code', async () => {
    const locked = overview(true);
    trustMock.overview.mockResolvedValue({ ...locked, proof: { ...locked.proof, locked_for_secs: 42 } });
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');
    expect(within(dialog).getByText('trust.panel.proofLocked:42')).toBeTruthy();
    // The server takes a recovery code during a lockout: the field stays.
    fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: 'abcd-efgh-ijkl' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
    await waitFor(() => expect(trustMock.set).toHaveBeenLastCalledWith('room', 'r1', { level: 'trusted', ...GATES('abcd-efgh-ijkl') }));
  });

  it('keeps the dialog and says why when the server refuses the code', async () => {
    const toast = vi.fn();
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockRejectedValueOnce(raiseRefusal()).mockRejectedValue(new Error('wrong code'));
    render(<AccessLevelControl target={ROOM} toast={toast} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: '000000' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('wrong code'), 'error'));
    expect(screen.getByRole('alertdialog')).toBeTruthy();
  });

  it('renders no per-agent list when the server sends none', async () => {
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    expect(screen.queryByTestId('access-agents')).toBeNull();
  });

  describe('per agent', () => {
    const agents = [
      row({ agent: 'ClaudeCode', level: 'standard', source: 'room' }),
      row({ agent: 'Codex', level: 'trusted', source: 'room', exception: true }),
      row({ agent: 'OpenCode', level: 'full', source: 'instance', exception: true, migrated: true }),
    ];

    it('shows each agent with its level in force and where it comes from', async () => {
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      render(<AccessLevelControl target={ROOM} />);
      const list = await screen.findByTestId('access-agents');
      expect(within(list).getByText('Claude Code')).toBeTruthy();
      expect(screen.getByTestId('access-agent-origin-ClaudeCode').textContent).toBe('access.agent.origin.room');
      expect(screen.getByTestId('access-agent-origin-Codex').textContent).toBe('access.agent.origin.roomException');
      expect(within(screen.getByTestId('access-agent-Codex')).getByText('trust.level.trusted')).toBeTruthy();
    });

    // KT-2451 — a native agent starts only at Accès complet: below it the row says so.
    it.each([['OpenCode', 'OpenCode'], ['GeminiCli', 'Gemini CLI']] as const)(
      'says %s starts only at Full access below it, and nothing at Full',
      async (agent, label) => {
        const rows = (level: TrustLevel) => [
          row({ agent: 'ClaudeCode', level }), row({ agent: 'Codex', level }), row({ agent, level }),
        ];
        trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', rows('trusted')));
        const { unmount } = render(<AccessLevelControl target={ROOM} />);
        const note = await screen.findByTestId(`access-agent-full-only-${agent}`);
        expect(note.textContent).toBe(`access.agent.fullOnly:${label}`);
        expect(screen.getByTestId(`access-agent-${agent}`).lastElementChild).toBe(note);
        // Claude Code and Codex run confined below it: no such note.
        expect(screen.queryByTestId('access-agent-full-only-ClaudeCode')).toBeNull();
        expect(screen.queryByTestId('access-agent-full-only-Codex')).toBeNull();
        unmount();
        trustMock.get.mockResolvedValue(view('full', 'full', 'room', rows('full')));
        render(<AccessLevelControl target={ROOM} />);
        await screen.findByTestId(`access-agent-${agent}`);
        expect(screen.queryByTestId(`access-agent-full-only-${agent}`)).toBeNull();
      },
    );

    it('writes a migrated row as not confined, never as Full access', async () => {
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      render(<AccessLevelControl target={ROOM} />);
      const migrated = await screen.findByTestId('access-agent-OpenCode');
      expect(within(migrated).getByText('access.agent.migrated')).toBeTruthy();
      expect(within(migrated).queryByText('trust.level.full')).toBeNull();
    });

    it('writes a migrated row that confines at its real level', async () => {
      const held = row({ agent: 'ClaudeCode', level: 'standard', source: 'room', exception: true, migrated: true });
      trustMock.get.mockResolvedValue(view('full', 'full', 'room', [held]));
      render(<AccessLevelControl target={ROOM} />);
      const line = await screen.findByTestId('access-agent-ClaudeCode');
      expect(within(line).getByText('access.agent.migratedLevel:trust.level.standard')).toBeTruthy();
      expect(within(line).queryByText('access.agent.migrated')).toBeNull();
      // One action lifts it: the agent follows the discussion again.
      await userEvent.setup().click(screen.getByTestId('access-agent-menu-ClaudeCode'));
      expect(screen.getByText('access.agent.reset.room')).toBeTruthy();
    });

    it('overrides one agent: a raise goes through the confirmation, then the agent route', async () => {
      const user = userEvent.setup();
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      agentsMock.set.mockImplementation(gated(view('standard', 'standard', 'room', agents)));
      render(<AccessLevelControl target={ROOM} />);
      await user.click(await screen.findByTestId('access-agent-menu-ClaudeCode'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.setLevel:trust.level.full' }));

      const dialog = await screen.findByRole('alertdialog', {
        name: 'access.raise.agentTitle:trust.level.full|Claude Code',
      });
      expect(agentsMock.set).toHaveBeenCalledTimes(1);
      // An agent's raise says what stays reachable and closed, as a scope's does.
      expect(limitLines(dialog, 'closed')).toContain('trust.panel.closed.runtimes');
      fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: '654321' } });
      fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.full' }));
      await waitFor(() => expect(agentsMock.set).toHaveBeenCalledWith(ROOM, 'ClaudeCode', {
        level: 'full', acknowledged_risks: true, acknowledged_vault_unprotected: false, proof: '654321',
      }));
      expect(trustMock.set).not.toHaveBeenCalled();
    });

    it('still confirms Full access for an agent whose former setting only lifted its confinement', async () => {
      const user = userEvent.setup();
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      agentsMock.set.mockImplementation(gated(view('standard', 'standard', 'room', agents)));
      render(<AccessLevelControl target={ROOM} />);
      await user.click(await screen.findByTestId('access-agent-menu-OpenCode'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.setLevel:trust.level.full' }));
      expect(await screen.findByRole('alertdialog', { name: 'access.raise.agentTitle:trust.level.full|OpenCode' })).toBeTruthy();
      expect(agentsMock.set).toHaveBeenCalledTimes(1);
    });

    it('lowers one agent at once', async () => {
      const user = userEvent.setup();
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      render(<AccessLevelControl target={ROOM} />);
      await user.click(await screen.findByTestId('access-agent-menu-Codex'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.setLevel:trust.level.standard' }));
      await waitFor(() => expect(agentsMock.set).toHaveBeenCalledWith(ROOM, 'Codex', expect.objectContaining({
        level: 'standard', acknowledged_risks: false,
      })));
      expect(screen.queryByRole('alertdialog')).toBeNull();
    });

    it('resets an exception of this room only', async () => {
      const user = userEvent.setup();
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      render(<AccessLevelControl target={ROOM} />);

      await user.click(await screen.findByTestId('access-agent-menu-ClaudeCode'));
      expect(screen.queryByRole('menuitem', { name: 'access.agent.reset.room' })).toBeNull();
      await user.keyboard('{Escape}');

      // A migrated row is a global exception: this room cannot remove it.
      await user.click(screen.getByTestId('access-agent-menu-OpenCode'));
      expect(screen.queryByRole('menuitem', { name: 'access.agent.reset.room' })).toBeNull();
      await user.keyboard('{Escape}');

      await user.click(screen.getByTestId('access-agent-menu-Codex'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.reset.room' }));
      await waitFor(() => expect(agentsMock.clear).toHaveBeenCalledWith(ROOM, 'Codex', undefined));
      expect(screen.queryByRole('alertdialog')).toBeNull();
    });
  });

  describe('a write the server measures as a raise (KT-2103)', () => {
    const agents = [row({ agent: 'Codex', level: 'standard', source: 'room', exception: true })];

    it('a room reset that lifts an agent asks the confirmation, then sends the gates with the DELETE', async () => {
      const toast = vi.fn();
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room'));
      trustMock.clear.mockImplementation(gated(view(null, 'standard', 'instance')));
      render(<AccessLevelControl target={ROOM} toast={toast} />);
      await screen.findByTestId('access-origin');
      fireEvent.change(select(), { target: { value: 'inherit' } });

      const dialog = await screen.findByRole('alertdialog', { name: 'access.raise.resetTitle' });
      expect(within(dialog).getByText('access.raise.resetIntro')).toBeTruthy();
      // A reset names no level: no effects, no lists of what a level leaves open.
      expect(within(dialog).queryByTestId('access-raise-effects')).toBeNull();
      expect(within(dialog).queryByTestId('access-raise-limits')).toBeNull();
      expect(trustMock.clear).toHaveBeenCalledTimes(1);
      expect(trustMock.clear).toHaveBeenCalledWith('room', 'r1', undefined);
      expect(select().value).toBe('standard');
      fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: '112233' } });
      fireEvent.click(within(dialog).getByRole('button', { name: 'access.raise.resetConfirm' }));
      await waitFor(() => expect(trustMock.clear).toHaveBeenLastCalledWith('room', 'r1', GATES('112233')));
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
      expect(toast).not.toHaveBeenCalled();
    });

    it('an agent reset that lifts the agent asks the confirmation, then sends the gates', async () => {
      const user = userEvent.setup();
      trustMock.overview.mockResolvedValue(overview(false));
      trustMock.get.mockResolvedValue(view('full', 'full', 'room', agents));
      agentsMock.clear.mockImplementation(gated(view('full', 'full', 'room')));
      render(<AccessLevelControl target={ROOM} />);
      await user.click(await screen.findByTestId('access-agent-menu-Codex'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.reset.room' }));

      const dialog = await screen.findByRole('alertdialog', { name: 'access.raise.resetAgentTitle:Codex' });
      expect(within(dialog).getByTestId('access-no-authenticator')).toBeTruthy();
      expect(agentsMock.clear).toHaveBeenCalledTimes(1);
      fireEvent.click(within(dialog).getByRole('button', { name: 'access.raise.resetConfirm' }));
      await waitFor(() => expect(agentsMock.clear).toHaveBeenLastCalledWith(ROOM, 'Codex', GATES(undefined)));
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    });

    it('pinning the scope at the level in force asks the confirmation the server requires', async () => {
      trustMock.get.mockResolvedValue(view(null, 'trusted', 'instance'));
      trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
      render(<AccessLevelControl target={ROOM} />);
      await screen.findByTestId('access-origin');
      fireEvent.change(select(), { target: { value: 'trusted' } });

      const dialog = await screen.findByRole('alertdialog', { name: 'trust.panel.title:trust.level.trusted' });
      fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: '445566' } });
      fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
      await waitFor(() => expect(trustMock.set).toHaveBeenLastCalledWith('room', 'r1', { level: 'trusted', ...GATES('445566') }));
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    });

    it('pinning an agent at its level in force asks the confirmation too', async () => {
      const user = userEvent.setup();
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', [row({ agent: 'Codex', level: 'trusted', source: 'instance', exception: true })]));
      agentsMock.set.mockImplementation(gated(view('standard', 'standard', 'room')));
      render(<AccessLevelControl target={ROOM} />);
      await user.click(await screen.findByTestId('access-agent-menu-Codex'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.setLevel:trust.level.trusted' }));
      const dialog = await screen.findByRole('alertdialog', { name: 'access.raise.agentTitle:trust.level.trusted|Codex' });
      fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: '778899' } });
      fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
      await waitFor(() => expect(agentsMock.set).toHaveBeenLastCalledWith(ROOM, 'Codex', { level: 'trusted', ...GATES('778899') }));
    });

    it('the level shown for an own exception stays selectable: the server judges it', async () => {
      const user = userEvent.setup();
      // A stored row may only confine: the level shown is what launches get, not what it stores.
      trustMock.get.mockResolvedValue(view('full', 'full', 'room', [row({ agent: 'Codex', level: 'trusted', source: 'room', exception: true })]));
      agentsMock.set.mockImplementation(gated(view('full', 'full', 'room')));
      render(<AccessLevelControl target={ROOM} />);
      await user.click(await screen.findByTestId('access-agent-menu-Codex'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.setLevel:trust.level.trusted' }));
      expect(await screen.findByRole('alertdialog', { name: 'access.raise.agentTitle:trust.level.trusted|Codex' })).toBeTruthy();
      expect(agentsMock.set).toHaveBeenCalledWith(ROOM, 'Codex', expect.objectContaining({ level: 'trusted', acknowledged_risks: false }));
    });

    it('a refusal that is not the raise gate never opens the dialog', async () => {
      const toast = vi.fn();
      trustMock.get.mockResolvedValue(view('trusted', 'trusted', 'room'));
      trustMock.clear.mockRejectedValue(new ApiRequestError(
        "following the instance level would raise this scope's level: choose it explicitly, with the strong confirmation", 'validation',
      ));
      render(<AccessLevelControl target={ROOM} toast={toast} />);
      await screen.findByTestId('access-origin');
      fireEvent.change(select(), { target: { value: 'inherit' } });
      await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('following the instance level'), 'error'));
      expect(screen.queryByRole('alertdialog')).toBeNull();
      expect(select().value).toBe('trusted');
    });

    it('a 409 on the first write says the access changed and reloads the view, with no dialog', async () => {
      const toast = vi.fn();
      trustMock.get.mockResolvedValue(view('full', 'full', 'room'));
      trustMock.set.mockRejectedValue(conflict());
      render(<AccessLevelControl target={ROOM} toast={toast} />);
      await screen.findByTestId('access-origin');
      const reads = trustMock.get.mock.calls.length;
      fireEvent.change(select(), { target: { value: 'standard' } });
      await waitFor(() => expect(toast).toHaveBeenCalledWith('access.conflict', 'error'));
      await waitFor(() => expect(trustMock.get.mock.calls.length).toBeGreaterThan(reads));
      expect(screen.queryByRole('alertdialog')).toBeNull();
    });

    it('a 409 on the confirmed write closes the dialog, says the access changed and reloads the view', async () => {
      const toast = vi.fn();
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      agentsMock.clear.mockRejectedValueOnce(raiseRefusal()).mockRejectedValue(conflict());
      const user = userEvent.setup();
      render(<AccessLevelControl target={ROOM} toast={toast} />);
      await user.click(await screen.findByTestId('access-agent-menu-Codex'));
      await user.click(await screen.findByRole('menuitem', { name: 'access.agent.reset.room' }));
      const dialog = await screen.findByRole('alertdialog');
      const reads = trustMock.get.mock.calls.length;
      fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: '123456' } });
      fireEvent.click(within(dialog).getByRole('button', { name: 'access.raise.resetConfirm' }));
      await waitFor(() => expect(toast).toHaveBeenCalledWith('access.conflict', 'error'));
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
      await waitFor(() => expect(trustMock.get.mock.calls.length).toBeGreaterThan(reads));
    });
  });

  describe('the refusal codes of a confirmed raise', () => {
    const refused = (code: string) => new ApiRequestError(`refused: ${code}`, code);
    const confirmWith = async (code: string, toast = vi.fn()) => {
      trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
      trustMock.set.mockRejectedValueOnce(raiseRefusal()).mockRejectedValueOnce(refused(code));
      render(<AccessLevelControl target={ROOM} toast={toast} />);
      await screen.findByTestId('access-origin');
      fireEvent.change(select(), { target: { value: 'trusted' } });
      const dialog = await screen.findByRole('alertdialog');
      fireEvent.change(screen.getByTestId('access-proof-input'), { target: { value: '000000' } });
      fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
      await waitFor(() => expect(trustMock.set).toHaveBeenCalledTimes(2));
      return { dialog, toast };
    };

    it('a wrong or used code keeps the dialog and asks for the code again', async () => {
      const { dialog, toast } = await confirmWith('strong_confirmation_required');
      expect(await within(dialog).findByText('access.raise.codeRequired')).toBeTruthy();
      expect(toast).not.toHaveBeenCalled();
    });

    it('a lockout keeps the dialog and reads the lock again', async () => {
      const overviews = trustMock.overview.mock.calls.length;
      await confirmWith('confirmation_locked');
      await waitFor(() => expect(trustMock.overview.mock.calls.length).toBeGreaterThan(overviews + 1));
      expect(screen.getByRole('alertdialog')).toBeTruthy();
    });

    it('no authenticator says so in the existing words', async () => {
      const { toast } = await confirmWith('not_enrolled');
      await waitFor(() => expect(toast).toHaveBeenCalledWith('trust.panel.proofMissing', 'error'));
    });

    it('a pending enrolment says so in the existing words', async () => {
      const { toast } = await confirmWith('enrolment_pending');
      await waitFor(() => expect(toast).toHaveBeenCalledWith('trust.proof.statusPending', 'error'));
    });

    it('a refusal that only mentions acknowledged_risks in its text never opens the dialog', async () => {
      const toast = vi.fn();
      trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
      trustMock.set.mockRejectedValue(new ApiRequestError('needs acknowledged_risks: true', 'validation'));
      render(<AccessLevelControl target={ROOM} toast={toast} />);
      await screen.findByTestId('access-origin');
      fireEvent.change(select(), { target: { value: 'trusted' } });
      await waitFor(() => expect(toast).toHaveBeenCalled());
      expect(screen.queryByRole('alertdialog')).toBeNull();
    });
  });

  it('says an agent whose row only confines follows the wider setting', async () => {
    trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', [
      row({ agent: 'Codex', level: 'standard', source: 'room', exception: true, row_level: 'trusted', grants: false }),
    ]));
    render(<AccessLevelControl target={ROOM} />);
    expect((await screen.findByTestId('access-agent-origin-Codex')).textContent)
      .toBe('access.agent.origin.followsWider:access.agent.origin.roomException');
    expect(within(screen.getByTestId('access-agent-Codex')).getByText('trust.level.standard')).toBeTruthy();
  });

  it('writes a refusal in the control when no toast is given (the workflow wizard)', async () => {
    trustMock.get.mockResolvedValue(view('full', 'full', 'room'));
    trustMock.set.mockRejectedValue(new Error('server down'));
    render(<AccessLevelControl target={{ scope: 'workflow', id: 'w1' }} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'standard' } });
    expect(await screen.findByText(/server down/)).toBeTruthy();
    expect(trustMock.set).toHaveBeenCalledWith('workflow', 'w1', expect.objectContaining({ level: 'standard' }));
  });
});

describe('the words of the raise confirmation, in every locale', () => {
  const REACHABLE = ['projectDatabases', 'network', 'kronnApi', 'otherRepositories', 'cliCredentials'];
  const NEVER = ['credentials', 'trust_settings', 'destructive_confirmations', 'peer_inheritance'];
  const load = async () => (await import('../../lib/i18n/testing')).dictionaries as Record<string, Record<string, string>>;

  it('closes the container runtimes, names the one project setting that reopens Docker, and keeps Docker off the reachable list', async () => {
    const dictionaries = await load();
    for (const [locale, text] of Object.entries(dictionaries)) {
      for (const key of REACHABLE) expect(text[`trust.panel.reachable.${key}`], `${locale} ${key}`).not.toMatch(/Docker/);
      expect(text['trust.panel.closed.runtimes'], locale).toMatch(/Docker.*Podman.*Kubernetes/);
      expect(text['trust.panel.closed.runtimes'], locale).toContain(text['projects.validationsAccess.trustDocker']);
    }
    const fr = dictionaries['fr'];
    // The network and Kronn's own API stay open: the agents' MCP bridge goes through it.
    expect(fr['trust.panel.reachable.network']).toMatch(/réseau/);
    expect(fr['trust.panel.reachable.kronnApi']).toMatch(/API de Kronn/);
    expect(fr['trust.panel.closed.kronnData']).toMatch(/clé de chiffrement/);
    expect(`${fr['trust.panel.closed.kronnData']} ${fr['trust.panel.closed.runtimes']}`).not.toMatch(/port d'API|réseau est fermé/);
    expect(fr['trust.effect.validations_docker']).toMatch(/dans un projet qui l'autorise/);
    expect(fr['trust.risk.validations_docker']).toMatch(/désactivé par défaut/);
    expect(fr['trust.risk.validations_docker']).toMatch(/root sur l'hôte/);
  });

  it('says what an unprotected vault opens besides Kronn\'s data, in every locale', async () => {
    for (const [locale, text] of Object.entries(await load())) {
      expect(text['access.raise.unconfined'], locale).toMatch(/Docker.*Kubernetes/);
      expect(text['trust.notEnforced'], locale).toBeTruthy();
      expect(text['trust.vault.containerUnavailable'], locale).toMatch(/Docker.*bwrap/);
      expect(text['trust.control.containerUnavailable'], locale).toContain('Docker');
    }
  });

  it('never claims secrets are never readable, and names the missing vault protection without the old « coffre »', async () => {
    const dictionaries = await load();
    for (const [locale, text] of Object.entries(dictionaries)) {
      expect(NEVER.map(kind => text[`trust.never.${kind}`]).join(' '), locale)
        .not.toMatch(/jamais lisibles|never readable|nunca son legibles/i);
    }
    const fr = dictionaries['fr'];
    expect(fr['trust.control.vaultUnavailable']).toMatch(/sandbox-exec ni bubblewrap/);
    expect(fr['trust.panel.vaultUnavailable']).toMatch(/indisponible sur cette machine/);
    expect(`${fr['trust.control.vaultUnavailable']} ${fr['trust.panel.vaultUnavailable']}`).not.toMatch(/coffre/);
  });

  // KT-2335 — a level is named as the picker names it, never by its engine value.
  it('names the level the owner browser needs as the level picker does', async () => {
    for (const [locale, text] of Object.entries(await load())) {
      for (const key of ['trust.risk.owner_browser', 'wf.ownerBrowser.hint']) {
        expect(text[key], `${locale} ${key}`).toContain(text['trust.level.full']);
        expect(text[key], `${locale} ${key}`).not.toMatch(/\bFull\b(?! access)/);
      }
    }
  });

  // KT-2335 — the Spanish vault is « almacén » everywhere, as in the quick-action effect.
  it('names the vault sandbox with one word in Spanish', async () => {
    const { es } = await load();
    for (const key of ['qe.levelApproved', 'qe.levelApprovedNoSandbox', 'trust.effect.quick_exec_line']) {
      expect(es[key], key).toMatch(/sandbox del almacén/);
      expect(es[key], key).not.toMatch(/bóveda/);
    }
  });
});

describe('NewRoomAccessGate', () => {
  it('applies the level only to the new room before its first turn', async () => {
    const ready = vi.fn();
    trustMock.set.mockResolvedValue(view('standard', 'standard', 'room'));
    render(<NewRoomAccessGate id="r1" level="standard" onReady={ready} onStop={vi.fn()} />);
    await waitFor(() => expect(ready).toHaveBeenCalledOnce());
    expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', expect.objectContaining({ level: 'standard', acknowledged_risks: false }));
    expect(trustMock.setInstance).not.toHaveBeenCalled();
  });

  it('starts once after a confirmed increase', async () => {
    const ready = vi.fn();
    trustMock.overview.mockResolvedValue(overview(false));
    trustMock.set.mockImplementation(gated(view('full', 'full', 'room')));
    render(<NewRoomAccessGate id="r1" level="full" onReady={ready} onStop={vi.fn()} />);
    const dialog = await screen.findByRole('alertdialog');
    expect(ready).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.full' }));
    await waitFor(() => expect(ready).toHaveBeenCalledOnce());
    expect(trustMock.set).toHaveBeenLastCalledWith('room', 'r1', expect.objectContaining({ level: 'full', acknowledged_risks: true }));
  });

  it('does not launch if an increase is cancelled', async () => {
    const ready = vi.fn();
    const stop = vi.fn();
    trustMock.set.mockImplementation(gated(view('full', 'full', 'room')));
    render(<NewRoomAccessGate id="r1" level="full" onReady={ready} onStop={stop} />);
    const dialog = await screen.findByRole('alertdialog');
    expect(ready).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    expect(stop).toHaveBeenCalledOnce();
    expect(ready).not.toHaveBeenCalled();
    expect(trustMock.set).toHaveBeenCalledTimes(1);
  });

  it('does not fall back to inherited full access after a failed downgrade', async () => {
    const ready = vi.fn();
    const stop = vi.fn();
    trustMock.set.mockRejectedValue(conflict());
    render(<NewRoomAccessGate id="r1" level="standard" onReady={ready} onStop={stop} />);
    await waitFor(() => expect(stop).toHaveBeenCalledWith('access.conflict'));
    expect(ready).not.toHaveBeenCalled();
  });
});
