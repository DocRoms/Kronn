/**
 * KT-2103 — the access journal in the reader's language: each line is worded
 * from the fields the server returns, a line written before them keeps its
 * English text, and the marker of the switch migration is never listed.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import type { TrustAuditEntry, TrustOverview, TrustScopeView } from '../../../types/generated';
import { dictionaries } from '../../../lib/i18n/testing';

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
// The French dictionary itself, interpolated as the app does.
vi.mock('../../../lib/I18nContext', async () => {
  const { dictionaries: dicts } = await import('../../../lib/i18n/testing');
  const fr: Record<string, string> = dicts.fr;
  const t = (key: string, ...args: (string | number)[]) =>
    args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), fr[key] ?? key);
  return { useT: () => ({ t, tp: t, locale: 'fr' }) };
});

import { auditLine } from '../../../lib/trustAuditLine';
import { TrustSection } from '../TrustSection';

const OVERVIEW: TrustOverview = {
  instance: { scope: 'instance', grants: true },
  effects: [],
  never_covered: [],
  sandbox: { available: true, protect_vault: true, protected: true },
  proof: { enrolled: true, pending: false, recovery_codes_left: 0, locked_for_secs: 0, admin_secret_path: '', data_dir: '', in_docker: false },
};

const INSTANCE: TrustScopeView = {
  setting: { scope: 'instance', level: 'standard', grants: true },
  effective: { level: 'standard', source: 'instance', explicit: true },
  agents: [],
  instance_level_explicit: true,
  migration_rows: [],
};

const entry = (over: Partial<TrustAuditEntry>): TrustAuditEntry => ({
  id: 'e1',
  at: '2026-11-28T09:12:00Z',
  event: 'setting',
  level: 'full',
  source: 'instance',
  subject: 'English subject',
  detail: 'English detail',
  active: false,
  cleared: false,
  confines_only: false,
  switch_migration: false,
  ...over,
});

/** The words of one line, its date aside. */
async function lineText(over: Partial<TrustAuditEntry>): Promise<string> {
  trustMock.audit.mockResolvedValue([entry(over)]);
  render(<TrustSection />);
  const line = await screen.findByTestId(`trust-audit-${over.id ?? 'e1'}`);
  const date = line.querySelector('time')?.textContent ?? '';
  return (line.textContent ?? '').slice(date.length);
}

beforeEach(() => {
  [...Object.values(trustMock), ...Object.values(agentsMock)].forEach(mock => mock.mockReset());
  trustMock.overview.mockResolvedValue(OVERVIEW);
  trustMock.instance.mockResolvedValue(INSTANCE);
});
afterEach(cleanup);

