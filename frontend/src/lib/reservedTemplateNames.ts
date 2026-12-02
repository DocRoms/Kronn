// Names Kronn fills in itself (`run.*`, `time.*`, `now*`, `project.*`,
// `refs.*`): the backend refuses them as launch values (`is_reserved_name`,
// backend/src/models/quick.rs), whose test compares these lists with its own.

export const RESERVED_EXACT = ['run', 'time', 'refs'];
export const RESERVED_NAMESPACES = ['run', 'time', 'project', 'refs'];
export const RESERVED_PREFIXES = ['now'];

/** Whether `name` (optionally `name | filter`) is a Kronn built-in. */
export function isReservedTemplateName(name: string): boolean {
  const base = name.split('|')[0].trim();
  return RESERVED_EXACT.includes(base)
    || RESERVED_NAMESPACES.some(namespace => base.startsWith(`${namespace}.`))
    || RESERVED_PREFIXES.some(prefix => base.startsWith(prefix));
}
