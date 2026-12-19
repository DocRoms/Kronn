import { useCallback, useState } from 'react';

type TurnLog = { owner: symbol; lines: string[]; open: boolean };
const EMPTY: string[] = [];

/** A callback can outlive its stream or run while another room is visible. */
export function useTurnLogs(activeId: string | null) {
  const [rooms, setRooms] = useState<Record<string, TurnLog>>({});
  const beginLogs = useCallback((id: string) => {
    const owner = Symbol();
    setRooms(prev => ({ ...prev, [id]: { owner, lines: [], open: false } }));
    return (line: string) => setRooms(prev => {
      const current = prev[id];
      if (current?.owner !== owner) return prev;
      return { ...prev, [id]: { ...current, lines: [...current.lines.slice(-49), line] } };
    });
  }, []);
  const clearLogs = useCallback((id: string) => setRooms(prev => {
    if (!prev[id]) return prev;
    const { [id]: _done, ...rest } = prev;
    return rest;
  }), []);
  const toggleLogs = useCallback(() => setRooms(prev => {
    if (!activeId || !prev[activeId]) return prev;
    const current = prev[activeId];
    return { ...prev, [activeId]: { ...current, open: !current.open } };
  }), [activeId]);
  const current = activeId ? rooms[activeId] : undefined;
  return { logs: current?.lines ?? EMPTY, open: current?.open ?? false, toggleLogs, beginLogs, clearLogs };
}
