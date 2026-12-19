import { afterEach, describe, expect, it } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { useCollectionSidebarOpen, usePersistentSidebarOpen } from '../usePersistentSidebarOpen';

const KEY = 'kronn:test:sidebarCollapsed';

afterEach(() => localStorage.clear());

// KT-2320 — on a phone the list is a drawer over the item.
describe('useCollectionSidebarOpen', () => {
  const render = (isMobile: boolean, selectedId: string | null) => renderHook(
    props => useCollectionSidebarOpen(props.isMobile, props.selectedId),
    { initialProps: { isMobile, selectedId } },
  );

  it('opens a phone on the item an address names, and on the list when it names none', () => {
    expect(render(true, 'one').result.current[0]).toBe(false);
    expect(render(true, null).result.current[0]).toBe(true);
  });

  it('closes the phone drawer when another item is named from outside the list', () => {
    const { result, rerender } = render(true, 'one');
    act(() => result.current[1](true));
    // Same item, new render: the drawer the user opened stays open.
    rerender({ isMobile: true, selectedId: 'one' });
    expect(result.current[0]).toBe(true);
    // Leaving the item (Back to the bare address) leaves the drawer as it is.
    rerender({ isMobile: true, selectedId: null });
    expect(result.current[0]).toBe(true);
    rerender({ isMobile: true, selectedId: 'two' });
    expect(result.current[0]).toBe(false);
  });

  it('closes on the item a list still loading resolves to', () => {
    const { result, rerender } = render(true, null);
    expect(result.current[0]).toBe(true);
    rerender({ isMobile: true, selectedId: 'one' });
    expect(result.current[0]).toBe(false);
  });

  it('leaves the desktop list open, whatever the item', () => {
    const { result, rerender } = render(false, 'one');
    expect(result.current[0]).toBe(true);
    rerender({ isMobile: false, selectedId: 'two' });
    expect(result.current[0]).toBe(true);
  });
});

describe('usePersistentSidebarOpen', () => {
  it('keeps the desktop rail collapse durable, and a phone out of it', () => {
    localStorage.setItem(KEY, 'true');
    const desktop = renderHook(() => usePersistentSidebarOpen(KEY, false, 'one'));
    expect(desktop.result.current[0]).toBe(false);
    act(() => desktop.result.current[1](true));
    expect(localStorage.getItem(KEY)).toBe('false');
    desktop.unmount();

    localStorage.setItem(KEY, 'true');
    // A phone on the bare address gets the list: the desktop collapse does not apply.
    expect(renderHook(() => usePersistentSidebarOpen(KEY, true, null)).result.current[0]).toBe(true);

    localStorage.setItem(KEY, 'false');
    const phone = renderHook(() => usePersistentSidebarOpen(KEY, true, null));
    act(() => phone.result.current[1](false));
    expect(localStorage.getItem(KEY)).toBe('false');
  });
});
