// Run from frontend with node e2e/perf/transcript.mjs. No server, credentials or user data.
import { chromium } from '@playwright/test';
import { build } from 'vite';
import react from '@vitejs/plugin-react';

const count = 2000;
const id = 'synthetic';
const messages = Array.from({ length: count }, (_, n) => ({
  id: 'm' + n, role: n % 2 ? 'Agent' : 'User', channel: 'main', kind: 'standard',
  agent_type: n % 2 ? 'ClaudeCode' : null,
  content: 'Message **' + n + '**\n\n' + ('A sample update with `code` and an *emphasis*. ').repeat(21),
  tokens_used: 0, timestamp: new Date(Date.UTC(2026, 8, 1, 0, n)).toISOString(),
}));
const room = {
  id, title: 'Synthetic room', agent: 'ClaudeCode', language: 'en', participants: ['ClaudeCode'],
  messages, message_count: count, non_system_message_count: count, archived: false, pinned: false,
  project_id: null, workspace_mode: 'Direct', created_at: messages[0].timestamp, updated_at: messages.at(-1).timestamp,
};

let initial = true;
function getData(path) {
  if (path === '/api/discussions/' + id) return room;
  if (path.endsWith('/poll')) {
    const detail = initial ? room : null;
    initial = false;
    return { revision: 'fixed', detail };
  }
  if (path.startsWith('/api/trust/') || path.endsWith('/scope') || path.endsWith('/plan')) return null;
  if (path.endsWith('/important')) return { items: [], total_all: 0 };
  if (path.endsWith('/questions')) return { questions: [], pending_count: 0 };
  return [];
}

const main = `
import { createRoot } from 'react-dom/client';
import { loadInitialLocale } from './lib/bootstrapLocale';
import { I18nProvider } from './lib/I18nContext';
import { DiscussionsPage } from './pages/DiscussionsPage';
import './styles/index.css';

const noop = () => {};
const props = {
  initialActiveDiscussionId: 'synthetic', allDiscussions: [{
    id: 'synthetic', title: 'Synthetic room', messages: [], participants: ['ClaudeCode'],
    message_count: 2000, agent: 'ClaudeCode', archived: false, pinned: false,
    created_at: '2026-09-01T00:00:00Z', updated_at: '2026-09-02T09:19:00Z',
  }],
  projects: [], agents: [], configLanguage: 'en', agentAccess: null,
  onNavigate: noop, toast: noop, refetchDiscussions: noop, refetchProjects: noop,
  sendingMap: {}, queuedMap: {}, streamingMap: {}, sendingStartMap: {},
  setSendingMap: noop, setQueuedMap: noop, setStreamingMap: noop, setSendingStartMap: noop,
  noteStreamTick: noop, cleanupStream: noop, abortControllers: {current: {}},
  markDiscussionSeen: noop, onActiveDiscussionChange: noop, lastSeenMsgCount: {},
};
loadInitialLocale('en').then(() => {
  document.body.innerHTML = '<div id="root" style="padding:24px 20px"></div>';
  createRoot(document.getElementById('root')).render(<I18nProvider><DiscussionsPage {...props}/></I18nProvider>);
});
`;

const bundle = await build({
  configFile: false, logLevel: 'error', worker: { format: 'es' },
  plugins: [react(), {
    name: 'synthetic-room',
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
  const client = await page.context().newCDPSession(page);
  await page.goto('http://localhost/');
  await page.locator('[data-message-id="m1999"]').first().waitFor({ state: 'attached', timeout: 20000 });
  const openMs = await page.evaluate(() => performance.now());
  await page.waitForTimeout(30000);
  await client.send('HeapProfiler.collectGarbage');
  const { nodes } = await client.send('Memory.getDOMCounters');
  const { usedSize } = await client.send('Runtime.getHeapUsage');
  const stats = await page.evaluate(() => ({
    elements: document.querySelectorAll('*').length,
    rows: document.querySelectorAll('.disc-messages [data-message-id]').length,
    atEnd: document.querySelector('.disc-messages').getBoundingClientRect().bottom >=
      document.querySelector('[data-message-id="m1999"]').getBoundingClientRect().bottom - 2,
  }));
  console.log({ browser: browser.version(), count, nodes, heapBytes: usedSize, openMs, ...stats });
  if (errors.length) throw Error(errors[0]);
} finally {
  await browser.close();
}
