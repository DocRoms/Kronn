// The "Stopped by a guard" notice of RunDetail: its heading is 11 px bold text on
// a warning tint laid over the page. Axe measured the warning colour itself at
// 3.94:1 there in the light theme (#b45309 on the composed #e9e3df), below WCAG
// AA. This test reads the real CSS: it composes the notice's tint over every
// surface it can sit on, in every theme, and measures the heading's colour on it.

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const TOKENS = readFileSync(join(__dirname, '..', 'tokens.css'), 'utf8');
const PAGE = readFileSync(join(__dirname, '..', '..', 'pages', 'WorkflowsPage.css'), 'utf8');
const MIN_CONTRAST = 4.5;
const SURFACES = ['kr-bg-base', 'kr-bg-raised', 'kr-bg-surface', 'kr-bg-elevated'];

type Rgb = [number, number, number];

function hex(value: string): Rgb | null {
  let digits = value.trim().replace('#', '');
  if (digits.length === 3) digits = digits.split('').map((c) => c + c).join('');
  if (!/^[0-9a-fA-F]{6}$/.test(digits)) return null;
  return [0, 2, 4].map((at) => parseInt(digits.slice(at, at + 2), 16)) as Rgb;
}

function luminance([r, g, b]: Rgb): number {
  const [lr, lg, lb] = [r, g, b].map((channel) => {
    const part = channel / 255;
    return part <= 0.03928 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
}

function contrast(a: Rgb, b: Rgb): number {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light + 0.05) / (dark + 0.05);
}

function themeBlocks(): Map<string, string> {
  const blocks = new Map<string, string>();
  const pattern = /(:root(?:\[data-theme="[^"]+"\])?)\s*\{([^}]*)\}/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(TOKENS)) !== null) {
    if (match[2].includes('--kr-warning:')) blocks.set(match[1], match[2]);
  }
  return blocks;
}

function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(PAGE);
  if (!match) throw new Error(`no ${selector} rule in WorkflowsPage.css`);
  return match[1];
}

/** A token's raw value in `theme`, falling back to the default `:root` block. */
function raw(theme: string, base: string, name: string): string | null {
  for (const block of [theme, base]) {
    const match = new RegExp(`--${name}:\\s*([^;]+);`).exec(block);
    if (match) return match[1].replace(/\/\*.*?\*\//g, '').trim();
  }
  return null;
}

function color(theme: string, base: string, name: string): Rgb | null {
  const value = raw(theme, base, name);
  if (value === null) return null;
  const alias = /^var\(--([\w-]+)\)$/.exec(value);
  return alias ? color(theme, base, alias[1]) : hex(value);
}

const background = rule('.wf-guard-stop');
const tint = /rgba\(var\(--([\w-]+)\),\s*([\d.]+)\)/.exec(background);
const heading = /color:\s*var\(--([\w-]+)\)/.exec(rule('.wf-guard-stop strong'));

function composed(theme: string, base: string, surface: Rgb): Rgb {
  const [, rgbToken, alpha] = tint!;
  const over = raw(theme, base, rgbToken)!.split(',').map((part) => Number(part.trim()));
  const a = Number(alpha);
  return surface.map((channel, i) => Math.round(over[i] * a + channel * (1 - a))) as Rgb;
}

describe('guard notice contrast', () => {
  const themes = themeBlocks();
  const base = themes.get(':root')!;

  it('reads the notice rules and the themes', () => {
    expect(themes.size).toBeGreaterThanOrEqual(5);
    expect(tint).not.toBeNull();
    expect(heading).not.toBeNull();
  });

  it('would catch the warning colour reported by Axe on the light theme', () => {
    const light = themes.get(':root[data-theme="light"]')!;
    const surface = color(light, base, 'kr-bg-raised')!;
    const warning = color(light, base, 'kr-warning')!;
    expect(contrast(warning, composed(light, base, surface))).toBeLessThan(MIN_CONTRAST);
  });

  for (const [selector, theme] of themeBlocks()) {
    it(`keeps the heading readable on the tinted notice in ${selector}`, () => {
      const text = color(theme, base, heading![1]);
      expect(text, `${heading![1]} in ${selector}`).not.toBeNull();
      for (const name of SURFACES) {
        const surface = color(theme, base, name);
        if (!surface) continue;
        const ratio = contrast(text!, composed(theme, base, surface));
        expect(ratio, `${heading![1]} on ${name} + tint in ${selector}`).toBeGreaterThanOrEqual(MIN_CONTRAST);
      }
    });
  }
});
