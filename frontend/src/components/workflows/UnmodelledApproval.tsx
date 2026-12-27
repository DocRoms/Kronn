// KT-1017 — a run value reaching a line Kronn does not check alone (a
// program it does not model, or any line an agent wrote) is refused unless a
// human confirms it. One approval covers the whole step, so every line it
// covers is listed; the server keeps an agent's save from setting it.
import { useEffect, useState } from 'react';
import { workflows as workflowsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { isAgentCode } from '../../lib/quickExecActivation';

interface UnmodelledApprovalProps {
  command: string;
  args: string[];
  /** The step's stdin template, which the same approval covers. */
  stdin?: string;
  /** The step's setup line, which the same approval covers. */
  setupCommand?: string;
  setupArgs?: string[];
  /** An agent last wrote these lines: any value needs the approval. */
  agentWritten?: boolean;
  /** The step's pinned scripts: a script shape on one needs no approval. */
  declaredScripts?: string[];
  /** A saved Quick Exec's line (KT-2212): one an agent wrote needs the
   *  activation whatever its arguments. */
  quickExec?: boolean;
  /** Drop a stored approval this line does not need. Off when the step's
   *  approval also covers other lines (CollectApiData sources). */
  clearStale?: boolean;
  approved: boolean;
  onChange: (approved: boolean) => void;
}

export function UnmodelledApproval({
  command, args, stdin, setupCommand, setupArgs, agentWritten, declaredScripts, quickExec, clearStale = true, approved, onChange,
}: UnmodelledApprovalProps) {
  const { t } = useT();
  const [covered, setCovered] = useState<string[]>([]);
  const key = JSON.stringify([
    command, args, stdin ?? null, setupCommand ?? null, setupArgs ?? [], !!agentWritten, declaredScripts ?? [], !!quickExec,
  ]);

  useEffect(() => {
    if (!command.trim()) {
      setCovered([]);
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      Promise.resolve()
        .then(() => workflowsApi.execLineCheck({
          command,
          args,
          ...(stdin ? { stdin } : {}),
          ...(setupCommand ? { setup_command: setupCommand, setup_args: setupArgs ?? [] } : {}),
          ...(agentWritten ? { agent_written: true } : {}),
          ...(declaredScripts && declaredScripts.length > 0 ? { declared_scripts: declaredScripts } : {}),
          ...(quickExec ? { quick_exec: true } : {}),
        }))
        .then(check => {
          if (cancelled) return;
          const lines = check.covered ?? [];
          setCovered(lines);
          // An approval no line needs any more never stays behind.
          if (clearStale && lines.length === 0 && approved) onChange(false);
        })
        .catch(() => { if (!cancelled) setCovered([]); });
    }, 300);
    return () => { cancelled = true; clearTimeout(timer); };
    // `key` carries every line; `approved` is read, never a trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  if (covered.length === 0) return null;
  const programs = [...new Set(covered.map(line => line.split(': ').slice(1).join(': ')))].join(', ');
  // KT-2212 — a saved Quick Exec line an agent wrote that hands no run value
  // to its program: what the human decides is whether to run this code at all.
  const agentCode = !!quickExec && isAgentCode({ ...(agentWritten === undefined ? {} : { agent_written: agentWritten }), args });
  // KT-1398 — say what is asked and why before the box: a bare checkbox under
  // the arguments was read as optional, and the run then failed.
  return (
    <div
      className="wf-unmodelled-block"
      data-approved={approved}
      data-agent-code={agentCode ? 'true' : undefined}
      data-testid="unmodelled-approval"
    >
      <p className="wf-unmodelled-title" role={approved ? undefined : 'alert'}>
        {agentCode
          ? (approved ? t('exec.approvalGivenCode', programs) : t('exec.approvalNeededCode', programs))
          : (approved ? t('exec.approvalGiven', programs) : t('exec.approvalNeeded', programs))}
      </p>
      <label className="wf-unmodelled-approval">
        <input
          type="checkbox"
          checked={approved}
          onChange={event => onChange(event.target.checked)}
        />
        <span>
          {agentCode
            ? t('exec.codeApprove', programs)
            : <>{agentWritten ? `${t('exec.agentWrittenApprove')} ` : ''}{t('exec.unmodelledApprove', programs)}</>}
        </span>
        <small>{t('exec.unmodelledCovers', covered.join(' · '))}</small>
      </label>
    </div>
  );
}
