// The summaries Kronn stores name a dependency by its English kind (`Quick API`,
// `Quick Exec`): the interface reads each in the glossary term of its own
// language, for rows stored before the quick action rename and after.
import { describe, expect, it } from 'vitest';
import { localizeAutoDisableSummary } from '../autoDisableReason';
import { dictionaries } from '../i18n/testing';

type Dicts = Record<string, Record<string, string>>;
const TERM: Record<string, RegExp> = {
  en: /^(?:API|CLI) quick action /,
  fr: /^Action rapide (?:API|CLI) /,
  es: /^Acción rápida (?:API|CLI) /,
  zh: /(?:API|CLI) 快捷操作/,
};

describe('a stored summary naming a quick action', () => {
  const STORED = [
    'Quick API « Météo » edited by Codex',
    'Quick Exec « lint » edited by an agent',
    'Quick API « Météo » created by Codex (shadows a shared reference)',
    'Quick Exec « lint » created by import (shadows a shared reference)',
  ];

  it('reads the glossary term in every language, never the former name', () => {
    for (const [locale, dict] of Object.entries(dictionaries as Dicts)) {
      const t = (key: string, ...args: (string | number)[]) =>
        (dict[key] ?? key).replace(/\{(\d+)\}/g, (_, index) => String(args[Number(index)]));
      for (const summary of STORED) {
        const text = localizeAutoDisableSummary(summary, 'Codex', t) ?? '';
        expect(text, `${locale}: ${summary}`).toMatch(TERM[locale]);
        expect(text, `${locale}: ${summary}`).not.toMatch(/Quick (?:API|Exec)|wf\.autoDisabled/);
        expect(text, `${locale}: ${summary}`).toMatch(/Météo|lint/);
      }
    }
  });

  it('keeps the Quick Prompt and Skill names', () => {
    const t = (key: string, ...args: (string | number)[]) =>
      ((dictionaries as Dicts)['fr'][key] ?? key).replace(/\{(\d+)\}/g, (_, index) => String(args[Number(index)]));
    expect(localizeAutoDisableSummary('Quick Prompt « Revue » edited by Codex', '', t)).toBe('Quick Prompt « Revue » modifié par Codex');
    expect(localizeAutoDisableSummary('Skill « Style » edited by an agent', '', t)).toBe('Skill « Style » modifié par un agent');
  });
});
