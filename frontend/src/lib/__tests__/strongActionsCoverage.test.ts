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

const METHOD = '"(GET|POST|PUT|PATCH|DELETE)"';

/** The routes of one `pub const NAME` of the server: a list of `(method, path)`
 *  tuples, one tuple, or a list of DELETE paths. A tuple rustfmt wraps over
 *  several lines, or ends with a comma, is read as well. */
function routesIn(source: string, name: string): [string, string][] {
  const start = source.indexOf(`pub const ${name}:`);
  if (start < 0) throw new Error(`no ${name}`);
  const line = source.slice(start, source.indexOf('\n', start));
  // A list ends at its closing `];` line, whatever its comments hold; one tuple ends its line.
  const value = line.trimEnd().endsWith('&[') ? source.slice(start, source.indexOf('\n];', start)) : line;
  const pairs = [...value.matchAll(new RegExp(`\\(\\s*${METHOD}\\s*,\\s*"([^"]+)"\\s*,?\\s*\\)`, 'g'))]
    .map(m => [m[1], m[2]] as [string, string]);
  // A method the pattern did not pair is a tuple it missed: fail rather than skip it.
  const methods = [...value.matchAll(new RegExp(METHOD, 'g'))].length;
  if (methods !== pairs.length) throw new Error(`${name}: ${methods} methods, ${pairs.length} routes read`);
  return methods > 0 ? pairs : [...value.matchAll(/"(\/api\/[^"]+)"/g)].map(m => ['DELETE', m[1]] as [string, string]);
}

describe('the server lists are read whole', () => {
  it('reads a tuple wrapped over several lines, with a trailing comma', () => {
    const wrapped = [
      'pub const LIST: &[(&str, &str)] = &[',
      '    // A comment that ends like a statement;',
      '    ("POST", "/api/a"),',
      '    (',
      '        "PUT",',
      '        "/api/projects/{id}/a-route-long-enough-for-rustfmt-to-wrap",',
      '    ),',
      '];',
      'pub const ONE: (&str, &str) = ("PUT", "/api/one");',
      'pub const PATHS: &[&str] = &[',
      '    "/api/projects/{id}",',
      '];',
    ].join('\n');
    expect(routesIn(wrapped, 'LIST')).toEqual([
      ['POST', '/api/a'],
      ['PUT', '/api/projects/{id}/a-route-long-enough-for-rustfmt-to-wrap'],
    ]);
    expect(routesIn(wrapped, 'ONE')).toEqual([['PUT', '/api/one']]);
    expect(routesIn(wrapped, 'PATHS')).toEqual([['DELETE', '/api/projects/{id}']]);
  });

  it('fails on a tuple it cannot read instead of skipping it', () => {
    const odd = 'pub const LIST: &[(&str, &str)] = &[\n    ("POST", ROUTE),\n];\n';
    expect(() => routesIn(odd, 'LIST')).toThrow('1 methods, 0 routes read');
  });
});

describe('the code dialog names every protected action', () => {
  const all = ['ALWAYS', 'CONDITIONAL', 'SENSITIVE_DELETES', 'LANE_SEEDS_ROUTE'].flatMap(name => routesIn(rust, name));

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
