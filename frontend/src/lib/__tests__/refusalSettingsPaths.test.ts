// KT-2335 — a refusal that sends the user to Settings names the real path:
// the Settings page, then a section of that page, in the UI's own words.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { dictionaries } from '../i18n/testing';
import { SETTINGS_SECTIONS, SETTINGS_SUB_PAGES, type SettingsFieldDef } from '../routes';

const SEP = ' › ';

/** Controls a refusal names as a last step that the search does not index (a
 *  button), with the file of the section that draws each. */
const DRAWN_CONTROLS: Readonly<Record<string, { file: string; keys: readonly string[] }>> = {
  'settings-identity': { file: 'components/settings/IdentitySection.tsx', keys: ['contacts.pairingGenerate'] },
};

interface Section { title: string; controls: string[] }
interface Place { settings: string; pages: { title: string; sections: Section[] }[]; zh: boolean }

const longestFirst = (labels: string[]) => [...labels].sort((a, b) => b.length - a.length);
// A label stops where the text does, at the next step, or at a space or punctuation:
// « Identityx » is not « Identity ».
const stopsAt = (rest: string, label: string) =>
  rest.startsWith(label) && /^($|[\s›.,;:!?)）。，；：”」])/u.test(rest.slice(label.length));
const take = (rest: string, labels: string[]) => longestFirst(labels).find(label => stopsAt(rest, label));

/** What is wrong with each mention of Settings in `text`, and how many steps each real path names. */
function readPaths(text: string, place: Place): { wrong: string[]; depths: number[] } {
  const wrong: string[] = [];
  const depths: number[] = [];
  const { settings } = place;
  for (let at = text.indexOf(settings); at !== -1; at = text.indexOf(settings, at + settings.length)) {
    const rest = text.slice(at + settings.length);
    const shown = `${settings}${rest.slice(0, 60)}`;
    if (!rest.startsWith(SEP)) {
      // Named alone as a place. In Chinese the word is also the verb « set »,
      // so only a quoted « “设置” » counts there.
      const asPlace = place.zh ? text[at - 1] === '“' : stopsAt(rest, '');
      if (asPlace) wrong.push(`no path: ${shown}`);
      continue;
    }
    let after = rest.slice(SEP.length);
    const page = place.pages.find(p => p.title === take(after, place.pages.map(q => q.title)));
    if (!page) { wrong.push(`no such page: ${shown}`); continue; }
    after = after.slice(page.title.length);
    if (!after.startsWith(SEP)) { depths.push(1); continue; }
    after = after.slice(SEP.length);
    const section = page.sections.find(q => q.title === take(after, page.sections.map(r => r.title)));
    if (!section) { wrong.push(`no such section on « ${page.title} »: ${shown}`); continue; }
    after = after.slice(section.title.length);
    if (!after.startsWith(SEP)) { depths.push(2); continue; }
    // A last step names a control of that section by its own label.
    after = after.slice(SEP.length);
    const control = take(after, section.controls);
    if (!control) { wrong.push(`no such control in « ${section.title} »: ${shown}`); continue; }
    if (after.slice(control.length).startsWith(SEP)) wrong.push(`too deep: ${shown}`);
    else depths.push(3);
  }
  return { wrong, depths };
}

const wrongPaths = (text: string, place: Place) => readPaths(text, place).wrong;

const fieldKeys = (fields: readonly SettingsFieldDef[]) =>
  fields.flatMap(field => (typeof field === 'string' ? [field] : [field.label, ...field.also]));

function placeOf(code: string, dict: Record<string, string>): Place {
  return {
    settings: dict['nav.config'],
    pages: SETTINGS_SUB_PAGES.map(page => ({
      title: dict[`settings.pages.${page}.title`],
      sections: SETTINGS_SECTIONS.filter(s => s.page === page).map(s => ({
        title: dict[s.title],
        // The names the section draws, as the search indexes them, and the controls declared above.
        controls: [
          ...fieldKeys([...s.fields, ...(s.folds ?? []).flatMap(fold => fold.fields)]),
          ...(DRAWN_CONTROLS[s.id]?.keys ?? []),
        ].map(key => dict[key]).filter(label => !!label && !label.includes(SEP)),
      })),
    })),
    zh: code === 'zh',
  };
}

