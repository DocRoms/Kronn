import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';

// A layout-only fixture: the shipped ThreadCard markup and CSS, no room.
const styles = [
  '../../src/styles/tokens.css',
  '../../src/components/ui/StatusBadge.css',
  '../../src/components/ui/ThreadCard.css',
].map(path => readFileSync(new URL(path, import.meta.url), 'utf8')).join('\n');

const SUMMARY = '2 PR enregistrées sur leurs branches, la troisième attend la revue du principal';

const card = (title: string) => `
  <article class="ui-thread-card" data-kind="publication" data-state="resolved" data-expanded="false">
    <header class="ui-thread-card-head">
      <span class="ui-thread-card-icon" aria-hidden="true"><svg width="16" height="16"></svg></span>
      <h2 class="ui-thread-card-title">${title}</h2>
      <span class="ui-status-badge ui-thread-card-state" data-tone="success">Publié</span>
      <button type="button" class="ui-thread-card-disclosure" aria-expanded="false">
        <span class="ui-thread-card-summary">${SUMMARY}</span>
        <svg class="ui-thread-card-chevron" aria-hidden="true"></svg>
      </button>
    </header>
  </article>`;

async function measure(page: Page, width: number) {
  await page.setViewportSize({ width, height: 600 });
  await page.setContent(`<style>* { box-sizing: border-box; } body { margin: 16px; }</style>
    ${card('Publication des branches du lot de corrections')}`);
  await page.addStyleTag({ content: styles });
  return page.evaluate(() => {
    const rect = (selector: string) => (document.querySelector(selector) as Element).getBoundingClientRect();
    const summary = document.querySelector('.ui-thread-card-summary') as HTMLElement;
    // One client rect per line box the text is laid out on, clipped ones included.
    const range = document.createRange();
    range.selectNodeContents(summary);
    const shown = summary.getBoundingClientRect();
    const lines = new Set([...range.getClientRects()]
      .filter(line => line.top < shown.bottom - 1)
      .map(line => Math.round(line.top))).size;
    const firstLine = range.getClientRects()[0];
    return {
      lines,
      summaryTop: firstLine.top,
      lineBottom: firstLine.bottom,
      chevronCentre: (rect('.ui-thread-card-chevron').top + rect('.ui-thread-card-chevron').bottom) / 2,
      badgeCentre: (rect('.ui-thread-card-state').top + rect('.ui-thread-card-state').bottom) / 2,
    };
  });
}

// KT-2520 — on a phone the folded line cut its summary mid-word after one line.
for (const width of [390, 400]) {
  test(`a folded card gives its summary a second line at ${width}px, badge and chevron on the first`, async ({ page }) => {
    const m = await measure(page, width);
    expect(m.lines).toBe(2);
    // The badge and the chevron are level with the summary's first line.
    for (const centre of [m.chevronCentre, m.badgeCentre]) {
      expect(centre).toBeGreaterThan(m.summaryTop);
      expect(centre).toBeLessThan(m.lineBottom);
    }
  });
}

test('a folded card keeps one line on a desktop', async ({ page }) => {
  const m = await measure(page, 1440);
  expect(m.lines).toBe(1);
});
