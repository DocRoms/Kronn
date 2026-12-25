import { useCallback, useEffect, useState } from 'react';
import type { WorkflowRun } from '../../types/generated';
import { workflows as workflowsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { runActionRefusal } from '../../lib/userError';
import { resumableFailure, resumeRequest } from '../../lib/failedRunResume';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import { ResumeFailedRunButton } from './ResumeFailedRunButton';

interface Props {
  workflowId: string;
  runId: string;
  /** Called once the run is resumed, to read its new state. */
  onResumed?: () => void;
}

/** KT-2088 — the resume of a failed workflow run where only its ids are known
 *  (a discussion's action card): shown only while the run can resume. */
export function FailedRunResume({ workflowId, runId, onResumed }: Props) {
  const { t } = useT();
  const [run, setRun] = useState<WorkflowRun | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(() => {
    workflowsApi.getRun(workflowId, runId).then(setRun).catch(() => setRun(null));
  }, [workflowId, runId]);
  useEffect(load, [load]);

  const resume = useAsyncGuard(async (retryUncertainEffect: boolean) => {
    setBusy(true);
    setError(null);
    try {
      if (!run) return;
      await workflowsApi.resumeRun(runId, resumeRequest(run, retryUncertainEffect));
      onResumed?.();
    } catch (e) {
      setError(runActionRefusal('resume', e, t));
    } finally {
      setBusy(false);
      load();
    }
  });

  if (!run || !resumableFailure(run)) return null;
  return (
    <div className="discussion-action-card__resume" data-testid="action-card-resume-failed">
      <ResumeFailedRunButton
        run={run}
        disabled={busy}
        className="discussion-action-card__resume-btn"
        onResume={retryUncertainEffect => void resume(retryUncertainEffect)}
      />
      {error && <p className="discussion-action-card__diagnostic" role="alert">{error}</p>}
    </div>
  );
}
