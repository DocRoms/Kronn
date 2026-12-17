// KT-2335 — a refusal that sends the user to Settings names the real path:
// the Settings page, then a section of that page, in the UI's own words.
import { describe, it, expect } from 'vitest';
import { dictionaries } from '../i18n/testing';
import { SETTINGS_SECTIONS, SETTINGS_SUB_PAGES } from '../routes';

const SEP = ' › ';

describe('refusal texts name a real Settings path', () => {
  for (const [code, dict] of Object.entries(dictionaries) as [string, Record<string, string>][]) {
    it(`in ${code}`, () => {
      const settings = dict['nav.config'];
      const pages = SETTINGS_SUB_PAGES.map(page => ({
        title: dict[`settings.pages.${page}.title`],
        sections: SETTINGS_SECTIONS.filter(s => s.page === page).map(s => dict[s.title]),
      }));
      const wrong: string[] = [];
      for (const [key, text] of Object.entries(dict)) {
        if (!key.startsWith('refusal.')) continue;
        let at = text.indexOf(settings);
        while (at !== -1) {
          const rest = text.slice(at + settings.length);
          // A path, or Settings named alone as a place (« “设置” »): the word
          // can also be a verb in a sentence.
          const named = rest.startsWith(SEP) || text[at - 1] === '“';
          const page = pages.find(p => rest.startsWith(`${SEP}${p.title}`));
          const after = page ? rest.slice(SEP.length + page.title.length) : '';
          // The page alone is a real path; a further step must be one of its sections.
          const real = page && (!after.startsWith(SEP) || page.sections.some(s => after.startsWith(`${SEP}${s}`)));
          if (named && !real) wrong.push(`${key}: ${settings}${rest.slice(0, 50)}`);
          at = text.indexOf(settings, at + settings.length);
        }
      }
      expect(wrong).toEqual([]);
    });
  }
});
