import assert from 'node:assert/strict';
import test from 'node:test';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

function fixture(overrides = {}) {
  const env = { ...process.env };
  delete env.KRONN_VITE_BACKEND_URL;
  delete env.KRONN_BACKEND_URL;
  delete env.KRONN_SANDBOX_DIR;
  return spawnSync(process.execPath, ['--input-type=module', '-e',
    "import { E2E_BACKEND_URL } from './backend-url.ts'; console.log(E2E_BACKEND_URL);"],
  { cwd: fileURLToPath(new URL('.', import.meta.url)), env: { ...env, ...overrides }, encoding: 'utf8' });
}

test('direct API calls require an explicit sandbox before a spec can run', () => {
  for (const env of [{}, { KRONN_VITE_BACKEND_URL: ' ' }, { KRONN_BACKEND_URL: '' },
    { KRONN_BACKEND_URL: 'http://localhost:3140' }]) {
    const result = fixture(env);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /KRONN_VITE_BACKEND_URL/);
    assert.equal(result.stdout, '');
  }
});

test('direct calls use the same explicit backend and precedence as Vite', () => {
  const sandbox = 'http://127.0.0.1:61140';
  const fallback = fixture({ KRONN_BACKEND_URL: sandbox });
  assert.equal(fallback.status, 0, fallback.stderr);
  assert.equal(fallback.stdout.trim(), sandbox);
  const lane = fixture({ KRONN_VITE_BACKEND_URL: sandbox, KRONN_BACKEND_URL: 'http://127.0.0.1:3140' });
  assert.equal(lane.status, 0, lane.stderr);
  assert.equal(lane.stdout.trim(), sandbox);
});
