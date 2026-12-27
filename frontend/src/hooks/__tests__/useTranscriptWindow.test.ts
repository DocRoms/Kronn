import { act, renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { useTranscriptWindow } from '../useTranscriptWindow';
import type { FoldedRenderItem } from '../../lib/orchestrationFold';
import type { DiscussionMessage } from '../../types/generated';

function message(id: string): DiscussionMessage {
  return {
    id, channel: 'main', role: 'User', agent_type: null, timestamp: '2026-01-01T00:00:00Z',
    content: id, auth_mode: null, tokens_used: 0,
  };
}

const rows = (count: number): FoldedRenderItem[] => Array.from({ length: count }, (_, idx) => ({
  kind: 'message', idx, msg: message(String(idx)),
}));

describe('transcript window', () => {
  it('follows new arrivals only at the end, preserving the first visible row across inserts', () => {
    const { result, rerender } = renderHook(
      (items: FoldedRenderItem[]) => useTranscriptWindow(items, 'a', null),
      { initialProps: rows(180) },
    );
    const more = rows(181);
    rerender(more);
    expect(result.current.rows.at(-1)).toBe(more.at(-1));
    act(() => result.current.onScroll(false));
    const first = result.current.rows[0];
    const updated = rows(185);
    rerender([{ kind: 'message', idx: 0, msg: message('insert') }, ...updated]);
    expect(result.current.rows[0]).toEqual(first);
    expect(result.current.hasLater).toBe(true);
    act(() => result.current.latest());
    expect(result.current.rows.at(-1)).toBe(updated.at(-1));
  });

  it('pages without gaps or duplicates at an uneven boundary', () => {
    const items = rows(87);
    const { result } = renderHook(() => useTranscriptWindow(items, 'a', null));
    const tail = result.current.rows;
    act(() => result.current.previous());
    expect([...result.current.rows, ...tail]).toEqual(items);
    act(() => result.current.next());
    expect(result.current.rows).toEqual(tail);
  });

  it('includes a tool target inside its answer, keeps it when the highlight clears and resets in another room', () => {
    const items = rows(280);
    const answer: FoldedRenderItem = {
      kind: 'message', idx: 90, msg: message('answer'), tools: [message('tool')],
    };
    items[90] = answer;
    const target = { discussionId: 'a', messageId: 'tool' };
    const { result, rerender } = renderHook(
      ({ room, reveal }) => useTranscriptWindow(items, room, reveal ? target : null),
      { initialProps: { room: 'a', reveal: true } },
    );
    expect(result.current.rows).toContain(answer);
    rerender({ room: 'a', reveal: false });
    expect(result.current.rows).toContain(answer);
    rerender({ room: 'b', reveal: false });
    expect(result.current.rows.at(-1)).toBe(items.at(-1));
  });
});
