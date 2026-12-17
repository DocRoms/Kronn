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

/** A CLI quick action's grant stores `Quick Exec « name »`: shown in the current term. */
function grantSubject(subject: string, t: Translate): string {
  const line = /^Quick Exec « (.+) »$/.exec(subject);
  return line ? t('trust.audit.quickExecLine', line[1]) : subject;
}

export function auditLine(entry: TrustAuditEntry, t: Translate): AuditLine | null {
  switch (entry.event) {
    case 'setting':
      return levelLine(entry, t);
    case 'proof':
    case 'proof_refused':
      return proofLine(entry, t);
    case 'grant':
      // Every grant line stores its level and scope: none needs its English detail.
      return {
        lead: grantSubject(entry.subject, t),
        rest: ` — ${t('trust.audit.grantedBy', t(`trust.level.${entry.level}`), t(`access.source.${entry.source}`))}`,
      };
    default:
      return null;
  }
}
