import { useEffect, useMemo, useRef, useState } from 'react';
import { ShieldAlert } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import type { AutoDisabledWorkflow, PendingApprovalLine } from '../../types/generated';
import { AUTO_DISABLE_REASON_KEY, localizeAutoDisableSummary } from '../../lib/autoDisableReason';
import './AutoDisabledReview.css';

/** A Cron, Tracker or Watch trigger runs on its own once enabled: always confirmed. */
function isScheduled(item: AutoDisabledWorkflow): boolean {
  return item.trigger.type === 'Cron' || item.trigger.type === 'Tracker' || item.trigger.type === 'Watch';
}

/** A line short enough to read whole is shown from the start. */
const SHORT_LINE_CHARS = 80;
const isShortLine = (line: PendingApprovalLine) => line.line.length <= SHORT_LINE_CHARS && !line.line.includes('\n');

const confirmScheduled = (item: AutoDisabledWorkflow, message: string) => !isScheduled(item) || window.confirm(message);

interface Props {
  items: AutoDisabledWorkflow[];
  /** Re-enables workflows that have no line awaiting approval. */
  onReenable: (ids: string[]) => Promise<void>;
  /** Approves exactly the lines shown, then re-enables `ids`. */
  onApprove: (lines: PendingApprovalLine[], ids: string[]) => Promise<void>;
  onOpen: (id: string) => void;
  onEdit: (id: string) => void;
  /** A workflow the review opens on (from the attention center). */
  focusId?: string | null;
}

/**
 * KT-1037, KT-2127 — workflows Kronn disabled on its own, and the Exec lines
 * that wait for a human's approval, listed for review. A line is approved only
 * after it has been shown; hidden when there is nothing to review.
 */
