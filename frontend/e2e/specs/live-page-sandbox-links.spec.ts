import { expect, test } from '@playwright/test';
import { buildSandboxDocument } from '../../src/lib/live-page-sandbox';

test.describe('Live Page sandbox links', () => {
  test('opens explicit links through the parent without granting iframe popups', async ({ page, context }) => {
    await context.route('https://example.test/**', route => route.fulfill({
      status: 200,
      contentType: 'text/html',
      body: '<title>Opened safely</title><h1>Opened safely</h1>',
    }));

    const channel = 'playwright-live-page-links';
    const sandboxDocument = buildSandboxDocument(`
      <script>
        parent.postMessage({
          type: 'kronn:page-open-link',
          version: 1,
          channel_id: ${JSON.stringify(channel)},
          url: 'https://example.test/forged-background-popup'
        }, '*');
      </script>
      <a id="report-link" href="https://example.test/report" target="_blank">Open report</a>
      <button id="script-link" onclick="window.open('https://example.test/scripted')">Open scripted report</button>
      <a id="active-link" href="javascript:alert('blocked')" target="_blank">Blocked active link</a>
    `, channel);

    await page.setContent(`
      <script>
        window.__openedLinks = [];
        window.__forgedMessages = [];
        addEventListener('message', event => {
          const message = event.data;
          if (message && message.type === 'kronn:page-open-link') {
            window.__forgedMessages.push(message.url);
          }
        });
        window.__connectLivePage = frame => {
          const linkChannel = new MessageChannel();
          linkChannel.port1.onmessage = event => {
            const message = event.data;
            if (
              !message
              || message.type !== 'kronn:page-open-link'
              || message.version !== 1
              || message.channel_id !== ${JSON.stringify(channel)}
            ) return;
            if (navigator.userActivation && !navigator.userActivation.isActive) return;
            let url;
            try { url = new URL(message.url); } catch (_error) { return; }
            if (
              (url.protocol !== 'http:' && url.protocol !== 'https:')
              || url.username
              || url.password
            ) return;
            window.__openedLinks.push(url.href);
            window.open(url.href, '_blank', 'noopener,noreferrer');
          };
          linkChannel.port1.start();
          frame.contentWindow.postMessage({
            type: 'kronn:page-link-port',
            version: 1,
            channel_id: ${JSON.stringify(channel)},
          }, '*', [linkChannel.port2]);
        };
      </script>
      <iframe title="Live Page" sandbox="allow-scripts"></iframe>
    `);
    await page.locator('iframe').evaluate((frame, srcdoc) => {
      const livePage = frame as HTMLIFrameElement;
      livePage.addEventListener('load', () => {
        (window as typeof window & {
          __connectLivePage: (target: HTMLIFrameElement) => void;
        }).__connectLivePage(livePage);
      }, { once: true });
      livePage.srcdoc = srcdoc;
    }, sandboxDocument);

    const iframe = page.locator('iframe');
    await expect(iframe).toHaveAttribute('sandbox', 'allow-scripts');
    const livePage = page.frameLocator('iframe');
    await expect.poll(() => page.evaluate(() => (
      window as typeof window & { __forgedMessages: string[] }
    ).__forgedMessages)).toEqual(['https://example.test/forged-background-popup']);
    expect(await page.evaluate(() => (
      window as typeof window & { __openedLinks: string[] }
    ).__openedLinks)).toEqual([]);

    const anchorPopup = page.waitForEvent('popup');
    await livePage.locator('#report-link').click();
    const openedAnchor = await anchorPopup;
    await expect(openedAnchor).toHaveURL('https://example.test/report');
    await expect(openedAnchor.locator('h1')).toHaveText('Opened safely');
    await openedAnchor.close();

    const scriptedPopup = page.waitForEvent('popup');
    await livePage.locator('#script-link').click();
    const openedScript = await scriptedPopup;
    await expect(openedScript).toHaveURL('https://example.test/scripted');
    await openedScript.close();

    await livePage.locator('#active-link').click();
    await livePage.locator('#active-link').evaluate(() => new Promise<void>(resolve => {
      requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
    }));
    expect(await page.evaluate(() => (
      window as typeof window & { __openedLinks: string[] }
    ).__openedLinks)).toEqual([
      'https://example.test/report',
      'https://example.test/scripted',
    ]);
  });

  test('relays static and dynamic links across Artifact revisions and views', async ({ page, context, baseURL }) => {
    const report = 'https://example.org/report?lang=en#page=12';
    const dynamic = 'https://example.org/appendix?lang=fr#notes';
    const internal = new URL('/projects?source=report#details', baseURL).href;
    await context.route('https://example.org/**', route => route.fulfill({ contentType: 'text/html', body: 'OK' }));
    let id = '';
    for (const revision of [1, 2]) {
      const html = `<!doctype html>
        <h1>Report ${revision}</h1>
        <a href="${report}" target="_blank" rel="noopener noreferrer">View report</a>
        <a href="${internal}" target="_blank" rel="noopener noreferrer">Projects</a>
        <button onclick="this.textContent='Selected'">Select</button>
        <a href="#details"><span>Details</span></a>
        <a href="#missing">Missing</a>
        <a href="#bad%escape">Malformed</a>
        <div style="height:150vh"></div><div id="details">Notes</div>
        <script>
          const a = document.createElement('a');
          a.href = '${dynamic}';
          a.target = '_blank';
          a.rel = 'noopener noreferrer';
          a.textContent = 'Appendix';
          document.body.prepend(a);
        </script>`;
      const saved = id
        ? await page.request.put(`/api/pages/${id}/html`, { data: { html } })
        : await page.request.post('/api/pages', { data: { title: `Link test ${Date.now()}`, datasets: [], html } });
      expect(saved.ok()).toBe(true);
      if (!id) id = (await saved.json()).data.id;

      for (const standalone of [false, true]) {
        const path = `${standalone ? '/standalone' : ''}/pages/${id}`;
        await page.goto(path);
        const selector = standalone ? 'standalone-live-page-frame' : 'live-page-frame';
        await expect(page.getByTestId(selector)).toHaveAttribute('sandbox', 'allow-scripts');
        const frame = page.frameLocator(`[data-testid="${selector}"]`);
        await expect(frame.locator('h1')).toHaveText(`Report ${revision}`);
        for (const [label, url] of [['View report', report], ['Appendix', dynamic]]) {
          const opened = page.waitForEvent('popup');
          await frame.getByText(label, { exact: true }).click();
          const popup = await opened;
          await expect(popup).toHaveURL(url);
          await popup.close();
        }
        await frame.getByText('Select', { exact: true }).click();
        await frame.getByText('Missing', { exact: true }).click();
        await frame.getByText('Malformed', { exact: true }).click();
        await expect(frame.locator('#details')).not.toBeInViewport();
        await frame.getByText('Details', { exact: true }).click();
        await expect(frame.locator('#details')).toBeInViewport();
        await expect(frame.locator('button')).toHaveText('Selected');
        await expect(page).toHaveURL(path);
        // The Projects screen may then select the first project and canonicalize its URL.
        const destination = page.evaluate(() => new Promise<string>(resolve => {
          window.addEventListener('popstate', () => resolve(location.href), { once: true, capture: true });
        }));
        await frame.getByText('Projects', { exact: true }).click();
        expect(await destination).toBe(internal);
        await expect(page).toHaveURL(/\/projects(?:[/?#]|$)/);
        expect(context.pages()).toHaveLength(1);
      }
    }
  });
});
