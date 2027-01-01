import type { WorkflowFieldChange, WorkflowRevision } from '../types/generated';
import type { DiffFileModel, DiffLineModel } from './diffModel';
import { lineDiff } from './lineDiff';

type Translate = (key: string, ...args: (string | number)[]) => string;

const PART_KEY: Readonly<Record<string, string>> = {
  steps: 'wf.autoDisabled.part.steps',
  on_failure: 'wf.autoDisabled.part.on_failure',
  trigger: 'wf.autoDisabled.part.trigger',
};

/** « fetch › prompt_template »: the step, then the field as the workflow stores it. */
function changePath(change: WorkflowFieldChange, t: Translate): string {
  const part = PART_KEY[change.field];
  const field = part ? t(part) : change.field;
  if (change.step !== null) return part ? change.step : `${change.step} › ${change.field}`;
  return change.field === 'steps' || change.field === 'on_failure' ? t('wf.changes.order', field) : field;
}

/** In each changed block, what went away before what replaced it. */
function removedFirst(lines: DiffLineModel[]): DiffLineModel[] {
  const ordered: DiffLineModel[] = [];
  let added: DiffLineModel[] = [];
  for (const line of lines) {
    if (line.kind === 'added') { added.push(line); continue; }
    if (line.kind !== 'removed') { ordered.push(...added); added = []; }
    ordered.push(line);
  }
  return [...ordered, ...added];
}

/** One changed field as a file of the shared DiffViewer (KT-2089). */
export function changeFile(change: WorkflowFieldChange, t: Translate): DiffFileModel {
  return textFile(changePath(change, t), change);
}

/** The files that differ between two revisions of a workflow (KT-2522). */
export function revisionFiles(older: WorkflowRevision, newer: WorkflowRevision): DiffFileModel[] {
  const files = ({ contents, definition }: WorkflowRevision): Record<string, string | undefined> =>
    ({ ...contents, 'workflow.json': JSON.stringify(definition, null, 2) });
  const [from, to] = [files(older), files(newer)];
  const paths = [...new Set([...Object.keys(from), ...Object.keys(to)])].sort();
  return paths
    .filter(path => from[path] !== to[path])
    .map(path => textFile(path, { before: from[path] ?? null, after: to[path] ?? null }));
}

function textFile(path: string, change: Pick<WorkflowFieldChange, 'before' | 'after'>): DiffFileModel {
  const before = change.before === null ? [] : change.before.split('\n');
  const after = change.after === null ? [] : change.after.split('\n');
  const removed = (text: string): DiffLineModel => ({ kind: 'removed', text });
  const added = (text: string): DiffLineModel => ({ kind: 'added', text });
  const compared = change.before !== null && change.after !== null ? lineDiff(change.before, change.after) : null;
  const lines: DiffLineModel[] = compared
    ? removedFirst(compared.map(line => line.kind === 'add' ? added(line.text)
      : line.kind === 'del' ? removed(line.text)
        : { kind: 'context', text: line.text }))
    : [...before.map(removed), ...after.map(added)];
  return {
    path,
    status: change.before === null ? 'added' : change.after === null ? 'deleted' : 'modified',
    added: lines.filter(line => line.kind === 'added').length,
    removed: lines.filter(line => line.kind === 'removed').length,
    hunks: [{ lines }],
  };
}
