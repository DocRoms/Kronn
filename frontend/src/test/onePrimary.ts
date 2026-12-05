// KT-1899 — a screen shows exactly one solid button, the one its table names.
import { expect } from 'vitest';
import { screenRoot, visibleSolidButtons } from '../lib/solidButtons';

/** Asserts the current screen (the open modal, else the page) shows one solid
 *  button whose accessible name matches `name`, and returns it. */
export function expectOnePrimary(name: string | RegExp, root: ParentNode = screenRoot()): HTMLElement {
  const solid = visibleSolidButtons(root);
  const names = solid.map(el => el.getAttribute('aria-label') ?? el.textContent?.trim() ?? '');
  expect(names, 'solid buttons on this screen').toHaveLength(1);
  if (typeof name === 'string') expect(names[0]).toBe(name);
  else expect(names[0]).toMatch(name);
  return solid[0];
}
