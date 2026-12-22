// Python floor of the document-exporter build (KT-2584): a too-old interpreter
// is skipped, a too-old venv is refused before pip runs, a recent one is kept.
// The interpreters are shell stubs that print a version, so this runs anywhere
// a POSIX shell does, offline.
//
// Usage: node desktop/scripts/build-docs-sidecar.test.mjs

import assert from 'node:assert/strict';
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { findPython, planVenv, venvProblem } from './build-docs-sidecar.mjs';

if (process.platform === 'win32') {
  console.log('skipped: the stub interpreters are POSIX shell scripts');
  process.exit(0);
}

const dir = mkdtempSync(join(tmpdir(), 'kronn-python-floor-'));
function stub(name, body) {
  const path = join(dir, name);
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
  return path;
}

try {
  const python310 = stub('python310', 'echo 3.10');
  const python311 = stub('python311', 'echo 3.11');
  const python315 = stub('python315', 'echo 3.15');
  const broken = stub('broken', 'exit 1');

  // (a) the first candidate is too old: the next recent one is taken.
  const found = findPython([[python310, []], [broken, []], [python315, []]]);
  assert.equal(found.program, python315);
  assert.deepEqual(found.version, [3, 15]);
  assert.equal(findPython([[python310, []], [broken, []]]), null);
  assert.equal(findPython([[join(dir, 'absent'), []]]), null);

  // (b) a venv on 3.10, or one that does not run, is refused with the
  // command that recreates it.
  const old = venvProblem(python310, '/work/venv');
  assert.match(old, /has Python 3\.10; .* needs Python 3\.11 or newer/);
  assert.match(old, /rm -rf "\/work\/venv" then run this build again/);
  assert.match(venvProblem(broken, '/work/venv'), /a Python that does not run/);

  // (c) a venv on 3.11 or newer is reused.
  assert.equal(venvProblem(python311, '/work/venv'), null);
  assert.equal(venvProblem(python315, '/work/venv'), null);

  // The build's own decision, on real folders. A venv whose Python was
  // uninstalled (bin/python a dangling link) is refused before `venv` or pip
  // runs, and left in place.
  const orphan = join(dir, 'orphan-venv');
  mkdirSync(join(orphan, 'bin'), { recursive: true });
  symlinkSync(join(dir, 'uninstalled', 'python3.10'), join(orphan, 'bin', 'python'));
  const refused = planVenv(orphan, join(orphan, 'bin', 'python'), [[python315, []]]);
  assert.match(refused.refuse, /has a Python that does not run; .* Recreate it: rm -rf /);
  assert.equal(refused.create, undefined);
  assert.ok(lstatSync(join(orphan, 'bin', 'python')).isSymbolicLink());
  // An empty folder (no interpreter at all) is refused the same way.
  mkdirSync(join(dir, 'empty-venv'));
  assert.ok(planVenv(join(dir, 'empty-venv'), join(dir, 'empty-venv', 'bin', 'python'), [[python315, []]]).refuse);
  // No folder: created with the first recent candidate. A recent venv: reused.
  const fresh = planVenv(join(dir, 'absent-venv'), join(dir, 'absent-venv', 'bin', 'python'), [[python310, []], [python315, []]]);
  assert.equal(fresh.create.program, python315);
  assert.ok(!existsSync(join(dir, 'absent-venv')));
  const kept = join(dir, 'kept-venv');
  mkdirSync(join(kept, 'bin'), { recursive: true });
  symlinkSync(python311, join(kept, 'bin', 'python'));
  assert.deepEqual(planVenv(kept, join(kept, 'bin', 'python'), []), { reuse: true });

  console.log('build-docs-sidecar Python floor: all checks passed');
} finally {
  rmSync(dir, { recursive: true, force: true });
}
