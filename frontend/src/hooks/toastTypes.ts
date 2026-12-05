export type ToastType = 'success' | 'error' | 'warning' | 'info';

/** A button in the toast that acts, then closes it (e.g. Undo). */
export interface ToastAction {
  label: string;
  onSelect: () => void;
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
}

export type ToastFn = (
  message: string,
  type?: ToastType,
  options?: ToastOptions,
) => void;
