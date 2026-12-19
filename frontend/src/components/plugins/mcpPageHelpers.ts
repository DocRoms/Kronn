export const slugify = (label: string) => label.toLowerCase().replace(/[^a-z0-9]/g, '-').replace(/-+/g, '-').replace(/^-|-$/g, '');

/** A label's key as Codex writes it, as the server compares names (KT-2333). */
export const labelKey = (label: string) =>
  label.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-|-$/g, '');

/** The first of `name`, `name (2)`, `name (3)`… no plugin holds (KT-2333). */
export function firstFreeLabel(name: string, taken: string[]): string {
  const held = new Set(taken.map(labelKey));
  for (let n = 1; ; n += 1) {
    const label = n === 1 ? name : `${name} (${n})`;
    if (!held.has(labelKey(label))) return label;
  }
}

export const hasAgentScope = (
  isGlobal: boolean,
  includeGeneral: boolean,
  projectIds: string[],
) => isGlobal || includeGeneral || projectIds.length > 0;

/** A catalogue entry's description in the UI language; a custom plugin keeps its own. */
export function catalogueDescription(
  t: (key: string, ...args: (string | number)[]) => string,
  def: { id: string; description: string },
): string {
  const key = `mcp.desc.${def.id}`;
  const text = t(key);
  return text === key ? def.description : text;
}

type Translate = (key: string, ...args: (string | number)[]) => string;
type TranslatePlural = (key: string, count: number, ...args: (string | number)[]) => string;

/** The scope of a plugin, as a merge notice names it. */
export interface MergedScope {
  label: string;
  is_global: boolean;
  include_general: boolean;
  project_ids: string[];
  host_sync: 'None' | 'GlobalOnly' | 'MirrorAll';
}

/** The scope a merged config had before this request: its cached copy, or the
 *  returned one minus the projects just ticked when the cache lacks it (KT-2333). */
export function scopeBeforeMerge(
  display: MergedScope & { merged_into_existing?: string },
  cached: (MergedScope & { id: string })[],
  requestedProjectIds: string[],
): MergedScope {
  const prior = cached.find(config => config.id === display.merged_into_existing);
  return prior ?? {
    ...display,
    project_ids: display.project_ids.filter(id => !requestedProjectIds.includes(id)),
  };
}

/** Where a plugin was already active, or a request to choose its scope when it
 *  was active nowhere (KT-2333). */
export function mergedScopeSentence(t: Translate, tp: TranslatePlural, before: MergedScope): string {
  const places: string[] = [];
  if (before.include_general) places.push(t('mcp.general'));
  if (before.is_global) places.push(t('mcp.mergedScope.allProjects'));
  else if (before.project_ids.length > 0) places.push(tp('mcp.mergedScope.projects', before.project_ids.length));
  if (before.host_sync === 'GlobalOnly') places.push(t('mcp.mergedScope.cliGlobal'));
  if (before.host_sync === 'MirrorAll') places.push(t('mcp.mergedScope.cliMirror'));
  const last = places.pop();
  if (last === undefined) return t('mcp.addMergedNoScope');
  return t('mcp.addMergedScope', places.length === 0
    ? last
    : t('mcp.mergedScope.both', places.join(t('mcp.mergedScope.separator')), last));
}

/** The notice for an add merged into an identical config: it names where that
 *  config was active before this request, since the merge keeps its scope. */
export function mergedNotice(t: Translate, tp: TranslatePlural, before: MergedScope): string {
  return `${t('mcp.addMerged', before.label)} ${mergedScopeSentence(t, tp, before)}`;
}
