import { resolve } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import type { UserConfig } from 'vite';
import viteConfig from './vite.config';

describe('Vite development proxy', () => {
  it('keeps backend API connections alive', () => {
    const proxy = (viteConfig as UserConfig).server?.proxy?.['/api'];
    expect(proxy).toBeTypeOf('object');
    if (!proxy || typeof proxy === 'string') throw new Error('Missing /api proxy options');

    const agent = proxy.agent as { options?: { keepAlive?: boolean } };
    expect(agent.options?.keepAlive).toBe(true);
  });
});

describe('Vite dependency cache', () => {
  it('keeps optimized modules in each checkout even when node_modules is shared', async () => {
    try {
      vi.stubEnv('VITE_CACHE_DIR', undefined);
      vi.stubEnv('VITE_DEV_PORT', undefined);
      vi.resetModules();
      const config = (await import('./vite.config')).default as UserConfig;
      expect(config.cacheDir).toBe('.vite');

      vi.stubEnv('VITE_DEV_PORT', '61372');
      vi.resetModules();
      const second = (await import('./vite.config')).default as UserConfig;
      expect(second.cacheDir).toBe('.vite/port-61372');

      vi.stubEnv('VITE_CACHE_DIR', resolve('lane', 'vite-cache'));
      vi.resetModules();
      const lane = (await import('./vite.config')).default as UserConfig;
      expect(lane.cacheDir).toBe(resolve('lane', 'vite-cache'));
    } finally {
      vi.unstubAllEnvs();
      vi.resetModules();
    }
  });
});
