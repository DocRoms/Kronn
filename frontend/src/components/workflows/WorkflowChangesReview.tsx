import { useEffect, useState } from 'react';
import { workflows as workflowsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { localizedRefusal } from '../../lib/userError';
import { localizeAutoDisableAuthor } from '../../lib/autoDisableReason';
import { changeFile } from '../../lib/workflowChanges';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import type { ChangedResource, WorkflowChanges } from '../../types/generated';
import { Button } from '../ui/Button';
import { DiffViewer } from '../ui/DiffViewer';
import { LoadingState } from '../ui/LoadingState';
import { useConfirm } from '../ui/useConfirm';
import './WorkflowChangesReview.css';

interface Props {
  workflowId: string;
  /** Offers « Réactiver » under the changes; without it, only the changes show. */
  onReenabled?: () => void;
  onOpen?: () => void;
}

const KINDS = ['workflow', 'prompt', 'qa', 'qe', 'skill'];

/**
 * KT-2089 — what agents changed since a human last had the workflow running,
 * then its re-enable: the server refuses it if anything changed after this was
 * read.
 */
export function WorkflowChangesReview({ workflowId, onReenabled, onOpen }: Props) {
  const { t, tp, locale } = useT();
  const { confirm, dialog } = useConfirm();
  const [loaded, setLoaded] = useState<WorkflowChanges | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    workflowsApi.changes(workflowId).then(
      changes => { if (live) setLoaded(changes); },
      (cause: unknown) => { if (live) setError(localizedRefusal(cause, t, tp, locale)); },
    );
    return () => { live = false; };
  }, [workflowId, round, t, tp, locale]);

  const reenable = useAsyncGuard(async (changes: WorkflowChanges) => {
    const name = changes.reenable.find(item => item.id === workflowId)?.name ?? '';
    if (changes.scheduled && !(await confirm({
      title: t('wf.autoDisabled.confirmScheduledTitle', name),
      message: t('wf.autoDisabled.confirmScheduled'),
      confirmLabel: t('wf.autoDisabled.reenable'),
      tone: 'primary',
    }))) return;
    setBusy(true);
    setError(null);
    try {
      await workflowsApi.reenableReviewed(changes);
      onReenabled?.();
    } catch (cause) {
      setError(localizedRefusal(cause, t, tp, locale));
      // What is shown may be what the server just refused.
      setRound(previous => previous + 1);
    } finally {
      setBusy(false);
    }
  });

  const heading = (resource: ChangedResource) =>
    t(`wf.changes.kind.${KINDS.includes(resource.kind) ? resource.kind : 'workflow'}`, resource.name);
  const subs = loaded?.reenable.filter(item => item.id !== workflowId) ?? [];

  return (
    <div className="wf-changes" data-testid="workflow-changes">
      {dialog}
      {!loaded && !error && <LoadingState size="sm" message={t('wf.changes.loading')} />}
      {loaded?.resources.length === 0 && <p className="wf-changes-note">{t('wf.changes.none')}</p>}
      {loaded?.resources.map(resource => (
        <section key={`${resource.workflow_id}|${resource.kind}|${resource.id}`} className="wf-changes-resource" data-testid="workflow-changes-resource">
          <h5 className="wf-changes-title">{heading(resource)}</h5>
          <p className="wf-changes-note">
            {t('wf.autoDisabled.byWhen', localizeAutoDisableAuthor(resource.edited_by, t), new Date(resource.edited_at).toLocaleString(locale))}
          </p>
          {resource.deleted && <p className="wf-changes-note">{t('wf.changes.deleted')}</p>}
          {resource.omitted.length > 0 && (
            <p className="wf-changes-note">{t('wf.changes.omitted', resource.omitted.join(', '))}</p>
          )}
          {resource.changes.length > 0
            ? <DiffViewer files={resource.changes.map(change => changeFile(change, t))} label={heading(resource)} maxHeight="md" />
            : !resource.deleted && resource.omitted.length === 0 && <p className="wf-changes-note">{t('wf.changes.same')}</p>}
        </section>
      ))}
      {loaded && onReenabled && loaded.reenable.length === 0 && (
        <p className="wf-changes-note" data-testid="workflow-changes-pending">{t('wf.changes.pending')}</p>
      )}
      {subs.length > 0 && onReenabled && (
        <p className="wf-changes-note">
          {tp('wf.autoDisabled.alsoReenables', subs.length, subs.map(sub => `« ${sub.name} »`).join(', '))}
        </p>
      )}
      {error && <p className="wf-changes-error" role="alert">{error}</p>}
      {loaded && (onReenabled || onOpen) && (
        <div className="wf-changes-actions">
          {onOpen && <Button size="sm" onClick={onOpen}>{t('wf.autoDisabled.openWorkflow')}</Button>}
          {onReenabled && loaded.reenable.length > 0 && (
            <Button size="sm" variant="primary" disabled={busy} data-testid="workflow-changes-reenable" onClick={() => void reenable(loaded)}>
              {t('wf.autoDisabled.reenable')}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}
