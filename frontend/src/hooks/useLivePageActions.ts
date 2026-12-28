import { useCallback, useEffect, useRef, useState } from 'react';
import { pages as pagesApi } from '../lib/api';
import type {
  LivePageAction, LivePageActionTrustRefusal, LivePageActionTrustState, LivePageDetail,
} from '../types/generated';
import {
  hostTheme,
  hostThemeTokens,
  liveActionBindingKey,
  postLivePageActionSlot,
  postLivePageActionStates,
  postLivePageTheme,
  type LivePageActionAnchor,
  type LivePageActionIntent,
} from '../lib/live-page-sandbox';
import { isLaunchOutcomeUnknown } from '../lib/actionDiagnostic';

export interface LivePageActiveActionState {
  activation: number;
  actionRef: string;
  bindings: Record<string, string>;
  /** The Page's display text for its bindings, for the card only. */
  bindingLabels?: Record<string, string>;
  anchor: LivePageActionAnchor;
  /** What this click turned into once launched or declined — its own launch,
   * never written back over the offer the other buttons still draw from. */
  card?: LivePageAction;
  /** The row's finished launch, reachable from a fresh offer. */
  previous?: LivePageAction;
  /** Starting values the Page draws from its data for this row's fields. */
  prefill?: Record<string, string>;
  /** Why this click opened a card although the action has a human approval. */
  trustNotice?: LivePageActionTrustRefusal;
  /** The trusted launch's result could not be read back (KT-1516). */
  outcomeUnknown?: boolean;
}

export interface UseLivePageActionsResult {
  actions: LivePageAction[];
  /** The latest launch of every row that has run, for the buttons' state. */
  launches: LivePageAction[];
  /** Each offer's human approval to run without its card (KT-1029). */
  trusts: LivePageActionTrustState[];
  reloadTrusts: () => Promise<void>;
  activeAction: LivePageActiveActionState | null;
  selectedAction: LivePageAction | null;
  /** The offer behind the open card, even once that card shows a launch. */
  selectedOffer: LivePageAction | null;
  handleIntent: (intent: LivePageActionIntent) => void;
  /** Keeps the open card glued to its row while the Page scrolls. */
  moveAnchor: (anchor: LivePageActiveActionState['anchor']) => void;
  handleChanged: (action: LivePageAction, activation: number) => void;
  close: () => void;
  reload: (pageId: string | null) => Promise<void>;
}

const IN_FLIGHT = new Set<LivePageAction['state']>(['launching', 'running']);
// A decline is not a run: it never marks a button nor stands for its row.
const NOT_A_RUN = new Set<LivePageAction['state']>(['proposed', 'cancelled']);
const LAUNCH_REFRESH_MS = 3_000;
// A launch that ended at once: its card shows why, since no card was open.
const ENDED_AT_ONCE = new Set<LivePageAction['state']>(['failed', 'preflight_failed']);
const TRUST_REFUSAL = /trusted launch refused: ([a-z_]+)/;

function trustRefusal(cause: unknown): LivePageActionTrustRefusal {
  const code = TRUST_REFUSAL.exec(cause instanceof Error ? cause.message : String(cause))?.[1];
  return (code ?? 'not_trusted') as LivePageActionTrustRefusal;
}

/** An editable field the Page fills from its own data for the clicked row. */
function prefillsFromPage(action: LivePageAction): boolean {
  return action.values.some(value =>
    value.provenance === 'user_input' && (value.source_ref ?? '').trim().startsWith('<page.'));
}

function launchKey(actionRef: string, bindingKey: string): string {
  return `${actionRef}\n${bindingKey}`;
}

function sameLaunches(left: LivePageAction[], right: LivePageAction[]): boolean {
  return left.length === right.length && left.every((launch, index) => {
    const other = right[index];
    return other !== undefined && launch.id === other.id && launch.state === other.state
      && launch.updated_at === other.updated_at;
  });
}

/**
 * Owns the load -> validate -> activate -> mutate lifecycle for a Page's
 * inline Kronn actions, shared by the embedded viewer, the standalone tab
 * and every mosaic tile so a `kronn:page-action` intent resolves identically
 * everywhere. Validation reads a ref mirror, not the `actions` state, because
 * the sandbox bridge relay is connected once per iframe load and would
 * otherwise close over a stale snapshot.
 *
 * `actions` are the Page's offers and are never mutated by a click: one block
 * draws a button per dataset row, so the result of one row's launch belongs to
 * that click's card alone. `launches` holds the latest run of each row, which
 * is what a button shows and what clicking it reopens.
 */
