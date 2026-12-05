import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../api', () => ({
  projects: { update: vi.fn() },
  planning: { update: vi.fn() },
  mcps: { updateConfig: vi.fn() },
}));

import { mcps, planning, projects } from '../api';
import { ApiRequestError } from '../apiRequestError';
import { importLegacyFavorites } from '../legacyFavorites';

const PROJECTS = 'kronn:collection-favorites:projects';
const PLANNING = 'kronn:collection-favorites:planning';
const PLUGINS = 'kronn:collection-favorites:plugins';

beforeEach(() => {
  localStorage.clear();
  vi.mocked(projects.update).mockResolvedValue({} as never);
  vi.mocked(planning.update).mockResolvedValue({} as never);
  vi.mocked(mcps.updateConfig).mockResolvedValue({} as never);
});

afterEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
});

describe('importLegacyFavorites (KT-1896)', () => {
  it('sends the ids this browser holds as pins, then forgets the sets', async () => {
    localStorage.setItem(PROJECTS, JSON.stringify(['p1', 'p2', 'p1']));
    localStorage.setItem(PLANNING, JSON.stringify(['t1']));
    localStorage.setItem(PLUGINS, JSON.stringify(['c1']));

    await importLegacyFavorites();

    expect(vi.mocked(projects.update).mock.calls).toEqual([['p1', { pinned: true }], ['p2', { pinned: true }]]);
    expect(planning.update).toHaveBeenCalledWith('t1', { pinned: true });
    expect(mcps.updateConfig).toHaveBeenCalledWith('c1', { pinned: true });
    for (const key of [PROJECTS, PLANNING, PLUGINS]) expect(localStorage.getItem(key)).toBeNull();
  });

  it('does nothing when no set is left', async () => {
    await importLegacyFavorites();
    expect(projects.update).not.toHaveBeenCalled();
    expect(planning.update).not.toHaveBeenCalled();
    expect(mcps.updateConfig).not.toHaveBeenCalled();
  });

  it('drops an id the server no longer knows', async () => {
    localStorage.setItem(PROJECTS, JSON.stringify(['gone', 'p1']));
    vi.mocked(projects.update).mockImplementation(async id => {
      if (id === 'gone') throw new ApiRequestError('Project not found', undefined, { success: false });
      return {} as never;
    });

    await importLegacyFavorites();

    expect(projects.update).toHaveBeenCalledWith('p1', { pinned: true });
    expect(localStorage.getItem(PROJECTS)).toBeNull();
  });

  it('keeps the set for the next start when the server did not answer', async () => {
    localStorage.setItem(PLANNING, JSON.stringify(['t1']));
    localStorage.setItem(PLUGINS, JSON.stringify(['c1']));
    vi.mocked(planning.update).mockRejectedValue(new TypeError('Failed to fetch'));
    vi.mocked(mcps.updateConfig).mockRejectedValue(new ApiRequestError('Server error (HTTP 500) — boom'));

    await importLegacyFavorites();

    expect(localStorage.getItem(PLANNING)).toBe(JSON.stringify(['t1']));
    expect(localStorage.getItem(PLUGINS)).toBe(JSON.stringify(['c1']));
  });

  it('forgets a set it cannot read', async () => {
    localStorage.setItem(PROJECTS, '[not json');
    localStorage.setItem(PLANNING, JSON.stringify({ t1: true }));

    await importLegacyFavorites();

    expect(projects.update).not.toHaveBeenCalled();
    expect(planning.update).not.toHaveBeenCalled();
    expect(localStorage.getItem(PROJECTS)).toBeNull();
    expect(localStorage.getItem(PLANNING)).toBeNull();
  });
});
