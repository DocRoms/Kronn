import { useEffect, useState } from 'react';
import { orchestration } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { allowedActions } from '../lib/orch-actions';
import { userError } from '../lib/userError';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { Button } from './ui/Button';
import { ConfirmDialog } from './ui/ConfirmDialog';
import type { TaskExecutionDetail } from '../types/generated';
import './ExecutionDecisionBar.css';

/** A decision whose form lives on the execution card of the plan. */
export type ExecutionDecision = 'approve' | 'request_changes' | 'reassign';

/** KT-1683 — the stop confirmation, the same wherever Stop is offered. */
export function StopExecutionDialog({ open, taskReference, onConfirm, onCancel }: {
  open: boolean;
  taskReference: string;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const { t } = useT();
  return (
    <ConfirmDialog
      open={open}
      title={t('orch.stopTitle', taskReference)}
      message={t('orch.stopConfirm')}
      confirmLabel={t('orch.stopAction')}
      tone="danger"
      onConfirm={onConfirm}
      onCancel={onCancel}
    />
  );
}

/**
 * KT-1683 — the controls of an execution on the notice that asks for its
 * review. Stop acts here; approve, request changes and reassign open the
 * execution card in the plan, where their forms are.
 */
export function ExecutionDecisionBar({ discussionId, executionId }: { discussionId: string; executionId: string }) {
  const { t } = useT();
  const [detail, setDetail] = useState<TaskExecutionDetail | null>(null);
  const [confirmStop, setConfirmStop] = useState(false);
  const [stopped, setStopped] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    orchestration.execution(executionId)
      .then(next => { if (active) setDetail(next); })
      // An execution that cannot be read offers no control rather than a wrong one.
      .catch(() => {});
    return () => { active = false; };
  }, [executionId]);

  const stop = useAsyncGuard(async () => {
    setConfirmStop(false);
    setError('');
    try {
      await orchestration.cancelExecution(executionId, 'Stopped from the review request in the room');
      setStopped(true);
    } catch (cause) {
      setError(userError(cause));
    }
  });

  if (stopped) {
    return <p className="orch-decision-note" role="status" data-testid="orch-decision-stopped">{t('orch.decision.stopped')}</p>;
  }
  if (!detail) return null;
  const execution = detail.lineage.execution;
  const actions = allowedActions(execution.status, execution.interrupted_from_status);
  if (!actions.stop) {
    return error ? <p className="orch-decision-error" role="alert" data-testid="orch-decision-error">{error}</p> : null;
  }
  const taskReference = detail.lineage.task_reference;
  // KT-2301 — the notice was read at mount: re-read before acting, so a state
  // that moved on says so instead of opening a panel that drops the request.
  const decide = async (action: ExecutionDecision) => {
    setError('');
    let fresh: TaskExecutionDetail;
    try {
      fresh = await orchestration.execution(executionId);
    } catch (cause) {
      setError(userError(cause));
      return;
    }
    setDetail(fresh);
    const now = fresh.lineage.execution;
    const allowed = allowedActions(now.status, now.interrupted_from_status);
    const stillAllowed = action === 'approve' ? allowed.approve
      : action === 'request_changes' ? allowed.requestChanges
        : allowed.reassign;
    if (!stillAllowed) {
      setError(t('orch.decision.noLongerAllowed', now.status));
      return;
    }
    window.dispatchEvent(new CustomEvent('kronn:open-discussion-plan', {
      detail: { discussionId, taskReference, executionAction: action },
    }));
  };

  return (
    <div className="orch-decision-bar" role="group" aria-label={t('orch.decision.label', taskReference)} data-testid="orch-decision-bar">
      {actions.approve && (
        <Button size="sm" data-testid="orch-decision-approve" onClick={() => void decide('approve')}>{t('orch.exec.approve')}</Button>
      )}
      {actions.requestChanges && (
        <Button size="sm" data-testid="orch-decision-request-changes" onClick={() => void decide('request_changes')}>{t('orch.exec.requestChanges')}</Button>
      )}
      {actions.reassign && (
        <Button size="sm" data-testid="orch-decision-reassign" onClick={() => void decide('reassign')}>{t('orch.exec.reassign')}</Button>
      )}
      <Button size="sm" variant="danger" data-testid="orch-decision-stop" onClick={() => setConfirmStop(true)}>{t('orch.exec.stop')}</Button>
      {error && <p className="orch-decision-error" role="alert">{error}</p>}
      <StopExecutionDialog
        open={confirmStop}
        taskReference={taskReference}
        onConfirm={() => void stop()}
        onCancel={() => setConfirmStop(false)}
      />
    </div>
  );
}