export function useLivePageActions(onUnavailable: () => void): UseLivePageActionsResult {
  const [actions, setActions] = useState<LivePageAction[]>([]);
  const actionsRef = useRef<LivePageAction[]>([]);
  const [launches, setLaunchesState] = useState<LivePageAction[]>([]);
  const launchesRef = useRef<LivePageAction[]>([]);
  const [activeAction, setActiveActionState] = useState<LivePageActiveActionState | null>(null);
  const activeActionRef = useRef<LivePageActiveActionState | null>(null);
  const activationRef = useRef(0);
  const [trusts, setTrusts] = useState<LivePageActionTrustState[]>([]);
  const trustsRef = useRef<LivePageActionTrustState[]>([]);
  // Rows whose trusted launch request is still on the wire.
  const trustedPendingRef = useRef(new Set<string>());
  // Bumped on every Page change: a launch answer from an earlier Page is dropped.
  const pageGenerationRef = useRef(0);
  const launchTrustedRef = useRef<(offer: LivePageAction, intent: LivePageActionIntent, bindingKey: string) => void>(() => {});
  const pageIdRef = useRef<string | null>(null);
  const onUnavailableRef = useRef(onUnavailable);
  useEffect(() => { onUnavailableRef.current = onUnavailable; });

  const setActiveAction = useCallback((next: LivePageActiveActionState | null) => {
    activeActionRef.current = next;
    setActiveActionState(next);
  }, []);

  const setLaunches = useCallback((next: LivePageAction[]) => {
    if (sameLaunches(launchesRef.current, next)) return;
    launchesRef.current = next;
    setLaunchesState(next);
  }, []);

  const reload = useCallback(async (pageId: string | null) => {
    const samePage = pageIdRef.current === pageId;
    if (!samePage) pageGenerationRef.current += 1;
    pageIdRef.current = pageId;
    const [nextActions, nextLaunches, nextTrusts] = pageId
      ? await Promise.all([
        pagesApi.actions(pageId),
        // The buttons' state is a comfort: a failure to read it must never
        // cost the Page its actions.
        Promise.resolve().then(() => pagesApi.actionLaunches(pageId)).catch(() => [] as LivePageAction[]),
        // Without approvals every click opens its card, which is the safe side.
        Promise.resolve().then(() => pagesApi.actionTrusts(pageId)).catch(() => [] as LivePageActionTrustState[]),
      ])
      : [[], [], []];
    // The answer for a Page the reader has since left must not replace this one.
    if (pageIdRef.current !== pageId) return;
    setActions(nextActions);
    actionsRef.current = nextActions;
    setLaunches(nextLaunches);
    trustsRef.current = nextTrusts;
    setTrusts(nextTrusts);
    // A periodic refresh keeps the open card, and what was typed in it, while
    // the Page still offers its action.
    const current = activeActionRef.current;
    if (!samePage || !current || !nextActions.some(action => action.action_ref === current.actionRef)) {
      setActiveAction(null);
    }
  }, [setActiveAction, setLaunches]);

  const reloadTrusts = useCallback(async () => {
    const pageId = pageIdRef.current;
    if (!pageId) return;
    const next = await pagesApi.actionTrusts(pageId).catch(() => [] as LivePageActionTrustState[]);
    if (pageIdRef.current !== pageId) return;
    trustsRef.current = next;
    setTrusts(next);
  }, []);

  const moveAnchor = useCallback((anchor: LivePageActiveActionState['anchor']) => {
    const current = activeActionRef.current;
    if (!current) return;
    const previous = current.anchor;
    if (previous.left === anchor.left && previous.top === anchor.top
      && previous.width === anchor.width && previous.height === anchor.height
      && previous.slot === anchor.slot) return;
    setActiveAction({ ...current, anchor });
  }, [setActiveAction]);

  const handleIntent = useCallback((intent: LivePageActionIntent) => {
    const exists = actionsRef.current.some(action => action.action_ref === intent.actionRef);
    if (!exists) {
      onUnavailableRef.current();
      return;
    }
    const bindingKey = liveActionBindingKey(intent.bindings);
    const current = activeActionRef.current;
    // A second click on the button whose card is open closes it.
    if (current && current.actionRef === intent.actionRef
      && liveActionBindingKey(current.bindings) === bindingKey) {
      setActiveAction(null);
      return;
    }
    // A row still running reopens on that run. A finished one opens a fresh
    // offer, with its last run one click away: relaunching is the usual intent.
    const latest = launchesRef.current.find(launch =>
      launch.action_ref === intent.actionRef && launch.binding_key === bindingKey);
    const running = latest && IN_FLIGHT.has(latest.state) ? latest : undefined;
    const offer = actionsRef.current.find(action => action.action_ref === intent.actionRef);
    const trust = trustsRef.current.find(state => state.action_ref === intent.actionRef);
    // The host owns the gesture: this intent only exists after the relay saw
    // a live user activation. The server re-checks the approval itself.
    if (!running && offer && trust?.active) {
      launchTrustedRef.current(offer, intent, bindingKey);
      return;
    }
    activationRef.current += 1;
    const activation = activationRef.current;
    setActiveAction({
      ...intent,
      activation,
      ...(running ? { card: running } : {}),
      ...(!running && latest ? { previous: latest } : {}),
      ...(!running && trust?.trust?.invalidated_reason ? { trustNotice: trust.trust.invalidated_reason } : {}),
    });
    if (running || !offer || !prefillsFromPage(offer)) return;
    // The card opens at once; its fields fill when the row's values arrive.
    void pagesApi.actionPrefill(offer.id, intent.bindings)
      .then(prefill => {
        const current = activeActionRef.current;
        if (current?.activation === activation) setActiveAction({ ...current, prefill });
      })
      .catch(() => { /* the reader types the value, as without a prefill */ });
  }, [setActiveAction]);

  // Keyed on the activation, not the block: a launch that answers after the
  // user has already clicked another row of the same block must not land on
  // that row's card.
  const handleChanged = useCallback((changed: LivePageAction, activation: number) => {
    const current = activeActionRef.current;
    if (current && current.activation === activation) {
      setActiveAction({ ...current, card: changed });
    }
    if (changed.binding_key == null || NOT_A_RUN.has(changed.state)) return;
    const key = launchKey(changed.action_ref, changed.binding_key);
    const others = launchesRef.current.filter(launch =>
      launchKey(launch.action_ref, launch.binding_key ?? '') !== key);
    // Plain code-unit order, like the server's, so a poll that brings nothing
    // new compares equal to what is already shown.
    setLaunches([...others, changed].sort((left, right) => {
      const a = launchKey(left.action_ref, left.binding_key ?? '');
      const b = launchKey(right.action_ref, right.binding_key ?? '');
      return a < b ? -1 : a > b ? 1 : 0;
    }));
  }, [setActiveAction, setLaunches]);

  // A trusted click: no card unless the server refuses or the launch fails at once.
  useEffect(() => {
    launchTrustedRef.current = (offer, intent, bindingKey) => {
      const generation = pageGenerationRef.current;
      const key = `${offer.live_page_id}\n${launchKey(intent.actionRef, bindingKey)}`;
      if (trustedPendingRef.current.has(key)) return;
      trustedPendingRef.current.add(key);
      const activationAtLaunch = activationRef.current;
      const current = () => pageGenerationRef.current === generation;
      const openCard = (card: LivePageAction | undefined, trustNotice?: LivePageActionTrustRefusal, outcomeUnknown = false) => {
        // A card the reader opened since is newer than this answer.
        if (activationRef.current !== activationAtLaunch) return;
        activationRef.current += 1;
        setActiveAction({
          ...intent, activation: activationRef.current,
          ...(card ? { card } : {}),
          ...(trustNotice ? { trustNotice } : {}),
          ...(outcomeUnknown ? { outcomeUnknown } : {}),
        });
      };
      void pagesApi.launchAction(offer.id, { variables: {}, bindings: intent.bindings, trusted: true })
        .then(launched => {
          if (!current()) return;
          handleChanged(launched, -1);
          if (ENDED_AT_ONCE.has(launched.state)) openCard(launched);
        })
        .catch(cause => {
          if (!current()) return;
          // Its run may exist: the card says so, nothing relaunches it.
          if (isLaunchOutcomeUnknown(cause)) {
            openCard(undefined, undefined, true);
            return;
          }
          const refusal = trustRefusal(cause);
          // A double gesture on one row is dropped, not turned into a card.
          if (refusal === 'rate_limited') return;
          openCard(undefined, refusal);
          void reloadTrusts();
        })
        .finally(() => { trustedPendingRef.current.delete(key); });
    };
  }, [handleChanged, reloadTrusts, setActiveAction]);

  const close = useCallback(() => setActiveAction(null), [setActiveAction]);

  // While any row runs, keep the buttons honest even with no card open.
  const anyInFlight = launches.some(launch => IN_FLIGHT.has(launch.state));
  useEffect(() => {
    if (!anyInFlight) return undefined;
    const timer = window.setInterval(() => {
      const pageId = pageIdRef.current;
      if (!pageId) return;
      void pagesApi.actionLaunches(pageId)
        .then(next => { if (pageIdRef.current === pageId) setLaunches(next); })
        .catch(() => { /* the next tick retries; the buttons keep their last state */ });
    }, LAUNCH_REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [anyInFlight, setLaunches]);

  const selectedOffer = activeAction
    ? actions.find(action => action.action_ref === activeAction.actionRef) ?? null
    : null;
  const selectedAction = activeAction ? activeAction.card ?? selectedOffer : null;

  return {
    actions, launches, trusts, reloadTrusts, activeAction, selectedAction, selectedOffer,
    handleIntent, handleChanged, close, reload, moveAnchor,
  };
}

/**
 * Mirror the host theme into the opaque iframe by message. Rebuilding the
 * document would reload it and discard Page state.
 */
export function useLivePageTheme(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
): void {
  useEffect(() => {
    const push = () => {
      const target = iframeRef.current?.contentWindow ?? null;
      const theme = hostTheme();
      if (target && theme) postLivePageTheme(target, channelId, theme, hostThemeTokens());
    };
    push();
    const observer = new MutationObserver(push);
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    return () => observer.disconnect();
  }, [channelId, iframeRef]);
}

/**
 * Reserve the measured card height in the Page DOM. The privileged action card
 * remains in the host while the slot keeps subsequent rows below it.
 */
export function useLivePageActionSlot(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  active: LivePageActiveActionState | null,
  cardHeight: number | null,
): void {
  const actionRef = active?.actionRef ?? null;
  const bindingKey = active ? liveActionBindingKey(active.bindings) : null;
  useEffect(() => {
    const target = iframeRef.current?.contentWindow ?? null;
    if (!target) return undefined;
    if (actionRef === null || bindingKey === null || !cardHeight) {
      postLivePageActionSlot(target, channelId, null);
      return undefined;
    }
    postLivePageActionSlot(target, channelId, { actionRef, bindingKey, height: cardHeight });
    // Closing the card must close the collapse, including on unmount. The
    // frame captured above is the one that was told to open it; a frame that
    // has since reloaded carries no slot to close anyway.
    return () => postLivePageActionSlot(target, channelId, null);
  }, [actionRef, bindingKey, cardHeight, channelId, iframeRef]);
}

/**
 * Skip automatic publication when runtimeData is unchanged to preserve Page
 * state. publishPageData stays unconditional for onLoad to seed fresh frames.
 * The revision changes whenever a publication changes a dataset.
 * `extraKey` covers what the host adds to runtimeData besides the Page itself
 * (the standalone tab's view parameters).
 */
export function usePublishPageDataWhenChanged(
  detail: LivePageDetail | null,
  publishPageData: () => void,
  extraKey = '',
): void {
  const publishedRef = useRef<string | null>(null);
  const signature = detail
    ? [detail.id, detail.slug, detail.title, detail.data_revision, detail.datasets.length, extraKey].join('\u0000')
    : null;
  useEffect(() => {
    if (signature === null || publishedRef.current === signature) return;
    publishedRef.current = signature;
    publishPageData();
  }, [publishPageData, signature]);
}

/** Publish row action states on change and reload; returns the iframe onLoad callback. */
export function useActionStatesInFrame(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  launches: LivePageAction[],
  publishPageData: () => void,
): () => void {
  const publishStates = useCallback(() => {
    const target = iframeRef.current?.contentWindow ?? null;
    if (target) postLivePageActionStates(target, channelId, launches);
  }, [channelId, iframeRef, launches]);
  useEffect(() => { publishStates(); }, [publishStates]);
  return useCallback(() => {
    publishPageData();
    publishStates();
  }, [publishPageData, publishStates]);
}
