// KT-2332 — every route the server protects has its words in the code dialog:
// a route missing here shows the dialog with no action named.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describeStrongAction } from '../strongActions';

const rust = readFileSync(
  join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..', 'backend', 'src', 'core', 'strong_confirm.rs'),
  'utf8',
);

/** The entries of one `pub const NAME` list of the server. */
function routes(name: string): [string, string][] {
  const start = rust.indexOf(`pub const ${name}`);
  expect(start, name).toBeGreaterThan(-1);
  const list = rust.slice(start, rust.indexOf('];', start));
  const pairs = [...list.matchAll(/\("(GET|POST|PUT|PATCH|DELETE)",\s*"([^"]+)"\)/g)].map(m => [m[1], m[2]] as [string, string]);
  return pairs.length > 0 ? pairs : [...list.matchAll(/"(\/api\/[^"]+)"/g)].map(m => ['DELETE', m[1]] as [string, string]);
}

describe('the code dialog names every protected action', () => {
  const all = [...routes('ALWAYS'), ...routes('CONDITIONAL'), ...routes('SENSITIVE_DELETES')];

  it('reads the server lists', () => {
    expect(all.length).toBeGreaterThan(40);
  });

  it('has words for each of them', () => {
    const unnamed = all
      .filter(([method, path]) => describeStrongAction(method, path.replace(/\{[^}]+\}/g, 'x1')).key === null)
      .map(([method, path]) => `${method} ${path}`);
    expect(unnamed).toEqual([]);
  });
});
