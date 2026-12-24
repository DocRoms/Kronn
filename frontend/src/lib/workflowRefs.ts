// KT-1448 — named workflow refs: the rules the backend applies (`workflows::refs`).
import type { ResourceRef, ResourceRefKind, WorkflowStep } from '../types/generated';

export const REF_KINDS: ResourceRefKind[] = ['page', 'workflow', 'quick_prompt', 'quick_api', 'quick_exec', 'skill'];

export const isValidRefName = (name: string) => /^[a-z][a-z0-9_]{0,40}$/.test(name);
export const isSafeRefId = (id: string) => /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(id);

export type RefOptions = Record<ResourceRefKind, { id: string; label: string }[]>;

export const MAX_WORKFLOW_REFS = 32;

/** KT-1843. Suggest only whole custom IDs and UUIDs in free text or data.
 * The picker already limits the catalog to the current project. Typed
 * bindings travel on their own and never need a second name here. */
export function suggestedWorkflowRefs(
  options: RefOptions,
  current: Partial<Record<string, ResourceRef>>,
  steps: readonly Partial<WorkflowStep>[],
): [string, ResourceRef][] {
  const taken = new Set(Object.keys(current));
  if (taken.size >= MAX_WORKFLOW_REFS) return [];
  const mentioned = new Set<string>();
  const pattern = /(?:^|[^a-z0-9_-])(custom-[a-z0-9_-]+|[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})(?![a-z0-9_-])/gi;
  // Read raw strings. Escaping a newline or tab before an ID would make
  // the n or t look like part of the same word.
  const collect = (value: unknown) => {
    if (typeof value === 'string') {
      for (const match of value.matchAll(pattern)) mentioned.add(match[1].toLowerCase());
    } else if (Array.isArray(value)) {
      value.forEach(collect);
    } else if (value && typeof value === 'object') {
      for (const [key, item] of Object.entries(value)) {
        collect(key);
        collect(item);
      }
    }
  };
  for (const step of steps) {
    collect([
      step.json_data_payload, step.prompt_template, step.quick_prompt_variables,
      step.exec_command, step.exec_args, step.exec_stdin, step.exec_setup_command, step.exec_setup_args,
      step.shadows?.map(shadow => shadow.prompt?.type === 'inline' ? shadow.prompt.template : null),
    ]);
  }
  if (!mentioned.size) return [];
  const suggestions: [string, ResourceRef][] = [];
  for (const kind of REF_KINDS) {
    const bound = new Set(Object.values(current).filter(ref => ref?.kind === kind).map(ref => ref?.id));
    for (const { id, label } of options[kind]) {
      if (!mentioned.has(id.toLowerCase()) || !isSafeRefId(id) || bound.has(id)) continue;
      const slug = label.normalize('NFKD').toLowerCase().replace(/\p{M}/gu, '')
        .replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '');
      const base = (kind + '_' + (slug || id.slice(0, 8).toLowerCase().replace(/-/g, '_'))).slice(0, 38);
      let name = base;
      for (let suffix = 2; taken.has(name); suffix++) name = base + '_' + suffix;
      suggestions.push([name, { kind, id }]);
      taken.add(name);
      bound.add(id);
      if (taken.size === MAX_WORKFLOW_REFS) return suggestions;
    }
  }
  return suggestions;
}
