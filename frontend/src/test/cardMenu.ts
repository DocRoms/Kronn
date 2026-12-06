// KT-1925 (owner) — a card header holds one action; the others moved into its
// « … » menu (`Menu`, items rendered only while it is open). These open the
// menu of the card an item belongs to, then reach the item by its test id.
// The trigger's id is the item's with the verb replaced by `menu`:
// `ext-api-edit-acme` → `ext-api-menu-acme`, `agent-uninstall-Codex` → `agent-menu-Codex`.
import { fireEvent, screen } from '@testing-library/react';

export function cardMenuTriggerId(itemTestId: string): string {
  const trigger = itemTestId.replace(/^(ext-api|agent)-[a-z]+-/, '$1-menu-');
  if (trigger === itemTestId) throw new Error(`no card menu for ${itemTestId}`);
  return trigger;
}

/** Open the item's card menu (unless it is open already) and return the item. */
export async function openCardMenuItem(itemTestId: string): Promise<HTMLElement> {
  if (!screen.queryByTestId(itemTestId)) {
    fireEvent.click(await screen.findByTestId(cardMenuTriggerId(itemTestId)));
  }
  return screen.findByTestId(itemTestId);
}

/** Open the item's card menu and choose the item. */
export async function chooseCardMenuItem(itemTestId: string): Promise<void> {
  fireEvent.click(await openCardMenuItem(itemTestId));
}
