import { useRef, type ReactNode, type RefObject } from 'react';
import { useT } from '../../lib/I18nContext';
import { Button } from './Button';
import type { NonEmptyLabel } from './IconButton';
import { Dialog, type DialogSize } from './Dialog';
import './ConfirmDialog.css';

/** danger: the action deletes or loses something; primary: it changes
 *  something and loses nothing. */
export type ConfirmTone = 'danger' | 'primary';

export interface ConfirmDialogProps<L extends string = string> {
  open: boolean;
  /** The question, which names the dialog: "Delete 3 projects?". */
  title: ReactNode;
  /** What happens, and what does not; line breaks are kept. */
  message?: ReactNode;
  /** What the answer needs besides the question (a code field, a list of
   *  effects), in the body under the message. */
  children?: ReactNode;
  /** The action, with the verb and the object: "Delete 3 projects", never
   *  "OK" or "Yes". Required and not empty. */
  confirmLabel: NonEmptyLabel<L>;
  /** Defaults to "Cancel". */
  cancelLabel?: string | undefined;
  tone?: ConfirmTone | undefined;
  onConfirm: () => void;
  /** A second way on, between Cancel and the action: "Discard" beside "Save". */
  otherAction?: { label: string; onSelect: () => void } | undefined;
  /** Cancel, Escape, the cross and the scrim. */
  onCancel: () => void;
  size?: DialogSize;
  /** A dialog that asks for a code focuses its field rather than Cancel. */
  initialFocus?: RefObject<HTMLElement | null>;
}

/** KT-1881 — the confirmation of an action, in place of window.confirm.
 *  An alertdialog named by its question, described by its message, the focus
 *  on Cancel (Enter right away answers no), the action last. It sits above a
 *  dialog or a drawer it is opened from. For a promise, see useConfirm. */
export function ConfirmDialog<L extends string>({
  open, title, message, children, confirmLabel, cancelLabel, tone = 'danger', onConfirm, onCancel, size = 'sm',
  initialFocus, otherAction,
}: ConfirmDialogProps<L>) {
  const { t } = useT();
  const cancelRef = useRef<HTMLButtonElement>(null);
  return (
    <Dialog
      open={open}
      onClose={onCancel}
      title={title}
      description={message}
      role="alertdialog"
      size={size}
      layer="nested"
      className="ui-confirm-dialog"
      initialFocus={initialFocus ?? cancelRef}
      footer={(
        <>
          <Button ref={cancelRef} variant="neutral" onClick={onCancel}>{cancelLabel ?? t('ui.confirm.cancel')}</Button>
          {otherAction && <Button variant="danger" onClick={otherAction.onSelect}>{otherAction.label}</Button>}
          <Button variant={tone} onClick={onConfirm}>{confirmLabel}</Button>
        </>
      )}
    >
      {children}
    </Dialog>
  );
}
