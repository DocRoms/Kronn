// Run from frontend with node e2e/perf/source-window.mjs. No server, credentials or user data.
import { withPerfPage } from './withPerfPage.mjs';

const path = 'main.rs';
const content = Array.from({ length: 50_000 }, (_, i) =>
  i === 3 || i === 49_997 ? 'fn needle() {}' : 'let value = 42;').join('\n');
function getData(url) {
  if (url.endsWith('/source-files')) return { entries: [{ path, name: path, is_dir: false }], truncated: false };
  if (url.endsWith('/source-file')) return { path, content };
  if (url.endsWith('/source-search')) return [{ path, match_count: 2 }];
  return [];
}
const main = `
import { createRoot } from 'react-dom/client';
import { loadInitialLocale } from './lib/bootstrapLocale';
import { I18nProvider } from './lib/I18nContext';
import { SourceCodeViewer } from './components/SourceCodeViewer';
import './styles/index.css';

loadInitialLocale('en').then(() => {
  document.body.innerHTML = '<div id="root" style="display:flex;height:800px"></div>';
  createRoot(document.getElementById('root')).render(<I18nProvider>
    <SourceCodeViewer projectId="demo" initialPath="main.rs" initialLine={40000} />
  </I18nProvider>);
});
`;

await withPerfPage(main, getData, async (page, browser) => {
  await page.goto('http://localhost/');
  async function measure(line) {
    await page.locator('[data-line="' + line + '"]').waitFor({ timeout: 5000 });
    const result = await page.locator('.source-code-scroll').evaluate((pane, n) => {
      const row = pane.querySelector('[data-line="' + n + '"]');
      const walker = document.createTreeWalker(pane, NodeFilter.SHOW_ALL);
      let nodes = 0;
      while (walker.nextNode()) nodes++;
      const box = pane.getBoundingClientRect();
      const bounds = row.getBoundingClientRect();
      return { line: n, nodes, rows: pane.querySelectorAll('.source-line').length,
        totalHeight: pane.scrollHeight, rowHeight: bounds.height,
        visible: bounds.top >= box.top - 1 && bounds.bottom <= box.bottom + 1 };
    }, line);
    console.log(browser.version(), result);
    if (!result.visible || result.nodes >= 3500) throw Error('Unexpected viewer size or position');
  }
  await measure(40000);
  await page.locator('.source-code-scroll').evaluate(pane => { pane.scrollTop = 20 * 999; });
  await measure(1000);
  await page.locator('.source-search input').fill('fn needle');
  await page.locator('.source-search-nav').waitFor();
  await measure(4);
  await page.locator('.source-search input').press('Enter');
  await measure(49998);
});
