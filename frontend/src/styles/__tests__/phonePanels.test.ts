// KT-2398 — a panel over a phone list hides all of it: the new discussion panel
// takes the list drawer's box, and the creation sheets start under the bar as
// tall as it publishes, never over its second row of tabs.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cssRules, declarations, stripComments } from '../themeAudit';
import { BREAKPOINTS } from '../designTokens';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');

type Rule = { media: string | null; selector: string; decls: Array<[string, string]> };

/** Every rule of a stylesheet in source order, with the media block it sits in. */
function rules(file: string): Rule[] {
  const css = stripComments(readFileSync(join(SRC, file), 'utf8'));
  const out: Rule[] = [];
  for (let at = 0, open = css.indexOf('{'); open !== -1; open = css.indexOf('{', at)) {
    const prelude = css.slice(at, open).trim().replace(/\s+/g, ' ');
    let depth = 1;
    let end = open + 1;
    for (; depth > 0 && end < css.length; end += 1) {
      if (css[end] === '{') depth += 1;
      else if (css[end] === '}') depth -= 1;
    }
    const body = css.slice(open + 1, end - 1);
    const media = prelude.startsWith('@media') ? prelude : null;
    for (const rule of media ? cssRules(body) : [{ selector: prelude, body }]) {
      for (const selector of rule.selector.split(',').map(s => s.trim())) {
        out.push({ media, selector, decls: declarations(rule.body) });
      }
    }
    at = end;
  }
  return out;
}

/** What a selector's own rules give at a window width, the later rule winning. */
function at(file: string, selector: string, width: number): Map<string, string> {
  const applies = (media: string | null) => {
    if (!media) return true;
    const [, bound, px] = /^@media \((max|min)-width: (\d+)px\)$/.exec(media) ?? [];
    if (!bound) return false;
    return bound === 'max' ? width <= Number(px) : width >= Number(px);
  };
  const result = new Map<string, string>();
  for (const rule of rules(file)) {
    if (rule.selector === selector && applies(rule.media)) rule.decls.forEach(([p, v]) => result.set(p, v));
  }
  return result;
}

const DISCUSSIONS = 'pages/DiscussionsPage.css';
// The discussions list is a fixed drawer while useIsMobile() holds: below --kr-bp-md.
const DRAWER = '.disc-sidebar[data-mobile="true"]';

describe('the new discussion panel over the phone list', () => {
  it.each([360, 400, 640, BREAKPOINTS.md - 1])('takes the drawer\'s box at %ipx', width => {
    const drawer = at(DISCUSSIONS, DRAWER, width);
    expect(drawer.get('position')).toBe('fixed');
    const overlay = at(DISCUSSIONS, '.disc-new-overlay', width);
    expect(overlay.get('position')).toBe('fixed');
    expect(overlay.get('inset')).toBe(drawer.get('inset'));
    expect(overlay.get('height')).toBe('auto');
    expect(overlay.get('max-height')).toBe('none');
    const card = at(DISCUSSIONS, '.disc-new-card', width);
    expect(card.get('height')).toBe('100%');
    expect(card.get('max-height')).toBe('none');
  });

  it('stays in the page beside the list from --kr-bp-md', () => {
    expect(at(DISCUSSIONS, '.disc-new-overlay', BREAKPOINTS.md).get('position')).toBe('relative');
  });
});

describe('the creation sheets on a phone', () => {
  it.each([
    ['pages/PlanningPage.css', '.planning-create-modal-backdrop', '.planning-create-modal'],
    ['pages/McpPage.css', '.mcp-add-modal-backdrop', '.mcp-add-modal'],
  ])('%s starts under the bar it publishes', (file, backdrop, sheet) => {
    expect(at(file, backdrop, 360).get('inset')).toBe('var(--app-bar-h, 56px) 0 0');
    expect(at(file, sheet, 360).get('max-height')).toBe('calc(100dvh - var(--app-bar-h, 56px))');
  });
});
