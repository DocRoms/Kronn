import { useEffect, useRef, useState } from 'react';
import { Check, Loader2, RotateCcw, X } from 'lucide-react';
import { planning } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { Button } from './ui/Button';
import { userError } from '../lib/userError';
import type {
  PlanningProposal,
  PlanningProposalItem,
  ProposalDecision,
} from '../types/generated';

interface Props {
  proposal: PlanningProposal;
  discussionId: string;
  compact?: boolean;
  onChanged?: (proposal: PlanningProposal) => void;
}

function freshIdempotencyKey() {
  return globalThis.crypto?.randomUUID?.()
    ?? `proposal-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

function itemTitle(
  item: PlanningProposalItem,
  fallback: string,
  t: (key: string, ...args: (string | number)[]) => string,
) {
  if (item.action === 'status' && item.payload.task_id && item.payload.status) {
    return t(
      'planning.proposalAction.status',
      item.payload.task_id,
      t(`planning.status.${item.payload.status}`),
    );
  }
  if (item.action === 'complete' && item.payload.task_id) {
    return t('planning.proposalAction.complete', item.payload.task_id);
  }
  if (item.action === 'unblock' && item.payload.task_id) {
    return t('planning.proposalAction.unblock', item.payload.task_id);
  }
  return item.payload.title?.trim() || item.payload.task_id?.trim() || fallback;
}

export function PlanningProposalReview({
  proposal,
  discussionId,
  compact = false,
  onChanged,
}: Props) {
  const { t } = useT();
  const [current, setCurrent] = useState(proposal);
  const [savingItemId, setSavingItemId] = useState<string | null>(null);
  const [rejectingItemId, setRejectingItemId] = useState<string | null>(null);
  const [rejectReason, setRejectReason] = useState('');
  const [errors, setErrors] = useState<Record<string, string>>({});
  const retryKeys = useRef(new Map<string, string>());

  useEffect(() => setCurrent(proposal), [proposal]);

  // S9 — the task a created one goes under, by its reference and title, read once each.
  const [parents, setParents] = useState<Record<string, { reference: string; title: string }>>({});
  const parentKey = [...new Set(current.items
    .filter(item => item.action === 'create' && item.payload.parent_id)
    .map(item => item.payload.parent_id as string))].join('\n');
  useEffect(() => {
    if (!parentKey) return;
    let active = true;
    for (const ref of parentKey.split('\n')) {
      planning.get(ref)
        .then(task => {
          if (active) setParents(previous => ({ ...previous, [ref]: { reference: task.reference, title: task.title } }));
        })
        .catch(() => { /* the reference alone is shown */ });
    }
    return () => { active = false; };
  }, [parentKey]);

  const decide = async (
    item: PlanningProposalItem,
    decision: ProposalDecision,
    reason?: string,
  ) => {
    if (item.state !== 'pending' || savingItemId) return;
    const retrySlot = `${item.id}:${decision}`;
    const idempotencyKey = retryKeys.current.get(retrySlot) ?? freshIdempotencyKey();
    retryKeys.current.set(retrySlot, idempotencyKey);
    setSavingItemId(item.id);
    setErrors(previous => ({ ...previous, [item.id]: '' }));
    try {
      const result = await planning.decideProposalItem(current.id, item.id, {
        decision,
        ...(reason?.trim() ? { reason: reason.trim() } : {}),
        idempotency_key: idempotencyKey,
      });
      const next: PlanningProposal = {
        ...current,
        aggregate_state: result.aggregate_state,
        items: current.items.map(candidate => (
          candidate.id === item.id ? result.item : candidate
        )),
      };
      retryKeys.current.delete(retrySlot);
      setCurrent(next);
      setRejectingItemId(null);
      setRejectReason('');
      onChanged?.(next);
      window.dispatchEvent(new CustomEvent('kronn:plan-proposals-changed', {
        detail: { discussionId },
      }));
    } catch (cause) {
      setErrors(previous => ({ ...previous, [item.id]: userError(cause) }));
    } finally {
      setSavingItemId(null);
    }
  };

  return (
    <div
      className="planning-review"
      data-state={current.aggregate_state}
      data-compact={compact}
    >
      {current.items.map((item, index) => {
        const isSaving = savingItemId === item.id;
        const isRejecting = rejectingItemId === item.id;
        return (
          <div className="planning-review-item" data-state={item.state} key={item.id}>
            <div className="planning-review-item-main">
              <span className="planning-review-item-state" data-state={item.state}>
                {item.state === 'accepted' && <Check size={10} />}
                {item.state === 'rejected' && <X size={10} />}
                {t(`planning.proposalItem.${item.state}`)}
              </span>
              <strong>
                {itemTitle(item, t('planning.proposalItemFallback', index + 1), t)}
              </strong>
              {item.action === 'create' && item.payload.parent_id && (() => {
                const parent = parents[item.payload.parent_id];
                return (
                  <small className="planning-review-parent" data-testid="proposal-parent">
                    {parent
                      ? t('planning.proposalParent', parent.reference, parent.title)
                      : t('planning.proposalParentRef', item.payload.parent_id)}
                  </small>
                );
              })()}
              {item.payload.description && <small>{item.payload.description}</small>}
              {item.rejected_reason && (
                <small>{t('planning.proposalRejectedReason', item.rejected_reason)}</small>
              )}
              {errors[item.id] && (
                <small className="planning-review-error">
                  {errors[item.id]}
                  <Button
                    size="sm"
                    variant="ghost"
                    icon={<RotateCcw />}
                    onClick={() => void decide(
                      item,
                      isRejecting ? 'reject' : 'accept',
                      isRejecting ? rejectReason : undefined,
                    )}
                  >
                    {t('planning.retry')}
                  </Button>
                </small>
              )}
              {isRejecting && (
                <div className="planning-review-reject">
                  <input
                    aria-label={t('planning.proposalRejectReason')}
                    autoFocus
                    value={rejectReason}
                    onChange={event => setRejectReason(event.target.value)}
                    onKeyDown={event => {
                      if (event.key === 'Enter') {
                        void decide(item, 'reject', rejectReason);
                      } else if (event.key === 'Escape') {
                        setRejectingItemId(null);
                        setRejectReason('');
                      }
                    }}
                    placeholder={t('planning.proposalRejectReason')}
                    maxLength={500}
                  />
                  <Button
                    size="sm"
                    icon={isSaving ? <Loader2 className="spin" /> : <Check />}
                    onClick={() => void decide(item, 'reject', rejectReason)}
                    disabled={isSaving}
                  >
                    {t('planning.rejectProposal')}
                  </Button>
                </div>
              )}
            </div>
            {item.state === 'pending' && !isRejecting && (
              <div className="planning-review-actions">
                <Button
                  size="sm"
                  data-action="reject"
                  icon={<X />}
                  onClick={() => {
                    setRejectingItemId(item.id);
                    setRejectReason('');
                  }}
                  disabled={Boolean(savingItemId)}
                >
                  {t('planning.rejectProposal')}
                </Button>
                <Button
                  size="sm"
                  data-action="accept"
                  icon={isSaving ? <Loader2 className="spin" /> : <Check />}
                  onClick={() => void decide(item, 'accept')}
                  disabled={Boolean(savingItemId)}
                >
                  {t('planning.acceptProposal')}
                </Button>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}
