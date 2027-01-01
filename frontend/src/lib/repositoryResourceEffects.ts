import type { TransferSide } from './repositoryResourceLinks';
import { isExecutable, type ResourceRow } from './repositoryResourceRows';
import type { RepositoryReadmeNote } from '../types/generated';

export type TransferKind =
  | 'publish'
  | 'update_repository'
  | 'import'
  | 'update_kronn'
  | 'use_native'
  | 'copy_native'
  | 'attach'
  | 'publish_selected';

export interface TransferPlan {
  kind: TransferKind;
  rows: ResourceRow[];
  /** Linked items the transfer also moves, dependencies first. */
  linked?: ResourceRow[];
}

export type EffectTone = 'write' | 'commit' | 'activation' | 'loss';

export interface EffectLine {
  tone: EffectTone;
  key: string;
  args: Array<string | number>;
  /** Set when `key` is a counted label (`<key>.one` / `.other`): `args[0]` is the count, read with `tp()`. */
  count?: number;
}

export interface EffectContext {
  kronnExists: boolean;
  /** Native file the action reads, when the row has several copies. */
  nativePath?: string;
  formatDate: (iso?: string) => string;
}

const PREFIX = 'projects.repositoryResources.effect.';
const line = (tone: EffectTone, key: string, ...args: Array<string | number>): EffectLine => (
  { tone, key: `${PREFIX}${key}`, args }
);
const counted = (tone: EffectTone, key: string, count: number, ...args: Array<string | number>): EffectLine => (
  { tone, key: `${PREFIX}${key}`, args: [count, ...args], count }
);

export const writesToRepository = (kind: TransferKind): boolean => (
  kind === 'publish' || kind === 'update_repository' || kind === 'publish_selected'
);

/** Which side a one-resource transfer writes, when its dependencies matter. */
export function transferSide(kind: TransferKind): TransferSide | null {
  if (kind === 'publish' || kind === 'update_repository') return 'repository';
  if (kind === 'import' || kind === 'update_kronn') return 'kronn';
  return null;
}

/** Every path a repository write would touch, shared scaffold included. */
export function writtenPaths(rows: ResourceRow[]): string[] {
  return [...new Set(rows.flatMap(row => (row.writePreview.length > 0 ? row.writePreview : [row.targetPath])))]
    .filter(Boolean)
    .sort();
}

/** The skills a transfer leaves unshared or unresolved, as one line each. */
function skillLines(plan: TransferPlan, writes: boolean): EffectLine[] {
  const rows = [...(plan.linked ?? []), ...plan.rows];
  const named = writes
    ? [...new Set(rows.flatMap(row => row.skillsNotCarried.map(skill => `${skill.name} (${skill.id})`)))]
    : [...new Set(rows.flatMap(row => row.skillsUnresolved))];
  if (named.length === 0) return [];
  const base = writes ? 'skillsNotCarried' : 'skillsUnresolved';
  return [counted('loss', base, named.length, named.join(', '))];
}

/** What becomes of a README people wrote in, or that Kronn cannot rewrite. */
function readmeLines(plan: TransferPlan, writes: boolean): EffectLine[] {
  const rows = [...(plan.linked ?? []), ...plan.rows];
  const named = (note: RepositoryReadmeNote) => rows.filter(row => row.readme === note).map(row => row.name).join(', ');
  const own = named('own_text');
  const left = writes ? named('left_alone') : '';
  return [
    ...(own ? [line('write', writes ? 'readmeKept' : 'readmeTaken', own)] : []),
    ...(left ? [line('write', 'readmeLeft', left)] : []),
  ];
}

/** The sentence(s) shown before a transfer: what is written and where,
 *  whether a commit is left to do, what runs, and what gets replaced. */
export function describeTransfer(plan: TransferPlan, context: EffectContext): EffectLine[] {
  const [row] = plan.rows;
  const linked = plan.linked ?? [];
  const linkedLine = linked.length > 0 ? [counted('write', 'linkedIncluded', linked.length)] : [];
  if (writesToRepository(plan.kind)) {
    const lines = [line('write', 'write', writtenPaths([...linked, ...plan.rows]).join(', '))];
    lines.push(...linkedLine, ...readmeLines(plan, true));
    if (!context.kronnExists) lines.push(line('write', 'createsFolder'));
    lines.push(line('commit', 'commitTodo'), line('activation', 'publishNoActivation'));
    const skills = skillLines(plan, true);
    lines.push(...skills);
    lines.push(plan.kind === 'update_repository'
      ? line('loss', 'lossRepository', context.formatDate(row.repositoryUpdatedAt))
      : line('loss', skills.length > 0 ? 'lossNoneElse' : 'lossNone'));
    return lines;
  }
  if (plan.kind === 'import' || plan.kind === 'update_kronn') {
    const path = row.displayPath;
    const skills = skillLines(plan, false);
    return [
      line('write', 'repositoryUntouched'),
      line('write', plan.kind === 'import' ? 'kronnCreates' : 'kronnReplaces', row.name, path),
      ...linkedLine,
      ...readmeLines(plan, false),
      line('commit', 'commitNone'),
      line('activation', isExecutable(row.kind) ? 'needsApproval' : 'noExecution'),
      ...skills,
      plan.kind === 'update_kronn'
        ? line('loss', 'lossKronn', context.formatDate(row.kronnUpdatedAt))
        : line('loss', skills.length > 0 ? 'lossNoneElse' : 'lossNone'),
    ];
  }
  const nativePath = context.nativePath ?? row.displayPath;
  if (plan.kind === 'use_native') {
    return [
      line('write', 'usePath', nativePath),
      line('commit', 'commitNone'),
      line('activation', 'useTracked'),
      line('loss', 'lossNone'),
    ];
  }
  if (plan.kind === 'copy_native') {
    return [
      line('write', 'copyPath', nativePath),
      line('commit', 'commitNone'),
      line('activation', 'copyActivation'),
      line('loss', 'lossNone'),
    ];
  }
  return [
    line('write', 'attach', row.name),
    line('commit', 'attachCommit'),
    line('activation', 'attachActivation'),
    line('loss', 'lossNone'),
  ];
}
