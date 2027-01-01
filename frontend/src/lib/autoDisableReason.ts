import type { AutoDisableReason } from '../types/generated';

/** i18n key of each reason Kronn records when it disables a workflow itself. */
export const AUTO_DISABLE_REASON_KEY: Record<AutoDisableReason, string> = {
  agent_edit: 'wf.autoDisabled.reason.agent_edit',
  dependency_edited_by_agent: 'wf.autoDisabled.reason.dependency_edited_by_agent',
  created_by_agent: 'wf.autoDisabled.reason.created_by_agent',
  imported: 'wf.autoDisabled.reason.imported',
  pending_approval: 'wf.autoDisabled.reason.pending_approval',
  repeated_failure: 'wf.autoDisabled.reason.repeated_failure',
};

/** The badge of a disabled workflow: a schedule paused before any of its runs
 *  started reads as a neutral pause, not as failures (KT-2339). */
export function autoDisableReasonKey(item: { reason: AutoDisableReason; summary: string }): string {
  if (item.reason === 'repeated_failure' && item.summary.startsWith('paused before its scheduled run:')) {
    return 'wf.autoDisabled.reason.paused_by_kronn';
  }
  return AUTO_DISABLE_REASON_KEY[item.reason];
}

/** KT-2339 — the configuration causes a schedule is paused for, by the code the backend stores. */
const PAUSE_CAUSE_KEY: Record<string, string> = {
  sub_workflow_foreach_needs_worktree: 'wf.autoDisabled.cause.sub_workflow_foreach_needs_worktree',
  sub_workflow_foreach_needs_project: 'wf.autoDisabled.cause.sub_workflow_foreach_needs_project',
  sub_workflow_child_disabled: 'wf.autoDisabled.cause.sub_workflow_child_disabled',
};

/** The cause code a paused schedule's summary names, when it names one. */
export function pauseCause(summary: string): string | null {
  const match = /^paused (?:after \d+ scheduled runs failed|before its scheduled run): ([a-z_]+)$/.exec(summary);
  return match ? match[1] : null;
}

function causeSentence(code: string, t: Translate): string {
  return t(Object.hasOwn(PAUSE_CAUSE_KEY, code) ? PAUSE_CAUSE_KEY[code] : 'wf.autoDisabled.cause.unknown');
}

type Translate = (key: string, ...args: (string | number)[]) => string;

/** KT-2324 — the authors the backend writes as English words; a name stays as written. */
const AUTHOR_KEY: Record<string, string> = {
  'an agent': 'wf.autoDisabled.by.anAgent',
  import: 'wf.autoDisabled.by.import',
};

/** Who disabled a workflow, in the interface's language. */
export function localizeAutoDisableAuthor(by: string, t: Translate): string {
  return AUTHOR_KEY[by] ? t(AUTHOR_KEY[by]) : by;
}

/** The kind a summary names, as the backend writes it, to its sentence: each
 *  reads the kind in the glossary term, with its own agreement. */
const DEPENDENCY_KEY: Record<string, string> = {
  'Quick API': 'wf.autoDisabled.summary.dependencyQa',
  'Quick Exec': 'wf.autoDisabled.summary.dependencyQe',
  'Quick Prompt': 'wf.autoDisabled.summary.dependencyQp',
  Skill: 'wf.autoDisabled.summary.dependencySkill',
};
const SHADOWS_KEY: Record<string, string> = {
  'Quick API': 'wf.autoDisabled.summary.shadowsQa',
  'Quick Exec': 'wf.autoDisabled.summary.shadowsQe',
  'Quick Prompt': 'wf.autoDisabled.summary.shadowsQp',
};

/** The parts of a workflow an agent edit can change, as the backend names them. */
const CHANGED_PARTS = ['steps', 'on_failure', 'trigger'] as const;

