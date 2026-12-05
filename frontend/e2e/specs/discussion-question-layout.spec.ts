import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';

// A layout-only fixture: use the shipped selectors and CSS without opening a
// real room, answering its question, or writing any application state.
const styles = [
  '../../src/styles/tokens.css',
  '../../src/pages/DiscussionsPage.css',
  '../../src/components/ui/Notice.css',
  '../../src/components/ui/Button.css',
  '../../src/components/NoticeSlot.css',
  '../../src/components/ThreadNotices.css',
].map(path => readFileSync(new URL(path, import.meta.url), 'utf8')).join('\n');

// KT-1344 — nothing floats over the conversation any more: the panel rail lives
// in the side panel's own column, and the in-conversation search is gone. What
// is left to guard is the arbitration notice's reveal button inside its column,
// above the thread slot's toggle row (KT-1904).
for (const width of [360, 1200]) {
  test(`arbitration reveal button stays reachable in the conversation column: ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 600 });
    await page.setContent(`
      <style>* { box-sizing: border-box; } body { margin: 0; }</style>
      <div class="disc-messages-git-row" style="height: 400px">
        <div class="disc-messages-col">
          <div class="notice-slot thread-notices">
            <div class="ui-notice" data-tone="warning" role="status">
              <span class="ui-notice-icon" aria-hidden="true"><svg width="16" height="16"></svg></span>
              <div class="ui-notice-body">
                <p class="ui-notice-title">1 arbitrage attendu</p>
                <div class="ui-notice-message"><span class="thread-notice-question">Une question assez longue pour vérifier la place du bouton de navigation</span></div>
                <div class="ui-notice-actions">
                  <button id="reveal" class="ui-button" data-variant="neutral" data-size="sm" onclick="this.dataset.clicked='true'"><span class="ui-button-label">Voir</span></button>
                </div>
              </div>
            </div>
            <button class="ui-button notice-slot-toggle" data-variant="ghost" data-size="sm" aria-expanded="false"><span class="ui-button-label">Afficher 2 autres avis</span></button>
          </div>
          <div class="disc-messages">Conversation</div>
        </div>
      </div>
    `);
    await page.addStyleTag({ content: styles });
    const reveal = page.locator('#reveal');
    expect(await reveal.evaluate(button => {
      const box = button.getBoundingClientRect();
      return button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
    })).toBe(true);
    await reveal.click();
    await expect(reveal).toHaveAttribute('data-clicked', 'true');
    // The toggle is a row under the notice: neither narrows the other.
    const [notice, toggle] = await page.evaluate(() => ['.ui-notice', '.notice-slot-toggle']
      .map(selector => document.querySelector(selector)!.getBoundingClientRect().width));
    expect(toggle).toBe(notice);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  });
}
