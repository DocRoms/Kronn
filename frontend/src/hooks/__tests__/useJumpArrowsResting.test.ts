// KT-2504 — off the thread's bottom the jump arrows rest once the reader stops
// scrolling, so a message's actions under them can be tapped; at the bottom,
// where the anchor holds their room, they stay.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { JUMP_ARROWS_REST_MS, useJumpArrowsResting } from '../useJumpArrowsResting';

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

describe('useJumpArrowsResting (KT-2504)', () => {
  it('shows the arrows while scrolling off the bottom, and rests them after the delay', () => {
    const { result } = renderHook(() => useJumpArrowsResting());
    act(() => result.current[1](400));
    expect(result.current[0]).toBe(false);
    act(() => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS - 1); });
    expect(result.current[0]).toBe(false);
    act(() => { vi.advanceTimersByTime(1); });
    expect(result.current[0]).toBe(true);
  });

  it('brings rested arrows back on the next scroll and counts the delay from it', () => {
    const { result } = renderHook(() => useJumpArrowsResting());
    act(() => result.current[1](400));
    act(() => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS); });
    expect(result.current[0]).toBe(true);
    act(() => result.current[1](380));
    expect(result.current[0]).toBe(false);
    act(() => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS / 2); });
    act(() => result.current[1](360));
    act(() => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS - 1); });
    expect(result.current[0]).toBe(false);
    act(() => { vi.advanceTimersByTime(1); });
    expect(result.current[0]).toBe(true);
  });

  it('never rests them at the bottom, where they hold their own room', () => {
    const { result } = renderHook(() => useJumpArrowsResting());
    act(() => result.current[1](400));
    act(() => result.current[1](0));
    act(() => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS * 3); });
    expect(result.current[0]).toBe(false);
    act(() => result.current[1](1.5));
    act(() => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS * 3); });
    expect(result.current[0]).toBe(false);
  });

  it('leaves no timer behind once unmounted', () => {
    const { result, unmount } = renderHook(() => useJumpArrowsResting());
    act(() => result.current[1](400));
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });
});
