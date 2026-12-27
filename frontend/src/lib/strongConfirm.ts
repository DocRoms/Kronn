// KT-1496 — a route that returns a secret or destroys data asks for the strong
// confirmation when one is enrolled. The server answers 403 with the stable
// code below; the screen asks for the code inline, exchanges it for a
// short-lived single-use grant bound to that one call (`POST /api/trust/grants`),
// then repeats the very same request with the grant in `X-Kronn-Grant`. A
// second protected action asks again.
import { ApiRequestError } from './apiRequestError';
import { getUILocale, t } from './i18n';
import { describeStrongAction, type StrongAction } from './strongActions';
import { closeCodeWindow, dropCodeWindow, liveCodeWindow, openCodeWindow, WINDOW_CONFIRMED_HEADER, WINDOW_HEADER } from './strongCodeWindow';
import type { StrongCodeWorth, StrongGrant } from '../types/generated';

export const STRONG_CONFIRMATION_REQUIRED = 'strong_confirmation_required';
export const CONFIRM_HEADER = 'X-Kronn-Confirm';
export const GRANT_HEADER = 'X-Kronn-Grant';
/** Wrong codes before the caller gives up (the server locks at five anyway). */
const MAX_ASKS = 5;

export interface StrongPrompt {
  method: string;
  /** The `/api/…` path, without its query. */
  path: string;
  /** What the dialog names, built from the call before the prompt is kept:
   *  never the request body, which can hold a passphrase or a key (KT-2332). */
  action: StrongAction;
  /** Why the previous code was refused, when this is a retry. */
  message: string | null;
  /** The stable code of that refusal, which the dialog words itself. */
  messageCode?: string;
  /** Any other refusal of the code (the grant refused, the network down): the dialog words it. */
  refusal?: unknown;
  /** KT-2152 — what the server says a code is worth on this call. */
  worth?: StrongCodeWorth;
  /** A code or `null` to give up; `true` confirms with the code still valid. */
  answer: (code: string | true | null) => void;
}

/** The owner closed the dialog: the action is simply not done, nothing to report
 *  (KT-2332). Keeps the refusal's code, so older checks still see it; its message
 *  is in the interface's language, so a screen that shows it anyway shows no server English. */
export class StrongConfirmDeclined extends ApiRequestError {
  constructor(refused: ApiRequestError) {
    super(t(getUILocale(), 'strongConfirm.declined'), refused.code, refused.body);
    this.name = 'StrongConfirmDeclined';
  }
}

export const isStrongDeclined = (error: unknown): error is StrongConfirmDeclined =>
  error instanceof StrongConfirmDeclined;

/** Every code try was refused: the server may now lock the confirmation, so a batch
 *  stops there. Worded in the interface's language, as a closed dialog is. */
export class StrongConfirmExhausted extends ApiRequestError {
  constructor(refused: ApiRequestError) {
    super(t(getUILocale(), 'strongConfirm.exhausted'), refused.code, refused.body);
    this.name = 'StrongConfirmExhausted';
  }
}

export const isStrongExhausted = (error: unknown): error is StrongConfirmExhausted =>
  error instanceof StrongConfirmExhausted;

/** The path of a call without its query: what a grant is bound to. */
const callPath = (path: string) => path.split('?')[0];

/** KT-2152 — routes whose proof is the code itself, spent on the one request
 *  that names what it confirms: a grant would be bound to the route only. */
const CODE_ONLY_ROUTES = new Set(['POST /api/workflows/approve-lines']);
const takesTheCode = (method: string, path: string) =>
  CODE_ONLY_ROUTES.has(`${method.toUpperCase()} ${callPath(path)}`);

type Listener = () => void;
type Minter = (method: string, path: string, code: string) => Promise<Pick<StrongGrant, 'grant' | 'code_window'>>;

const listeners = new Set<Listener>();
const waiting: StrongPrompt[] = [];
let current: StrongPrompt | null = null;
let mint: Minter | null = null;

/** The request layer registers how a code becomes a grant (it owns the auth headers). */
export function registerGrantMinter(minter: Minter) {
  mint = minter;
}