describe('TrustSection — the access journal, in French', () => {
  it('words a level the migration of the old switch gave an agent', async () => {
    const text = await lineText({
      agent: 'Codex', set_by: 'migration',
      subject: 'Codex access level set to full', detail: 'by migration; was inherited',
    });
    // KT-2335 — an agent of the default access had no level of its own: it followed the default.
    expect(text).toBe("Codex : niveau Accès complet (avant : accès par défaut) — par la migration de l'ancien interrupteur");
  });

  it('names the human, the level before, and a write that only confines', async () => {
    const text = await lineText({
      level: 'trusted', previous_level: 'standard', set_by: 'human', set_by_name: 'Romu', confines_only: true,
    });
    expect(text).toBe('Accès par défaut : niveau Confiance (avant : Standard) — par Romu · ne peut que restreindre (écrit sans confirmation)');
  });

  it('names the owner\'s session when the instance has no name for its owner, and words a removal', async () => {
    const text = await lineText({ agent: 'ClaudeCode', source: 'room', set_by: 'human', cleared: true, previous_level: 'full' });
    expect(text).toBe('Claude Code (discussion) : niveau propre retiré (avant : Accès complet) — par la session du propriétaire');
  });

  it('names the old switch turned after the migration', async () => {
    const text = await lineText({ agent: 'Codex', set_by: 'old_switch' });
    expect(text).toBe("Codex : niveau Accès complet (avant : accès par défaut) — par l'ancien interrupteur « Accès complet »");
  });

  // KT-2335 — « hérité » only where a level is inherited: the default access itself starts at Standard.
  it('names what a first level replaced: Standard, the default access, or the inherited level', async () => {
    expect(await lineText({ level: 'trusted', set_by: 'human' }))
      .toBe('Accès par défaut : niveau Confiance (avant : Standard) — par la session du propriétaire');
    cleanup();
    expect(await lineText({ source: 'room', level: 'trusted', set_by: 'human' }))
      .toBe('Discussion : niveau Confiance (avant : hérité) — par la session du propriétaire');
  });

  it('never calls a confirmation alone « code accepté »', async () => {
    const text = await lineText({
      event: 'proof', level: 'standard', proof_kind: 'confirmation_only', channel: 'http',
      route: 'POST /api/config/agent-access', proof_object: 'Codex',
    });
    expect(text).toBe("Confirmation seule acceptée (aucun authentificateur) · Changer l'accès de Codex · par HTTP");
    expect(text.toLowerCase()).not.toContain('code accepté');
  });

  it('words an accepted code and a refusal that locks the confirmation', async () => {
    expect(await lineText({
      event: 'proof', proof_kind: 'code', channel: 'ui', route: 'PUT /api/trust/instance', proof_object: 'instance',
    })).toBe("Code accepté · Changer l'accès par défaut · depuis un navigateur");
    cleanup();
    expect(await lineText({
      event: 'proof_refused', proof_kind: 'code', proof_refusal: 'locked', locked_secs: 60, channel: 'bridge',
      route: 'PUT /api/trust/instance', proof_object: 'instance',
    })).toBe("Code erroné — ALERTE : échecs répétés, la confirmation est verrouillée 60 s · Changer l'accès par défaut · par le bridge d'un agent");
  });

  it('words an enrolment step the admin secret authorised', async () => {
    const text = await lineText({ event: 'proof', proof_kind: 'admin_secret', channel: 'http', route: 'POST /api/trust/proof/enroll', proof_object: 'proof' });
    expect(text).toBe("Étape d'enrôlement autorisée par le secret administrateur · Configurer l'authentificateur · par HTTP");
  });

  // KT-2335 — the action in plain words, never a route or an id.
  it('names an agent, a strong-confirmed call, and leaves out a call it cannot name', async () => {
    expect(await lineText({
      event: 'proof', proof_kind: 'code', channel: 'ui',
      route: 'PUT /api/trust/rooms/{id}/agents/{agent}', proof_object: 'room:r1/ClaudeCode',
    })).toBe("Code accepté · Changer l'accès de Claude Code · depuis un navigateur");
    cleanup();
    expect(await lineText({
      event: 'proof', proof_kind: 'code', channel: 'ui', route: 'DELETE /api/projects/{id}', proof_object: 'p1',
    })).toBe('Code accepté · Supprimer ce projet · depuis un navigateur');
    cleanup();
    const unknown = await lineText({
      event: 'proof', proof_kind: 'code', channel: 'http', route: 'POST /api/somewhere/{id}', proof_object: 'x1',
    });
    expect(unknown).toBe('Code accepté · par HTTP');
  });

  it('words a withdrawal from the name, actor and effective level saved on the line', async () => {
    const text = await lineText({
      event: 'withdrawn', approval: 'exec_step_line', grant_name: 'Rapport', object_ref: 'Publier',
      withdrawal: { kind: 'level', level: 'standard', source: 'instance', by: 'Alice' },
    });
    expect(text).toBe('Étape Exec « Publier » du workflow « Rapport » — autorisation retirée par Alice · niveau actuel : Standard (accès par défaut)');
    cleanup();
    expect(await lineText({
      event: 'withdrawn', approval: 'quick_exec_line', grant_name: 'Mesures',
      withdrawal: { kind: 'binary_blocked', binary: 'curl' },
    })).toBe('Action rapide CLI « Mesures » — autorisation retirée · le programme « curl » a été bloqué pour les agents de ce projet');
    cleanup();
    expect(await lineText({ event: 'withdrawn' })).toBe('retiré · English subject — English detail');
  });

  it.each(['en', 'fr', 'es', 'zh'] as const)('uses the %s dictionary for grants and every withdrawal reason', locale => {
    const dict: Record<string, string> = dictionaries[locale];
    const t = (key: string, ...args: (string | number)[]) =>
      args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), dict[key] ?? key);
    for (const approval of ['room_scope_read', 'room_scope_plan', 'code_write_other_project',
      'validations_docker', 'validations_unconfined', 'exec_step_line', 'quick_exec_line'] as const) {
      const line = auditLine(entry({ event: 'grant', approval, grant_name: 'Aurora', object_ref: 'Export' }), t);
      expect(line?.lead).toBeTruthy();
      if (!approval.startsWith('validations')) expect(line?.lead).toContain('Aurora');
      expect(line?.lead).not.toMatch(/English|trust\.audit|\{\d\}/);
    }
    const reasons: NonNullable<TrustAuditEntry['withdrawal']>[] = [
      { kind: 'level', source: 'room', level: 'standard', by: null }, { kind: 'line_refused' },
      { kind: 'binary_blocked', binary: 'curl' }, { kind: 'save_rules' }, { kind: 'runtime' },
      { kind: 'argument_program' },
    ];
    for (const withdrawal of reasons) {
      const line = auditLine(entry({ event: 'withdrawn', approval: 'quick_exec_line', grant_name: 'Aurora', withdrawal }), t);
      expect(line?.lead).toContain('Aurora');
      expect(line?.rest).toBeTruthy();
      expect(line?.rest).not.toMatch(/English|trust\.audit|\{\d\}/);
    }
  });

  it('words a grant from its level and scope', async () => {
    const text = await lineText({ event: 'grant', level: 'trusted', subject: 'Collect AWS', detail: 'granted by trust level trusted (instance)' });
    expect(text).toBe('Collect AWS — accordé par le niveau Confiance (accès par défaut)');
  });

  it('names a CLI quick action grant by its current term', async () => {
    const text = await lineText({
      event: 'grant', level: 'trusted', subject: 'Quick Exec « Collect AWS »',
      object_kind: 'quick_exec', object_id: 'qe1', detail: 'granted by trust level trusted (instance)',
    });
    expect(text).toBe('Action rapide CLI « Collect AWS » — accordé par le niveau Confiance (accès par défaut)');
  });

  // KT-2335 — the marker is written on every install: a fresh one opens on an empty journal.
  it('never lists the marker of the switch migration', async () => {
    trustMock.audit.mockResolvedValue([entry({
      switch_migration: true, level: 'standard', set_by: 'migration',
      subject: '__switch_migration__ access level set to standard', detail: 'by migration; was inherited',
    })]);
    render(<TrustSection />);
    expect(await screen.findByTestId('trust-audit-empty')).toBeInTheDocument();
    expect(document.body.textContent).not.toContain('__switch_migration__');
  });

  it('keeps the English text of a line written before the journal kept its facts', async () => {
    expect(await lineText({
      agent: 'Codex', subject: 'Codex access level set to full', detail: 'by migration; was inherited',
    })).toBe('Codex access level set to full — by migration; was inherited');
    cleanup();
    // An older proof line may be a confirmation alone: its label never says « code ».
    const proof = await lineText({
      event: 'proof', subject: 'PUT /api/trust/instance · instance',
      detail: 'no authenticator enrolled: the explicit confirmation alone was accepted through the http channel',
    });
    expect(proof).toBe('confirmation acceptée · PUT /api/trust/instance · instance — no authenticator enrolled: the explicit confirmation alone was accepted through the http channel');
  });
});

