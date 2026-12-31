/** The box a node scrolls in, `null` for the window. An observer's margin counts from
 *  its root only: without it, a thumbnail in a panel loads once already on screen. */
export function scrollRoot(node: Element): Element | null {
  for (let box = node.parentElement; box; box = box.parentElement) {
    if (/^(auto|scroll|overlay)$/.test(getComputedStyle(box).overflowY)) return box;
  }
  return null;
}
