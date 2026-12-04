// KT-2227 — a disabled « Suivant » / « Enregistrer » (.wf-next-btn) must look
// disabled, with the same treatment as `.btn:disabled`, and must not react to hover.
import { describe, it, expect } from 'vitest';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cssText } from '../../test/cssBlocks';
import { cssRules, declarations } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');

function ruleFor(file: string, selector: string): Map<string, string> {
  const rule = cssRules(cssText(join(SRC, file))).find(r => r.selector.split(',').some(s => s.trim() === selector));
  if (!rule) throw new Error(`no ${selector} rule in ${file}`);
  return new Map(declarations(rule.body));
}

describe('.wf-next-btn:disabled', () => {
  const rule = ruleFor('pages/WorkflowsPage.css', '.wf-next-btn:disabled');
  const btn = ruleFor('styles/components.css', '.btn:disabled');

  it('uses the design-system disabled look', () => {
    expect(rule.get('opacity')).toBe(btn.get('opacity'));
    expect(rule.get('cursor')).toBe('not-allowed');
  });

  it('has no hover or active effect that could apply while disabled', () => {
    const css = cssText(join(SRC, 'pages/WorkflowsPage.css'));
    expect(css).not.toMatch(/\.wf-next-btn:(hover|active)(?!:not\(:disabled\))/);
  });
});
