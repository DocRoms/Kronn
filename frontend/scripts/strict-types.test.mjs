import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { compare, diagnostics, flags, measure } from './strict-types.mjs';

describe('stricter TypeScript options', () => {
  it('checks index signature access and exact optional properties in the shared project with no per-file allowances', () => {
    const read = path => JSON.parse(readFileSync(new URL(path, import.meta.url), 'utf8'));
    const config = read('../tsconfig.json');
    const baseline = read('./strict-types-baseline.json');
    expect(config.compilerOptions.noPropertyAccessFromIndexSignature).toBe(true);
    expect(config.compilerOptions.exactOptionalPropertyTypes).toBe(true);
    expect(flags).toEqual(['noUncheckedIndexedAccess']);
    expect(Object.keys(baseline).sort()).toEqual(Object.keys(measure(() => new Map()).counts).sort());
  });

  it('counts each located diagnostic once and normalizes Windows separators', () => {
    const rows = diagnostics([
      'src\\lib\\name (legacy).ts(12,4): error TS2532: missing',
      '  continued explanation',
      'src/lib/name (legacy).ts(14,9): error TS2532: also missing',
    ].join('\r\n'), 2);
    expect(rows.size).toBe(1);
    expect(rows.get('src/lib/name (legacy).ts')).toHaveLength(2);
  });

  it('does not record a broken compiler or project as an improvement', () => {
    expect(() => diagnostics('error TS5023: Unknown option', 1)).toThrow();
    expect(() => diagnostics('', 1)).toThrow();
    expect(() => diagnostics('src/oops.ts(2,1): error TS2345: test', 0)).toThrow();
    expect(() => diagnostics('src/oops.ts(2,1): error TS2345: test', null)).toThrow();
    expect(diagnostics('', 0).size).toBe(0);
  });

  it('keeps independent limits for each compiler, flag and file even when totals match', () => {
    const old = measure(() => new Map([['src/a.ts', ['old']]]));
    const next = measure((compiler, flag) => new Map([
      [compiler === 'tsc6' && flag === flags[0] ? 'src/b.ts' : 'src/a.ts', ['changed']],
    ]));
    expect(Object.keys(next.counts)).toHaveLength(2);
    const changes = compare(old.counts, next.counts);
    expect(changes).toContainEqual({
      key: 'tsc6 --noUncheckedIndexedAccess', file: 'src/b.ts', allowed: 0, actual: 1,
    });
    expect(changes).toHaveLength(2);
    expect(() => compare({}, next.counts)).toThrow();
  });
});
