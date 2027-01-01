/**
 * `window.kronn`, version 1: the one interface of an Artifact with Kronn.
 *
 * In Kronn the object is there before the page's first script. An exported page gets the same
 * one from `js/kronn/core.js`, with `available: false`: it reaches no network, and every
 * operation answers `kronn_unavailable`.
 *
 * An operation never throws and never rejects. It resolves to `{ ok: true, value }` or to
 * `{ ok: false, error: { code, message } }`. A code is stable; a message is for a person.
 */
export interface KronnError<Code extends string = string> {
  code: Code | 'kronn_unavailable' | 'failed';
  message: string;
}
export type KronnRefused<Code extends string = string> = { ok: false; error: KronnError<Code> };
export type KronnResult<Value, Code extends string = never> = { ok: true; value: Value } | KronnRefused<Code>;

/** Asked from a click, a key or a touch. One gesture asks for one thing: the next needs another. */
export type GestureCode = 'needs_click' | 'invalid_request';

export interface KronnDataset {
  kind: 'snapshot' | 'time_series' | 'collection';
  /** `null`: never written, or written as null. Always `null` for a time series. */
  current: unknown;
  /** Of a time series, the oldest first. */
  points: Array<{ observed_at: string; value: unknown }>;
}

export interface KronnPageData {
  version: 1;
  page: { id: string; slug: string; title: string; data_revision: number; params?: Record<string, string> };
  prefs?: Record<string, boolean>;
  datasets: Record<string, KronnDataset>;
}

export interface KronnRun {
  run_id: string;
  workflow_id: string;
  workflow_name: string;
  status: string;
  started_at: string | null;
  step_index: number | null;
  total_steps: number | null;
  current_step: string | null;
  awaits_decision: boolean;
  /** The run in Kronn, for `links.open`. */
  link: string;
}

export type RefreshCode =
  | GestureCode
  /** The page has no data of this name. */
  | 'not_found'
  /** No enabled workflow fills it, or several do. */
  | 'no_producer' | 'multiple_producers'
  /** The workflow needs values nobody gave. */
  | 'missing_variables'
  /** The person said no. */
  | 'not_delegated'
  | 'busy'
  /** No answer after 10 minutes, or it was lost: the workflow may be running. Do not ask again by itself. */
  | 'outcome_unknown';

export type GateDecision = 'approve' | 'request_changes' | 'reject';
export type GateCode =
  | GestureCode
  /** The page does not declare `<meta name="kronn-runs" content="decide">`. */
  | 'not_declared'
  | 'not_delegated' | 'busy' | 'refused'
  /** No answer after 10 minutes, or it was lost: the decision may be taken. */
  | 'outcome_unknown';

export type SaveCode =
  /** A value JSON would change; the message names its place, as in `tile.sites[0].who`. */
  | 'invalid_json'
  | 'too_large'
  /** A `clear()` came after this `set()`. */
  | 'cleared'
  /** Another save than `ifVersion` is there: read it, then decide. */
  | 'conflict'
  | 'unreadable' | 'unavailable' | 'invalid_request';
/** `version` names the save that is there now, or that there is none. Another one after each write. */
export type KronnSaved<Value> = { ok: true; value: Value; version: string } | KronnRefused<SaveCode>;
/** Write only if this save is still there. Without it, the last write wins. */
export interface KronnSaveOptions { ifVersion?: string }

export interface Kronn {
  /** False outside Kronn. */
  readonly available: boolean;
  /** Of this contract. */
  readonly version: 1;
  readonly data: {
    /** `null` before the first data, and outside Kronn. */
    readonly current: KronnPageData | null;
    /** Waits for the first data, 30 seconds at most. */
    get(name: string): Promise<KronnResult<KronnDataset, 'not_found' | 'timeout'>>;
    /** Runs the workflow that fills it, under an approval already given or once the person agrees. */
    refresh(name: string): Promise<KronnResult<{ run_id: string }, RefreshCode>>;
  };
  readonly runs: {
    /** The unfinished runs. `null` before the first list. */
    readonly current: KronnRun[] | null;
    /** For a page that declares `<meta name="kronn-runs">`. */
    list(): Promise<KronnResult<KronnRun[], 'not_declared' | 'timeout'>>;
  };
  readonly gates: {
    /** `request_changes` needs a comment. The person confirms in Kronn. */
    decide(runId: string, decision: GateDecision, comment?: string): Promise<KronnResult<{ run_id: string; status: string | null }, GateCode>>;
  };
  readonly prefs: {
    /** `null`: never chosen. */
    get(key: 'notice-dismissed'): Promise<KronnResult<boolean | null, 'invalid_request' | 'timeout'>>;
    set(key: 'notice-dismissed', value: boolean): Promise<KronnResult<null, GestureCode>>;
  };
  readonly links: {
    /** An `http(s)` address, in a new tab. One of Kronn opens in Kronn. */
    open(url: string): Promise<KronnResult<null, GestureCode>>;
  };
  readonly files: {
    /** A file of the Artifact (`img/a.png`) or of the library (`kronn-asset:<id>`), within 5 minutes. */
    get(path: string): Promise<KronnResult<{ url: string; blob: Blob }, 'not_found' | 'unreadable' | 'timeout'>>;
  };
  /** One save per Artifact, shared by everyone who opens it. */
  readonly save: {
    /** `null`: nothing saved. */
    get(): Promise<KronnSaved<unknown>>;
    /** A property worth `undefined` is left out. In a list, or for the value itself, it is refused. */
    set(value: unknown, options?: KronnSaveOptions): Promise<KronnSaved<null>>;
    clear(options?: KronnSaveOptions): Promise<KronnSaved<null>>;
  };
  /**
   * Calls `listener` with what is already known, then at each change. Returns at once the
   * function that stops it, which may be called again. Outside Kronn nothing ever comes.
   */
  on(event: 'data', listener: (data: KronnPageData) => void): () => void;
  on(event: 'runs', listener: (runs: KronnRun[]) => void): () => void;
  on(event: 'theme', listener: (theme: string) => void): () => void;
  /** @deprecated Rejects. Use `files.get`. */
  file(path: string): Promise<{ url: string; blob: Blob }>;
  /** @deprecated Rejects. Use `save`. */
  readonly state: { load(): Promise<unknown>; save(value: unknown): Promise<void>; clear(): Promise<void> };
}

declare global {
  interface Window { kronn: Kronn }
}
