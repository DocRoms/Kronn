import { describe, expect, it } from 'vitest';
import { readdirSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const SRC = resolve(__dirname, '../..');
/** The script injected in an Artifact's frame: each step is best effort there, and the page has nobody to tell. */
const EMBEDDED = new Set(['lib/live-page-sandbox.ts', 'lib/live-page-files-runtime.ts']);
const EMPTY = [/\bcatch\s*(?:\([^)]*\))?\s*\{\s*\}/g, /\.catch\(\s*\(?[^)=]*\)?\s*=>\s*(?:\{\s*\}|undefined|null|void 0|\[\])\s*,?\s*\)/g];

/** The 1-based lines where an error is caught and dropped without a word. */
function silentCatches(text: string): number[] {
  const lines = text.split('\n');
  return EMPTY.flatMap(pattern => [...text.matchAll(pattern)].flatMap(match => {
    const at = text.slice(0, match.index).split('\n').length - 1;
    const explained = /\/\/|\/\*/.test(lines[at] ?? '') || /^\s*(?:\/\/|\*|\/\*)/.test(lines[at - 1] ?? '');
    return explained ? [] : [at + 1];
  }));
}

const sources = readdirSync(SRC, { recursive: true, encoding: 'utf8' })
  .map(path => path.replaceAll('\\', '/'))
  .filter(path => /\.tsx?$/.test(path) && !/__tests__|\.test\./.test(path) && !EMBEDDED.has(path));

describe('KT-1890 — a caught error', () => {
  it('is reported, or says in the code why silence is right', () => {
    expect(sources.length).toBeGreaterThan(300);
    const silent = sources.flatMap(path => {
      const text = readFileSync(join(SRC, path), 'utf8');
      return silentCatches(text).map(line => `${path}:${line}`);
    });
    expect(silent).toEqual([]);
  });

  it('is found on one line or several, unless a comment gives the reason', () => {
    expect(silentCatches('try { a(); } catch {}')).toEqual([1]);
    expect(silentCatches('try {\n  a();\n} catch (error) {\n}')).toEqual([3]);
    expect(silentCatches('a()\n  .catch(\n    () => {\n    },\n  )')).toEqual([2]);
    expect(silentCatches('try {\n  a();\n} catch {\n  // storage is off\n}')).toEqual([]);
    expect(silentCatches('// storage is off\ntry { a(); } catch {}')).toEqual([]);
  });
});
