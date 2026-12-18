// KT-2504 — the thread's « ↑ »/« ↓ » arrows never lie over the last message:
// the anchor they hang from is as tall as they are, so the end of the thread
// keeps their room. KT-1905 still holds: the anchor sticks to the thread's own
// bottom edge, never over the composer.
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cssRules, declarations } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const RULES = cssRules(readFileSync(join(SRC, 'pages', 'DiscussionsPage.css'), 'utf8'));

/** What the rules written exactly as `selector` declare, the later one winning. */
function own(selector: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const rule of RULES) {
    if (!rule.selector.split(',').map(s => s.trim()).includes(selector)) continue;
    for (const [name, value] of declarations(rule.body)) out.set(name, value);
  }
  return out;
}

describe('the thread\'s jump arrows (KT-2504)', () => {
  it('hang from an anchor stuck to the thread\'s bottom edge (KT-1905)', () => {
    const anchor = own('.disc-scroll-jump-anchor');
    expect([anchor.get('position'), anchor.get('bottom')]).toEqual(['sticky', '0']);
  });

  it('keep their room at the end of the thread: they sit in the anchor\'s flow, which takes their height', () => {
    expect(own('.disc-scroll-jump-anchor').get('height') ?? 'auto').toBe('auto');
    expect(own('.disc-scroll-jump-stack').get('position') ?? 'static').toBe('static');
  });

  it('reserve nothing when no arrow shows', () => {
    expect(own('.disc-scroll-jump-stack:empty').get('display')).toBe('none');
  });

  it('let a tap through the anchor\'s empty part to the message under it', () => {
    expect(own('.disc-scroll-jump-anchor').get('pointer-events')).toBe('none');
    expect(own('.disc-scroll-jump-btn').get('pointer-events')).toBe('auto');
    expect(own('.disc-jump-to-bottom').get('pointer-events')).toBe('auto');
  });

  it('rest out of sight and let taps through, unless a keyboard focus is on them', () => {
    const resting = '.disc-scroll-jump-stack[data-resting="true"]:not(:focus-within)';
    expect(own(resting).get('opacity')).toBe('0');
    expect(own(`${resting} .disc-scroll-jump-btn`).get('pointer-events')).toBe('none');
  });
});
