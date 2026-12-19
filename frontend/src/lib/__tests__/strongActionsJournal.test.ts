// KT-2355 — the access journal knows a plugin save by its route and id, never
// its body: the line names the reach or the launch, not « widen the reach ».
import { describe, expect, it } from 'vitest';
import { journalActionText } from '../strongActions';
import { dictionaries } from '../i18n/testing';

const translate = (locale: keyof typeof dictionaries) => (key: string, ...args: (string | number)[]) =>
  args.reduce<string>((text, arg, index) => text.replace(`{${index}}`, String(arg)), dictionaries[locale][key] ?? key);

describe('the journal line of a proven plugin save', () => {
  it.each([
    ['fr', 'Modifier la portée ou le lancement d\'un plugin', 'Élargir la portée'],
    ['en', 'Change the reach or the launch of a plugin', 'Widen where'],
  ] as const)('names the reach or the launch in %s', (locale, words, widen) => {
    const line = journalActionText(translate(locale), 'PATCH /api/mcps/configs/{id}', 'x');
    expect(line).toContain(words);
    expect(line).not.toContain(widen);
  });

  it('names an approval and a creation by what they run', () => {
    const t = translate('fr');
    expect(journalActionText(t, 'POST /api/mcps/configs/{id}/approve-launch', 'x')).toContain('Approuver le lancement');
    expect(journalActionText(t, 'POST /api/mcps/configs', '-')).toBe('Ajouter un plugin qui lance une commande sur votre machine');
  });
});
