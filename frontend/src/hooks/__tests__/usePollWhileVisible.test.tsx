import { requireAt } from '../../test/requireAt';
import { describe, it, expect, vi, afterEach } from 'vitest';
import { renderHook, waitFor, act } from '@testing-library/react';
import { useApi } from '../useApi';
import { usePollWhileVisible } from '../usePollWhileVisible';

function setVisibility(state: 'visible' | 'hidden') {
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => state });
}

describe('usePollWhileVisible', () => {
  afterEach(() => {
    vi.useRealTimers();
    setVisibility('visible');
  });

  it('shows a collection changed elsewhere, without a loading flash or a reload', async () => {
    let rows = ['a'];
    const fetcher = vi.fn(() => Promise.resolve([...rows]));
    const { result } = renderHook(() => {
      const api = useApi(fetcher, []);
      usePollWhileVisible(api.pollRefetch, 50);
      return api;
    });
    await waitFor(() => expect(result.current.data).toEqual(['a']));

    rows = ['a', 'b'];
    await waitFor(() => expect(result.current.data).toEqual(['a', 'b']));
    expect(result.current.loading).toBe(false);
  });

  it('keeps the shown list and raises no error when a poll fails', async () => {
    let fail = false;
    const fetcher = vi.fn(() => (fail ? Promise.reject(new Error('busy')) : Promise.resolve(['a'])));
    const { result } = renderHook(() => useApi(fetcher, []));
    await waitFor(() => expect(result.current.data).toEqual(['a']));
    fail = true;
    await act(async () => { result.current.pollRefetch(); });
    expect(result.current.data).toEqual(['a']);
    expect(result.current.error).toBeNull();
  });

  it('does not poll while the tab is hidden, and polls once it is visible again', () => {
    vi.useFakeTimers();
    const poll = vi.fn();
    renderHook(() => usePollWhileVisible(poll, 1000));
    setVisibility('hidden');
    vi.advanceTimersByTime(3000);
    expect(poll).not.toHaveBeenCalled();
    setVisibility('visible');
    act(() => { document.dispatchEvent(new Event('visibilitychange')); });
    expect(poll).toHaveBeenCalledTimes(1);
  });

  it('lets a slow poll land instead of invalidating it with the next tick', async () => {
    const pending: Array<(rows: string[]) => void> = [];
    const fetcher = vi.fn(() => new Promise<string[]>(resolve => { pending.push(resolve); }));
    const { result } = renderHook(() => useApi(fetcher, []));
    await act(async () => { requireAt(pending, 0)(['a']); });
    await waitFor(() => expect(result.current.data).toEqual(['a']));

    // Two ticks while the first poll is still waiting: the second is skipped.
    act(() => { result.current.pollRefetch(); });
    act(() => { result.current.pollRefetch(); });
    expect(fetcher).toHaveBeenCalledTimes(2);
    await act(async () => { requireAt(pending, 1)(['a', 'b']); });
    await waitFor(() => expect(result.current.data).toEqual(['a', 'b']));
  });

  it('clears an earlier error once a poll succeeds', async () => {
    let fail = true;
    const fetcher = vi.fn(() => (fail ? Promise.reject(new Error('down')) : Promise.resolve(['a'])));
    const { result } = renderHook(() => useApi(fetcher, []));
    await waitFor(() => expect(result.current.error).toBe('down'));
    fail = false;
    await act(async () => { result.current.pollRefetch(); });
    await waitFor(() => expect(result.current.data).toEqual(['a']));
    expect(result.current.error).toBeNull();
  });

  it('never lets an older visible fetch overwrite what a later poll read', async () => {
    const pending: Array<(rows: string[]) => void> = [];
    const fetcher = vi.fn(() => new Promise<string[]>(resolve => { pending.push(resolve); }));
    const { result } = renderHook(() => useApi(fetcher, []));
    await act(async () => { requireAt(pending, 0)(['a']); });
    await waitFor(() => expect(result.current.data).toEqual(['a']));

    // A slow manual fetch, then a tick: the poll waits for the manual one.
    act(() => { result.current.refetch(); });
    act(() => { result.current.pollRefetch(); });
    expect(fetcher).toHaveBeenCalledTimes(2);
    await act(async () => { requireAt(pending, 1)(['newest']); });
    await waitFor(() => expect(result.current.data).toEqual(['newest']));
    expect(result.current.loading).toBe(false);
  });
});
