// KT-2394 — the create form's documents drop zone shows its border in every
// theme, as the workflow import drop zone does: `--kr-border` vanished on the
// dark modal surface.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { composite, contrastRatio, cssRules, declarations, loadThemes, parseColor, resolveValue } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');

function declaration(file: string, selector: string, property: string): string | undefined {
  const css = readFileSync(join(SRC, file), 'utf8');
  const rule = cssRules(css).find(r => r.selector === selector);
  return rule ? new Map(declarations(rule.body)).get(property) : undefined;
}

describe('the documents drop zone', () => {
  const border = declaration('pages/Dashboard.css', '.dash-drop-zone', 'border') ?? '';

  it('has the import drop zone border', () => {
    expect(border).toBe(declaration('pages/WorkflowsPage.css', '.wf-import-dropzone', 'border'));
  });

  it('shows its border on the modal surface of every theme', () => {
    const colour = border.match(/var\(--kr-[a-z-]+\)/)?.[0] ?? '';
    const faint: string[] = [];
    for (const [theme, tokens] of loadThemes(SRC)) {
      const line = parseColor(resolveValue(colour, tokens));
      const surface = parseColor(resolveValue('var(--kr-bg-elevated)', tokens));
      expect(line, theme).not.toBeNull();
      expect(surface, theme).not.toBeNull();
      const ratio = contrastRatio(composite(line!, surface!), surface!);
      if (ratio < 1.3) faint.push(`${theme}: ${ratio.toFixed(2)}`);
    }
    expect(faint).toEqual([]);
  });
});
