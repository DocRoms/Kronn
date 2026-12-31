// KT-2394 — on a phone the app bar shows every tab, the bell and help whole,
// each at least 44px wide and tall: the tabs take a second row of their own,
// a count sits on its icon's corner, and the pages under the bar take the
// height it publishes, on every screen.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cssRules, declarations, loadThemes, resolveValue, stripComments } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const PHONE = '@media (max-width: 639px)';

/** The rules of every block of a stylesheet under one media query, by default the phone's
    (`@media (max-width: 639px)`, below --kr-bp-sm). */
function phoneRules(file: string, query = PHONE): Map<string, Map<string, string>> {
  const css = readFileSync(join(SRC, file), 'utf8');
  const rules = new Map<string, Map<string, string>>();
  for (let at = css.indexOf(query); at !== -1; at = css.indexOf(query, at + 1)) {
    const open = css.indexOf('{', at);
    let depth = 1;
    let end = open + 1;
    for (; depth > 0 && end < css.length; end += 1) {
      if (css[end] === '{') depth += 1;
      else if (css[end] === '}') depth -= 1;
    }
    for (const rule of cssRules(css.slice(open + 1, end - 1))) {
      for (const selector of rule.selector.split(',').map(s => s.trim())) {
        rules.set(selector, new Map([...(rules.get(selector) ?? []), ...declarations(rule.body)]));
      }
    }
  }
  return rules;
}

/** The rules of a stylesheet outside any at-rule block, the later declaration winning. */
function baseRules(file: string): Map<string, Map<string, string>> {
  let css = stripComments(readFileSync(join(SRC, file), 'utf8'));
  for (let at = css.indexOf('@'); at !== -1; at = css.indexOf('@')) {
    let depth = 0;
    let end = css.indexOf('{', at);
    do {
      if (css[end] === '{') depth += 1;
      else if (css[end] === '}') depth -= 1;
      end += 1;
    } while (depth > 0 && end < css.length);
    css = css.slice(0, at) + css.slice(end);
  }
  const rules = new Map<string, Map<string, string>>();
  for (const rule of cssRules(css)) {
    for (const selector of rule.selector.split(',').map(s => s.trim())) {
      rules.set(selector, new Map([...(rules.get(selector) ?? []), ...declarations(rule.body)]));
    }
  }
  return rules;
}

const px = (value: string) => {
  const tokens = loadThemes(SRC).get('dark')!;
  return Number.parseFloat(resolveValue(value, tokens));
};

describe('the app bar on a phone', () => {
  const rules = phoneRules('pages/Dashboard.css');
  const rule = (selector: string) => rules.get(selector) ?? new Map<string, string>();

  it('gives the tabs a row of their own', () => {
    expect(rule('.dash-nav').get('flex-wrap')).toBe('wrap');
    expect(rule('.dash-nav-tabs[data-mobile="true"]').get('flex')).toBe('1 0 100%');
    expect(rule('.dash-nav-tabs[data-mobile="true"]').get('order')).toBe('1');
  });

  it('makes every tab, the bell and help a 44px target', () => {
    const tab = rule('.dash-nav-tabs .dash-nav-btn[data-mobile="true"]');
    expect(tab.get('flex')).toBe('1 1 44px');
    expect(tab.get('min-height')).toBe('44px');
    for (const selector of ['.dash-nav > .dash-nav-btn', '.dash-nav-activity-btn']) {
      expect(rule(selector).get('min-width'), selector).toBe('44px');
      expect(rule(selector).get('min-height'), selector).toBe('44px');
    }
  });

  it('fits the eight tabs at 44px in a 360px window, and all of them in a narrower one', () => {
    const [block, inline = block] = rule('.dash-nav').get('padding')!.split(/\s+/);
    expect(8 * 44 + 2 * px(inline!)).toBeLessThanOrEqual(360);
    const tab = rule('.dash-nav-tabs .dash-nav-btn[data-mobile="true"]');
    expect(tab.get('min-width')).toBe('0');
    expect(tab.get('padding-inline')).toBe('0');
  });
});

describe('a count on a tab', () => {
  const base = baseRules('pages/Dashboard.css');
  const rule = (selector: string) => base.get(selector) ?? new Map<string, string>();

  it('never squeezes the icon', () => {
    expect(rule('.dash-nav-btn > svg').get('flex-shrink')).toBe('0');
  });

  it('follows a label in the flow, never over it (KT-1711)', () => {
    expect(rule('.dash-nav-badge').get('position')).toBeUndefined();
    expect(rule('.dash-nav-badge').get('flex')).toBe('0 0 auto');
  });

  it('sits on the corner of an icon-only tab\'s icon, out of the flow and of the taps', () => {
    const badge = rule('.dash-nav-btn[data-mobile="true"] .dash-nav-badge');
    expect(badge.get('position')).toBe('absolute');
    expect(badge.get('pointer-events')).toBe('none');
    // From the tab's centre: above the 16px icon's top edge, right of its centre.
    const top = /^calc\(50% - (.+)\)$/.exec(badge.get('top') ?? '')?.[1];
    const left = /^calc\(50% \+ (.+)\)$/.exec(badge.get('left') ?? '')?.[1];
    expect(px(top!)).toBeGreaterThan(8);
    expect(px(left!)).toBeGreaterThan(0);
    // A « 99+ » (26px) on a 44px tab stays clear of the next tab's icon.
    const tab = Number.parseFloat(rule('.dash-nav-btn[data-mobile="true"]').get('min-width')!);
    expect(tab).toBe(44);
    expect(tab / 2 + px(left!) + 26).toBeLessThan(tab + tab / 2 - 8);
  });
});

