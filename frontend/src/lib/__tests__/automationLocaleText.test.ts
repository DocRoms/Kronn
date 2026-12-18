// KT-2328 — Automation texts in the four locales: no backtick, raw step type
// id, English word left in another locale, or straight apostrophe in French.
import { describe, expect, it } from 'vitest';
import { dictionaries } from '../i18n/testing';

type Locale = keyof typeof dictionaries;
const LOCALES = Object.keys(dictionaries) as Locale[];
const text = (locale: Locale, key: string) => (dictionaries[locale] as Record<string, string>)[key];

describe('the workflow wizard texts (KT-2328)', () => {
  it('names the step a launch variable comes from by its label, with no backtick', () => {
    for (const locale of LOCALES) {
      const hint = text(locale, 'wiz.wfVariablesHint');
      expect(hint, locale).not.toMatch(/`|ApiCall/);
      expect(hint, locale).toContain(text(locale, 'wiz.stepTypeApiCall'));
    }
  });

  it('writes the quick-start sources and the Exec patterns in Spanish', () => {
    for (const key of ['wiz.quickstart.source.starter', 'wiz.quickstart.source.preset', 'wiz.execSetupPresetPick']) {
      expect(text('es', key), key).not.toMatch(/\bpreset\b|^Demo plugin$/i);
    }
  });

  it('uses the typographic apostrophe in the French texts of this pass', () => {
    const keys = ['wiz.wfVariablesHint', 'exp.keepUrls.nothingLeft', 'orch.workerReason.notConfigured',
      ...Object.keys(dictionaries.fr).filter(key => key.startsWith('wiz.starter.chartbeatTop5.'))];
    for (const key of keys) expect(text('fr', key), key).not.toContain("'");
  });
});
