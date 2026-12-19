// KT-2353 — the « Publier N PR » card reads at WCAG AA (4.5:1) in every theme.
// The light capture measured the insertion count at 4.32:1: the status green
// on a row of a pending card. Grounds are composed as the browser paints them:
// the row's tint over the card, over the orchestrator bubble the card is posted
// in, at its strongest violet stop, over the thread's surface (`.disc-chat-area`).
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  composite, contrastRatio, cssRules, declarations, loadThemes, parseColor, resolveValue,
  themeColor, type Rgba, type ThemeTokens,
} from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const THEMES = loadThemes(SRC);
const read = (...path: string[]) => cssRules(readFileSync(join(SRC, ...path), 'utf8'));
const CARD_RULES = read('components', 'PublishCard.css');
const RULES = [...read('pages', 'DiscussionsPage.css'), ...read('components', 'ui', 'ThreadCard.css'), ...CARD_RULES];

const BUBBLE = '.disc-msg-bubble[data-role="orchestrator"]';
const PENDING = '.ui-thread-card[data-state="pending"]';
const CARD_PENDING = '.ui-thread-card.publish-card[data-state="pending"]';

/** The last value of `prop` in the rules written exactly as `selector`. */
function declared(selector: string, prop: string): string | null {
  let value: string | null = null;
  for (const rule of RULES) {
    if (!rule.selector.split(',').map(s => s.trim()).includes(selector)) continue;
    for (const [name, v] of declarations(rule.body)) if (name === prop) value = v;
  }
  return value;
}

function must(selector: string, prop: string): string {
  const value = declared(selector, prop);
  if (!value) throw new Error(`${selector} declares no ${prop}`);
  return value;
}

function paint(selector: string, prop: string, tokens: ThemeTokens): Rgba {
  const value = must(selector, prop);
  const color = parseColor(resolveValue(value, tokens));
  if (!color) throw new Error(`${selector} ${prop} is ${value}, not a colour`);
  return color;
}

/** The colour a background paints; a gradient at its strongest stop. */
function fill(value: string, tokens: ThemeTokens): Rgba {
  const stops = (resolveValue(value, tokens).match(/rgba?\([^()]*\)|#[0-9a-f]{3,8}\b/gi) ?? [])
    .map(parseColor)
    .filter((stop): stop is Rgba => stop !== null);
  if (!stops.length) throw new Error(`${value} paints no colour`);
  return stops.reduce((strongest, stop) => (stop.a > strongest.a ? stop : strongest));
}

type Ground = [string, Rgba];

/** One layer over another as the browser paints it: each channel to a byte.
 *  Unrounded, matrix's error text read 4.50 on a pending card's row; painted, 4.49. */
function over(top: Rgba, under: Rgba): Rgba {
  const { r, g, b } = composite(top, under);
  return { r: Math.round(r), g: Math.round(g), b: Math.round(b), a: 1 };
}

function cards(tokens: ThemeTokens): Ground[] {
  const thread = themeColor(tokens, '--kr-bg-surface')!;
  const bubble = over(fill(must(BUBBLE, 'background'), tokens), thread);
  // The card's own rule wins over ThreadCard's; its image lies over its colour.
  let pending = over(fill(declared(CARD_PENDING, 'background-color') ?? must(PENDING, 'background-color'), tokens), bubble);
  const tint = declared(CARD_PENDING, 'background-image');
  if (tint) pending = over(fill(tint, tokens), pending);
  return [
    ['pending card', pending],
    ['settled card', over(fill(must('.ui-thread-card', 'background-color'), tokens), bubble)],
  ];
}

const rows = (tokens: ThemeTokens): Ground[] => cards(tokens).map(([name, card]) =>
  [`row of a ${name}`, over(paint('.publish-card__repository', 'background', tokens), card)]);

function misses(selectors: string[], grounds: (tokens: ThemeTokens) => Ground[]): string[] {
  const out: string[] = [];
  for (const [theme, tokens] of THEMES) {
    for (const selector of selectors) {
      const text = paint(selector, 'color', tokens);
      for (const [name, ground] of grounds(tokens)) {
        const ratio = contrastRatio(text, ground);
        if (ratio < 4.5) out.push(`${theme} ${selector} on a ${name}: ${ratio.toFixed(2)}`);
      }
    }
  }
  return out;
}

describe('publication card contrast (KT-2353)', () => {
  it('measures every theme', () => {
    expect([...THEMES.keys()].sort()).toEqual(['arcade', 'dark', 'euronews', 'gotham', 'light', 'matrix', 'sakura']);
  });

  it('reads the insertion and deletion counts at 4.5:1 on a row', () => {
    expect(misses(['.publish-card__plus', '.publish-card__minus'], rows)).toEqual([]);
  });

  it('reads every other text of a row at 4.5:1, a failed outcome and a problem included', () => {
    expect(misses([
      '.publish-card__name', '.publish-card__branch', '.publish-card__facts', '.publish-card__tasks',
      '.publish-card__detail', '.publish-card__problem', '.publish-card__link',
      ".publish-card__result[data-outcome='failed'] .publish-card__outcome",
    ], rows)).toEqual([]);
  });

  it('reads the texts written on the card itself at 4.5:1', () => {
    expect(misses([
      '.publish-card__intro', '.publish-card__empty', '.publish-card__draft', '.publish-card__loading',
      '.publish-card__error',
    ], cards)).toEqual([]);
  });

  it('measures under the bubble at its strongest violet stop', () => {
    expect(fill(must(BUBBLE, 'background'), THEMES.get('dark')!).a).toBe(0.1);
  });

  it('fades no text of the card: a blocked row says why in full contrast', () => {
    const fading = CARD_RULES.flatMap(rule => declarations(rule.body)
      .filter(([name, value]) => name === 'opacity' || (name === 'filter' && /opacity/.test(value)))
      .map(([name, value]) => `${rule.selector} ${name}: ${value}`));
    expect(fading).toEqual([]);
  });
});
