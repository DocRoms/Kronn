// KT-2103 — one line of the access journal in the reader's language, from the
// fields the server returns. A line written before those fields returns null:
// the caller shows its English subject and detail.
import type { TrustAuditEntry } from '../types/generated';
import { AGENT_LABELS } from './constants';

type Translate = (key: string, ...args: (string | number)[]) => string;

/** The emphasised part of a line, and what follows it. */
export interface AuditLine {
  lead: string;
  rest: string;
}

const CHANNELS = new Set(['ui', 'http', 'bridge']);

function levelLine(entry: TrustAuditEntry, t: Translate): AuditLine | null {
  if (entry.switch_migration) return { lead: t('trust.audit.switchMigration'), rest: '' };
  if (!entry.set_by) return null;
  const scope = t(`trust.audit.scope.${entry.source}`);
  const who = entry.agent
    ? entry.source === 'instance'
      ? AGENT_LABELS[entry.agent] ?? entry.agent
      : t('trust.audit.agentIn', AGENT_LABELS[entry.agent] ?? entry.agent, t(`access.source.${entry.source}`))
    : scope;
  const before = entry.previous_level ? t(`trust.level.${entry.previous_level}`) : t('trust.audit.inherited');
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
  const parts = [entry.route, entry.proof_object].filter((part): part is string => !!part);
  if (entry.channel && CHANNELS.has(entry.channel)) parts.push(t(`trust.audit.channel.${entry.channel}`));
  return { lead, rest: parts.map(part => ` · ${part}`).join('') };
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
        lead: entry.subject,
        rest: ` — ${t('trust.audit.grantedBy', t(`trust.level.${entry.level}`), t(`access.source.${entry.source}`))}`,
      };
    default:
      return null;
  }
}
