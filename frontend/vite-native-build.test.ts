// @vitest-environment node
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { ViteDevServer } from 'vite';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { nativeBuildPlugin } from './vite-native-build';

let root: string;
let marker: string;
const httpServer = new EventEmitter();

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), 'kronn-build-'));
  const session = join(root, 'session');
  marker = session + '.build';
  vi.stubEnv('KRONN_DEV_BACKEND_FAILURE_FILE', session);
  vi.stubEnv('KRONN_VITE_BACKEND_URL', undefined);
});

afterEach(() => {
  httpServer.emit('close');
  vi.unstubAllEnvs();
  rmSync(root, { force: true, recursive: true });
});

function connect() {
  const ws = Object.assign(new EventEmitter(), { send: vi.fn() });
  const plugin = nativeBuildPlugin();
  if (typeof plugin.configureServer !== 'function') throw new Error('Missing native build hook');
  plugin.configureServer.call({} as never, { ws, httpServer } as unknown as ViteDevServer);
  const tab = { send: vi.fn() };
  ws.emit('kronn:build:get', {}, tab);
  return { ws, tab };
}

it('answers late tabs and clears the notice after a no-op build', async () => {
  writeFileSync(marker, 'building\n');
  const { ws, tab } = connect();
  expect(tab.send).toHaveBeenCalledWith('kronn:build', 'building');
  rmSync(marker);
  await vi.waitFor(() => expect(ws.send).toHaveBeenLastCalledWith('kronn:build', 'idle'), { timeout: 3000 });
});

it('does not expose arbitrary marker contents or replay an old success', () => {
  writeFileSync(marker, 'unknown phase');
  expect(connect().tab.send).toHaveBeenCalledWith('kronn:build', 'idle');
  httpServer.emit('close');
  writeFileSync(marker, 'ready');
  utimesSync(marker, 1, 1);
  expect(connect().tab.send).toHaveBeenCalledWith('kronn:build', 'idle');
});

it('does not send host build events to a worker lane', () => {
  vi.stubEnv('KRONN_VITE_BACKEND_URL', 'http://worker.invalid');
  writeFileSync(marker, 'building');
  const { ws, tab } = connect();
  expect(ws.send).not.toHaveBeenCalled();
  expect(tab.send).not.toHaveBeenCalled();
});