describe('the pages under the bar', () => {
  it.each([
    ['pages/Dashboard.css', '.project-page'],
    ['pages/DiscussionsPage.css', '.disc-root'],
    ['pages/PlanningPage.css', '.planning-page'],
    ['pages/PagesPage.css', '.live-pages'],
    ['pages/McpPage.css', '.mcp-page'],
    ['pages/WorkflowsPage.css', '.automation-page'],
  ])('%s keeps %s under the bar it publishes, on every screen', (file, selector) => {
    expect(baseRules(file).get(selector)?.get('height')).toBe('calc(100vh - var(--app-bar-h, 56px))');
    expect(phoneRules(file).get(selector)?.get('height')).toBeUndefined();
  });

  it.each([
    ['pages/Dashboard.css', '.project-shell'],
    ['pages/McpPage.css', '.mcp-plugin-shell'],
  ])('%s lets %s shrink with a short screen', (file, selector) => {
    expect(baseRules(file).get(selector)?.get('min-height')).toBe('0');
  });
});

describe('a project on a phone on its side', () => {
  const rules = phoneRules('pages/Dashboard.css', '@media (max-width: 767px) and (max-height: 480px)');
  const rule = (selector: string) => rules.get(selector) ?? new Map<string, string>();
  const listClosed = ':not(:has(.collection-shell-sidebar))';

  it('flows with the page instead of nesting scrolls while its list is closed', () => {
    expect(rule(`.project-page${listClosed}`).get('height')).toBe('auto');
    expect(rule(`.project-shell${listClosed}`).get('overflow')).toBe('visible');
    expect(rule(`.project-shell${listClosed} .collection-shell`).get('overflow')).toBe('visible');
    expect(rule('.project-shell .collection-shell-detail').get('overflow')).toBe('visible');
    expect(rule('.project-detail-card').get('height')).toBe('auto');
    const body = rule('.project-detail-card .dash-card-body');
    expect(body.get('flex')).toBe('none');
    expect(body.get('overflow-y')).toBe('visible');
  });

  it('keeps the header and the tabs whole', () => {
    for (const selector of ['.project-detail-card > .ui-header', '.project-detail-tabs']) {
      expect(rule(selector).get('flex-shrink'), selector).toBe('0');
    }
  });
});

describe('a list drawer on a phone on its side', () => {
  const rules = phoneRules('components/CollectionShell.css', '@media (max-width: 767px) and (max-height: 480px)');
  const drawer = '.collection-shell-sidebar[data-mobile="true"]';
  const rule = (selector: string) => rules.get(selector) ?? new Map<string, string>();

  it('puts the list\'s actions on the search\'s row and gives the list the rest', () => {
    expect(rule(drawer).get('display')).toBe('grid');
    expect(rule(drawer).get('grid-template-columns')).toBe('minmax(0, 1fr) auto');
    expect(rule(drawer).get('grid-template-rows')).toBe('auto minmax(0, 1fr)');
    expect(rule(`${drawer} > *`).get('grid-column')).toBe('1 / -1');
    expect(rule(`${drawer} > .collection-shell-header`).get('grid-area')).toBe('1 / 1');
    expect(rule(`${drawer} > .collection-shell-titlebar`).get('grid-area')).toBe('1 / 2');
  });

  it('sets the keyboard hints aside and keeps the title for assistive technology', () => {
    expect(rule(`${drawer} .disc-sidebar-footer`).get('display')).toBe('none');
    expect(rule(`${drawer} .collection-shell-title`).get('clip-path')).toBe('inset(50%)');
    expect(rule(`${drawer} .collection-shell-title`).get('display')).toBeUndefined();
  });
});

describe('a project on a phone held upright, its list closed', () => {
  const rules = phoneRules('pages/Dashboard.css', '@media (max-width: 767px) and (min-height: 481px)');
  const rule = (selector: string) => rules.get(selector) ?? new Map<string, string>();
  const mobile = '.project-shell .collection-shell[data-mobile="true"]';

  // KT-2321 — the card took the whole detail under the opener, so the detail
  // scrolled by the opener's height and the sticky opener covered the header.
  it('stacks the opener above a card that fills the rest, so nothing scrolls under the opener', () => {
    const detail = `${mobile} > .collection-shell-detail`;
    expect(rule(detail).get('display')).toBe('flex');
    expect(rule(detail).get('flex-direction')).toBe('column');
    const opener = rule(`${detail} > .collection-shell-open`);
    expect(opener.get('flex')).toBe('0 0 auto');
    expect(opener.get('align-self')).toBe('flex-start');
    const card = rule(`${detail} > .collection-shell-open + .project-detail-card`);
    expect(card.get('flex')).toBe('1 1 0');
    expect(card.get('height')).toBe('auto');
    expect(card.get('min-height')).toBe('0');
  });
});
