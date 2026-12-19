import type { Locator, Page } from '@playwright/test';
import { test, expect } from '../fixtures/kronn-fixture';

/**
 * KT-2504 — at the bottom of a long room the thread's « ↑ » arrow shows, and it
 * must never cover the last message's actions: the « ⋯ » menu on a phone, the
 * inline actions on a desktop. When the last message unfolds its details, the
 * thread stays at its exact bottom, so the same holds. `toBeVisible()` cannot
 * see an arrow painted over a button, so each action must be the element at
 * its own centre point.
 */

const TITLE = `KT-2504 thread arrows ${Date.now()}`;
// Unfolded, its two short details grow it by about 60 px at every width.
const LAST = '**KT-2504 — last message**\n\nFirst detail.\n\nSecond detail.';
const WIDTHS = [390, 400, 1440];
let discussionId = '';
let lastMessageId = '';

const longBody = (index: number) => [
  `Message ${index} — long enough to make the room scroll.`,
  '',
  ...Array.from({ length: 5 }, (_, line) => `Line ${line + 1} of message ${index}. `.repeat(4)),
].join('\n');

/** What sits at the centre of `target`: 'self' when the target (or a child) does. */
function hitAtCentre(target: Locator): Promise<string> {
  return target.evaluate(element => {
    const box = element.getBoundingClientRect();
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    const thread = element.closest('.disc-messages')?.getBoundingClientRect();
    if (!thread || y < thread.top || y > thread.bottom) return 'outside the thread';
    const hit = document.elementFromPoint(x, y);
    if (hit === null) return 'nothing';
    if (element.contains(hit)) return 'self';
    return `${hit.tagName.toLowerCase()}.${[...hit.classList].join('.')} "${hit.textContent?.trim().slice(0, 20) ?? ''}"`;
  });
}

/** Distance from the bottom of the thread, read once the layout has had two frames. */
function distanceFromBottom(thread: Locator): Promise<number> {
  return thread.evaluate(el => new Promise<number>(resolve => {
    requestAnimationFrame(() => requestAnimationFrame(() => {
      resolve(Math.round(el.scrollHeight - el.scrollTop - el.clientHeight));
    }));
  }));
}

/** Scroll to `offset` px above the bottom; retried while opening still pins the bottom. */
async function scrollAboveBottom(thread: Locator, offset: number) {
  await expect.poll(async () => {
    await thread.evaluate((el, d) => { el.scrollTop = el.scrollHeight - el.clientHeight - d; }, offset);
    return distanceFromBottom(thread);
  }).toBe(offset);
}

/** The last message's actions as shown at this width. */
async function lastActions(last: Locator, phone: boolean): Promise<Locator[]> {
  if (phone) return [last.getByTestId('message-actions-menu')];
  await expect(last.getByTestId('message-actions-menu')).toHaveCount(0);
  const inline = await last.locator('.kr-message-actions button').all();
  expect(inline.length).toBeGreaterThan(1);
  return inline;
}

/** Nothing covers the last message's actions, and they work: the « ⋯ » menu
 *  opens on a phone, Reply starts a reply on a desktop. */
