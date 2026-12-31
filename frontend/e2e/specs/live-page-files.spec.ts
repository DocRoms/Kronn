/**
 * An Artifact made of files (KT-2075), in the real sandboxed frame: its styles, scripts and
 * pictures come from its revision, and nothing in the frame reaches the network.
 */
import { deflateSync } from 'node:zlib';
import type { APIRequestContext, Page } from '@playwright/test';
import { expect, test } from '../fixtures/kronn-fixture';

/** A plain square: its colour tells which file was shown. */
function png(red: number, green: number, blue: number, side = 8): Buffer {
  const crc = (bytes: Buffer) => {
    let value = ~0;
    for (const byte of bytes) {
      value ^= byte;
      for (let bit = 0; bit < 8; bit += 1) value = (value >>> 1) ^ (value & 1 ? 0xedb88320 : 0);
    }
    return ~value >>> 0;
  };
  const chunk = (type: string, body: Buffer) => {
    const named = Buffer.concat([Buffer.from(type), body]);
    const size = Buffer.alloc(4);
    size.writeUInt32BE(body.length);
    const sum = Buffer.alloc(4);
    sum.writeUInt32BE(crc(named));
    return Buffer.concat([size, named, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(side, 0);
  head.writeUInt32BE(side, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.from([0, ...Array.from({ length: side }, () => [red, green, blue]).flat()]);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', head), chunk('IDAT', deflateSync(Buffer.concat(Array.from({ length: side }, () => row)))), chunk('IEND', Buffer.alloc(0)),
  ]);
}

async function picture(request: APIRequestContext, name: string, bytes: Buffer): Promise<string> {
  const added = await request.post('/api/assets', { multipart: { file: { name, mimeType: 'image/png', buffer: bytes } } });
  const { data } = (await added.json()) as { data: { asset: { id: string } } };
  return data.asset.id;
}

interface Revision { id: string; revision: number }

async function save(request: APIRequestContext, pageId: string, change: Record<string, unknown>): Promise<Revision> {
  const saved = await request.put(`/api/pages/${pageId}/html`, { data: change });
  const answer = (await saved.json()) as { success: boolean; error?: string; data: Revision };
  expect(answer.success, answer.error).toBe(true);
  return answer.data;
}

const HTML = `<!doctype html><html><head>
<link rel="stylesheet" href="css/main.css">
<script>window.order=[]</script>
<script src="js/deferred.js" defer></script>
<script src="js/first.js"></script>
</head><body>
<h1 id="title">Aube</h1>
<img id="near" src="img/red.png" alt="">
<img id="hidden" src="img/blue.png" alt="" hidden>
<img id="absent" src="img/absent.png" alt="" onerror="window.absentSaid=true">
<div style="height:6000px"></div>
<picture><source srcset="img/blue.png 1x, img/red.png 2x"><img id="far" src="img/red.png" alt=""></picture>
</body></html>`;

const FIRST = `order.push('first:'+Boolean(document.getElementById('title')));
window.text='</script><!-- kept';
window.probe=async()=>{
  const colour=async source=>{const c=document.createElement('canvas');c.width=c.height=1;c.getContext('2d').drawImage(source,0,0);return Array.from(c.getContext('2d').getImageData(0,0,1,1).data).slice(0,3).join();};
  const out={};
  const one=await kronn.file('data/level.json');
  out.same=one===await kronn.file('data/level.json');
  out.json=JSON.parse(await one.blob.text()).trees;
  out.fetched=(await (await fetch('data/level.json')).json()).trees;
  out.absent=await kronn.file('nope.json').catch(error=>error.code);
  out.status=(await fetch('nope.json')).status;
  const image=new Image();image.src='img/blue.png';await image.decode();out.outside=await colour(image);
  const own=URL.createObjectURL(await (await fetch('img/red.png')).blob());
  out.bitmap=await colour(await createImageBitmap(await (await fetch(own)).blob()));
  out.network=await fetch('https://example.test/').then(()=>'open',()=>'closed');
  return out;
};`;

async function aube(request: APIRequestContext) {
  const [red, blue] = [await picture(request, 'red.png', png(255, 0, 0)), await picture(request, 'blue.png', png(0, 0, 255))];
  const created = await request.post('/api/pages', { data: { title: `E2E files ${Date.now()}`, html: '<h1>Empty</h1>' } });
  const { data } = (await created.json()) as { data: { id: string; slug: string } };
  const first = await save(request, data.id, {
    html: HTML,
    files: [
      { path: 'css/main.css', content: '@import "parts/base.css";\n#title{color:rgb(1,2,3)}' },
      { path: 'css/parts/base.css', content: 'body{background:url("../../img/red.png")}' },
      { path: 'js/first.js', content: FIRST },
      { path: 'js/deferred.js', content: "order.push('deferred:'+Boolean(document.getElementById('far')))" },
      { path: 'data/level.json', content: '{"trees":12}' },
      { path: 'img/red.png', asset_id: red },
      { path: 'img/blue.png', asset_id: blue },
    ],
  });
  return { id: data.id, first, red, blue };
}

const frameOf = (page: Page) => page.frameLocator('[data-testid="standalone-live-page-frame"]');

test.describe('Artifact made of files', () => {
  test('its styles, scripts and pictures come from its revision, without the network', async ({ page }) => {
    const { id, red, blue } = await aube(page.request);
    // The page holds its own copy: the library may lose the original.
    for (const asset of [red, blue]) expect((await page.request.delete(`/api/assets/${asset}`)).ok()).toBe(true);
    await page.goto(`/standalone/pages/${id}`);
    const frame = frameOf(page);
    await expect(frame.locator('#title')).toHaveCSS('color', 'rgb(1, 2, 3)');
    await expect(frame.locator('body')).toHaveCSS('background-image', /^url\("data:image\/png/);
    const loaded = (selector: string) => frame.locator(selector).evaluate((image: HTMLImageElement) => image.naturalWidth);
    await expect.poll(() => loaded('#near')).toBe(8);
    await expect.poll(() => loaded('#hidden')).toBe(8);
    // Six screens below: not asked for yet, until the reader comes near.
    expect(await loaded('#far')).toBe(0);
    await frame.locator('#far').scrollIntoViewIfNeeded();
    await expect.poll(() => loaded('#far')).toBeGreaterThan(0);

    const inside = await frame.locator('body').evaluate(() => {
      const page = window as unknown as { order: string[]; text: string; absentSaid: boolean; probe: () => Promise<unknown> };
      return page.probe().then(probe => ({ order: page.order, text: page.text, absentSaid: page.absentSaid, probe }));
    });
    expect(inside).toEqual({
      order: ['first:false', 'deferred:true'],
      text: '</script><!-- kept',
      absentSaid: true,
      probe: {
        same: true, json: 12, fetched: 12, absent: 'not_found', status: 404,
        outside: '0,0,255', bitmap: '255,0,0', network: 'closed',
      },
    });
    await expect(page.getByTestId('live-page-file-notice')).toContainText('img/absent.png');
  });

  test('a revision that changes one style is shown, and an older one comes back whole', async ({ page }) => {
    const { id, first } = await aube(page.request);
    await page.goto(`/standalone/pages/${id}`);
    const title = frameOf(page).locator('#title');
    await expect(title).toHaveCSS('color', 'rgb(1, 2, 3)');
    const second = await save(page.request, id, {
      base_revision_id: first.id,
      files: [{ path: 'css/main.css', replace: [{ old: 'rgb(1,2,3)', new: 'rgb(9,8,7)' }] }],
    });
    // Same HTML: the open tab still follows, here as when the reader comes back to it.
    await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
    await expect(title).toHaveCSS('color', 'rgb(9, 8, 7)');
    await save(page.request, id, { base_revision_id: second.id, from_revision_id: first.id });
    await page.reload();
    await expect(title).toHaveCSS('color', 'rgb(1, 2, 3)');
    await expect.poll(() => frameOf(page).locator('#near').evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(8);
  });

  test('a PDF holds every picture, on screen or not', async ({ page }) => {
    const { id } = await aube(page.request);
    let sent: { html: string; page_images: string[] } | null = null;
    await page.route('**/api/docs/pdf', async route => {
      sent = route.request().postDataJSON() as { html: string; page_images: string[] };
      await route.continue();
    });
    await page.goto(`/pages/${id}`);
    await expect(page.frameLocator('[data-testid="live-page-frame"]').locator('#title')).toBeVisible();
    await page.getByTestId('live-page-export-menu').locator('summary').click();
    await page.getByTestId('live-page-export-menu').getByRole('button', { name: /PDF/ }).click();
    await expect.poll(() => sent !== null, { timeout: 30_000 }).toBe(true);
    const { html, page_images } = sent as unknown as { html: string; page_images: string[] };
    for (const name of ['near', 'hidden', 'far']) {
      expect(html, name).toMatch(new RegExp(`<img[^>]*id="${name}"[^>]*src="data:image/png`));
    }
    expect(html).not.toMatch(/(?:src|href)="blob:/);
    expect(page_images.length).toBeGreaterThan(1);
  });
});
