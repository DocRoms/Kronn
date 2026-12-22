import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const desktopDir = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const repoDir = resolve(desktopDir, '..');
const venvDir = join(repoDir, 'target', 'docs-sidecar-build-venv');
const isWindows = process.platform === 'win32';
const venvPython = isWindows
  ? join(venvDir, 'Scripts', 'python.exe')
  : join(venvDir, 'bin', 'python');

// The document exporter's dependencies (Pillow 13, FastAPI, uvicorn) need it.
export const MIN_PYTHON = [3, 11];

function run(program, args, options = {}) {
  const result = spawnSync(program, args, {
    cwd: repoDir,
    env: process.env,
    stdio: 'inherit',
    ...options,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

/** `[major, minor]` of a Python, or null when it does not run. */
export function pythonVersion(program, prefix = []) {
  const result = spawnSync(
    program,
    [...prefix, '-c', 'import sys; print("%d.%d" % sys.version_info[:2])'],
    { encoding: 'utf8' },
  );
  if (result.error || result.status !== 0) return null;
  const match = /^(\d+)\.(\d+)$/.exec(result.stdout.trim());
  return match ? [Number(match[1]), Number(match[2])] : null;
}

export function recentEnough(version) {
  if (!version) return false;
  const [major, minor] = version;
  return major > MIN_PYTHON[0] || (major === MIN_PYTHON[0] && minor >= MIN_PYTHON[1]);
}

/** The first candidate recent enough; an older one is skipped, not taken. */
export function findPython(candidates) {
  for (const [program, prefix] of candidates) {
    const version = pythonVersion(program, prefix);
    if (recentEnough(version)) return { program, prefix, version };
  }
  return null;
}

/**
 * Why an existing venv cannot be reused, or null when it can. It is never
 * deleted here: the message gives the command that recreates it.
 */
export function venvProblem(python, dir) {
  const version = pythonVersion(python);
  if (recentEnough(version)) return null;
  const found = version ? `Python ${version.join('.')}` : 'a Python that does not run';
  const remove = isWindows ? `rmdir /s /q "${dir}"` : `rm -rf "${dir}"`;
  return (
    `The build venv ${dir} has ${found}; the document exporter needs Python ` +
    `${MIN_PYTHON.join('.')} or newer. Recreate it: ${remove} then run this build again.`
  );
}

/**
 * What to do with the build venv, decided before `venv` or pip runs: reuse it,
 * create it with a recent Python, or refuse. An existing folder is judged by
 * its interpreter even when that one is missing or a dangling link (its
 * Python uninstalled): it is refused, never recreated over.
 */
export function planVenv(dir, python, candidates) {
  if (existsSync(dir)) {
    const problem = venvProblem(python, dir);
    return problem ? { refuse: problem } : { reuse: true };
  }
  const found = findPython(candidates);
  if (!found) {
    return {
      refuse: `Python ${MIN_PYTHON.join('.')}+ is required to build the bundled document exporter.`,
    };
  }
  return { create: found };
}

function main() {
  const candidates = isWindows
    ? [['python', []], ['py', ['-3']]]
    : [['python3', []], ['python', []]];
  const plan = planVenv(venvDir, venvPython, candidates);
  if (plan.refuse) {
    console.error(plan.refuse);
    process.exit(1);
  }
  if (plan.create) {
    run(plan.create.program, [...plan.create.prefix, '-m', 'venv', venvDir]);
  }

  run(venvPython, [
    '-m',
    'pip',
    'install',
    '--disable-pip-version-check',
    '--quiet',
    '--upgrade',
    join(repoDir, 'backend', 'sidecars', 'docs') + '[bundle]',
  ]);
  run(venvPython, [
    join(repoDir, 'backend', 'sidecars', 'docs', 'build_bundle.py'),
    '--output',
    join(repoDir, 'desktop', 'src-tauri', 'resources', 'docs-sidecar'),
  ]);
  run(venvPython, [
    join(repoDir, 'backend', 'sidecars', 'mcp', 'build_bundle.py'),
  ]);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main();
}
