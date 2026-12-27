// KT-1900 — the state of a detail's side panel and of its Details button.
import { useCallback, useRef, useState } from 'react';
import type { DetailKind, DetailPanelId } from './detailPanels';
import type { DetailHeaderDetails } from './ui/DetailHeader';

/** The id of a detail's side panel, for the Details button's `aria-controls`. */
export const detailPanelDomId = (kind: DetailKind) => `detail-panel-${kind}`;

/** Which panel shows (null: closed), and the Details button that opens it on
 *  `first`. The focus goes back to that button when the panel closes. */
export function useDetailPanel<K extends DetailKind>(kind: K, first: DetailPanelId<K>, testId?: string) {
  const [active, setActive] = useState<DetailPanelId<K> | null>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const toggle = useCallback(() => setActive(current => (current ? null : first)), [first]);
  const close = useCallback(() => setActive(null), []);
  const details: DetailHeaderDetails = {
    onToggle: toggle,
    expanded: active !== null,
    controls: detailPanelDomId(kind),
    ...(testId === undefined ? {} : { testId }),
    buttonRef,
  };
  return { active, open: setActive, close, details, buttonRef };
}
