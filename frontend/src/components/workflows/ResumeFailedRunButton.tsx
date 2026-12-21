import { AlertTriangle, RotateCcw } from 'lucide-react';
import type { WorkflowRun } from '../../types/generated';
import { useT } from '../../lib/I18nContext';
import { useConfirm } from '../ui/useConfirm';
import { isSubWorkflowIntent, resumableFailure, uncertainSideEffectIntent } from '../../lib/failedRunResume';

interface Props {
  run: Pick<WorkflowRun, 'status' | 'state' | 'run_type' | 'parent_run_id'>;
  /** `retryUncertainEffect` once the human confirmed a replay that may repeat an effect. */
  onResume: (retryUncertainEffect: boolean) => void;
  disabled?: boolean;
  className?: string;
}

/** KT-2088 — « Resume from the failed step », shown only while the run can. A
 *  step that may already have had its effect asks the human first. */
export function ResumeFailedRunButton({ run, onResume, disabled, className = 'wf-run-cancel-btn' }: Props) {
  const { t } = useT();
  const { confirm, dialog } = useConfirm();
  const failure = resumableFailure(run);
  if (!failure) return null;
  const uncertain = uncertainSideEffectIntent(run);
  return (
    <>
      <button
        type="button"
        className={className}
        data-testid="resume-failed-run"
        disabled={disabled}
        onClick={async (e) => {
          e.stopPropagation();
          if (!uncertain) {
            onResume(false);
            return;
          }
          const subWorkflowNote = isSubWorkflowIntent(uncertain) ? ` ${t('wf.resumeSubWorkflowEffectNote')}` : '';
          const replay = await confirm({
            title: t('wf.resumeFailedUncertainTitle', uncertain.step_name),
            message: t('wf.resumeFailedUncertainConfirm', uncertain.step_name, uncertain.step_type) + subWorkflowNote,
            confirmLabel: t('wf.resumeFailedUncertainConfirmLabel'),
            tone: 'danger',
          });
          if (replay) onResume(true);
        }}
        title={t('wf.resumeFailedHint', failure.step_name)}
      >
        {uncertain ? <AlertTriangle size={10} /> : <RotateCcw size={10} />}
        {t('wf.resumeFailed')}
      </button>
      {/* The dialog is portalled, but its clicks still reach the run row. */}
      <span onClick={(e) => e.stopPropagation()}>{dialog}</span>
    </>
  );
}
