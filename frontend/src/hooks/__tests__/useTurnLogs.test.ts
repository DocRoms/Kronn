import { act, renderHook } from '@testing-library/react';
import { expect, it } from 'vitest';
import { useTurnLogs } from '../useTurnLogs';

it('keeps live logs and disclosure state with their own run and ignores late lines', () => {
  const { result, rerender } = renderHook((id: string) => useTurnLogs(id), { initialProps: 'a' });
  let first!: (line: string) => void;
  let second!: (line: string) => void;
  act(() => { first = result.current.beginLogs('a'); first('first'); });
  act(() => result.current.toggleLogs());
  rerender('b');
  expect(result.current.logs).toEqual([]);
  expect(result.current.open).toBe(false);
  act(() => { second = result.current.beginLogs('b'); second('other'); first('late in first'); });
  expect(result.current.logs).toEqual(['other']);
  rerender('a');
  expect(result.current.open).toBe(true);
  expect(result.current.logs).toEqual(['first', 'late in first']);
  act(() => { result.current.beginLogs('a')('next'); first('expired'); });
  expect(result.current.logs).toEqual(['next']);
  expect(result.current.open).toBe(false);
});
