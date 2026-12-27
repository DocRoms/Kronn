// KT-2152 — a confirmation code that stays valid for a while, in this tab only:
// its token lives in this module's memory, never in storage, a cookie or a URL.
// The server decides what it covers and when it ends; this copy only drives the
// dialog and the countdown.
import type { StrongCodeCovered, StrongCodeWindow } from '../types/generated';

export const WINDOW_HEADER = 'X-Kronn-Code-Window';
/** The owner confirmed this very call in the dialog. */
export const WINDOW_CONFIRMED_HEADER = 'X-Kronn-Code-Window-Confirmed';

export interface LiveCodeWindow {
  token: string;
  /** `Date.now()` at which it ends. */
  until: number;
  /** Its code was typed to approve a command. */
  approves: boolean;
}

type Listener = () => void;
const listeners = new Set<Listener>();
let live: LiveCodeWindow | null = null;
let ending: ReturnType<typeof setTimeout> | undefined;
let closeOnServer: ((token: string) => void) | null = null;

function set(next: LiveCodeWindow | null) {
  clearTimeout(ending);
  live = next;
  if (next) ending = setTimeout(() => dropCodeWindow(next.token), next.until - Date.now());
  listeners.forEach(listener => listener());
}

/** The request layer registers how a window is closed on the server. */
export function registerWindowCloser(closer: (token: string) => void) {
  closeOnServer = closer;
}

export function openCodeWindow(opened: StrongCodeWindow) {
  if (opened.valid_for_secs <= 0) return;
  set({ token: opened.token, until: Date.now() + opened.valid_for_secs * 1000, approves: opened.approves });
}

export function liveCodeWindow(): LiveCodeWindow | null {
  if (live && live.until <= Date.now()) return null;
  return live;
}

/** Whether this window spares the code on a call the owner confirms. */
export const confirms = (window: LiveCodeWindow | null, covered: StrongCodeCovered | null | undefined) =>
  window !== null && (covered === 'confirm' || (covered === 'approve' && window.approves));

/** Whole seconds left, 0 once it ended. */
export const secondsLeft = (window: LiveCodeWindow | null) =>
  window ? Math.max(0, Math.ceil((window.until - Date.now()) / 1000)) : 0;

/** Forget a window the server no longer accepts. */
export function dropCodeWindow(token: string) {
  if (live?.token === token) set(null);
}

/** End the window now, here and on the server. */
export function closeCodeWindow() {
  if (!live) return;
  const { token } = live;
  set(null);
  closeOnServer?.(token);
}

export function subscribeCodeWindow(listener: Listener): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** Stable between changes, for `useSyncExternalStore`. */
export const codeWindowSnapshot = () => live;

/** A duration in words: "1 minute 42 secondes", or "1 min 42 s" when short. */
export function codeDuration(locale: string, secs: number, unitDisplay: 'long' | 'short' = 'long'): string {
  const unit = (value: number, name: 'minute' | 'second') =>
    new Intl.NumberFormat(locale, { style: 'unit', unit: name, unitDisplay }).format(value);
  const minutes = Math.floor(secs / 60);
  const rest = secs % 60;
  return [minutes > 0 && unit(minutes, 'minute'), (rest > 0 || minutes === 0) && unit(rest, 'second')]
    .filter(Boolean).join(' ');
}
