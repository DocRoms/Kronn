// KT-2559 — the readiness warnings (design drift, never a blocker): shown with
// the blockers but apart from them, in the interface language. The server's
// own message stays one click away for the detail it carries.
import { useEffect, useState } from 'react';
import { Info } from 'lucide-react';
import { workflows as workflowsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import type { Workflow, WorkflowWarning } from '../../types/generated';

const KNOWN_KINDS: readonly string[] = [
  'duplicated_exec_script',
  'exec_bypasses_plugin',
  'foreach_parent_in_other_project',
  'unreachable_signal',
  'bash_heredoc_substitution',
  'missing_step_data',
  'shadow_model_unavailable',
];

interface ReadinessWarningsProps {
  /** The workflow being shown: a warning raised on another one names it. */
  workflowId: string;
  warnings: WorkflowWarning[];
}

export function ReadinessWarnings({ workflowId, warnings }: ReadinessWarningsProps) {
  const { t } = useT();
  if (warnings.length === 0) return null;
  const title = t('wf.warnings.title');
  return (
    <section className="wf-warn-panel" role="status" aria-label={title} data-testid="readiness-warnings">
      <h4 className="wf-warn-title"><Info size={14} aria-hidden="true" />{title}</h4>
      <ul className="wf-warn-list">
        {warnings.map((warning, index) => {
          const known = KNOWN_KINDS.includes(warning.kind);
          return (
            <li key={`${warning.workflow_id}:${warning.kind}:${warning.steps.join(',')}:${index}`} className="wf-warn-item" data-kind={warning.kind}>
              <strong>{known ? t(`wf.warnings.${warning.kind}.title`) : warning.message}</strong>
              {warning.workflow_id !== workflowId && (
                <span className="wf-warn-where">{t('wf.warnings.inWorkflow', warning.workflow_name)}</span>
              )}
              {warning.steps.length > 0 && (
                <p className="wf-warn-steps">{t('wf.warnings.steps', warning.steps.join(', '))}</p>
              )}
              <p className="wf-warn-fix">
                <span className="wf-warn-fix-label">{t('wf.warnings.change')}</span>{' '}
                {known ? t(`wf.warnings.${warning.kind}.fix`) : warning.action}
              </p>
              {known && (
                <details className="wf-warn-detail" open={warning.kind === 'missing_step_data'}>
                  <summary>{t('wf.warnings.detail')}</summary>
                  <p>{warning.message}</p>
                </details>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** The editor's own panel: reads the saved workflow's warnings, and again after each save. */
export function WorkflowReadinessWarnings({ workflow }: { workflow: Pick<Workflow, 'id' | 'updated_at'> }) {
  const [warnings, setWarnings] = useState<WorkflowWarning[]>([]);
  useEffect(() => {
    let cancelled = false;
    Promise.resolve()
      .then(() => workflowsApi.readiness(workflow.id))
      .then(found => { if (!cancelled) setWarnings(found?.warnings ?? []); })
      .catch(() => { if (!cancelled) setWarnings([]); });
    return () => { cancelled = true; };
  }, [workflow.id, workflow.updated_at]);
  return <ReadinessWarnings workflowId={workflow.id} warnings={warnings} />;
}
