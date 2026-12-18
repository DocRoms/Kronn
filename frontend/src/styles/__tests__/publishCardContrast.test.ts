// KT-2353 — the « Publier N PR » card reads at WCAG AA (4.5:1) in every theme.
// The light capture measured the insertion count at 4.32:1: the status green
// on a row of a pending card. Grounds are composed as the browser paints them:
// the row's tint over the card's, over the thread's surface (`.disc-chat-area`).
// The bubble's own tint is not counted, as in the capture.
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
const RULES = [
  ...cssRules(readFileSync(join(SRC, 'components', 'ui', 'ThreadCard.css'), 'utf8')),
  ...cssRules(readFileSync(join(SRC, 'components', 'PublishCard.css'), 'utf8')),
];

/** The last value of `prop` in the rules written exactly as `selector`. */
function declared(selector: string, prop: string): string | null {
  let value: string | null = null;
  for (const rule of RULES) {
    if (!rule.selector.split(',').map(s => s.trim()).includes(selector)) continue;
    for (const [name, v] of declarations(rule.body)) if (name === prop) value = v;
  }
  return value;
}

function paint(selector: string, prop: string, tokens: ThemeTokens): Rgba {
  const value = declared(selector, prop);
  const color = value && parseColor(resolveValue(value, tokens));
  if (!color) throw new Error(`${selector} ${prop} is ${value ?? 'not declared'}, not a colour`);
  return color;
}

type Ground = [string, Rgba];

function cards(tokens: ThemeTokens): Ground[] {
  const thread = themeColor(tokens, '--kr-bg-surface')!;
  return [
    ['pending card', composite(paint('.ui-thread-card[data-state="pending"]', 'background-color', tokens), thread)],
    ['settled card', composite(paint('.ui-thread-card', 'background-color', tokens), thread)],
  ];
}

const rows = (tokens: ThemeTokens): Ground[] => cards(tokens).map(([name, card]) =>
  [`row of a ${name}`, composite(paint('.publish-card__repository', 'background', tokens), card)]);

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

  it('marks a blocked row without fading the sentence that says why', () => {
    expect(declared('.publish-card__repository[data-blocked]', 'opacity')).toBeNull();
  });
});
