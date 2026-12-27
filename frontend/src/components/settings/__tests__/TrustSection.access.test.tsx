/**
 * KT-2103 — Settings › Accès par défaut: the one access control for the
 * instance, and the one-time card shown while the default level was never
 * chosen and the old switch left rows. Choosing never deletes a row; each row
 * goes only when the owner removes it.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AgentAccessView, AgentMigrationRow, TrustOverview, TrustScopeView } from '../../../types/generated';

const { trustMock, agentsMock } = vi.hoisted(() => ({
  trustMock: {
    overview: vi.fn(),
    audit: vi.fn(),
    instance: vi.fn(),
    setInstance: vi.fn(),
    get: vi.fn(),
    set: vi.fn(),
    clear: vi.fn(),
  },
  agentsMock: { set: vi.fn(), clear: vi.fn() },
}));
vi.mock('../../../lib/api', async () => {
  const real = await vi.importActual<Record<string, object>>('../../../lib/api');
  return { ...real, trust: trustMock, trustAgents: agentsMock };
});
vi.mock('../../../lib/I18nContext', () => {
  const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);
  return { useT: () => ({ t, tp: t, locale: 'fr' }) };
});

import { TrustSection } from '../TrustSection';
import { formatResourceDate } from '../../../lib/formatResourceDate';
import { ApiRequestError } from '../../../lib/apiRequestError';

const raiseRefusal = () => new ApiRequestError(
  "choosing Trusted or Full access needs acknowledged_risks: true — the risk panel's confirmation", 'raise_confirmation_required',
);
const conflict = () => new ApiRequestError(
  "the access levels changed while this was being confirmed: it would now raise an agent's access. Try again", 'access_changed',
);

const OVERVIEW: TrustOverview = {
  instance: { scope: 'instance', grants: true },
  effects: [],
  never_covered: [],
  sandbox: { available: true, protect_vault: true, protected: true },
  proof: { enrolled: false, pending: false, recovery_codes_left: 0, locked_for_secs: 0, admin_secret_path: '', data_dir: '', in_docker: false },
};

const row = (over: Partial<AgentAccessView>): AgentAccessView => ({
  agent: 'ClaudeCode', level: 'full', source: 'instance', exception: true, migrated: true, reach_level: 'standard', grants: true, ...over,
});

/** The instance view; the server lists a stored migration row for each
 *  migrated instance exception, plus `extra` rows of other scopes. */
function instance(explicit: boolean, agents: AgentAccessView[], extra: AgentMigrationRow[] = []): TrustScopeView {
  const stored = agents
    .filter(agent => agent.migrated && agent.exception && agent.source === 'instance')
    .map(agent => ({ scope: 'instance' as const, agent: agent.agent, level: agent.level, effective: agent.level, grants: true }));
  return {
    setting: explicit ? { scope: 'instance', level: 'standard', grants: true } : { scope: 'instance', grants: true },
    effective: { level: 'standard', source: 'instance', explicit },
    agents,
    instance_level_explicit: explicit,
    migration_rows: [...stored, ...extra],
  };
}

beforeEach(() => {
  [...Object.values(trustMock), ...Object.values(agentsMock)].forEach(mock => mock.mockReset());
  trustMock.overview.mockResolvedValue(OVERVIEW);
  trustMock.audit.mockResolvedValue([]);
  trustMock.setInstance.mockResolvedValue(instance(true, []));
  agentsMock.clear.mockResolvedValue(instance(false, []));
});
afterEach(cleanup);

describe('TrustSection — Accès par défaut', () => {
  it('is titled « Accès par défaut » and uses the one access control for the instance', async () => {
    trustMock.instance.mockResolvedValue(instance(true, []));
    render(<TrustSection />);
    expect(screen.getByText('trust.section.title')).toBeTruthy();
    expect(await screen.findByTestId('access-control-instance')).toBeTruthy();
    expect(screen.queryByTestId('trust-control-instance')).toBeNull();
  });

  it('says a raise needs the confirmation alone while no authenticator is enrolled', async () => {
    trustMock.instance.mockResolvedValue(instance(true, []));
    render(<TrustSection />);
    expect((await screen.findByTestId('trust-need-proof')).textContent).toContain('access.default.noAuthenticator');
    expect(screen.getByTestId('trust-need-proof-link').getAttribute('href')).toBe('/config/security#settings-authenticator');
  });

  // KT-2451 — without an authenticator, an agent's shell can read the export over raw loopback.
  it('says plainly that an agent can read the secrets through the local API while no authenticator is enrolled', async () => {
    trustMock.instance.mockResolvedValue(instance(true, []));
    render(<TrustSection />);
    expect((await screen.findByTestId('trust-local-api-secrets')).textContent).toBe('access.default.localApiSecrets');
  });

  it('dates the access log in the interface locale, under a sub-heading', async () => {
    const at = '2026-11-28T09:12:00Z';
    trustMock.instance.mockResolvedValue(instance(true, []));
    trustMock.audit.mockResolvedValue([
      { id: 'a1', at, event: 'setting', level: 'full', source: 'instance', subject: 'Codex access level set to full', detail: 'by ui; was inherited', active: false },
    ]);
    render(<TrustSection />);
    const log = await screen.findByTestId('trust-audit');
    expect(log.querySelector('time')?.textContent).toBe(formatResourceDate(at, 'fr'));
    expect(screen.getByText('trust.audit.title').className).toBe('access-journal-title');
  });

  it('says nothing about the authenticator once it is enrolled', async () => {
    trustMock.overview.mockResolvedValue({ ...OVERVIEW, proof: { ...OVERVIEW.proof, enrolled: true } });
    trustMock.instance.mockResolvedValue(instance(true, []));
    render(<TrustSection />);
    await screen.findByTestId('access-control-instance');
    await waitFor(() => expect(trustMock.overview).toHaveBeenCalled());
    expect(screen.queryByTestId('trust-need-proof')).toBeNull();
    expect(screen.queryByTestId('trust-local-api-secrets')).toBeNull();
  });
});

