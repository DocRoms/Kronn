import { useMemo, useState } from 'react';

// Lines never wrap. Keep a block on either side of the viewport, updating
// only at block boundaries so a wheel tick rarely reparses any syntax.
export const SOURCE_ROW_PX = 20;
const BLOCK = 48;
const WINDOW = BLOCK * 5;

function startFor(row: number, length: number) {
  const block = Math.floor(row / BLOCK);
  return Math.max(0, Math.min((block - 1) * BLOCK, length - WINDOW));
}

/** The first match number of each line, including an end sentinel.
 * The file-wide counter stays the same when the mounted range moves. */
function matchOffsets(lines: string[], query: string) {
  const offsets = [0];
  const needle = query.toLowerCase();
  if (!needle) return offsets;
  let count = 0;
  for (const line of lines) {
    const text = line.toLowerCase();
    let at = text.indexOf(needle);
    while (at >= 0) {
      count++;
      at = text.indexOf(needle, at + needle.length);
    }
    offsets.push(count);
  }
  return offsets;
}

export function useSourceWindow(
  path: string | null, content: string | null, targetLine: number | null,
  query: string, matchIndex: number,
) {
  const lines = useMemo(() => content?.split('\n') ?? [], [content]);
  const offsets = useMemo(() => matchOffsets(lines, query), [lines, query]);
  const count = offsets.at(-1) ?? 0;
  const active = count ? matchIndex % count : -1;
  const target = useMemo(() => {
    if (active >= 0) return offsets.findIndex(offset => offset > active) - 1;
    return targetLine && targetLine <= lines.length ? targetLine - 1 : null;
  }, [active, offsets, lines.length, targetLine]);

  // A new destination must mount before scrollIntoView. Ordinary scrolling
  // afterwards wins, including while annotations and commit details load.
  const [view, setView] = useState({ path, target, query, matchIndex, start: 0 });
  if (view.path !== path || view.target !== target || view.query !== query || view.matchIndex !== matchIndex) {
    const start = target === null
      ? (view.path === path ? view.start : 0)
      : startFor(target, lines.length);
    setView({ path, target, query, matchIndex, start });
  }
  const start = Math.max(0, Math.min(view.start, lines.length - WINDOW));
  const end = Math.min(start + WINDOW, lines.length);
  const visible = useMemo(() => lines.slice(start, end), [lines, start, end]);

  return {
    visible, start, active, before: offsets[start] ?? 0,
    top: start * SOURCE_ROW_PX,
    bottom: (lines.length - end) * SOURCE_ROW_PX,
    windowed: lines.length > WINDOW,
    onScroll(scrollTop: number) {
      const first = startFor(Math.floor(scrollTop / SOURCE_ROW_PX), lines.length);
      if (first !== start) setView({ path, target, query, matchIndex, start: first });
    },
  };
}
