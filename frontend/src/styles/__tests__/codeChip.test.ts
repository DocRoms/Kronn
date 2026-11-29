// KT-2149 — the `.code` chip (setup wizard: agent version, install command,
// full-access flag, scan path) must read in every theme. It once took the code
// block background, which light themes keep dark, under the inherited dark text.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SURFACE_TOKENS, composite, contrastRatio, cssRules, declarations, loadThemes, parseColor, resolveValue,
} from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const THEMES = loadThemes(SRC);

function codeChipRule(): Map<string, string> {
  const css = readFileSync(join(SRC, 'styles', 'components.css'), 'utf8');
  const rule = cssRules(css).find(r => r.selector.split(',').some(s => s.trim() === '.code'));
  if (!rule) throw new Error('no .code rule in styles/components.css');
  return new Map(declarations(rule.body));
}

describe('.code chip', () => {
  const rule = codeChipRule();

  it('sets its own text colour and background from tokens', () => {
    expect(rule.get('color')).toMatch(/^var\(--kr-/);
    expect(rule.get('background')).toMatch(/^var\(--kr-/);
  });

  it('keeps 4.5:1 text on every opaque surface of every theme', () => {
    const low: string[] = [];
    for (const [theme, tokens] of THEMES) {
      const text = parseColor(resolveValue(rule.get('color') ?? 'var(--kr-text-primary)', tokens));
      const chip = parseColor(resolveValue(rule.get('background') ?? 'transparent', tokens));
      expect(text, `${theme} text`).not.toBeNull();
      expect(chip, `${theme} background`).not.toBeNull();
      for (const surface of SURFACE_TOKENS) {
        const under = parseColor(resolveValue(`var(${surface})`, tokens));
        if (!under || under.a < 1) continue;
        const ratio = contrastRatio(text!, composite(chip!, under));
        if (ratio < 4.5) low.push(`${theme} on ${surface}: ${ratio.toFixed(2)}`);
      }
    }
    expect(low).toEqual([]);
  });
});
