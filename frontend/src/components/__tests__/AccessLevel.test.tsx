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

import { AccessLevelControl } from '../AccessLevel';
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
      { approval: 'host_access', from_level: 'full', enforced: true },
    ],
    never_covered: ['credentials'],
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

describe('AccessLevelControl', () => {
  it('says an inherited level comes from the default access, and follows it in the select', async () => {
    trustMock.get.mockResolvedValue(view(null, 'trusted', 'instance'));
    render(<AccessLevelControl target={ROOM} />);
    const origin = await screen.findByTestId('access-origin');
    expect(origin.textContent).toBe('access.origin.inherited.instance');
    expect(origin.dataset.state).toBe('inherited');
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
    expect(origin.dataset.state).toBe('own');
    expect(select().value).toBe('trusted');
    fireEvent.change(select(), { target: { value: 'inherit' } });
    await waitFor(() => expect(trustMock.clear).toHaveBeenCalledWith('room', 'r1', undefined));
    expect(trustMock.set).not.toHaveBeenCalled();
    expect(screen.queryByRole('alertdialog')).toBeNull();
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
      level: 'standard', acknowledged_risks: false, acknowledged_vault_unprotected: false, proof: undefined,
    }));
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
    const approvals = within(dialog).getAllByRole('listitem').map(item => item.getAttribute('data-approval'));
    expect(approvals).toEqual(['quick_exec_line', 'host_access']);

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

  it('asks for the confirmation alone when no authenticator is enrolled', async () => {
    trustMock.overview.mockResolvedValue(overview(false));
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    await screen.findByTestId('access-origin');
    fireEvent.change(select(), { target: { value: 'trusted' } });

    const dialog = await screen.findByRole('alertdialog');
    expect(screen.queryByTestId('access-proof-input')).toBeNull();
    expect(within(dialog).getByTestId('access-no-authenticator')).toBeTruthy();
    fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
    await waitFor(() => expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', {
      level: 'trusted', acknowledged_risks: true, acknowledged_vault_unprotected: false, proof: undefined,
    }));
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

  it('names an unprotected vault, and the raise acknowledges it', async () => {
    trustMock.overview.mockResolvedValue(overview(false, false));
    trustMock.get.mockResolvedValue(view(null, 'standard', 'instance'));
    trustMock.set.mockImplementation(gated(view('trusted', 'trusted', 'room')));
    render(<AccessLevelControl target={ROOM} />);
    expect(await screen.findByText('trust.control.vaultUnavailable')).toBeTruthy();
    fireEvent.change(select(), { target: { value: 'trusted' } });
    const dialog = await screen.findByRole('alertdialog');
    expect(within(dialog).getByText('trust.panel.vaultUnavailable:')).toBeTruthy();
    fireEvent.click(within(dialog).getByRole('button', { name: 'trust.panel.confirm:trust.level.trusted' }));
    await waitFor(() => expect(trustMock.set).toHaveBeenCalledWith('room', 'r1', expect.objectContaining({
      acknowledged_risks: true, acknowledged_vault_unprotected: true,
    })));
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

    it('writes a migrated row as not confined, never as Full access', async () => {
      trustMock.get.mockResolvedValue(view('standard', 'standard', 'room', agents));
      render(<AccessLevelControl target={ROOM} />);
      const migrated = await screen.findByTestId('access-agent-OpenCode');
      expect(within(migrated).getByText('access.agent.migrated')).toBeTruthy();
      expect(within(migrated).queryByText('trust.level.full')).toBeNull();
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
