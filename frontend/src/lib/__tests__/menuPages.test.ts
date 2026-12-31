import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';
import { MENU_HIDDEN_KEY, showInMenu, startWithShortMenu, useHiddenPages } from '../menuPages';
import { isSyncedKey } from '../uiPreferences';

describe('the buttons of the menu', () => {
  beforeEach(() => localStorage.clear());

  it('shows everything on an installation that never chose', () => {
    expect(renderHook(() => useHiddenPages()).result.current).toEqual([]);
  });

  it('starts a new installation without Planning and Assets, and keeps a choice already made', () => {
    startWithShortMenu();
    const { result } = renderHook(() => useHiddenPages());
    expect(result.current).toEqual(['planning', 'library']);
    act(() => { showInMenu('planning', true); showInMenu('library', true); });
    expect(result.current).toEqual([]);
    act(() => startWithShortMenu());
    expect(result.current).toEqual([]);
  });

  it('never hides Settings, nor anything on an unreadable value', () => {
    const { result, rerender } = renderHook(() => useHiddenPages());
    act(() => showInMenu('settings', false));
    expect(result.current).toEqual([]);
    for (const bad of ['["settings","nope","mcps"]', '{', '{"a":1}']) {
      localStorage.setItem(MENU_HIDDEN_KEY, bad);
      rerender();
      expect(result.current).toEqual(bad.startsWith('[') ? ['mcps'] : []);
    }
  });

  it('follows the reader to another browser', () => {
    expect(isSyncedKey(MENU_HIDDEN_KEY, false)).toBe(true);
  });
});
