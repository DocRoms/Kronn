import { useId, useState } from 'react';
import { ChevronDown, ShieldCheck, ShieldOff, ShieldAlert } from 'lucide-react';
import type { LivePageActionTrustState, LivePageApproval } from '../types/generated';
import { pages as pagesApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { userError } from '../lib/userError';
import './LivePageTrustedActions.css';

export interface LivePageTrustedActionsProps {
  pageId: string;
  trusts: LivePageActionTrustState[];
  /** What else the page does without a card (KT-2774). */
  approvals: LivePageApproval[];
  onChanged: () => Promise<void> | void;
}

const ANSWER_KEY: Record<string, string> = {
  approve: 'livePage.gate.approve',
  request_changes: 'livePage.gate.requestChanges',
  reject: 'livePage.gate.reject',
};

export const TRUSTED_ACTIONS_EXPANDED_KEY = 'kronn:pageTrustedActionsExpanded';

function readExpanded(): boolean {
  try {
    return localStorage.getItem(TRUSTED_ACTIONS_EXPANDED_KEY) === 'true';
  } catch {
    return false;
  }
}

function writeExpanded(value: boolean): void {
  try {
    localStorage.setItem(TRUSTED_ACTIONS_EXPANDED_KEY, String(value));
  } catch {
    // Private mode or blocked storage: the panel simply starts collapsed next time.
  }
}

/** Withdrawn approvals first, then actions awaiting approval, then the approved ones. */
function eligibleRank(state: LivePageActionTrustState): number {
  if (state.trust?.invalidated_reason) return 0;
  return state.active ? 2 : 1;
}

/**
 * The human side of KT-1029: from the Page's details, never from its HTML, a
 * reader lets one action run on a click without its card, or withdraws that.
 */
export function LivePageTrustedActions({ pageId, trusts, approvals, onChanged }: LivePageTrustedActionsProps) {
  const { t, tp } = useT();
  const detailsId = useId();
  const [expanded, setExpanded] = useState(readExpanded);
  const [confirming, setConfirming] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // The fingerprint shown here is what the server checks: a change since is refused.
  const approve = useAsyncGuard(async (state: LivePageActionTrustState) => {
    if (!state.fingerprint) return;
    try {
      await pagesApi.trustAction(state.action_id, state.fingerprint);
      setError(null);
      setConfirming(null);
    } catch (cause) {
      setError(userError(cause));
    }
    await onChanged();
  });

  const revoke = useAsyncGuard(async (state: LivePageActionTrustState) => {
    try {
      await pagesApi.revokeActionTrust(state.action_id);
      setError(null);
    } catch (cause) {
      setError(userError(cause));
    }
    await onChanged();
  });

  const withdraw = useAsyncGuard(async (approval: LivePageApproval) => {
    try {
      await pagesApi.revokeApproval(pageId, approval.id);
      setError(null);
    } catch (cause) {
      setError(userError(cause));
    }
    await onChanged();
  });

  if (trusts.length === 0 && approvals.length === 0) return null;

  const eligible = trusts
    .filter(state => state.fingerprint || state.active)
    .sort((a, b) => eligibleRank(a) - eligibleRank(b));
  const groups = new Map<string, LivePageActionTrustState[]>();
  for (const state of trusts) {
    if (state.fingerprint || state.active) continue;
    const reason = state.refusal ?? 'unknown';
    groups.set(reason, [...(groups.get(reason) ?? []), state]);
  }
  const active = eligible.filter(state => state.active).length;
  const approved = active + approvals.length;
  const pending = eligible.length - active;
  const ineligible = trusts.length - eligible.length;
  const withdrawn = trusts.filter(state => state.trust?.invalidated_reason).length;

  const toggle = () => {
    setExpanded(value => {
      writeExpanded(!value);
      return !value;
    });
  };

  const renderRow = (state: LivePageActionTrustState) => {
    const invalidated = state.trust?.invalidated_reason ?? null;
    return (
      <li key={state.action_id} data-testid={`page-trust-${state.action_ref}`}>
        <span className="live-page-trusted-actions__name">
          {state.target_name}
        </span>
        {state.also_runs.length > 0 && <small>{t('pages.trust.alsoRuns', state.also_runs.join(', '))}</small>}
        {state.active ? (
          <>
            <span className="live-page-trusted-actions__badge">{t('pages.trust.active')}</span>
            <button type="button" onClick={() => void revoke(state)}>
              <ShieldOff size={12} aria-hidden /> {t('pages.trust.revoke')}
            </button>
          </>
        ) : confirming === state.action_id ? (
          <span className="live-page-trusted-actions__confirm">
            <span>{t('pages.trust.confirm', state.target_name)}</span>
            <button type="button" onClick={() => void approve(state)}>{t('pages.trust.confirmYes')}</button>
            <button type="button" onClick={() => setConfirming(null)}>{t('common.cancel')}</button>
          </span>
        ) : (
          <>
            {invalidated && (
              <span className="live-page-trusted-actions__notice" role="status">
                <ShieldAlert size={12} aria-hidden /> {t('pages.trust.invalidated', t(`pages.trust.reason.${invalidated}`))}
              </span>
            )}
            {state.fingerprint && (
              <button type="button" onClick={() => setConfirming(state.action_id)}>
                <ShieldCheck size={12} aria-hidden /> {invalidated ? t('pages.trust.reapprove') : t('pages.trust.approve')}
              </button>
            )}
            {invalidated && (
              <button type="button" onClick={() => void revoke(state)}>{t('pages.trust.dismiss')}</button>
            )}
          </>
        )}
      </li>
    );
  };

  const counts = eligible.length + approvals.length === 0
    ? [tp('pages.trust.summaryNone', ineligible)]
    : [
      t('pages.trust.summaryPending', pending),
      tp('pages.trust.summaryApproved', approved),
      ...(ineligible > 0 ? [tp('pages.trust.summaryIneligible', ineligible)] : []),
    ];
  if (withdrawn > 0) counts.push(tp('pages.trust.summaryWithdrawn', withdrawn));

  return (
    <section
      className="live-page-trusted-actions"
      aria-label={t('pages.trust.title')}
      data-testid="page-trusted-actions"
      data-expanded={expanded}
    >
      <div className="live-page-trusted-actions__summary">
        <ShieldCheck size={13} aria-hidden />
        <strong>{t('pages.trust.title')}</strong>
        <span className="live-page-trusted-actions__counts" data-testid="page-trusted-actions-counts">
          {counts.join(' · ')}
        </span>
        <button
          type="button"
          className="live-page-trusted-actions__toggle"
          onClick={toggle}
          aria-expanded={expanded}
          aria-controls={detailsId}
          data-testid="page-trusted-actions-toggle"
        >
          {expanded ? t('pages.trust.hideDetails') : t('pages.trust.details')}
          <ChevronDown size={12} aria-hidden />
        </button>
      </div>
      {error && <p className="live-page-trusted-actions__error" role="alert">{error}</p>}
      {expanded && (
        <div id={detailsId} className="live-page-trusted-actions__details">
          <small className="live-page-trusted-actions__hint">{t('pages.trust.hint')}</small>
          {eligible.length > 0 && (
            <ul data-testid="page-trusted-actions-eligible">{eligible.map(renderRow)}</ul>
          )}
          {approvals.length > 0 && (
            <ul data-testid="page-approvals">
              {approvals.map(approval => (
                <li key={approval.id}>
                  <span className="live-page-trusted-actions__name">{approval.workflow_name}</span>
                  <small>
                    {approval.kind === 'refresh'
                      ? t('pages.trust.refresh', approval.subject)
                      : t('pages.trust.gate', approval.subject, t(ANSWER_KEY[approval.decision] ?? 'pages.trust.reason.unknown'))}
                    {approval.project_name && ` · ${approval.project_name}`}
                  </small>
                  <span className="live-page-trusted-actions__badge">{t('pages.trust.active')}</span>
                  <button type="button" onClick={() => void withdraw(approval)}>
                    <ShieldOff size={12} aria-hidden /> {t('pages.trust.revoke')}
                  </button>
                </li>
              ))}
            </ul>
          )}
          {[...groups.entries()].map(([reason, states]) => (
            <details
              key={reason}
              className="live-page-trusted-actions__group"
              data-testid={`page-trust-group-${reason}`}
              open={states.some(state => state.trust?.invalidated_reason) || undefined}
            >
              <summary>
                <ChevronDown size={12} aria-hidden className="live-page-trusted-actions__chevron" />
                <span>{t('pages.trust.ineligible', t(`pages.trust.reason.${reason}`))}</span>
                <span className="live-page-trusted-actions__count">{states.length}</span>
              </summary>
              <ul>{states.map(renderRow)}</ul>
            </details>
          ))}
        </div>
      )}
    </section>
  );
}
