import { useMemo, useState } from 'react';
import type { FoldedRenderItem } from '../lib/orchestrationFold';

// Page after grouping so a tool call and its answer cannot be split. The
// underlying message index still spans the room, including off-page replies.
export const TRANSCRIPT_PAGE_SIZE = 80;

function firstId(item: FoldedRenderItem) {
  return item.kind === 'message' ? item.msg.id : item.messages[0]?.id;
}

function contains(item: FoldedRenderItem, id: string) {
  if (item.kind === 'message') return item.msg.id === id || item.tools?.some(tool => tool.id === id);
  if (item.kind === 'orchestration-marker' && item.expanded) return false;
  return item.messages.some(message => message.id === id);
}

type Position = {
  room: string | null;
  anchor: string | undefined;
  offset: number;
  fallback: number;
  size: number;
};

export function useTranscriptWindow(
  items: FoldedRenderItem[],
  room: string | null,
  target: { discussionId: string; messageId: string } | null,
) {
  // A null position follows the tail. A fixed page follows its first message
  // through inserts and folds. A navigation request centres the requested row
  // before the scroll effect runs and stays put when the highlight times out.
  const [wholeRoom, setWholeRoom] = useState<string | null>(null);
  if (wholeRoom && wholeRoom !== room) setWholeRoom(null);
  const expanded = !!wholeRoom && wholeRoom === room;
  const [position, setPosition] = useState<Position | null>(null);
  const [handled, setHandled] = useState<typeof target>(null);
  const last = Math.max(0, items.length - TRANSCRIPT_PAGE_SIZE);
  if (position && position.room !== room) setPosition(null);
  if (target && target.discussionId === room && target !== handled && items.length) {
    const index = items.findIndex(item => contains(item, target.messageId));
    if (index >= 0) {
      setHandled(target);
      setPosition({ room, anchor: target.messageId, offset: TRANSCRIPT_PAGE_SIZE / 2, fallback: index, size: TRANSCRIPT_PAGE_SIZE });
    }
  }

  const start = useMemo(() => {
    if (!position || position.room !== room) return last;
    const { anchor, offset, fallback } = position;
    const index = anchor ? items.findIndex(item => contains(item, anchor)) : -1;
    const latestStart = Math.max(0, items.length - position.size);
    return Math.max(0, Math.min(latestStart, (index < 0 ? fallback : index) - offset));
  }, [items, position, room, last]);
  const end = Math.min(start + (position?.size ?? TRANSCRIPT_PAGE_SIZE), items.length);
  const rows = useMemo(() => expanded ? items : items.slice(start, end), [expanded, items, start, end]);

  function hold(index: number, size = TRANSCRIPT_PAGE_SIZE) {
    const item = items[index];
    if (item) setPosition({ room, anchor: firstId(item), offset: 0, fallback: index, size });
  }

  return {
    rows,
    expanded,
    canExpand: items.length > TRANSCRIPT_PAGE_SIZE,
    toggleAll: () => setWholeRoom(expanded ? null : room),
    hasEarlier: !expanded && start > 0,
    hasLater: !expanded && end < items.length,
    // Shorten the edge page instead of repeating most of the preceding one.
    previous: () => hold(Math.max(0, start - TRANSCRIPT_PAGE_SIZE), Math.min(start, TRANSCRIPT_PAGE_SIZE)),
    next: () => hold(end, Math.min(items.length - end, TRANSCRIPT_PAGE_SIZE)),
    first: () => hold(0),
    latest: () => setPosition(null),
    onScroll(atEnd: boolean) {
      if (target || expanded) return;
      if (atEnd && position) setPosition(null);
      if (!atEnd && !position && items.length) hold(start);
    },
  };
}
