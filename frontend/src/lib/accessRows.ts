// KT-2103 — what the Settings and the discussion read from a scope's per-agent
// access rows and the rows the migration of the old switch left.
import type { AgentAccessView, AgentMigrationRow, AgentType, TrustScopeView } from '../types/generated';
import { isNativeAgent } from './agentFullAccess';

type View = TrustScopeView | null | undefined;

/** KT-2451 — a native agent starts only at Accès complet: Kronn cannot confine
 *  its shell, so below it Kronn refuses it. */
export function fullOnly(row: AgentAccessView): boolean {
  return isNativeAgent(row.agent) && row.level !== 'full';
}

/** The rows the boot migration of the old switch wrote that are still stored,
 *  in every scope: the server lists them, the card removes each on its scope. */
export function migrationRows(view: View): AgentMigrationRow[] {
  return view?.migration_rows ?? [];
}

/** The one-time card: the default level was never chosen, and the old switch
 *  left rows behind. */
export function showMigrationCard(view: View): boolean {
  return view != null && !view.instance_level_explicit && migrationRows(view).length > 0;
}

/** A migration row as the per-agent summary shows it: the level its scope's
 *  launches get now, not the stored one. A full row only lifts confinement, so
 *  while it gives that it reads as the old setting, never as Accès complet. */
export function migrationRowAccess(row: AgentMigrationRow): AgentAccessView {
  return {
    agent: row.agent,
    level: row.effective,
    source: row.scope,
    ...(row.scope_id === undefined ? {} : { source_id: row.scope_id }),
    exception: true,
    migrated: row.level === 'full' && row.effective === 'full',
    reach_level: row.effective,
    row_level: row.level,
    grants: row.grants,
  };
}

/** How a row names its level. The old switch set to « full » only lifts the
 *  confinement, so it never reads as Accès complet; set lower, it confines the
 *  agent to that level, and says so (KT-2205). */
export function agentLevelText(t: T, row: Pick<AgentAccessView, 'level' | 'migrated'>): string {
  const level = t(`trust.level.${row.level}`);
  if (!row.migrated) return level;
  return row.level === 'full' ? t('access.agent.migrated') : t('access.agent.migratedLevel', level);
}

/** The level an agent runs at in this scope: its own row, else the scope's. */
export function agentLevel(view: View, agent: AgentType): AgentAccessView | null {
  if (!view) return null;
  return view.agents.find(row => row.agent === agent) ?? {
    agent,
    level: view.effective.level,
    source: view.effective.source,
    exception: false,
    migrated: false,
    reach_level: view.effective.level,
    grants: true,
  };
}

/** Some agent runs at Accès complet in this scope. Without per-agent rows,
 *  every agent runs at the scope's level. */
export function someAgentFull(view: View): boolean {
  if (!view) return false;
  const rows = view.agents;
  return rows.length > 0 ? rows.some(row => row.level === 'full') : view.effective.level === 'full';
}

type T = (key: string, ...args: (string | number)[]) => string;

/** KT-2451 — the warning for agents held below Accès complet: Kronn refuses a
 *  native agent there instead of running it confined. Codex under Docker is
 *  held by nothing (`codexInContainer`): the warning says so instead. */
export function restrictedAgentsText(
  t: T,
  agents: readonly AgentType[],
  label: (agent: AgentType) => string,
  { codexInContainer = false }: { codexInContainer?: boolean } = {},
): string {
  const confined = agents.filter(agent => !isNativeAgent(agent));
  const refused = agents.filter(isNativeAgent);
  return [
    confined.length > 0 ? t('access.restricted.agent', confined.map(label).join(', ')) : '',
    refused.length > 0 ? t('access.restricted.nativeRefused', refused.map(label).join(', ')) : '',
    codexInContainer ? t('access.restricted.codexContainer') : '',
  ].filter(Boolean).join(' ');
}

/** A row written without the raise gates only confines: below what it stores,
 *  the agent follows the wider setting. */
export function rowFollowsWider(row: AgentAccessView): boolean {
  return !row.grants && row.row_level != null && row.row_level !== row.level;
}

/** Where an agent's level comes from, as every per-agent list words it. */
export function agentOrigin(t: T, row: AgentAccessView) {
  const origin = sourceOrigin(t, row);
  return rowFollowsWider(row) ? t('access.agent.origin.followsWider', origin) : origin;
}

function sourceOrigin(t: T, row: AgentAccessView) {
  switch (row.source) {
    case 'room':
      return row.exception ? t('access.agent.origin.roomException') : t('access.agent.origin.room');
    case 'workflow':
      return row.exception ? t('access.agent.origin.workflowException') : t('access.agent.origin.workflow');
    case 'instance':
      return row.exception ? t('access.agent.origin.instanceException') : t('access.agent.origin.instance');
    default:
      // KT-2335 — nothing set anywhere is the default access too: one wording before and after a change.
      return t('access.agent.origin.instance');
  }
}