function advance() {
  current = waiting.shift() ?? null;
  listeners.forEach(listener => listener());
}

/** What the dialog shows now: one prompt at a time. */
export function currentStrongPrompt(): StrongPrompt | null {
  return current;
}

export function subscribeStrongPrompt(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

interface PromptDetails { action?: StrongAction; messageCode?: string; refusal?: unknown; worth?: StrongCodeWorth }

/** Ask the owner for the code of `method path`; `null` when they decline. */
export async function askStrongCode(
  method: string,
  path: string,
  message: string | null,
  details: Omit<PromptDetails, 'worth'> = {},
): Promise<string | null> {
  // Without a worth the dialog offers no confirmation but the code.
  const answer = await askStrong(method, path, message, details);
  return typeof answer === 'string' ? answer : null;
}

function askStrong(
  method: string,
  path: string,
  message: string | null,
  details: PromptDetails,
): Promise<string | true | null> {
  return new Promise(resolve => {
    const prompt: StrongPrompt = {
      method,
      path: callPath(path),
      action: details.action ?? describeStrongAction(method, path),
      message,
      ...(details.messageCode !== undefined && { messageCode: details.messageCode }),
      refusal: details.refusal,
      ...(details.worth && { worth: details.worth }),
      answer: code => {
        resolve(code);
        advance();
      },
    };
    if (current) {
      waiting.push(prompt);
    } else {
      current = prompt;
      listeners.forEach(listener => listener());
    }
  });
}

export const isStrongRequired = (code: string | undefined | null): boolean =>
  code === STRONG_CONFIRMATION_REQUIRED;

/** The server's lock after repeated wrong codes (429): a backup code lifts it. */
export const CONFIRMATION_LOCKED = 'confirmation_locked';

/** A refusal another code may answer: a missing or wrong code, or a lock a backup code lifts. */
export const isCodeRefusal = (
  code: string | undefined | null,
): code is typeof STRONG_CONFIRMATION_REQUIRED | typeof CONFIRMATION_LOCKED =>
  isStrongRequired(code) || code === CONFIRMATION_LOCKED;

interface Refusal { message: string | null; code?: string; error?: unknown }

/** The worth of a code, carried by the refusal of a call that had no proof. */
const worthOf = (body: unknown): StrongCodeWorth | undefined =>
  (body as { data?: StrongCodeWorth | null } | null | undefined)?.data ?? undefined;

/** The refusal the dialog words, `null` when nothing the owner typed was refused.
 *  A code window that no longer passes is forgotten: the dialog asks for a code. */
function refusalOf(sent: Record<string, string>, code: string | undefined, message: string | null): Refusal {
  if (sent[WINDOW_HEADER]) dropCodeWindow(sent[WINDOW_HEADER]);
  if (code === CONFIRMATION_LOCKED) closeCodeWindow();
  const typed = Object.keys(sent).length > 0 && !sent[WINDOW_HEADER];
  if (!typed && code !== CONFIRMATION_LOCKED) return { message: null };
  return code === undefined ? { message } : { message, code };
}

/** Ask for the code until it yields a grant (or, with no minter, a code header).
 *  `declined` when the owner closes the dialog, `null` when they run out of tries. */
async function proofHeaders(
  method: string,
  path: string,
  refusal: Refusal,
  action: StrongAction,
  worth?: StrongCodeWorth,
): Promise<Record<string, string> | 'declined' | null> {
  let shown = refusal;
  // KT-2152 — showing a value needs no dialog while a code is valid.
  const live = liveCodeWindow();
  if (live && worth?.covered === 'show') return { [WINDOW_HEADER]: live.token };
  for (let asked = 0; asked < MAX_ASKS; asked += 1) {
    const code = await askStrong(method, path, shown.message, {
      action,
      ...(shown.code !== undefined && { messageCode: shown.code }),
      refusal: shown.error,
      ...(worth && { worth }),
    });
    if (code === null) return 'declined';
    if (code === true) {
      const confirmed = liveCodeWindow();
      if (confirmed) return { [WINDOW_HEADER]: confirmed.token, [WINDOW_CONFIRMED_HEADER]: '1' };
      // It ended between the click and here: this was no try of a code.
      shown = { message: null };
      asked -= 1;
      continue;
    }
    // A code that stays valid opens its window first, then proves the call by it.
    const codeOnly = takesTheCode(method, path);
    const lasting = !!worth?.covered && worth.valid_for_secs > 0;
    if (!mint || (codeOnly && !lasting)) return { [CONFIRM_HEADER]: code };
    try {
      const minted = await mint(method, callPath(path), code);
      // The code typed last is the one that stays valid.
      if (minted.code_window) {
        closeCodeWindow();
        openCodeWindow(minted.code_window);
        if (codeOnly) return { [WINDOW_HEADER]: minted.code_window.token, [WINDOW_CONFIRMED_HEADER]: '1' };
      }
      // The duration was turned off meanwhile: that code is spent, ask for another.
      if (codeOnly) {
        shown = { message: null };
        worth = undefined;
        continue;
      }
      return { [GRANT_HEADER]: minted.grant };
    } catch (error) {
      // A lockout ended every window on the server.
      if (error instanceof ApiRequestError && error.code === CONFIRMATION_LOCKED) closeCodeWindow();
      shown = {
        message: error instanceof Error ? error.message : String(error),
        ...(error instanceof ApiRequestError && error.code !== undefined && { code: error.code }),
        error,
      };
    }
  }
  return null;
}

/** Run a request, and when the server asks for the strong confirmation, ask the
 *  owner for the code and run it again with the grant it buys. `path` is the
 *  `/api/…` path of the call; `attempt` receives the extra headers to add;
 *  `body` is what the call sends: only the words the dialog names are kept. */
export async function withStrongConfirm<T>(
  method: string,
  path: string,
  attempt: (extraHeaders: Record<string, string>) => Promise<T>,
  body?: unknown,
): Promise<T> {
  const action = describeStrongAction(method, path, body);
  let headers: Record<string, string> = {};
  let worth: StrongCodeWorth | undefined;
  for (let asked = 0; ; asked += 1) {
    try {
      return await attempt(headers);
    } catch (error) {
      if (!(error instanceof ApiRequestError) || !isCodeRefusal(error.code)) throw error;
      if (asked >= MAX_ASKS) throw new StrongConfirmExhausted(error);
      worth = worthOf(error.body) ?? worth;
      // The refusal of a code just sent, or a lock met before any: a backup code lifts it.
      const granted = await proofHeaders(method, path, refusalOf(headers, error.code, error.message), action, worth);
      if (granted === 'declined') throw new StrongConfirmDeclined(error);
      if (granted === null) throw new StrongConfirmExhausted(error);
      headers = granted;
    }
  }
}

/** `fetch` for the calls that read the raw response (downloads, uploads).
 *  Closing the dialog, or running out of tries, rejects as `withStrongConfirm` does. */
export async function strongFetch(url: string, init: RequestInit & { method?: string }, path: string): Promise<Response> {
  const method = init.method ?? 'GET';
  const action = describeStrongAction(method, path);
  const callWith = (extra: Record<string, string>) =>
    fetch(url, { ...init, headers: { ...(init.headers as Record<string, string> | undefined), ...extra } });
  let headers: Record<string, string> = {};
  let worth: StrongCodeWorth | undefined;
  let response = await callWith(headers);
  for (let asked = 0; ; asked += 1) {
    if (response.status !== 403 && response.status !== 429) return response;
    const body = await response.clone().json().catch(() => /* a refusal without JSON is returned as it came */ null) as { error_code?: string; error?: string } | null;
    if (!isCodeRefusal(body?.error_code)) return response;
    const refused = new ApiRequestError(body?.error ?? '', body?.error_code, body);
    if (asked >= MAX_ASKS) throw new StrongConfirmExhausted(refused);
    worth = worthOf(body) ?? worth;
    const granted = await proofHeaders(method, path, refusalOf(headers, body?.error_code, body?.error ?? null), action, worth);
    if (granted === 'declined') throw new StrongConfirmDeclined(refused);
    if (granted === null) throw new StrongConfirmExhausted(refused);
    headers = granted;
    response = await callWith(headers);
  }
}
