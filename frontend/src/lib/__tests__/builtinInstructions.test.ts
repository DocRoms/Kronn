// KT-2328 — the built-in profiles and directives, read in the UI language by
// their stable id. The backend ships them in English (one role in French): the
// lists and the English labels are checked against its files, so a renamed or
// new built-in fails here instead of showing a stale or raw name.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { AgentProfile, Directive } from '../../types/generated';
import { dictionaries } from '../i18n/testing';
import { BUILTIN_DIRECTIVE_IDS, BUILTIN_PROFILE_IDS, directiveNameOf, directiveText, profileText } from '../builtinInstructions';

const BACKEND = resolve(__dirname, '../../../../backend/src');

/** The ids a `const BUILTIN_…: &[…] = &[ … ];` block of the backend lists. */
function shippedIds(file: string, table: string): string[] {
  const source = readFileSync(resolve(BACKEND, file), 'utf8');
  const start = source.indexOf(`const ${table}:`);
  const block = source.slice(start, source.indexOf('];', start));
  return [...block.matchAll(/id: "([^"]+)"/g)].map(match => match[1]).sort();
}

function frontmatter(folder: string, id: string, field: string): string {
  const raw = readFileSync(resolve(BACKEND, folder, `${id}.md`), 'utf8');
  const value = raw.match(new RegExp(`^${field}: (.*)$`, 'm'))?.[1] ?? '';
  return value.replace(/^"(.*)"$/, '$1');
}

const translate = (locale: keyof typeof dictionaries) => (key: string) => dictionaries[locale][key as keyof typeof dictionaries.fr] ?? key;

describe('built-in profiles and directives', () => {
  it('know every built-in the backend ships, and no other', () => {
    expect(shippedIds('core/profiles.rs', 'BUILTIN_PROFILES')).toEqual([...BUILTIN_PROFILE_IDS].sort());
    expect(shippedIds('core/directives.rs', 'BUILTIN_DIRECTIVES')).toEqual([...BUILTIN_DIRECTIVE_IDS].sort());
  });

  it('read in English exactly as shipped, the French role of « batman » in French', () => {
    for (const id of BUILTIN_PROFILE_IDS) {
      expect(dictionaries.en[`builtin.profile.${id}.name` as keyof typeof dictionaries.en], id).toBe(frontmatter('profiles', id, 'name'));
      const shippedIn = id === 'batman' ? dictionaries.fr : dictionaries.en;
      expect(shippedIn[`builtin.profile.${id}.role` as keyof typeof dictionaries.en], id).toBe(frontmatter('profiles', id, 'role'));
    }
    for (const id of BUILTIN_DIRECTIVE_IDS) {
      expect(dictionaries.en[`builtin.directive.${id}.name` as keyof typeof dictionaries.en], id).toBe(frontmatter('directives', id, 'name'));
      expect(dictionaries.en[`builtin.directive.${id}.description` as keyof typeof dictionaries.en], id).toBe(frontmatter('directives', id, 'description'));
    }
  });

  it('show a built-in in French by its id, and a custom one as written', () => {
    const t = translate('fr');
    const qa = { id: 'qa-engineer', name: 'QA Engineer', role: 'QA Engineer', is_builtin: true } as AgentProfile;
    expect(profileText(qa, t)).toEqual({ name: 'Ingénieur qualité', role: 'Ingénieur qualité (QA)' });
    expect(profileText({ ...qa, is_builtin: false }, t)).toEqual({ name: 'QA Engineer', role: 'QA Engineer' });
    expect(profileText({ ...qa, id: 'a-later-builtin' }, t)).toEqual({ name: 'QA Engineer', role: 'QA Engineer' });

    const saver = { id: 'token-saver', name: 'Token Saver', description: 'Minimize token usage', is_builtin: true } as Directive;
    expect(directiveText(saver, t).name).toBe('Économie de tokens');
    expect(directiveText({ ...saver, is_builtin: false }, t)).toEqual({ name: 'Token Saver', description: 'Minimize token usage' });
    // A conflict names a directive by its id: shown by name, the id kept only when nothing names it.
    expect(directiveNameOf('verbose', [], t)).toBe('Détaillé');
    expect(directiveNameOf('mine', [{ ...saver, id: 'mine', name: 'Mine', is_builtin: false }], t)).toBe('Mine');
    expect(directiveNameOf('gone', [], t)).toBe('gone');
  });

  it('leave no English built-in name in French, beyond the role names Scrum keeps', () => {
    const kept = new Set(['Batman', 'Entrepreneur', 'Mentor', 'Product Owner', 'Scrum Master', 'SRE / DevOps']);
    const english = [
      ...BUILTIN_PROFILE_IDS.flatMap(id => [`builtin.profile.${id}.name`, `builtin.profile.${id}.role`]),
      ...BUILTIN_DIRECTIVE_IDS.flatMap(id => [`builtin.directive.${id}.name`, `builtin.directive.${id}.description`]),
    ].filter(key => {
      const fr = dictionaries.fr[key as keyof typeof dictionaries.fr];
      return fr === dictionaries.en[key as keyof typeof dictionaries.en] && !kept.has(fr);
    });
    expect(english).toEqual([]);
  });
});
