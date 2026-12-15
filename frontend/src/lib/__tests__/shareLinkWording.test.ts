// KT-2371 — what the settings say a member receives is what the code
// does, in every language.
import { describe, it, expect } from 'vitest';
import { dictionaries } from '../i18n/testing';

type Locale = keyof typeof dictionaries;
const LOCALES = Object.keys(dictionaries) as Locale[];
const words = (locale: Locale) => dictionaries[locale] as Record<string, string>;

describe('the share line of each member', () => {
  // A deleted contact gets the discussion back only once paired again, from
  // its card, and that give-back asks for the code like any share.
  it.each(LOCALES)('a deleted contact: pair it again, give it back from its card, with the code (%s)', locale => {
    const text = words(locale)['disc.shareLink.deleted'];
    const expected = {
      en: ['Pair it again', 'card', 'code'],
      fr: ['Appairez-le de nouveau', 'fiche', 'code'],
      es: ['Vuelve a emparejarlo', 'tarjeta', 'código'],
      zh: ['重新配对', '卡片', '验证码'],
    }[locale];
    for (const part of expected) expect(text).toContain(part);
  });

  // Delivered at reconnection, by the catch-up of the link.
  it.each(LOCALES)('an offline member receives the messages when it reconnects (%s)', locale => {
    const text = words(locale)['disc.shareLink.offline'];
    const expected = {
      en: 'when it reconnects',
      fr: 'à sa reconnexion',
      es: 'al reconectarse',
      zh: '重新连接后',
    }[locale];
    expect(text).toContain(expected);
  });
});
