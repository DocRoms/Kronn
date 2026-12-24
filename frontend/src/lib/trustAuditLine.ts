// KT-2103 — one line of the access journal in the reader's language, from the
// fields the server returns. A line written before those fields returns null:
// the caller shows its English subject and detail.
import type { TrustAuditEntry } from '../types/generated';
import { AGENT_LABELS } from './constants';
import { journalActionText } from './strongActions';

type Translate = (key: string, ...args: (string | number)[]) => string;

/** The emphasised part of a line, and what follows it. */
export interface AuditLine {
  lead: string;
  rest: string;
}

const CHANNELS = new Set(['ui', 'http', 'bridge']);

/** KT-2335 — the lines a person reads: the marker of the switch migration is
 *  written on every install, a fresh one too, and records no change of its own
 *  (each level it carried has its own line). */
export function journalEntries(entries: readonly TrustAuditEntry[]): TrustAuditEntry[] {
  return entries.filter(entry => !entry.switch_migration);
}

/** The level before the write. None is the instance's Standard for its own
 *  level, the default access for an agent of it, and inherited for a scope. */
function previousLevel(entry: TrustAuditEntry, t: Translate): string {
  if (entry.previous_level) return t(`trust.level.${entry.previous_level}`);
  if (entry.source !== 'instance') return t('trust.audit.inherited');
  return entry.agent ? t('access.source.instance') : t('trust.level.standard');
}

function levelLine(entry: TrustAuditEntry, t: Translate): AuditLine | null {
  if (!entry.set_by) return null;
  const scope = t(`trust.audit.scope.${entry.source}`);
  const who = entry.agent
    ? entry.source === 'instance'
      ? AGENT_LABELS[entry.agent] ?? entry.agent
      : t('trust.audit.agentIn', AGENT_LABELS[entry.agent] ?? entry.agent, t(`access.source.${entry.source}`))
    : scope;
  const before = previousLevel(entry, t);
  const lead = entry.cleared
    ? t('trust.audit.levelCleared', who, before)
    : t('trust.audit.levelSet', who, t(`trust.level.${entry.level}`), before);
  const by = entry.set_by === 'human'
    ? entry.set_by_name ? t('trust.audit.by.named', entry.set_by_name) : t('trust.audit.by.human')
    : t(`trust.audit.by.${entry.set_by}`);
  const confines = entry.confines_only ? ` · ${t('trust.audit.confinesOnly')}` : '';
  return { lead, rest: ` — ${by}${confines}` };
}

function proofLine(entry: TrustAuditEntry, t: Translate): AuditLine | null {
  if (!entry.proof_kind) return null;
  let lead: string;
  if (entry.event === 'proof_refused') {
    if (entry.proof_kind === 'grant') lead = t('trust.audit.refused.grant');
    else if (entry.proof_refusal === 'locked') lead = t('trust.audit.refused.locked', entry.locked_secs ?? 0);
    else lead = t(`trust.audit.refused.${entry.proof_refusal ?? 'invalid'}`);
  } else {
    lead = t(`trust.audit.kind.${entry.proof_kind}`);
  }
  // The action in plain words, never its route or ids (KT-2335).
  const action = journalActionText(t, entry.route, entry.proof_object);
  const parts = action ? [action] : [];
  if (entry.channel && CHANNELS.has(entry.channel)) parts.push(t(`trust.audit.channel.${entry.channel}`));
  return { lead, rest: parts.map(part => ` · ${part}`).join('') };
}

/** The approval says what the saved name identifies. For a step the
 *  reference is its own name and the saved name is the workflow's. */
function grantSubject(entry: TrustAuditEntry, t: Translate): string {
  const name = entry.grant_name;
  switch (entry.approval) {
    case 'validations_docker': return t('trust.audit.integrationDocker');
    case 'validations_unconfined': return t('trust.audit.integrationUnconfined');
  }
  if (name != null) {
    switch (entry.approval) {
      case 'quick_exec_line': return t('trust.audit.quickExecLine', name);
      case 'exec_step_line': if (entry.object_ref != null) return t('trust.audit.stepLine', entry.object_ref, name); break;
      case 'room_scope_read': return t('trust.audit.projectRead', name);
      case 'room_scope_plan': return t('trust.audit.projectPlan', name);
      case 'code_write_other_project': return t('trust.audit.projectCode', name);
    }
  }
  // Old Quick Exec lines used this fixed label before the name was stored.
  const line = /^Quick Exec « (.+) »$/.exec(entry.subject);
  return line ? t('trust.audit.quickExecLine', line[1]) : entry.subject;
}

function withdrawalLine(entry: TrustAuditEntry, t: Translate): AuditLine | null {
  const reason = entry.withdrawal;
  if (!reason) return null;
  let why: string;
  switch (reason.kind) {
    case 'level':
      why = t('trust.audit.currentLevel', t(`trust.level.${reason.level}`), t(`access.source.${reason.source}`));
      break;
    case 'binary_blocked': why = t('trust.audit.binaryBlocked', reason.binary); break;
    case 'line_refused': why = t('trust.audit.lineRefused'); break;
    case 'save_rules': why = t('trust.audit.saveRules'); break;
    case 'runtime': why = t('trust.audit.runtime'); break;
    case 'argument_program': why = t('trust.audit.argumentProgram'); break;
    default: return null;
  }
  const action = reason.kind === 'level' && reason.by
    ? t('trust.audit.revokedBy', reason.by) : t('trust.audit.revoked');
  return { lead: grantSubject(entry, t), rest: ` — ${action} · ${why}` };
}

export function auditLine(entry: TrustAuditEntry, t: Translate): AuditLine | null {
  switch (entry.event) {
    case 'setting':
      return levelLine(entry, t);
    case 'proof':
    case 'proof_refused':
      return proofLine(entry, t);
    case 'withdrawn':
      return withdrawalLine(entry, t);
    case 'grant':
      // Every grant line stores its level and scope: none needs its English detail.
      return {
        lead: grantSubject(entry, t),
        rest: ` — ${t('trust.audit.grantedBy', t(`trust.level.${entry.level}`), t(`access.source.${entry.source}`))}`,
      };
    default:
      return null;
  }
}