/** Whether the version a person had is kept, to compare with (KT-2089, KT-2313). */
export function hasKeptVersion(item: { reason: AutoDisableReason; kept_version?: boolean }): boolean {
  return item.kept_version === true || item.reason === 'agent_edit' || item.reason === 'dependency_edited_by_agent';
}

/** What an import turned off; KT-2324 — an Artifact import names its Artifact. */
const IMPORT_SUMMARIES: readonly [RegExp, string][] = [
  [/^imported from the file of « (.+) »$/, 'wf.autoDisabled.summary.imported'],
  [/^imported from the artifact « (.+) »$/, 'wf.autoDisabled.summary.importedArtifact'],
  [/^updated from the file of « (.+) »$/, 'wf.autoDisabled.summary.updated'],
  [/^no longer in the file of « (.+) »$/, 'wf.autoDisabled.summary.dropped'],
  [/^runs « (.+) », no longer in the file of « (.+) »$/, 'wf.autoDisabled.summary.runsDropped'],
];

/**
 * The stored summary is English prose built by the backend; the interface shows
 * it in its own language, from the patterns the backend writes. A summary this
 * build does not know reads as a generic sentence, never raw.
 */
export function localizeAutoDisableSummary(
  summary: string,
  disabledBy: string,
  t: Translate,
): string | null {
  // KT-2339 — a schedule Kronn paused: how many runs failed, the cause and its fix.
  const repeated = /^paused after (\d+) scheduled runs failed: ([a-z_]+)$/.exec(summary);
  if (repeated) return t('wf.autoDisabled.summary.repeatedFailure', repeated[1], causeSentence(repeated[2], t));
  const refused = /^paused before its scheduled run: ([a-z_]+)$/.exec(summary);
  if (refused) return t('wf.autoDisabled.summary.refusedBeforeStart', causeSentence(refused[1], t));
  const changed = /^([a-z_, ]+) changed by (.+)$/.exec(summary);
  if (changed) {
    const parts = changed[1].split(',').map(part => part.trim()).filter(Boolean);
    const named = parts.map(part => (CHANGED_PARTS as readonly string[]).includes(part)
      ? t(`wf.autoDisabled.part.${part}`)
      : t('wf.autoDisabled.part.other'));
    return t('wf.autoDisabled.summary.changed', [...new Set(named)].join(', '), localizeAutoDisableAuthor(changed[2], t));
  }
  const dependency = /^(Quick API|Quick Prompt|Quick Exec|Skill) « (.+) » edited by (.+)$/.exec(summary);
  if (dependency) return t(DEPENDENCY_KEY[dependency[1]], dependency[2], localizeAutoDisableAuthor(dependency[3], t));
  const shadows = /^(Quick API|Quick Prompt|Quick Exec) « (.+) » created by (.+) \(shadows a shared reference\)$/.exec(summary);
  if (shadows) return t(SHADOWS_KEY[shadows[1]], shadows[2], localizeAutoDisableAuthor(shadows[3], t));
  const created = /^created by (.+)$/.exec(summary);
  if (created) return t('wf.autoDisabled.summary.created', localizeAutoDisableAuthor(created[1] || disabledBy, t));
  const bundle = /^bundle « (.+) » proposed by an agent$/.exec(summary);
  if (bundle) return t('wf.autoDisabled.summary.bundle', bundle[1]);
  const restored = /^restored from a backup, failed validation: ([\s\S]+)$/.exec(summary);
  if (restored) return t('wf.autoDisabled.summary.restored', restored[1]);
  for (const [pattern, key] of IMPORT_SUMMARIES) {
    const named = pattern.exec(summary);
    if (named) return t(key, ...named.slice(1));
  }
  if (summary === 'imported from an artifact') return t('wf.autoDisabled.summary.importedAnArtifact');
  if (summary === "imported from the project's resource library") return t('wf.autoDisabled.summary.importedRepository');
  return summary.trim() ? t('wf.autoDisabled.summary.unknown') : null;
}
