// KT-2373 — the update pill (RTK, ccusage) writes --kr-warning-ink on its own
// warning tint. The text holds 4.5:1 in every theme, at rest and on hover, over
// every opaque surface; the tints are read from the pill's rules themselves.
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { composite, contrastRatio, cssRules, loadThemes, stripComments, themeColor } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const THEMES = loadThemes(SRC);
const THEME_NAMES = ['dark', 'arcade', 'light', 'matrix', 'gotham', 'sakura', 'euronews'];
const SURFACES = ['--kr-bg-base', '--kr-bg-raised', '--kr-bg-surface', '--kr-bg-elevated'];

/** The warning-tint alphas the pill's rules paint (rest, hover and focus). */
function pillTints(): number[] {
  const css = stripComments(readFileSync(join(SRC, 'pages', 'SettingsPage.css'), 'utf8'));
  return cssRules(css)
    .filter(rule => rule.selector.includes('.set-compression-update-pill'))
    .flatMap(rule => [...rule.body.matchAll(/background:\s*rgba\(var\(--kr-warning-rgb\),\s*([\d.]+)\)/g)])
    .map(match => Number(match[1]));
}

describe('update pill contrast (KT-2373)', () => {
  it('paints its text in the warning ink, on a rest and a hover tint', () => {
    const css = stripComments(readFileSync(join(SRC, 'pages', 'SettingsPage.css'), 'utf8'));
    const rest = cssRules(css).find(rule => rule.selector === '.set-compression-update-pill');
    expect(rest?.body).toMatch(/color:\s*var\(--kr-warning-ink\)/);
    expect(pillTints().length).toBeGreaterThanOrEqual(2);
  });

  it('reads at WCAG AA in every theme, on every tint and opaque surface', () => {
    const misses: string[] = [];
    for (const theme of THEME_NAMES) {
      const tokens = THEMES.get(theme)!;
      const ink = themeColor(tokens, '--kr-warning-ink');
      const warning = themeColor(tokens, '--kr-warning');
      expect(ink, `${theme} --kr-warning-ink`).not.toBeNull();
      for (const surface of SURFACES) {
        for (const alpha of pillTints()) {
          const tint = composite({ ...warning!, a: alpha }, themeColor(tokens, surface)!);
          const ratio = contrastRatio(ink!, tint);
          if (ratio < 4.5) misses.push(`${theme} at ${alpha} on ${surface}: ${ratio.toFixed(2)}`);
        }
      }
    }
    expect(misses).toEqual([]);
  });
});
