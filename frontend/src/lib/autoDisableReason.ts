import type { AutoDisableReason } from '../types/generated';

/** i18n key of each reason Kronn records when it disables a workflow itself. */
export const AUTO_DISABLE_REASON_KEY: Record<AutoDisableReason, string> = {
  agent_edit: 'wf.autoDisabled.reason.agent_edit',
  dependency_edited_by_agent: 'wf.autoDisabled.reason.dependency_edited_by_agent',
  created_by_agent: 'wf.autoDisabled.reason.created_by_agent',
  imported: 'wf.autoDisabled.reason.imported',
  pending_approval: 'wf.autoDisabled.reason.pending_approval',
};

type Translate = (key: string, ...args: (string | number)[]) => string;

/** The parts of a workflow an agent edit can change, as the backend names them. */
const CHANGED_PARTS = ['steps', 'on_failure', 'trigger'] as const;

/**
 * The stored summary is English prose built by the backend; the interface shows
 * it in its own language, from the patterns the backend writes. A summary this
 * build does not know is not shown rather than shown raw.
 */
export function localizeAutoDisableSummary(
  summary: string,
  disabledBy: string,
  t: Translate,
): string | null {
  const changed = /^([a-z_, ]+) changed by (.+)$/.exec(summary);
  if (changed) {
    const parts = changed[1].split(',').map(part => part.trim()).filter(Boolean);
    const named = parts.map(part => (CHANGED_PARTS as readonly string[]).includes(part)
      ? t(`wf.autoDisabled.part.${part}`)
      : t('wf.autoDisabled.part.other'));
    return t('wf.autoDisabled.summary.changed', [...new Set(named)].join(', '), changed[2]);
  }
  const dependency = /^(Quick API|Quick Prompt|Skill) « (.+) » edited by (.+)$/.exec(summary);
  if (dependency) return t('wf.autoDisabled.summary.dependency', dependency[1], dependency[2], dependency[3]);
  const created = /^created by (.+)$/.exec(summary);
  if (created) return t('wf.autoDisabled.summary.created', created[1] || disabledBy);
  const imported = /^imported from the file of « (.+) »$/.exec(summary);
  if (imported) return t('wf.autoDisabled.summary.imported', imported[1]);
  return null;
}