describe('TrustSection — the one-time migration card', () => {
  it('lists the migrated rows while the default level was never chosen', async () => {
    trustMock.instance.mockResolvedValue(instance(false, [
      row({ agent: 'ClaudeCode' }),
      row({ agent: 'Codex' }),
      row({ agent: 'OpenCode', exception: false, migrated: false, level: 'standard' }),
    ]));
    render(<TrustSection />);
    const card = await screen.findByTestId('access-migration-card');
    expect(card).toBeTruthy();
    expect(screen.getByTestId('access-migration-row-ClaudeCode')).toBeTruthy();
    expect(screen.getByTestId('access-migration-row-Codex')).toBeTruthy();
    // A row the migration did not write is not the card's.
    expect(screen.queryByTestId('access-migration-row-OpenCode')).toBeNull();
  });

  it('reads a migrated row as « sans confinement (ancien réglage) », never « Accès complet »', async () => {
    trustMock.instance.mockResolvedValue(instance(false, [row({})]));
    render(<TrustSection />);
    const line = await screen.findByTestId('access-migration-row-ClaudeCode');
    expect(line.textContent).toContain('access.agent.migrated');
    expect(line.textContent).not.toContain('trust.level.full');
  });

  it('is hidden once the default level is explicit, even with migrated rows left', async () => {
    trustMock.instance.mockResolvedValue(instance(true, [row({})]));
    render(<TrustSection />);
    await screen.findByTestId('access-control-instance');
    expect(screen.queryByTestId('access-migration-card')).toBeNull();
  });

  it('once the default is chosen, a stored old-switch row reads as the level the agent really gets', async () => {
    // The server keeps the row in migration_rows, but a human level decides:
    // the row can only restrict, so the agent runs at the chosen default.
    const view = instance(true, [
      row({ agent: 'ClaudeCode', level: 'standard', exception: false, migrated: false, row_level: 'full' }),
    ], [{ scope: 'instance', agent: 'ClaudeCode', level: 'full', effective: 'standard', grants: true }]);
    trustMock.instance.mockResolvedValue(view);
    render(<TrustSection />);
    const line = await screen.findByTestId('access-agent-ClaudeCode');
    expect(line.textContent).toContain('trust.level.standard');
    expect(line.textContent).not.toContain('access.agent.migrated');
    expect(screen.getByTestId('access-agent-origin-ClaudeCode').textContent).toBe('access.agent.origin.instance');
    expect(screen.queryByTestId('access-migration-card')).toBeNull();
  });

  it('the card says the chosen default decides and a remaining row can only restrict', async () => {
    const fr = (await import('../../../lib/i18n/locales/fr')).default;
    const en = (await import('../../../lib/i18n/locales/en')).default;
    expect(fr['access.migration.keep']).not.toContain('restent listées');
    expect(fr['access.migration.keep']).toContain("jamais l'élever");
    expect(en['access.migration.keep']).toContain('never raise it');
    trustMock.instance.mockResolvedValue(instance(false, [row({})]));
    render(<TrustSection />);
    const card = await screen.findByTestId('access-migration-card');
    expect(card.textContent).toContain('access.migration.keep');
  });

  it('is hidden when no migrated row is left', async () => {
    trustMock.instance.mockResolvedValue(instance(false, [row({ migrated: false })]));
    render(<TrustSection />);
    await screen.findByTestId('access-control-instance');
    expect(screen.queryByTestId('access-migration-card')).toBeNull();
  });

  it('removes one row through the DELETE route, and only that row', async () => {
    trustMock.instance.mockResolvedValue(instance(false, [row({ agent: 'ClaudeCode' }), row({ agent: 'Codex' })]));
    render(<TrustSection />);
    fireEvent.click(await screen.findByTestId('access-migration-remove-Codex'));
    await waitFor(() => expect(agentsMock.clear).toHaveBeenCalledTimes(1));
    expect(agentsMock.clear).toHaveBeenCalledWith({ scope: 'instance' }, 'Codex', undefined);
    expect(trustMock.setInstance).not.toHaveBeenCalled();
    // A removal that lowers is written at once: no confirmation.
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('keeps the level in force as the chosen default without removing a row', async () => {
    trustMock.instance.mockResolvedValue(instance(false, [row({})]));
    render(<TrustSection />);
    fireEvent.click(await screen.findByTestId('access-migration-keep-level'));
    await waitFor(() => expect(trustMock.setInstance).toHaveBeenCalledWith({ level: 'standard' }));
    expect(agentsMock.clear).not.toHaveBeenCalled();
  });

  it('lists a row the migration wrote in a room, and removes it on that room', async () => {
    const inRoom: AgentMigrationRow = { scope: 'room', scope_id: 'r9', agent: 'Codex', level: 'full', effective: 'full', grants: true };
    trustMock.instance.mockResolvedValue(instance(false, [], [inRoom]));
    render(<TrustSection />);
    const line = await screen.findByTestId('access-migration-row-Codex-room-r9');
    expect(line.textContent).toContain('access.agent.migrated');
    expect(line.textContent).toContain('access.agent.origin.roomException');
    fireEvent.click(screen.getByTestId('access-migration-remove-Codex-room-r9'));
    await waitFor(() => expect(agentsMock.clear).toHaveBeenCalledWith({ scope: 'room', id: 'r9' }, 'Codex', undefined));
  });

  it('removing a room row that lifts the agent asks the confirmation, then sends the gates', async () => {
    const toast = vi.fn();
    const inRoom: AgentMigrationRow = { scope: 'room', scope_id: 'r9', agent: 'Codex', level: 'standard', effective: 'standard', grants: true };
    trustMock.instance.mockResolvedValue(instance(false, [], [inRoom]));
    agentsMock.clear.mockRejectedValueOnce(raiseRefusal()).mockResolvedValue(instance(false, []));
    render(<TrustSection toast={toast} />);
    fireEvent.click(await screen.findByTestId('access-migration-remove-Codex-room-r9'));

    const dialog = await screen.findByRole('alertdialog', { name: 'access.raise.resetAgentTitle:Codex' });
    expect(agentsMock.clear).toHaveBeenCalledTimes(1);
    // The row stays listed while the owner decides.
    expect(screen.getByTestId('access-migration-row-Codex-room-r9')).toBeTruthy();
    fireEvent.click(within(dialog).getByRole('button', { name: 'access.raise.resetConfirm' }));
    await waitFor(() => expect(agentsMock.clear).toHaveBeenLastCalledWith({ scope: 'room', id: 'r9' }, 'Codex', {
      acknowledged_risks: true, acknowledged_vault_unprotected: false,
    }));
    expect(agentsMock.clear.mock.calls.at(-1)?.[2]).not.toHaveProperty('proof');
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(toast).not.toHaveBeenCalled();
  });

  it('cancelling the confirmation of a removal keeps the row', async () => {
    const inRoom: AgentMigrationRow = { scope: 'room', scope_id: 'r9', agent: 'Codex', level: 'standard', effective: 'standard', grants: true };
    trustMock.instance.mockResolvedValue(instance(false, [], [inRoom]));
    agentsMock.clear.mockRejectedValue(raiseRefusal());
    render(<TrustSection />);
    fireEvent.click(await screen.findByTestId('access-migration-remove-Codex-room-r9'));
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(agentsMock.clear).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('access-migration-row-Codex-room-r9')).toBeTruthy();
  });

  it('a 409 on a removal says the access changed and reloads the view', async () => {
    const toast = vi.fn();
    trustMock.instance.mockResolvedValue(instance(false, [row({ agent: 'Codex' })]));
    agentsMock.clear.mockRejectedValue(conflict());
    render(<TrustSection toast={toast} />);
    const remove = await screen.findByTestId('access-migration-remove-Codex');
    await screen.findByTestId('access-control-instance');
    const reads = trustMock.instance.mock.calls.length;
    fireEvent.click(remove);
    await waitFor(() => expect(toast).toHaveBeenCalledWith('access.conflict', 'error'));
    await waitFor(() => expect(trustMock.instance.mock.calls.length).toBeGreaterThan(reads));
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('reads the level again after a removal, and the card goes with the last row', async () => {
    let current = instance(false, [row({})]);
    trustMock.instance.mockImplementation(() => Promise.resolve(current));
    agentsMock.clear.mockImplementation(() => {
      current = instance(false, []);
      return Promise.resolve(current);
    });
    render(<TrustSection />);
    fireEvent.click(await screen.findByTestId('access-migration-remove-ClaudeCode'));
    await waitFor(() => expect(screen.queryByTestId('access-migration-card')).toBeNull());
  });
});