export function AutoDisabledReview({ items, onReenable, onApprove, onOpen, onEdit, focusId }: Props) {
  const { t, tp, locale } = useT();
  const [open, setOpen] = useState(false);
  const [shown, setShown] = useState<ReadonlySet<string>>(new Set());
  const [reviewAll, setReviewAll] = useState(false);
  const focusRef = useRef<HTMLLIElement | null>(null);

  // The review opens once per workflow the attention center points at.
  const [openedFor, setOpenedFor] = useState<string | null>(null);
  if (focusId && focusId !== openedFor) {
    setOpenedFor(focusId);
    setOpen(true);
  }
  useEffect(() => {
    if (open && focusId) focusRef.current?.scrollIntoView?.({ block: 'center' });
  }, [open, focusId, items.length]);

  const isShown = (line: PendingApprovalLine) => isShortLine(line) || shown.has(line.approval_hash);
  const reveal = (hashes: string[]) => setShown(current => new Set([...current, ...hashes]));

  const allLines = useMemo(() => {
    const byHash = new Map<string, PendingApprovalLine>();
    for (const item of items) for (const line of item.pending_lines) byHash.set(line.approval_hash, line);
    return [...byHash.values()];
  }, [items]);
  const disabledCount = items.filter(item => !item.enabled).length;
  // A sub-workflow of a listed workflow is reviewed inside it, once.
  const rootOf = useMemo(() => {
    const map = new Map<string, AutoDisabledWorkflow>();
    for (const item of items) {
      for (const subId of item.sub_workflow_ids) {
        if (subId !== item.id && !map.has(subId)) map.set(subId, item);
      }
    }
    // Two workflows listing each other would hide both: keep the first as a root.
    for (const [subId, root] of [...map]) {
      if (map.get(root.id)?.id === subId) map.delete(subId);
    }
    return map;
  }, [items]);
  const visibleItems = items.filter(item => !rootOf.has(item.id));
  // A root's count already holds its sub-workflows': each is counted once, on its root.
  const unlistedCount = visibleItems.reduce((sum, item) => sum + item.unlisted_approvals, 0);
  const panelName = t('wf.approvalPanelName');
  const coveredBy = (item: AutoDisabledWorkflow) =>
    items.filter(other => other.id !== item.id && item.sub_workflow_ids.includes(other.id) && rootOf.get(other.id) === item);
  const idsToEnable = (item: AutoDisabledWorkflow) =>
    [...(item.enabled ? [] : [item]), ...coveredBy(item).filter(sub => !sub.enabled)];
  const highlightId = (focusId && rootOf.get(focusId)?.id) || focusId;

  const reenableOne = useAsyncGuard(async (item: AutoDisabledWorkflow) => {
    if (!confirmScheduled(item, t('wf.autoDisabled.confirmScheduled', item.name))) return;
    await onReenable(idsToEnable(item).map(entry => entry.id));
  });
  const approveOne = useAsyncGuard(async (item: AutoDisabledWorkflow) => {
    if (item.pending_lines.some(line => !isShown(line))) return;
    const enabling = idsToEnable(item);
    if (!enabling.every(entry => confirmScheduled(entry, t('wf.autoDisabled.confirmScheduled', entry.name)))) return;
    await onApprove(item.pending_lines, enabling.map(entry => entry.id));
  });
  const reenableAll = useAsyncGuard(async () => {
    const disabled = items.filter(item => !item.enabled);
    const scheduled = disabled.filter(isScheduled).length;
    const message = scheduled > 0
      ? t('wf.autoDisabled.confirmAllScheduled', tp('wf.autoDisabled.confirmAllScheduled.n0', disabled.length), tp('wf.autoDisabled.confirmAllScheduled.n1', scheduled))
      : tp('wf.autoDisabled.confirmAll', disabled.length);
    if (!window.confirm(message)) return;
    if (allLines.length === 0) {
      await onReenable(disabled.map(item => item.id));
      return;
    }
    // Every line is on screen before this second click approves them.
    if (allLines.some(line => !isShown(line))) return;
    await onApprove(allLines, disabled.map(item => item.id));
    setReviewAll(false);
  });
  const startReviewAll = () => {
    setOpen(true);
    setReviewAll(true);
    reveal(allLines.map(line => line.approval_hash));
  };

  if (disabledCount === 0 && allLines.length === 0 && unlistedCount === 0) return null;

  const renderLines = (item: AutoDisabledWorkflow) => {
    const groups = new Map<string, PendingApprovalLine[]>();
    for (const line of item.pending_lines) groups.set(line.workflow_id, [...(groups.get(line.workflow_id) ?? []), line]);
    return [...groups.entries()].map(([workflowId, lines]) => (
      <div key={workflowId} className="wf-pending-group">
        {lines[0].sub_workflow && (
          <div className="wf-pending-group-title" data-testid="pending-subworkflow">
            {t('wf.autoDisabled.subWorkflow', lines[0].workflow_name)}
          </div>
        )}
        {lines.map(line => (
          <div key={line.approval_hash} className="wf-pending-line" data-testid="pending-line">
            <span className="wf-pending-step">{line.step}</span>
            <span className="wf-pending-phase">{t(`wf.autoDisabled.phase.${line.phase}`)}</span>
            {isShown(line)
              ? <code className="wf-pending-code">{line.line}</code>
              : <code className="wf-pending-code wf-pending-code-hidden">{t('wf.autoDisabled.lineHidden')}</code>}
            {isShown(line)
              ? <span className="wf-pending-seen" data-testid="pending-seen">{t('wf.autoDisabled.seen')}</span>
              : (
                <button type="button" className="wf-small-btn" onClick={() => reveal([line.approval_hash])}>
                  {t('wf.autoDisabled.show')}
                </button>
              )}
          </div>
        ))}
      </div>
    ));
  };

  const alsoNote = (item: AutoDisabledWorkflow) => {
    const subs = coveredBy(item).filter(sub => !sub.enabled);
    return subs.length > 0 ? tp('wf.autoDisabled.alsoReenables', subs.length, subs.map(sub => `« ${sub.name} »`).join(', ')) : '';
  };

  const renderFooter = (item: AutoDisabledWorkflow) => {
    const lines = item.pending_lines;
    if (lines.length === 0) {
      return (
        <div className="wf-pending-footer">
          {item.unlisted_approvals > 0 && (
            <span className="wf-pending-hint" data-testid="pending-unlisted">
              {tp('wf.autoDisabled.unlisted', item.unlisted_approvals, panelName)}
            </span>
          )}
          {item.unlisted_approvals > 0 && (
            <button type="button" className="wf-small-btn" onClick={() => onOpen(item.id)}>
              {t('wf.autoDisabled.openWorkflow')}
            </button>
          )}
          {alsoNote(item) && <span className="wf-pending-hint">{alsoNote(item)}</span>}
          {!item.enabled && (
            <button type="button" className="wf-small-btn" onClick={() => reenableOne(item)}>
              {t('wf.autoDisabled.reenable')}
            </button>
          )}
        </div>
      );
    }
    const remaining = lines.filter(line => !isShown(line)).length;
    return (
      <div className="wf-pending-footer">
        <span className="wf-pending-hint" data-testid="pending-hint">
          {[
            remaining > 0 ? tp('wf.autoDisabled.remaining', remaining, lines.length) : '',
            remaining === 0 && item.unlisted_approvals > 0 ? tp('wf.autoDisabled.unlisted', item.unlisted_approvals, panelName) : '',
            alsoNote(item),
            remaining === 0 && !item.enabled && isScheduled(item) ? t('wf.autoDisabled.scheduledNote') : '',
          ].filter(Boolean).join(' · ')}
        </span>
        <button type="button" className="wf-small-btn" onClick={() => onEdit(item.id)}>
          {t('wf.autoDisabled.openEditor')}
        </button>
        <button
          type="button"
          className="wf-small-btn wf-small-btn-accent wf-pending-approve"
          disabled={remaining > 0}
          onClick={() => approveOne(item)}
        >
          {item.enabled ? tp('wf.autoDisabled.approve', lines.length) : tp('wf.autoDisabled.approveAndReenable', lines.length)}
        </button>
      </div>
    );
  };

  return (
    <div className="wf-auto-disabled" role="region" aria-label={t('wf.autoDisabled.title')}>
      <div className="wf-auto-disabled-banner" data-testid="auto-disabled-banner">
        <ShieldAlert size={14} />
        <span className="flex-1">
          {disabledCount > 0 && tp('wf.autoDisabled.banner', disabledCount)}
          {allLines.length > 0 && (
            <>
              {disabledCount > 0 && ' · '}
              <strong data-testid="auto-disabled-banner-lines">{tp('wf.autoDisabled.bannerLines', allLines.length)}</strong>
            </>
          )}
          {unlistedCount > 0 && (
            <>
              {(disabledCount > 0 || allLines.length > 0) && ' · '}
              <span data-testid="auto-disabled-banner-unlisted">
                {tp('wf.autoDisabled.bannerUnlisted', unlistedCount, panelName)}
              </span>
            </>
          )}
        </span>
        <button
          type="button"
          className="wf-small-btn"
          aria-expanded={open}
          onClick={() => setOpen(value => !value)}
        >
          {t('wf.autoDisabled.details')}
        </button>
      </div>
      {open && (
        <div className="wf-auto-disabled-panel" data-testid="auto-disabled-panel">
          <ul className="wf-auto-disabled-list">
            {visibleItems.map(item => (
              <li
                key={item.id}
                ref={item.id === highlightId ? focusRef : undefined}
                className="wf-auto-disabled-row"
                data-testid="auto-disabled-row"
                data-focused={item.id === highlightId ? 'true' : undefined}
              >
                <div className="wf-auto-disabled-main">
                  <button type="button" className="wf-auto-disabled-name" onClick={() => onOpen(item.id)}>
                    {item.name}
                  </button>
                  <span className="wf-auto-disabled-reason">{t(AUTO_DISABLE_REASON_KEY[item.reason])}</span>
                  {(() => {
                    const summary = localizeAutoDisableSummary(item.summary, item.disabled_by, t);
                    return summary ? <span className="wf-auto-disabled-summary">{summary}</span> : null;
                  })()}
                  {item.disabled_by && (
                    <span className="wf-auto-disabled-meta">
                      {t('wf.autoDisabled.byWhen', item.disabled_by, new Date(item.disabled_at).toLocaleString(locale))}
                    </span>
                  )}
                  {item.pending_lines.length > 0 && (
                    <span className="wf-pending-count">{tp('wf.autoDisabled.lines', item.pending_lines.length)}</span>
                  )}
                </div>
                {item.pending_lines.length > 0 && <div className="wf-pending-lines">{renderLines(item)}</div>}
                {renderFooter(item)}
              </li>
            ))}
          </ul>
          <div className="wf-auto-disabled-actions">
            {reviewAll && allLines.length > 0 && (
              <span className="wf-pending-hint" data-testid="review-all-hint">{t('wf.autoDisabled.reviewAllHint')}</span>
            )}
            {disabledCount > 0 && (
              <button
                type="button"
                className="wf-small-btn wf-small-btn-accent"
                onClick={() => (allLines.length > 0 && !reviewAll ? startReviewAll() : reenableAll())}
              >
                {allLines.length > 0 && reviewAll
                  ? tp('wf.autoDisabled.approveAll', allLines.length)
                  : t('wf.autoDisabled.reenableAll')}
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
