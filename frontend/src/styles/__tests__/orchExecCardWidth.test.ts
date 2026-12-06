// KT-2264 — the task execution card in the plan panel must never be wider than
// the panel. `.orch-exec` is a grid; without an explicit column its implicit
// `auto` column took the min-content of the nowrap title, so a long title
// widened every row (facts, rate-limit wait, queue, DoD, actions) past the
// panel and the title's own ellipsis never applied. jsdom cannot lay out, so
// the rule is read from the stylesheet.
import { describe, it, expect } from 'vitest';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cssText } from '../../test/cssBlocks';
import { cssRules, declarations } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const CSS = cssText(join(SRC, 'components/DiscussionPlanPanel.css'));

/** Every declaration that applies to `selector`, later rules winning, as the cascade does. */
function declared(selector: string): Map<string, string> {
  const merged = new Map<string, string>();
  for (const rule of cssRules(CSS)) {
    if (!rule.selector.split(',').some(s => s.trim() === selector)) continue;
    for (const [prop, value] of declarations(rule.body)) merged.set(prop, value);
  }
  if (merged.size === 0) throw new Error(`no ${selector} rule in DiscussionPlanPanel.css`);
  return merged;
}

describe('.orch-exec card width', () => {
  it('lays its rows in one column that can shrink below its content', () => {
    const card = declared('.orch-exec');
    expect(card.get('display')).toBe('grid');
    expect(card.get('grid-template-columns')?.replace(/\s+/g, '')).toBe('minmax(0,1fr)');
  });

  it('ellipses the title instead of wrapping it', () => {
    const title = declared('.orch-exec-task');
    expect(title.get('white-space')).toBe('nowrap');
    expect(title.get('overflow')).toBe('hidden');
    expect(title.get('text-overflow')).toBe('ellipsis');
  });

  it.each(['.orch-exec-queued', '.orch-exec-recovery', '.orch-exec-failing'])(
    '%s breaks a long token inside the card',
    selector => {
      expect(declared(selector).get('overflow-wrap')).toBe('anywhere');
    },
  );
});
