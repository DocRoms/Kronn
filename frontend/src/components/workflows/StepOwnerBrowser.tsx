/**
 * The owner's browser for one Agent step: the widest capability a step can be
 * given (every session the owner has logged in), so it is a human choice, said
 * in plain words and confirmed when turned on. Agents cannot set it (the
 * backend refuses), and under Docker it is not available.
 */
import { useEffect, useState } from 'react';
import { Globe } from 'lucide-react';
import { health as healthApi } from '../../lib/api';
import { useConfirm } from '../ui/useConfirm';
import type { WorkflowStep } from '../../types/generated';

type Translate = (key: string, ...args: (string | number)[]) => string;

interface Props {
  step: WorkflowStep;
  /** The step's `agent_settings.owner_browser` after an edit. */
  onChange: (enabled: boolean) => void;
  t: Translate;
  /** Overrides the health probe; absent: read from the backend. */
  inDocker?: boolean;
  testId?: string;
}

/** The agents with an adapter for the owner's browser (mirrors `AgentSettings::owner_browser_refusal`). */
const OWNER_BROWSER_AGENTS: readonly string[] = ['ClaudeCode'];

export function StepOwnerBrowser({ step, onChange, t, inDocker, testId = 'wf-step-owner-browser' }: Props) {
  const [probed, setProbed] = useState(false);
  const { confirm, dialog } = useConfirm();
  useEffect(() => {
    if (inDocker !== undefined) return;
    try {
      healthApi.get().then(h => setProbed(!!h?.in_docker)).catch(() => { /* the host name in a hint only */ });
    } catch { /* no health probe: treated as a native install */ }
  }, [inDocker]);
  const docker = inDocker ?? probed;
  const enabled = step.agent_settings?.owner_browser === true;
  const supported = OWNER_BROWSER_AGENTS.includes(step.agent);
  // An enabled setting stays visible and can be turned off whatever the agent or host.
  const blocked = !enabled && (docker || !supported);
  const reason = docker ? t('wf.ownerBrowser.docker') : !supported ? t('wf.ownerBrowser.noAdapter') : null;

  const toggle = async (next: boolean) => {
    if (next && !(await confirm({
      title: t('wf.ownerBrowser.confirmTitle'),
      message: t('wf.ownerBrowser.confirm'),
      confirmLabel: t('wf.ownerBrowser.confirmAction'),
      tone: 'danger',
    }))) return;
    onChange(next);
  };

  return (
    <div className="flex-1" data-testid={testId}>
      <label className="wf-checkbox-label">
        <input
          type="checkbox"
          data-testid={`${testId}-toggle`}
          checked={enabled}
          disabled={blocked}
          aria-describedby={`${testId}-hint`}
          onChange={e => { void toggle(e.target.checked); }}
        />
        <Globe size={12} /> {t('wf.ownerBrowser.label')}
      </label>
      <p id={`${testId}-hint`} className="text-xs text-muted mb-1">
        {t('wf.ownerBrowser.hint')}
      </p>
      {(blocked || (enabled && reason)) && reason && (
        <p role="note" data-testid={`${testId}-reason`} className="text-xs text-muted mb-1">{reason}</p>
      )}
      {dialog}
    </div>
  );
}