describe('the migration card says what choosing the default does', () => {
  it('says the listed agents take the chosen level, in every locale', () => {
    expect(dictionaries.fr['access.migration.pick']).toBe(
      'Choisissez ci-dessous le niveau que prennent tous les agents, ou gardez celui en vigueur. '
      + 'Ce choix vaut aussi pour les agents listés ci-dessous : ceux qui tournent sans confinement passent à ce niveau, '
      + 'et leur ligne ne peut plus que les restreindre.',
    );
    expect(dictionaries.en['access.migration.pick']).toContain('move to this level');
    expect(dictionaries.es['access.migration.pick']).toContain('pasan a este nivel');
    expect(dictionaries.zh['access.migration.pick']).toContain('将改为此级别');
    for (const dict of Object.values(dictionaries)) {
      expect(dict['access.migration.pick']).not.toMatch(/removes none|ne retire aucune|no retira ninguna|不会移除/);
    }
  });

  it('shows that wording on the card', async () => {
    trustMock.audit.mockResolvedValue([]);
    trustMock.instance.mockResolvedValue({
      ...INSTANCE,
      setting: { scope: 'instance', grants: true },
      effective: { level: 'standard', source: 'instance', explicit: false },
      instance_level_explicit: false,
      agents: [{ agent: 'Codex', level: 'full', source: 'instance', exception: true, migrated: true, reach_level: 'standard', grants: true }],
      migration_rows: [{ scope: 'instance', agent: 'Codex', level: 'full', effective: 'full', grants: true }],
    });
    render(<TrustSection />);
    const card = await screen.findByTestId('access-migration-card');
    expect(card.textContent).toContain('passent à ce niveau, et leur ligne ne peut plus que les restreindre.');
  });
});
