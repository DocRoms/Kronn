export type ToastType = 'success' | 'error' | 'warning' | 'info';

/** A button in the toast that acts, then closes it unless `keepOpen` (e.g. Undo). */
export interface ToastAction {
  label: string;
  /** `restore` shows a `keepOpen` toast again. */
  onSelect: (restore: () => void) => void;
  /** KT-2270 — the toast steps aside, never over the dialog the action opened (full
   *  screen on a phone), and comes back on `restore`: « Details » opens again. */
  keepOpen?: boolean;
}

export interface ToastOptions {
  persistent?: boolean;
  copyable?: string;
  dedup?: boolean;
  action?: ToastAction;
}

export interface Toast {
  id: number;
  message: string;
  type: ToastType;
  persistent: boolean;
  copyable: string | null;
  action?: ToastAction;
  /** Stepped aside for its `keepOpen` action. */
  hidden?: boolean;
}

export type ToastFn = (
  message: string,
  type?: ToastType,
  options?: ToastOptions,
) => void;
