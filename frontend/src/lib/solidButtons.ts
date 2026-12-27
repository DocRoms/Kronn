// KT-1899 — one solid action per screen. Button's primary variant is the only
// solid button; an open modal dialog is a screen of its own, and so is an
// element marked `data-solid-scope`, or each child of one marked
// `data-solid-scope="children"` (the sections of a Settings sub-page).

export const SOLID_BUTTON_SELECTOR = '.ui-button[data-variant="primary"], .ui-icon-button[data-variant="primary"]';

/** Where the reader's screen is: the last open modal dialog, else the page. */
export function screenRoot(doc: Document = document): ParentNode {
  const modals = doc.querySelectorAll<HTMLElement>('[aria-modal="true"]');
  return modals.length > 0 ? modals[modals.length - 1] : doc.body;
}

function isShown(el: HTMLElement): boolean {
  if (el.closest('[hidden], [inert], [aria-hidden="true"]')) return false;
  // checkVisibility covers display:none and closed <details>; jsdom lacks it.
  return typeof el.checkVisibility === 'function' ? el.checkVisibility() : true;
}

/** The solid buttons the reader sees under `root`. */
export function visibleSolidButtons(root: ParentNode = screenRoot()): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(SOLID_BUTTON_SELECTOR)].filter(isShown);
}

/** The visible solid buttons of the screen, grouped by the scope that holds
 *  each one (its closest scope inside the screen, else the screen). */
export function solidButtonsByScope(root: ParentNode = screenRoot()): HTMLElement[][] {
  const groups = new Map<ParentNode, HTMLElement[]>();
  for (const button of visibleSolidButtons(root)) {
    let scope = button.closest<HTMLElement>('[data-solid-scope]');
    if (scope?.dataset['solidScope'] === 'children') {
      scope = [...scope.children].find(child => child.contains(button)) as HTMLElement;
    }
    const key = scope && root.contains(scope) ? scope : root;
    groups.set(key, [...(groups.get(key) ?? []), button]);
  }
  return [...groups.values()];
}
