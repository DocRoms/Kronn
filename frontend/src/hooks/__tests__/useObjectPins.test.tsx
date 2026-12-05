import { describe, expect, it, vi } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { useObjectPins } from '../useObjectPins';

type Row = { id: string; pinned: boolean };

function deferred() {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

function setup(initial: Row[], save: (id: string, pinned: boolean) => Promise<unknown>) {
  const onError = vi.fn();
  const hook = renderHook(
    ({ items }) => useObjectPins<Row>({ items, getId: row => row.id, isPinned: row => row.pinned, save, onError }),
    { initialProps: { items: initial } },
  );
  return { ...hook, onError };
}

describe('useObjectPins (KT-1896)', () => {
  it('reads the favourite from the object', () => {
    const { result } = setup([{ id: 'a', pinned: true }, { id: 'b', pinned: false }], vi.fn());
    expect(result.current.isFavorite({ id: 'a', pinned: true })).toBe(true);
    expect(result.current.isFavorite({ id: 'b', pinned: false })).toBe(false);
  });

  it('turns the star at once, writes it through the API, then follows the list', async () => {
    const pending = deferred();
    const save = vi.fn(() => pending.promise);
    const row = { id: 'a', pinned: false };
    const { result, rerender } = setup([row], save);

    act(() => { void result.current.toggle(row); });
    expect(save).toHaveBeenCalledWith('a', true);
    expect(result.current.isFavorite(row)).toBe(true);

    await act(async () => { pending.resolve(); await pending.promise; });
    // The list now says the same: the object is the source again.
    const refreshed = { id: 'a', pinned: true };
    rerender({ items: [refreshed] });
    expect(result.current.isFavorite(refreshed)).toBe(true);
    // A later change from elsewhere shows: nothing masks the object.
    const unpinnedElsewhere = { id: 'a', pinned: false };
    rerender({ items: [unpinnedElsewhere] });
    expect(result.current.isFavorite(unpinnedElsewhere)).toBe(false);
  });

  it('puts the star back and reports when the API refuses', async () => {
    const pending = deferred();
    const row = { id: 'a', pinned: true };
    const { result, onError } = setup([row], () => pending.promise);

    act(() => { void result.current.toggle(row); });
    expect(result.current.isFavorite(row)).toBe(false);
    const failure = new Error('offline');
    await act(async () => { pending.reject(failure); await pending.promise.catch(() => {}); });

    expect(result.current.isFavorite(row)).toBe(true);
    expect(onError).toHaveBeenCalledWith(failure);
  });

  it('ignores a second click while the first is on its way', async () => {
    const pending = deferred();
    const save = vi.fn(() => pending.promise);
    const row = { id: 'a', pinned: false };
    const { result } = setup([row], save);

    act(() => { void result.current.toggle(row); });
    act(() => { void result.current.toggle(row); });
    expect(save).toHaveBeenCalledTimes(1);
    expect(result.current.isFavorite(row)).toBe(true);
    await act(async () => { pending.resolve(); await pending.promise; });
  });
});