async function expectActionsWork(page: Page, last: Locator, phone: boolean, where: string) {
  for (const action of await lastActions(last, phone)) {
    const name = await action.getAttribute('aria-label');
    expect(await hitAtCentre(action), `« ${name} », ${where}`).toBe('self');
  }
  if (phone) {
    await last.getByTestId('message-actions-menu').click();
    const menu = page.getByRole('menu', { name: /^(Actions du message|Message actions)$/ });
    await expect(menu.getByRole('menuitem', { name: /^(Répondre|Reply)$/ })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(menu).toBeHidden();
  } else {
    await last.getByRole('button', { name: /^(Répondre|Reply)$/ }).click();
    await expect(page.locator('.disc-reply-composer-preview')).toContainText(/Réponse à|Replying to/);
  }
}

async function openRoom(page: Page, width: number) {
  await page.setViewportSize({ width, height: width < 640 ? 844 : 900 });
  await page.goto(`/discussions/${discussionId}`);
  const thread = page.locator('.disc-messages');
  const last = thread.locator(`[data-message-id="${lastMessageId}"]`);
  await expect(last).toBeVisible({ timeout: 15_000 });
  // The start-up screen fades out over the page before it leaves.
  await expect(page.locator('#kronn-boot')).toHaveCount(0);
  await expect
    .poll(() => thread.evaluate(el => el.scrollHeight - el.clientHeight), { timeout: 15_000 })
    .toBeGreaterThan(400);
  const up = thread.getByRole('button', { name: /^(Aller au début|Jump to top)$/ });
  return { thread, last, up };
}

/** No route lets a client post as Kronn's orchestrator: the room stays the real
 *  one, only its last message reads as an orchestrator notice. */
async function showLastAsOrchestrator(page: Page) {
  const asNotice = (detail: { messages?: Array<Record<string, unknown>> } | null) => detail?.messages
    ? {
      ...detail,
      messages: detail.messages.map(message => message.id === lastMessageId
        ? { ...message, author_pseudo: 'Orchestrateur', kind: 'orchestration' }
        : message),
    }
    : detail;
  await page.route(new RegExp(`/api/discussions/${discussionId}(/poll)?(\\?.*)?$`), async route => {
    if (route.request().method() !== 'GET') return route.fallback();
    const response = await route.fetch();
    const body = await response.json();
    if (body?.data) {
      body.data = route.request().url().includes('/poll')
        ? { ...body.data, detail: asNotice(body.data.detail) }
        : asNotice(body.data);
    }
    return route.fulfill({ status: response.status(), contentType: 'application/json', body: JSON.stringify(body) });
  });
}

test.beforeAll(async ({ request }) => {
  const created = await request.post('/api/discussions', {
    data: { title: TITLE, agent: 'Codex', language: 'fr', initial_prompt: longBody(0), no_agent: true },
  });
  expect(created.ok()).toBe(true);
  discussionId = (await created.json())?.data?.id as string;
  expect(discussionId).toBeTruthy();
  for (let index = 1; index <= 12; index += 1) {
    const posted = await request.post(`/api/discussions/${discussionId}/messages`, {
      data: { content: index === 12 ? LAST : longBody(index) },
    });
    expect(posted.ok()).toBe(true);
  }
  const loaded = await request.get(`/api/discussions/${discussionId}`);
  expect(loaded.ok()).toBe(true);
  const messages = (await loaded.json())?.data?.messages as Array<{ id: string; content: string }>;
  expect(messages.at(-1)?.content).toBe(LAST);
  lastMessageId = messages.at(-1)?.id ?? '';
});

test.afterAll(async ({ request }) => {
  if (discussionId) await request.delete(`/api/discussions/${discussionId}`).catch(() => {});
});

for (const width of WIDTHS) {
  const phone = width < 640;

  test(`the last message's actions stay clear of the thread arrows at the bottom: ${width}px`, async ({ page }) => {
    const { thread, last, up } = await openRoom(page, width);
    await expect.poll(() => distanceFromBottom(thread)).toBeLessThanOrEqual(2);
    await expect(up).toBeVisible();
    await expectActionsWork(page, last, phone, `${width}px, at the bottom`);
  });

  test(`the thread stays at its bottom when the last message unfolds its details: ${width}px`, async ({ page }) => {
    await showLastAsOrchestrator(page);
    const { thread, last, up } = await openRoom(page, width);
    // Away and back: opening pins the bottom for a moment, and would follow the unfolding by itself.
    await scrollAboveBottom(thread, 30);
    await scrollAboveBottom(thread, 0);
    await last.getByRole('button', { name: /^(Voir les détails|Show details)$/ }).click();
    await expect(last.getByRole('button', { name: /^(Masquer les détails|Hide details)$/ }))
      .toHaveAttribute('aria-expanded', 'true');
    let settled = -1;
    await expect.poll(async () => {
      const before = settled;
      settled = await distanceFromBottom(thread);
      return settled === before;
    }).toBe(true);
    expect(settled, `${width}px, distance from the bottom after « Voir les détails »`).toBeLessThanOrEqual(2);
    await expect(up).toBeVisible();
    await expectActionsWork(page, last, phone, `${width}px, after « Voir les détails »`);
  });

  // Off the bottom the arrows float over the messages: once the reader stops
  // scrolling they rest, and the « ⋯ » of a message under them can be tapped.
  if (phone) {
    test(`a message's « ⋯ » under the floating arrows can be tapped once the reader stops scrolling: ${width}px`, async ({ page }) => {
      const { thread } = await openRoom(page, width);
      const down = thread.getByTestId('disc-scroll-to-bottom');
      const target = thread.locator('[data-message-id]').nth(6).getByTestId('message-actions-menu');
      await scrollAboveBottom(thread, 1500);
      await expect(down).toBeVisible();
      // Bring that « ⋯ » level with the « ↓ » arrow.
      await expect.poll(async () => {
        const [menuBox, downBox] = [await target.boundingBox(), await down.boundingBox()];
        if (!menuBox || !downBox) return Number.POSITIVE_INFINITY;
        const delta = menuBox.y + menuBox.height / 2 - (downBox.y + downBox.height / 2);
        if (Math.abs(delta) > 1) await thread.evaluate((el, d) => { el.scrollTop += d; }, delta);
        return Math.abs(Math.round(delta));
      }).toBeLessThanOrEqual(1);
      await thread.evaluate(el => { el.dispatchEvent(new Event('scroll')); });
      expect(await hitAtCentre(target), `${width}px, while scrolling the « ↓ » arrow covers the « ⋯ »`).not.toBe('self');

      await expect.poll(() => hitAtCentre(target), { timeout: 5_000 }).toBe('self');
      await target.click();
      const menu = page.getByRole('menu', { name: /^(Actions du message|Message actions)$/ });
      await expect(menu.getByRole('menuitem', { name: /^(Répondre|Reply)$/ })).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(menu).toBeHidden();

      // The next scroll brings the arrows back (the pointer leaves the « ⋯ »,
      // whose hover tooltip would lie over them).
      await page.mouse.move(1, 1);
      await thread.evaluate(el => { el.scrollTop -= 40; });
      await expect.poll(() => hitAtCentre(down)).toBe('self');
    });
  }
}
