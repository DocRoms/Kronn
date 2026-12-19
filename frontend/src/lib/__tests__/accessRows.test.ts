import { describe, expect, it } from 'vitest';
import type { AgentAccessView, AgentMigrationRow, TrustScopeView } from '../../types/generated';
import {
  agentLevel, agentOrigin, fullOnly, migrationRowAccess, migrationRows, restrictedAgentsText, showMigrationCard, someAgentFull,
} from '../accessRows';
import { NATIVE_AGENTS } from '../agentFullAccess';

const row = (over: Partial<AgentAccessView>): AgentAccessView => ({
  agent: 'ClaudeCode', level: 'standard', source: 'instance', exception: false, migrated: false, reach_level: 'standard', grants: true, ...over,
});

const view = (
  level: 'standard' | 'trusted' | 'full',
  agents: AgentAccessView[] = [],
  explicit = true,
  migration: AgentMigrationRow[] = [],
): TrustScopeView => ({
  setting: { scope: 'room', scope_id: 'r1', grants: true },
  effective: { level, source: 'instance', explicit },
  agents,
  instance_level_explicit: explicit,
  migration_rows: migration,
});

describe('someAgentFull — the terminal gate (KT-2103)', () => {
  it('opens when one agent runs at Accès complet, even below a lower room level', () => {
    expect(someAgentFull(view('standard', [row({}), row({ agent: 'Codex', level: 'full', exception: true })]))).toBe(true);
  });

  it('stays closed when an agent set apart lowers the only full row away', () => {
    expect(someAgentFull(view('full', [row({ level: 'trusted', exception: true })]))).toBe(false);
  });

  it('counts a migrated row: the old switch ran unconfined', () => {
    expect(someAgentFull(view('standard', [row({ level: 'full', exception: true, migrated: true })]))).toBe(true);
  });

  it('falls back to the scope level without per-agent rows, and stays closed without a view', () => {
    expect(someAgentFull(view('full'))).toBe(true);
    expect(someAgentFull(view('trusted'))).toBe(false);
    expect(someAgentFull(null)).toBe(false);
  });
});

describe('agentLevel', () => {
  it('takes the agent row, else the scope level as a non-exception', () => {
    const v = view('trusted', [row({ agent: 'Codex', level: 'full', exception: true })]);
    expect(agentLevel(v, 'Codex')?.level).toBe('full');
    expect(agentLevel(v, 'ClaudeCode')).toMatchObject({ level: 'trusted', exception: false, migrated: false });
    expect(agentLevel(null, 'Codex')).toBeNull();
  });
});

describe('the migration card condition', () => {
  const stored: AgentMigrationRow = { scope: 'instance', agent: 'ClaudeCode', level: 'full', effective: 'full', grants: true };
  const inRoom: AgentMigrationRow = { scope: 'room', scope_id: 'r9', agent: 'Codex', level: 'standard', effective: 'standard', grants: true };

  it('shows while the instance level is not explicit and the server lists migration rows', () => {
    expect(showMigrationCard(view('standard', [], false, [stored]))).toBe(true);
    expect(migrationRows(view('standard', [], false, [stored, inRoom]))).toEqual([stored, inRoom]);
  });

  it('reads the stored rows, not the per-agent view: a migrated flag alone is not a row', () => {
    const flaggedOnly = row({ level: 'full', exception: true, migrated: true });
    expect(showMigrationCard(view('standard', [flaggedOnly], false))).toBe(false);
    expect(migrationRows(view('standard', [flaggedOnly], false))).toEqual([]);
  });

  it('hides once the level is chosen, or without a view', () => {
    expect(showMigrationCard(view('standard', [], true, [stored]))).toBe(false);
    expect(showMigrationCard(null)).toBe(false);
  });

  it('shows a full row as the old setting and a standard row as its level, on its own scope', () => {
    expect(migrationRowAccess(stored)).toMatchObject({ source: 'instance', exception: true, migrated: true });
    expect(migrationRowAccess(inRoom)).toMatchObject({ source: 'room', source_id: 'r9', level: 'standard', migrated: false });
  });

  it('shows what the row gives now, not what it stores: a capped full row reads as its level in force', () => {
    const capped: AgentMigrationRow = { ...stored, effective: 'trusted', grants: false };
    expect(migrationRowAccess(capped)).toMatchObject({ level: 'trusted', migrated: false, row_level: 'full', grants: false });
  });
});

describe('agentOrigin — a row that only confines', () => {
  const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);

  it('says the agent follows the wider setting when its row is held below what it stores', () => {
    const capped = row({ level: 'trusted', exception: true, row_level: 'full', grants: false });
    expect(agentOrigin(t, capped)).toBe('access.agent.origin.followsWider:access.agent.origin.instanceException');
  });

  // KT-2335 — one wording for the default access, before any level is set and after.
  it('words an agent with nothing set anywhere as the default access', () => {
    expect(agentOrigin(t, row({ source: 'default' }))).toBe('access.agent.origin.instance');
    expect(agentOrigin(t, row({ source: 'instance' }))).toBe('access.agent.origin.instance');
  });

  it('says nothing more for a row that grants, or one that gives what it stores', () => {
    expect(agentOrigin(t, row({ exception: true, row_level: 'full', level: 'full', grants: true })))
      .toBe('access.agent.origin.instanceException');
    expect(agentOrigin(t, row({ exception: true, row_level: 'standard', level: 'standard', grants: false })))
      .toBe('access.agent.origin.instanceException');
  });
});

// KT-2451 — Kronn cannot confine a native agent's shell: below Accès complet it refuses it.
describe('the native agents start only at Accès complet', () => {
  const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);

  it.each(NATIVE_AGENTS)('notes %s below Accès complet, and not at it', agent => {
    for (const level of ['standard', 'trusted'] as const) expect(fullOnly(row({ agent, level }))).toBe(true);
    expect(fullOnly(row({ agent, level: 'full' }))).toBe(false);
  });

  it.each(['ClaudeCode', 'Codex'] as const)('never notes %s: it runs confined instead', agent => {
    expect(fullOnly(row({ agent, level: 'standard' }))).toBe(false);
  });

  it('says a native agent is refused and the others run confined, each in its own sentence', () => {
    const label = (agent: string) => agent.toUpperCase();
    expect(restrictedAgentsText(t, ['Codex'], label)).toBe('access.restricted.agent:CODEX');
    expect(restrictedAgentsText(t, ['GeminiCli', 'Kiro'], label)).toBe('access.restricted.nativeRefused:GEMINICLI, KIRO');
    expect(restrictedAgentsText(t, ['ClaudeCode', 'OpenCode'], label))
      .toBe('access.restricted.agent:CLAUDECODE access.restricted.nativeRefused:OPENCODE');
    expect(restrictedAgentsText(t, [], label)).toBe('');
  });
});
