import { useEffect, useRef, type RefObject } from 'react';

/** Below this, a container is at its exact bottom (fractional scroll offsets). */
const EXACT_BOTTOM_PX = 1;

/**
 * KT-2504 — keep `container` at its exact bottom while what it holds grows
 * (details unfolded, an image loaded, a card expanded), as long as the user
 * is at the bottom: within `tolerance` and not moving up. Returns the detach.
 *
 * A child seen for the first time is not growth: new messages keep the
 * page's own scroll.
 */
export function keepBottomOnGrowth(container: HTMLElement, tolerance: number): () => void {
  if (typeof ResizeObserver !== 'function') return () => {};
  const gap = () => container.scrollHeight - container.scrollTop - container.clientHeight;
  let atBottom = gap() < tolerance;
  let lastTop = container.scrollTop;

  const onScroll = () => {
    const top = container.scrollTop;
    if (gap() <= EXACT_BOTTOM_PX) atBottom = true;
    // Any move up is the user's: growth never pulls them back down.
    else if (top < lastTop) atBottom = false;
    else if (top > lastTop) atBottom ||= gap() < tolerance;
    lastTop = top;
  };

  const heights = new WeakMap<Element, number>();
  const sizes = new ResizeObserver(entries => {
    let grew = false;
    for (const entry of entries) {
      const height = entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height;
      const before = heights.get(entry.target);
      heights.set(entry.target, height);
      if (before !== undefined && before !== height) grew = true;
      if (!entry.target.isConnected) sizes.unobserve(entry.target);
    }
    if (!grew || !atBottom) return;
    container.scrollTop = container.scrollHeight;
    // A wheel turned before this scroll's own event must still read as a move up.
    lastTop = container.scrollTop;
  });
  // The container itself: a taller composer or a resized window shrinks it.
  sizes.observe(container);
  for (const child of Array.from(container.children)) sizes.observe(child);
  const rows = new MutationObserver(records => {
    for (const record of records) {
      record.removedNodes.forEach(node => { if (node instanceof Element) sizes.unobserve(node); });
      record.addedNodes.forEach(node => { if (node instanceof Element) sizes.observe(node); });
    }
  });
  rows.observe(container, { childList: true });
  container.addEventListener('scroll', onScroll, { passive: true });
  return () => {
    container.removeEventListener('scroll', onScroll);
    rows.disconnect();
    sizes.disconnect();
  };
}

/**
 * Attach {@link keepBottomOnGrowth} to whatever element `containerRef` holds
 * after each render, and start over when `resetKey` changes (another room).
 */
export function useKeepBottomOnGrowth(
  containerRef: RefObject<HTMLElement | null>,
  resetKey: unknown,
  tolerance: number,
): void {
  const attached = useRef<{ container: HTMLElement; key: unknown; detach: () => void } | null>(null);
  // No dependency list: the container mounts and unmounts with the room view.
  useEffect(() => {
    const container = containerRef.current;
    const current = attached.current;
    if (current?.container === container && Object.is(current.key, resetKey)) return;
    current?.detach();
    attached.current = container
      ? { container, key: resetKey, detach: keepBottomOnGrowth(container, tolerance) }
      : null;
  });
  useEffect(() => () => {
    attached.current?.detach();
    attached.current = null;
  }, []);
}
