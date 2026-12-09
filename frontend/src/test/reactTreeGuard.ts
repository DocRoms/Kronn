// KT-2300 — React reports a broken tree only on the console: two siblings with
// one key left stacked notices in every room (KT-2291) while every test passed.
const REACT_TREE_ERRORS = [
  /Encountered two children with the same key/,
  /Each child in a list should have a unique "key" prop/,
  /cannot be a descendant of|cannot contain a nested/,
  /Maximum update depth exceeded/,
];

let found: string[] = [];

export function installReactTreeGuard(): void {
  const consoleError = console.error.bind(console);
  console.error = (...args: unknown[]) => {
    // React passes a format string: fill its %s so the message names the key and component.
    const [format, ...rest] = args;
    const text = typeof format === 'string'
      ? format.replace(/%s/g, () => String(rest.shift() ?? '')).trim()
      : args.map(String).join(' ');
    if (REACT_TREE_ERRORS.some(pattern => pattern.test(text))) found.push(text.replace(/\s+/g, ' ').slice(0, 400));
    consoleError(...args);
  };
}

/** The reports since the last call; the setup fails the test that left any. */
export function takeReactTreeErrors(): string[] {
  const taken = found;
  found = [];
  return taken;
}
