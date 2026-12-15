/** KT-2329 — `name` if no item bears it yet, else the first free `name (2)`,
 *  `name (3)`…: an import or a copy never shows two items under one name. */
export function distinctName(name: string, taken: Iterable<string>): string {
  const names = new Set(taken);
  if (!names.has(name)) return name;
  for (let index = 2; ; index += 1) {
    const candidate = `${name} (${index})`;
    if (!names.has(candidate)) return candidate;
  }
}
