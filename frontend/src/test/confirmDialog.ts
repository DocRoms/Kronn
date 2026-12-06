// KT-1925 — answering a ConfirmDialog (useConfirm) from a test, where a test
// used to stub window.confirm. The dialog is an alertdialog whose action is
// the danger or primary Button, and whose Cancel is the neutral one.
import { fireEvent, screen, within } from '@testing-library/react';

async function openConfirm(): Promise<HTMLElement> {
  return screen.findByRole('alertdialog');
}

/** Choose the dialog's action. With `label`, also check the action says it. */
export async function acceptConfirm(label?: string): Promise<HTMLElement> {
  const dialog = await openConfirm();
  const action = label
    ? within(dialog).getByRole('button', { name: label })
    : dialog.querySelector<HTMLElement>('.ui-button[data-variant="danger"], .ui-button[data-variant="primary"]');
  if (!action) throw new Error('the confirmation has no action button');
  fireEvent.click(action);
  return dialog;
}

/** Choose Cancel: nothing must happen. */
export async function dismissConfirm(): Promise<HTMLElement> {
  const dialog = await openConfirm();
  const cancel = dialog.querySelector<HTMLElement>('.ui-dialog-footer .ui-button[data-variant="neutral"], .ui-button[data-variant="neutral"]');
  if (!cancel) throw new Error('the confirmation has no Cancel button');
  fireEvent.click(cancel);
  return dialog;
}