describe('refusal texts name a real Settings path', () => {
  for (const [code, dict] of Object.entries(dictionaries) as [string, Record<string, string>][]) {
    it(`in ${code}`, () => {
      const place = placeOf(code, dict);
      // An empty label would match anything.
      expect(place.settings).toBeTruthy();
      for (const page of place.pages) {
        expect(page.title).toBeTruthy();
        for (const section of page.sections) expect(section.title).toBeTruthy();
      }
      const refusals = Object.entries(dict).filter(([key]) => key.startsWith('refusal.'));
      const wrong = refusals.flatMap(([key, text]) => wrongPaths(text, place).map(problem => `${key}: ${problem}`));
      expect(wrong).toEqual([]);
      // The check reads paths at all: refusals do name some.
      expect(refusals.filter(([, text]) => text.includes(`${place.settings}${SEP}`)).length).toBeGreaterThan(5);
    });
  }
});

describe('refusal paths in every language', () => {
  // A translation names the same steps as the English text, no fewer.
  it('name as many steps as in English', () => {
    const en = dictionaries.en as Record<string, string>;
    const enPlace = placeOf('en', en);
    const shorter: string[] = [];
    for (const [code, dict] of Object.entries(dictionaries) as [string, Record<string, string>][]) {
      const place = placeOf(code, dict);
      for (const [key, text] of Object.entries(en)) {
        if (!key.startsWith('refusal.') || !dict[key]) continue;
        const want = readPaths(text, enPlace).depths;
        const got = readPaths(dict[key], place).depths;
        if (JSON.stringify(got) !== JSON.stringify(want)) shorter.push(`${code} ${key}: ${got} for ${want}`);
      }
    }
    expect(shorter).toEqual([]);
  });
});

describe('the path check itself', () => {
  const place = placeOf('en', dictionaries.en as Record<string, string>);
  it.each([
    'Install it in Settings › Agents and models › Agents, or choose another agent.',
    'Fix it in Settings › You › Identity.',
    'Turn it on (Settings › You).',
    'Ask for a pairing code (Settings › You › Identity › Generate a pairing code) and paste it here.',
  ])('accepts « %s »', text => {
    expect(wrongPaths(text, place)).toEqual([]);
  });
  it.each([
    ['a misspelt page', 'Install it in Settings › Agents and model › Agents.'],
    ['a section of another page', 'Install it in Settings › You › Agents.'],
    ['a label that runs on', 'Fix it in Settings › You › Identityx.'],
    ['a control no screen names', 'Fix it in Settings › You › Identity › Bogus button.'],
    ['a control of another section', 'Fix it in Settings › You › Identity › Agents.'],
    ['a fifth step', 'Fix it in Settings › You › Identity › Generate a pairing code › More.'],
    ['Settings with no path', 'Turn it on in Settings, then try again.'],
  ])('refuses %s', (_, text) => {
    expect(wrongPaths(text, place)).toHaveLength(1);
  });
  it('reads the longest page title first', () => {
    const nested: Place = {
      settings: 'Settings',
      pages: [
        { title: 'Agents', sections: [{ title: 'Keys', controls: [] }] },
        { title: 'Agents and models', sections: [{ title: 'Agents', controls: [] }] },
      ],
      zh: false,
    };
    expect(wrongPaths('in Settings › Agents and models › Agents.', nested)).toEqual([]);
    expect(wrongPaths('in Settings › Agents › Agents.', nested)).toHaveLength(1);
  });
  it('declares only controls their section draws', () => {
    const src = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
    for (const [id, { file, keys }] of Object.entries(DRAWN_CONTROLS)) {
      expect(SETTINGS_SECTIONS.some(section => section.id === id), id).toBe(true);
      const source = readFileSync(join(src, file), 'utf8');
      for (const key of keys) expect(source, `${file} draws ${key}`).toContain(`'${key}'`);
    }
  });
  it('lets the Chinese verb 设置 be, but not a quoted 设置 with no path', () => {
    const zh = placeOf('zh', dictionaries.zh as Record<string, string>);
    expect(wrongPaths('提交名称和邮箱需同时设置。', zh)).toEqual([]);
    expect(wrongPaths('请在“设置”中开启。', zh)).toHaveLength(1);
  });
});
