import { defineConfig } from '@playwright/test';

// Both servers serve static Vite builds. Never reuse a running developer server.
const preview = (port: number, cwd: string) => ({
  command: `node node_modules/vite/bin/vite.js preview --host 127.0.0.1 --strictPort --port ${port}`,
  url: `http://127.0.0.1:${port}`,
  reuseExistingServer: false,
  cwd,
});

export default defineConfig({
  testDir: './e2e/captures',
  fullyParallel: true,
  workers: 2,
  retries: 0,
  timeout: 20_000,
  reporter: 'list',
  webServer: [
    preview(43171, process.env.UI_CAPTURE_BASE ?? '../../before/frontend'),
    preview(43172, '.'),
  ],
});
