import { chromium } from '@playwright/test';
import { build } from 'vite';
import react from '@vitejs/plugin-react';

// Build the real components against fixture data. Intercept every request
// in a fresh browser context, including requests outside the synthetic origin.
export async function withPerfPage(main, getData, measure) {
  const bundle = await build({
    configFile: false, logLevel: 'error', worker: { format: 'es' },
    plugins: [react(), {
      name: 'synthetic-page',
      enforce: 'pre',
      load(path) { if (path.endsWith('/src/main.tsx')) return main; },
    }],
    build: { write: false },
  });
  const { output } = Array.isArray(bundle) ? bundle[0] : bundle;
  const files = new Map(output.map(asset => ['/' + asset.fileName, asset]));
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, serviceWorkers: 'block' });
    const errors = [];
    page.on('pageerror', error => { errors.push(error.message); console.error(error.stack?.slice(0, 360)); });
    await page.route('**/*', route => {
      const url = new URL(route.request().url());
      const path = url.pathname;
      if (url.origin !== 'http://localhost' || route.request().method() !== 'GET') return route.abort();
      const file = files.get(path === '/' ? '/index.html' : path);
      if (file) return route.fulfill({
        body: file.code ?? Buffer.from(file.source),
        contentType: path.endsWith('.js') ? 'application/javascript' : path === '/' ? 'text/html' :
          path.endsWith('.css') ? 'text/css' : 'application/octet-stream',
      });
      const data = getData(path);
      return route.fulfill({ json: { success: true, error: null, data } });
    });
    await measure(page, browser);
    if (errors.length) throw Error(errors[0]);
  } finally {
    await browser.close();
  }
}
