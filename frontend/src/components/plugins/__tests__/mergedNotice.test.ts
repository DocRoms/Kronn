import { describe, expect, it } from 'vitest';
import { dictionaries } from '../../../lib/i18n/testing';
import { pluralForm } from '../../../lib/i18n/plural';
import { mergedNotice, scopeBeforeMerge } from '../mcpPageHelpers';

const t = (key: string, ...args: (string | number)[]) =>
  args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), dictionaries.fr[key] ?? key);
const tp = (key: string, count: number, ...args: (string | number)[]) =>
  t(`${key}.${pluralForm('fr', count)}`, count, ...args);
const config = {
  label: 'GitHub',
  is_global: false,
  include_general: false,
  project_ids: [] as string[],
  host_sync: 'None' as const,
};

describe('mergedNotice (KT-2333)', () => {
  it('names where the existing plugin is already active', () => {
    expect(mergedNotice(t, tp, { ...config, is_global: true, include_general: true }))
      .toMatch(/^« GitHub » existait déjà .* Il est déjà actif dans Général et tous les projets\.$/);
    expect(mergedNotice(t, tp, { ...config, project_ids: ['p1'] }))
      .toMatch(/Il est déjà actif dans 1 projet\.$/);
  });

  it('counts every project it had before, the ones just ticked included', () => {
    const merged = { ...config, id: 'c1', merged_into_existing: 'c1', project_ids: ['p1', 'p2', 'p3', 'p4'] };
    const cached = [{ ...config, id: 'c1', project_ids: ['p1', 'p2', 'p3'] }];
    expect(mergedNotice(t, tp, scopeBeforeMerge(merged, cached, ['p3', 'p4'])))
      .toMatch(/Il est déjà actif dans 3 projets\.$/);
  });

  it('asks for a scope only when the plugin truly had none', () => {
    const merged = { ...config, id: 'c1', merged_into_existing: 'c1', project_ids: ['p3'] };
    expect(mergedNotice(t, tp, scopeBeforeMerge(merged, [{ ...config, id: 'c1', project_ids: ['p3'] }], ['p3'])))
      .toMatch(/Il est déjà actif dans 1 projet\.$/);
    expect(mergedNotice(t, tp, scopeBeforeMerge(merged, [{ ...config, id: 'c1' }], ['p3'])))
      .toMatch(/Il n’est encore actif dans aucun projet ni dans Général : choisissez sa portée\.$/);
    // Not in the cache: the returned config minus the projects just ticked.
    expect(scopeBeforeMerge({ ...merged, project_ids: ['p1', 'p3'] }, [], ['p3']).project_ids).toEqual(['p1']);
  });

  it('names the local CLI files it is written into', () => {
    expect(mergedNotice(t, tp, { ...config, include_general: true, project_ids: ['p1'], host_sync: 'GlobalOnly' }))
      .toMatch(/actif dans Général, 1 projet et les fichiers globaux de vos CLI locales\.$/);
    expect(mergedNotice(t, tp, { ...config, host_sync: 'MirrorAll' }))
      .toMatch(/actif dans tous les fichiers de vos CLI locales\.$/);
  });

  it('asks for a scope when the existing plugin is active nowhere', () => {
    expect(mergedNotice(t, tp, config))
      .toMatch(/Il n’est encore actif dans aucun projet ni dans Général : choisissez sa portée\.$/);
  });
});
