import { afterEach, describe, expect, it } from 'vitest';
import {
  INSTRUCTION_FAVORITES_STORAGE_KEYS,
  directiveOrigin,
  instructionsPath,
  instructionsProjectFromSearch,
  isInstructionKind,
  parseConflicts,
  profileOrigin,
  projectsDefaultingToProfile,
  readInstructionFavorites,
  writeInstructionFavorites,
} from '../agentInstructions';

// KT-1924 — the one place agent instructions are managed, and how the other
// surfaces reach it.

afterEach(() => {
  for (const key of Object.values(INSTRUCTION_FAVORITES_STORAGE_KEYS)) localStorage.removeItem(key);
});

describe('agentInstructions', () => {
  it('addresses each tab of « Consignes des agents », filtered on a project when asked', () => {
    expect(instructionsPath()).toBe('/workflows/skills');
    expect(instructionsPath('profiles')).toBe('/workflows/profiles');
    expect(instructionsPath('directives', 'p 1')).toBe('/workflows/directives?project=p%201');
    expect(instructionsProjectFromSearch('?project=p%201')).toBe('p 1');
    expect(instructionsProjectFromSearch('?project=')).toBeNull();
    expect(instructionsProjectFromSearch('')).toBeNull();
  });

  it('knows its three kinds and nothing else', () => {
    expect(isInstructionKind('skills')).toBe(true);
    expect(isInstructionKind('directives')).toBe(true);
    expect(isInstructionKind('workflows')).toBe(false);
    expect(isInstructionKind(null)).toBe(false);
  });

  it('keeps the pins of each kind apart, and reads a broken store as none', () => {
    writeInstructionFavorites('profiles', new Set(['kai']));
    writeInstructionFavorites('directives', new Set(['terse']));
    expect([...readInstructionFavorites('profiles')]).toEqual(['kai']);
    expect([...readInstructionFavorites('directives')]).toEqual(['terse']);
    expect(readInstructionFavorites('skills').size).toBe(0);
    localStorage.setItem(INSTRUCTION_FAVORITES_STORAGE_KEYS.skills, '{not json');
    expect(readInstructionFavorites('skills').size).toBe(0);
    localStorage.setItem(INSTRUCTION_FAVORITES_STORAGE_KEYS.skills, JSON.stringify(['a', 3, 'b']));
    expect([...readInstructionFavorites('skills')]).toEqual(['a', 'b']);
  });

  it('tells where a profile or a directive comes from', () => {
    expect(profileOrigin({ is_builtin: true })).toBe('kronn');
    expect(profileOrigin({ is_builtin: false })).toBe('personal');
    expect(directiveOrigin({ is_builtin: true, source_url: 'https://x.dev' })).toBe('external');
    expect(directiveOrigin({ is_builtin: true, source_url: null })).toBe('kronn');
    expect(directiveOrigin({ is_builtin: false, source_url: undefined })).toBe('personal');
  });

  it('lists the projects that start with a profile, and reads the conflicts typed in a form', () => {
    const projects = [
      { id: 'a', default_profile_id: 'kai' },
      { id: 'b', default_profile_id: null },
      { id: 'c', default_profile_id: 'kai' },
    ];
    expect(projectsDefaultingToProfile('kai', projects).map(project => project.id)).toEqual(['a', 'c']);
    expect(parseConflicts(' verbose, ,terse, verbose ')).toEqual(['verbose', 'terse']);
    expect(parseConflicts('')).toEqual([]);
  });
});
