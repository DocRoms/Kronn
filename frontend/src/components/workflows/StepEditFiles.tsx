/**
 * KT-2528 — whether a Claude Code or Codex step may edit its run's own worktree
 * below Full access. The hint says when the setting has no effect: Kronn never
 * lets such a step write in the project's main checkout.
 */
import { FilePen } from 'lucide-react';
import type { WorkflowStep } from '../../types/generated';

interface Props {
  step: WorkflowStep;
  /** Each run works in its own worktree. */
  isolated: boolean;
  onChange: (enabled: boolean) => void;
  t: (key: string, ...args: (string | number)[]) => string;
  testId?: string;
}

/** The agents an OS sandbox holds (mirrors `access_launch::sandboxed_step_access`). */
const SANDBOXED_AGENTS: readonly string[] = ['ClaudeCode', 'Codex'];

export function StepEditFiles({ step, isolated, onChange, t, testId = 'wf-step-edit-files' }: Props) {
  if (!SANDBOXED_AGENTS.includes(step.agent)) return null;
  const enabled = step.agent_settings?.edit_files === true;
  return (
    <div className="flex-1" data-testid={testId}>
      <label className="wf-label">
        <input
          type="checkbox"
          data-testid={`${testId}-toggle`}
          checked={enabled}
          aria-describedby={`${testId}-hint`}
          onChange={e => onChange(e.target.checked)}
        />{' '}
        <FilePen size={12} /> {t('wf.editFiles.label')}
      </label>
      <p id={`${testId}-hint`} className="text-xs text-muted mb-1">{t('wf.editFiles.hint')}</p>
      {enabled && !isolated && (
        <p role="note" data-testid={`${testId}-note`} className="text-xs text-muted mb-1">{t('wf.editFiles.notIsolated')}</p>
      )}
    </div>
  );
}
