#!/usr/bin/env node
// KT-2609. Run each option alone so overlapping diagnostics never hide a
// regression in another option, compiler or source file.
import { spawnSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const baseline = join(root, 'scripts', 'strict-types-baseline.json');
const compilers = {
  tsc: '@typescript/native/bin/tsc',
  tsc6: 'typescript/bin/tsc6',
};
export const flags = [
  'noUncheckedIndexedAccess',
  'exactOptionalPropertyTypes',
  'noPropertyAccessFromIndexSignature',
];

export function diagnostics(text, status) {
  const files = new Map();
  for (const line of text.split(/\r?\n/)) {
    if (!line.trim() || /^\s/.test(line)) continue; // continuation of a diagnostic
    const match = /^(.*)\(\d+,\d+\): error TS\d+:/.exec(line);
    if (!match) throw new Error('Unrecognized TypeScript output: ' + line);
    const file = match[1].replaceAll('\\', '/').replace(/^\.\//, '');
    if (!file.startsWith('src/')) throw new Error('Unexpected diagnostic: ' + line);
    const entries = files.get(file) ?? [];
    entries.push(line);
    files.set(file, entries);
  }
  if (files.size ? ![1, 2].includes(status) : status !== 0) {
    throw new Error('Unexpected compiler exit status ' + status);
  }
  return files;
}

export function measure(run) {
  const counts = {};
  const failures = new Map();
  for (const flag of flags) {
    for (const compiler of Object.keys(compilers)) {
      const key = compiler + ' --' + flag;
      const files = run(compiler, flag);
      failures.set(key, files);
      counts[key] = Object.fromEntries([...files.keys()].sort().map(file => [file, files.get(file).length]));
    }
  }
  return { counts, failures };
}

export function compare(before, after) {
  const changes = [];
  for (const [key, files] of Object.entries(after)) {
    if (!Object.hasOwn(before, key)) throw new Error('Missing compiler baseline for ' + key);
    for (const file of new Set([...Object.keys(files), ...Object.keys(before[key])])) {
      const allowed = before[key][file] ?? 0;
      const actual = files[file] ?? 0;
      if (!Number.isSafeInteger(allowed) || allowed < 0) throw new Error('Invalid count for ' + file);
      if (allowed !== actual) changes.push({ key, file, allowed, actual });
    }
  }
  return changes;
}

function check(compiler, flag) {
  // A warm TS6 cache can report TS2488 again in an unchanged file.
  // Use a clean program for each measurement, including local updates.
  const result = spawnSync(process.execPath, [
    join(root, 'node_modules', compilers[compiler]), '--project', 'tsconfig.json',
    '--noEmit', '--pretty', 'false', '--locale', 'en', '--' + flag,
    '--incremental', 'false',
  ], { cwd: root, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.signal || result.stderr) throw new Error(result.stderr || result.signal);
  return diagnostics(result.stdout, result.status);
}

function main() {
  const update = process.argv.includes('--update');
  const previous = JSON.parse(readFileSync(baseline, 'utf8'));
  const { counts, failures } = measure(check);
  const changes = compare(previous, counts);
  for (const [key, files] of Object.entries(counts)) {
    const total = Object.values(files).reduce((sum, n) => sum + n, 0);
    console.log(key, total, 'diagnostics in', Object.keys(files).length, 'files');
  }
  const growth = changes.filter(({ actual, allowed }) => actual > allowed);
  for (const { key, file, actual, allowed } of growth) {
    console.error(key, file, allowed, '→', actual);
    for (const line of failures.get(key).get(file)) console.error(line);
  }
  if (growth.length) {
    process.exitCode = 1;
  } else if (update) {
    writeFileSync(baseline, JSON.stringify(counts, null, 2) + '\n');
    console.log('Lowered', changes.length, 'file limits.');
  } else if (changes.length) {
    console.log('Reduced counts. Run pnpm typecheck:strict --update to keep the improvements.');
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
