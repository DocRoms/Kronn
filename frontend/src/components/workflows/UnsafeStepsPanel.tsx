// KT-1017 — saved Exec steps that interpolate a value into inline code are
// refused at run time. This panel names them and, on request, shows the
// suggested positional-argument rewrite as a diff; nothing is applied until
// the user clicks Apply. When a step needs a manual fix, it offers a ready
// prompt to hand to an agent. KT-1138 — a line that only lacks a human's
// approval is told apart from a value inside code, and blocked sub-workflows
// or rollbacks are named so a saved chain is never mistaken for a ready one.
import { useEffect, useState } from 'react';
import { AlertTriangle, ShieldCheck } from 'lucide-react';
import { quickExecs as quickExecsApi, workflows as workflowsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { commandLine } from '../../lib/commandLine';
import { groupQuickExecBlockers } from '../../lib/pendingQuickExecs';
import { ActivateAllQuickExecs, ReadVariables, type PendingActivation } from '../QuickExecActivation';
import { activationRequest, isAgentCode } from '../../lib/quickExecActivation';
import { blockerReasonKey } from '../../lib/blockerReason';
import { localizedRefusal } from '../../lib/userError';
import { useConfirm } from '../ui/useConfirm';
import '../QuickExecActivation.css';
import type { DisabledSubWorkflow, QuickExec, UnsafeExecStep, Workflow, WorkflowBlocker, WorkflowReadiness } from '../../types/generated';
import { isStrongDeclined } from '../../lib/strongConfirm';
import { ReadinessWarnings } from './ReadinessWarnings';

interface UnsafeStepsPanelProps {
  workflow: Workflow;
  onApply: (issue: UnsafeExecStep) => Promise<void>;
  /** KT-1017 — a human approves the steps whose lines need it, in one save. */
  onApprove?: (...issues: ApprovedStep[]) => Promise<void>;
  /** A Quick Exec was activated here: the page re-reads what still waits. */
  onActivated?: () => void;
  /** Opens the workflow's project setting, for a foreach that needs a project. */
  onAttachProject?: () => void;
}

/** The line a human approves, named by its hash; a step a level approved has none. */
export type ApprovedStep = Pick<UnsafeExecStep, 'step_name' | 'on_failure' | 'approval_hash'>;

const issueKey = (issue: UnsafeExecStep) =>
  `${issue.on_failure ? 'rollback' : 'main'}:${issue.step_name}:${issue.phase}:${issue.source_alias ?? ''}`;

/** The line of the Quick Exec a blocker names, as read with the blockers. */
const quickExecLine = (execs: QuickExec[], id: string) => {
  const exec = execs.find(item => item.id === id);
  return exec ? commandLine(exec.command, exec.args) : '';
};

/** KT-2339 — a SubWorkflow foreach in a workflow that runs in no worktree. */
export const FOREACH_NEEDS_WORKTREE = 'sub_workflow_foreach_needs_worktree';
/** The same, in a workflow with no project: a project is the fix, never isolation. */
const FOREACH_NEEDS_PROJECT = 'sub_workflow_foreach_needs_project';
/** A step that runs a disabled sub-workflow. */
const CHILD_DISABLED = 'sub_workflow_child_disabled';

/** A sentence written for the human, for the reasons whose message is written for an agent. */
const OWN_EXPLANATION: Readonly<Record<string, string>> = {
  [FOREACH_NEEDS_WORKTREE]: 'wf.foreachWorktree.explain',
  [FOREACH_NEEDS_PROJECT]: 'wf.foreachWorktree.explainNoProject',
  [CHILD_DISABLED]: 'wf.childDisabled.explain',
  // KT-2652: native Windows has no run folder for the approved copy of a script.
  scripts_need_run_folder: 'wf.scriptsNeedRunFolder.explain',
};

/** KT-2212 — a stored command the save rules now refuse (`STALE_COMMAND_REASON`). */
const isStale = (blocker: WorkflowBlocker) => blocker.reason === 'stale_command';

const phaseLabel = (issue: UnsafeExecStep, t: (key: string, ...args: (string | number)[]) => string) => {
  if (issue.phase === 'setup') return ` (${t('wf.unsafeSetup')})`;
  if (issue.phase === 'stdin') return ' (stdin)';
  if (issue.phase === 'source') return ` (${t('wf.unsafeSource', issue.source_alias ?? '')})`;
  return '';
};

export function UnsafeStepsPanel({ workflow, onApply, onApprove, onActivated, onAttachProject }: UnsafeStepsPanelProps) {
  const { t, tp, locale } = useT();
  const { confirm, dialog } = useConfirm();
  const [found, setFound] = useState<UnsafeExecStep[]>([]);
  // The version `found` was read for: older lines approve nothing.
  const [foundFor, setFoundFor] = useState<Workflow | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [applying, setApplying] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [readiness, setReadiness] = useState<WorkflowReadiness | null>(null);
  const [reload, setReload] = useState(0);
  const busy = applying !== null || foundFor !== workflow;
  const [approveError, setApproveError] = useState<string | null>(null);
  // The Quick Execs the blockers name, read with them: the line shown is the
  // line an activation sends.
  const [blockedExecs, setBlockedExecs] = useState<QuickExec[]>([]);

  useEffect(() => {
    let cancelled = false;
    Promise.resolve()
      .then(() => workflowsApi.unsafeSteps(workflow.id))
      .then(lines => { if (!cancelled) { setFound(lines); setFoundFor(workflow); } })
      .catch(() => { if (!cancelled) { setFound([]); setFoundFor(workflow); } });
    Promise.resolve()
      .then(() => workflowsApi.readiness(workflow.id))
      .then(async found => {
        const named = (found?.blockers ?? []).some(blocker => blocker.quick_exec);
        const execs = named ? await Promise.resolve(quickExecsApi.list()).catch(() => /* the blockers show without their lines */ []) : [];
        if (cancelled) return;
        setReadiness(found ?? null);
        setBlockedExecs(execs ?? []);
      })
      .catch(() => { if (!cancelled) setReadiness(null); });
    return () => { cancelled = true; };
  }, [workflow, reload]);

  // KT-2212 round 13 — a step with a stored command the save rules now refuse
  // never runs, whatever is approved on it: its lines are not approvals to
  // give. The step shows its stale blocker (« edit the step ») instead; the
  // server leaves these lines out too (`unsafe_steps_of`).
  // Round 14 (N3): matched per step, rollback side, phase (the stdin a main
  // command reads is that command's) and inline source alias, as the server
  // does, so a live phase of a step with a stale one keeps its line.
  const staleSteps = (readiness?.blockers ?? []).filter(
    blocker => blocker.workflow_id === workflow.id && isStale(blocker) && blocker.step,
  );
  const issuePhase = (issue: UnsafeExecStep) => (issue.phase === 'stdin' ? 'main' : issue.phase);
  const issues = found.filter(issue => !staleSteps.some(blocker =>
    blocker.step === issue.step_name
    && blocker.on_failure === issue.on_failure
    && blocker.phase === issuePhase(issue)
    && (blocker.source_alias ?? null) === (issue.source_alias ?? null)));

  // KT-1398 — a saved Quick Exec a collection runs is activated here, on the
  // Quick Exec itself: the run reads the approval from its row. KT-1490: the
  // line shown is the line sent, and the server refuses it if it changed since;
  // the panel then reads again and shows the new line.
  const approveQuickExec = async (blocker: WorkflowBlocker) => {
    const target = blocker.quick_exec;
    if (!target || applying) return;
    setApplying(`qe:${target.id}`);
    setApproveError(null);
    try {
      const exec = blockedExecs.find(item => item.id === target.id);
      if (!exec) throw new Error(t('wf.qeApproveMissing', target.name));
      await quickExecsApi.activate(exec.id, activationRequest(exec));
      setReload(value => value + 1);
      onActivated?.();
    } catch (error) {
      if (!isStrongDeclined(error)) setApproveError(localizedRefusal(error, t, tp, locale));
      setReload(value => value + 1);
    } finally {
      setApplying(null);
    }
  };

  // KT-2339 — the setting that fixes a foreach without a worktree, set in one click.
  const requireIsolation = async () => {
    if (applying) return;
    setApplying('isolation');
    setApproveError(null);
    try {
      await workflowsApi.update(workflow.id, {
        workspace_config: { ...(workflow.workspace_config ?? { hooks: {} }), require_isolation: true },
      });
      onActivated?.();
    } catch (error) {
      if (!isStrongDeclined(error)) setApproveError(localizedRefusal(error, t, tp, locale));
    } finally {
      setApplying(null);
      setReload(value => value + 1);
    }
  };

  // KT-2339 — the disabled sub-workflow a step runs, enabled once the person confirms.
  const enableChild = async (child: DisabledSubWorkflow) => {
    if (applying) return;
    const yes = await confirm({
      title: t('wf.childDisabled.confirm', child.name),
      confirmLabel: t('wf.childDisabled.enable'),
      tone: 'primary',
    });
    if (!yes) return;
    setApplying(`child:${child.id}`);
    setApproveError(null);
    try {
      await workflowsApi.reenable([child.id]);
      onActivated?.();
    } catch (error) {
      if (!isStrongDeclined(error)) setApproveError(localizedRefusal(error, t, tp, locale));
    } finally {
      setApplying(null);
      setReload(value => value + 1);
    }
  };

  // Blockers that live in another workflow of the chain, grouped by workflow;
  // a disabled sub-workflow is counted apart, as the list and the wizard show it.
  const elsewhere = new Map<string, { name: string; total: number; human: number; disabled: number }>();
  // This workflow's blockers the unsafe-line list does not already show
  // (unpinned scripts, allowlist, destructive or missing config).
  const shown = (blocker: WorkflowBlocker) => issues.some(issue =>
    issue.step_name === blocker.step
    && issue.phase === blocker.phase
    && issue.on_failure === blocker.on_failure
    && issue.reason === blocker.reason);
  const local: WorkflowBlocker[] = [];
  for (const blocker of readiness?.blockers ?? []) {
    if (blocker.workflow_id === workflow.id) {
      if (!shown(blocker)) local.push(blocker);
      continue;
    }
    const entry = elsewhere.get(blocker.workflow_id) ?? { name: blocker.workflow_name, total: 0, human: 0, disabled: 0 };
    entry.total += 1;
    if (blocker.reason === CHILD_DISABLED) entry.disabled += 1;
    else if (blocker.human_only) entry.human += 1;
    elsewhere.set(blocker.workflow_id, entry);
  }

  // KT-2559 — design warnings never block: shown apart, even with no blocker.
  const warnings = (
    <ReadinessWarnings workflowId={workflow.id} warnings={readiness?.warnings ?? []} />
  );
  if (issues.length === 0 && local.length === 0 && elsewhere.size === 0) return warnings;

  // KT-1695 — a Quick Exec several steps use is listed once, with its steps.
  const quickExecGroups = groupQuickExecBlockers(local);
  const stepsOf = new Map(quickExecGroups.map(group => [group.quickExec.id, group.steps]));
  // KT-2212 round 12 — a Quick Exec whose stored command the save rules now
  // refuse is not an activation to give (the server refuses it, and would fail
  // the whole batch): it is shown with « edit the line », never activated.
  const staleQuickExecs = new Set(
    local.filter(isStale).flatMap(blocker => (blocker.quick_exec ? [blocker.quick_exec.id] : [])),
  );
  const firstOfQuickExec = new Set<WorkflowBlocker>();
  const seenQuickExecs = new Set<string>();
  for (const blocker of local) {
    if (!blocker.quick_exec || seenQuickExecs.has(blocker.quick_exec.id)) continue;
    seenQuickExecs.add(blocker.quick_exec.id);
    firstOfQuickExec.add(blocker);
  }
  const activatable: PendingActivation[] = quickExecGroups.flatMap(group => {
    if (staleQuickExecs.has(group.quickExec.id)) return [];
    const exec = blockedExecs.find(item => item.id === group.quickExec.id);
    return exec ? [{
      id: exec.id,
      name: group.quickExec.name,
      program: group.quickExec.program,
      command: exec.command,
      args: exec.args,
      exec,
      steps: group.steps,
    }] : [];
  });

  const codeIssues = issues.filter(issue => issue.reason !== 'unmodelled_program');
  const approvalIssues = issues.filter(issue => issue.reason === 'unmodelled_program');
  const sameStep = (a: ApprovedStep, b: ApprovedStep) => a.step_name === b.step_name && a.on_failure === b.on_failure;
  // A script's contents are approved in the editor: its step stays out of the
  // common approval, which one refused step would refuse whole.
  const together = approvalIssues.filter(issue => issue.approval_hash && !local.some(
    blocker => blocker.phase === 'script' && blocker.step === issue.step_name && blocker.on_failure === issue.on_failure));
  const needsHuman = approvalIssues.length > 0 || local.some(blocker => blocker.human_only);
  // The banner, the room card and the messages point to this name: unsafe code beside it never hides it.
  const panelName = t('wf.approvalPanelName');
  const title = needsHuman
    ? codeIssues.length > 0 ? t('wf.unsafeAndApprovalTitle', panelName) : t('wf.approvalTitle', panelName)
    : codeIssues.length > 0 ? t('wf.unsafeTitle') : t('wf.readinessTitle');

  // Nothing failed when the only thing left is a human's activation: the panel
  // is neutral then, and keeps the error frame for code that is unsafe.
  const waitingOnly = codeIssues.length === 0 && needsHuman
    && local.every(blocker => blocker.human_only || (!!blocker.quick_exec && !isStale(blocker)));

  // A line that needs a human's approval is not an agent's to work around.
  const manualIssues = issues.filter(
    issue => !issue.suggested_args && issue.reason !== 'unmodelled_program',
  );
  const agentPrompt = manualIssues.length === 0 ? '' : tp('wf.unsafeAgentPrompt', manualIssues.length, workflow.name, workflow.id, manualIssues
      .map(issue => {
        const what = issue.placeholder || issue.reason;
        const why = issue.manual_fix ? ` — ${issue.manual_fix}` : '';
        return `- ${issue.step_name}${phaseLabel(issue, t)} : ${what}${why}`;
      })
      .join('\n'));

  const copyPrompt = async () => {
    try {
      await navigator.clipboard.writeText(agentPrompt);
      setCopied(true);
    } catch {
      // Clipboard can be refused; the prompt stays visible to copy by hand.
      setCopied(false);
    }
  };

  const apply = async (issue: UnsafeExecStep) => {
    const key = issueKey(issue);
    if (applying) return;
    setApplying(key);
    try {
      await onApply(issue);
      setOpen(null);
    } finally {
      setApplying(null);
    }
  };

  const approve = async (...shown: UnsafeExecStep[]) => {
    const [first] = shown;
    if (applying || !onApprove || !first) return;
    setApplying(issueKey(first));
    try {
      await onApprove(...shown);
      setOpen(null);
    } finally {
      setApplying(null);
    }
  };

  return (
    <>
    <section
      className="wf-unsafe-panel"
      role="alert"
      aria-label={title}
      data-tone={waitingOnly ? 'neutral' : 'error'}
    >
      {dialog}
      <ActivateAllQuickExecs
        items={activatable}
        disabled={busy}
        onActivated={() => { setReload(value => value + 1); onActivated?.(); }}
        onRefresh={() => setReload(value => value + 1)}
        heading={(
          <h4 className="wf-unsafe-title">
            {waitingOnly ? <ShieldCheck size={14} /> : <AlertTriangle size={14} />}
            {title}
          </h4>
        )}
      />
      {codeIssues.length > 0 && <p className="wf-unsafe-intro" data-kind="code">{t('wf.unsafeIntro')}</p>}
      {approvalIssues.length > 0 && (
        <p className="wf-unsafe-intro" data-kind="approval">{t('wf.approvalIntro')}</p>
      )}
      {onApprove && together.some(issue => together[0] && !sameStep(issue, together[0])) && (
        <button
          type="button"
          className="wf-btn-secondary wf-unsafe-apply"
          disabled={busy}
          onClick={() => { void approve(...together); }}
        >
          {t('wf.unsafeApproveAll')}
        </button>
      )}
      {local.length > 0 && (
        <ul className="wf-unsafe-list" data-testid="readiness-local">
          {local.map((blocker, index) => {
            // The later steps of a Quick Exec already listed add nothing.
            if (blocker.quick_exec && !firstOfQuickExec.has(blocker)) return null;
            const steps = blocker.quick_exec ? stepsOf.get(blocker.quick_exec.id) ?? [] : [];
            const reason = t(blockerReasonKey(blocker.reason, blocker.kind));
            return (
            <li
              key={`${blocker.on_failure ? 'rollback' : 'main'}:${blocker.step ?? ''}:${blocker.phase ?? ''}:${blocker.kind}:${index}`}
              className="wf-unsafe-item"
              data-kind={blocker.kind}
            >
              <div className="wf-unsafe-item-head">
                <span>
                  <strong>{blocker.quick_exec ? blocker.quick_exec.name : blocker.step ?? blocker.workflow_name}</strong>
                  {blocker.phase && !blocker.quick_exec ? ` (${blocker.phase})` : ''}
                  {blocker.on_failure && !blocker.quick_exec ? ` — ${t('wf.readinessRollback')}` : ''}
                  {' — '}
                  <span data-testid="blocker-reason" title={blocker.reason ?? blocker.kind}>{reason}</span>
                  {blocker.human_only ? ` — ${t('wf.readinessHumanOnly')}` : ''}
                  {steps.length > 0 ? ` — ${t('qeActivation.usedBy', steps.join(', '))}` : ''}
                </span>
              </div>
              {/* A Quick Exec's message is written for an agent (French, and it points to this very
                  panel): the human reads a sentence built here instead. */}
              {blocker.reason === CHILD_DISABLED && blocker.disabled_sub_workflow ? (
                <p className="wf-unsafe-manual-reason" data-testid="readiness-own-explanation">
                  {/* Only the recovery after a failure runs a rollback step: a run without one goes on. */}
                  {t(blocker.on_failure ? 'wf.childDisabled.explainNamedRollback' : 'wf.childDisabled.explainNamed', blocker.disabled_sub_workflow.name)}
                </p>
              ) : blocker.reason && Object.hasOwn(OWN_EXPLANATION, blocker.reason) ? (
                <p className="wf-unsafe-manual-reason" data-testid="readiness-own-explanation">
                  {t(blocker.reason === CHILD_DISABLED && blocker.on_failure ? 'wf.childDisabled.explainRollback' : OWN_EXPLANATION[blocker.reason])}
                </p>
              ) : !blocker.quick_exec ? (
                <p className="wf-unsafe-manual-reason">{blocker.message}</p>
              ) : !staleQuickExecs.has(blocker.quick_exec.id) && (
                <p className="wf-unsafe-manual-reason" data-testid="quick-exec-waiting">
                  {blocker.quick_exec.program
                    ? t('wf.qeWaitingExplain', reason, blocker.quick_exec.program)
                    : t('wf.qeWaitingExplainNoProgram', reason)}
                </p>
              )}
              {blocker.quick_exec && staleQuickExecs.has(blocker.quick_exec.id) ? (
                <div className="wf-unsafe-fix" data-testid="readiness-quick-exec-stale" data-stale="true">
                  <pre className="qe-command">{quickExecLine(blockedExecs, blocker.quick_exec.id)}</pre>
                  <p className="wf-unsafe-manual" title={blocker.message}>
                    <strong>{t('qeActivation.staleTitle', blocker.quick_exec.name)}</strong>
                  </p>
                  <p className="wf-unsafe-manual">{t('qeActivation.staleHint', blocker.quick_exec.name)}</p>
                </div>
              ) : blocker.quick_exec ? (
                <div className="wf-unsafe-fix" data-testid="readiness-quick-exec">
                  <pre className="qe-command">{quickExecLine(blockedExecs, blocker.quick_exec.id)}</pre>
                  {(() => {
                    const target = blocker.quick_exec;
                    const exec = blockedExecs.find(item => item.id === target.id);
                    // KT-2212 — code an agent wrote is read and accepted as
                    // code; its variables and their sources are shown.
                    return (
                      <>
                        {exec && <ReadVariables variables={exec.variables} program={target.program} projectId={exec.project_id} />}
                        <button
                          type="button"
                          className="wf-btn-secondary wf-unsafe-apply"
                          disabled={busy}
                          onClick={() => { void approveQuickExec(blocker); }}
                        >
                          {exec && isAgentCode(exec)
                            ? t('wf.qeApproveCode', target.name, target.program)
                            : t('wf.qeApprove', target.name, target.program)}
                        </button>
                      </>
                    );
                  })()}
                  {approveError && <p className="wf-unsafe-manual-reason" role="alert">{approveError}</p>}
                </div>
              ) : blocker.reason === CHILD_DISABLED && blocker.disabled_sub_workflow ? (
                <div className="wf-unsafe-fix" data-testid="readiness-child-disabled">
                  <button
                    type="button"
                    className="wf-btn-secondary wf-unsafe-apply"
                    disabled={busy}
                    onClick={() => { if (blocker.disabled_sub_workflow) void enableChild(blocker.disabled_sub_workflow); }}
                  >
                    {t('wf.childDisabled.enable')}
                  </button>
                  {approveError && <p className="wf-unsafe-manual-reason" role="alert">{approveError}</p>}
                </div>
              ) : blocker.reason === FOREACH_NEEDS_PROJECT && onAttachProject ? (
                <div className="wf-unsafe-fix" data-testid="readiness-foreach-project">
                  <button type="button" className="wf-btn-secondary wf-unsafe-apply" onClick={onAttachProject}>
                    {t('wf.autoDisabled.attachProject')}
                  </button>
                </div>
              ) : blocker.reason === FOREACH_NEEDS_WORKTREE ? (
                <div className="wf-unsafe-fix" data-testid="readiness-foreach-worktree">
                  <button
                    type="button"
                    className="wf-btn-secondary wf-unsafe-apply"
                    disabled={busy}
                    onClick={() => { void requireIsolation(); }}
                  >
                    {t('wiz.requireIsolationAction')}
                  </button>
                  {approveError && <p className="wf-unsafe-manual-reason" role="alert">{approveError}</p>}
                </div>
              ) : blocker.reason === 'level_never_approves' && blocker.step && onApprove ? (
                // KT-2212 round 14 (N4) — a step a level approved before the
                // rule: a human's approval replaces the level's.
                <div className="wf-unsafe-fix" data-testid="readiness-level-step">
                  <p className="wf-unsafe-manual">{blocker.action}</p>
                  <button
                    type="button"
                    className="wf-btn-secondary wf-unsafe-apply"
                    disabled={busy}
                    onClick={() => {
                      const step = blocker.step ?? '';
                      setApplying(`level:${step}`);
                      void Promise.resolve(onApprove({ step_name: step, on_failure: blocker.on_failure }))
                        .finally(() => { setApplying(null); setReload(value => value + 1); });
                    }}
                  >
                    {t('wf.unsafeApprove')}
                  </button>
                </div>
              ) : blocker.reason && Object.hasOwn(OWN_EXPLANATION, blocker.reason) ? null : (
                // The explanation above already says the fix in the interface's words.
                <p className="wf-unsafe-manual">{blocker.action}</p>
              )}
            </li>
            );
          })}
        </ul>
      )}
      {elsewhere.size > 0 && (
        <div className="wf-unsafe-chain" data-testid="readiness-chain">
          <p className="wf-unsafe-intro">{t('wf.readinessChildren')}</p>
          <ul className="wf-unsafe-list">
            {[...elsewhere.entries()].map(([id, entry]) => {
              // No « 0 to activate »: a chain without a line to activate only counts its blockers.
              const count = entry.human > 0
                ? tp('wf.readinessChildItem', entry.total, entry.name, entry.human)
                : tp('wf.readinessChildCount', entry.total, entry.name);
              // A disabled sub-workflow is one of the blockers: named once, never counted again.
              const label = entry.disabled === 0
                ? count
                : entry.disabled === entry.total
                  ? tp('wf.readinessChildDisabledOnly', entry.total, entry.name)
                  : t(
                    entry.human > 0 ? 'wf.readinessChildItemWithDisabled' : 'wf.readinessChildCountWithDisabled',
                    count,
                    tp('wf.disabledChildren', entry.disabled),
                  );
              return <li key={id} className="wf-unsafe-item">{label}</li>;
            })}
          </ul>
        </div>
      )}
      <ul className="wf-unsafe-list">
        {issues.map(issue => {
          const key = issueKey(issue);
          // KT-1490 — a line waiting for activation shows what it runs and its
          // activate button at once: the human is here to activate it.
          const waiting = issue.reason === 'unmodelled_program' && !!onApprove;
          // A waiting line says so after its name: its reason would repeat it.
          const what = issue.placeholder
            ? <code>{issue.placeholder}</code>
            : issue.reason === 'unmodelled_program' ? null : (
              <span data-testid="issue-reason" title={issue.reason}>
                {t(blockerReasonKey(issue.reason, 'unsafe_interpolation'))}
              </span>
            );
          return (
            <li key={key} className="wf-unsafe-item">
              <div className="wf-unsafe-item-head">
                <span>
                  <strong>{issue.step_name}</strong>
                  {phaseLabel(issue, t)}
                  {what && <>{' — '}{what}</>}
                  {issue.reason === 'unmodelled_program'
                    ? ` — ${issue.agent_written ? t('wf.unsafeAgentWritten') : t('wf.unsafeUnmodelled', issue.command)}`
                    : ''}
                </span>
                {!waiting && (
                  <button
                    type="button"
                    className="wf-btn-secondary"
                    aria-expanded={open === key}
                    onClick={() => setOpen(open === key ? null : key)}
                  >
                    {issue.suggested_args
                      ? t('wf.unsafeSuggest')
                      : issue.reason === 'unmodelled_program' ? t('wf.approvalReview') : t('wf.unsafeHow')}
                  </button>
                )}
              </div>
              {(open === key || waiting) && (
                issue.suggested_args ? (
                  <div className="wf-unsafe-fix">
                    <pre className="wf-unsafe-diff" aria-label={t('wf.unsafeDiff')}>
                      <span className="wf-unsafe-diff-old">{`- ${issue.command} ${JSON.stringify(issue.args)}`}</span>
                      {'\n'}
                      <span className="wf-unsafe-diff-new">{`+ ${issue.command} ${JSON.stringify(issue.suggested_args)}`}</span>
                    </pre>
                    <button
                      type="button"
                      className="wf-btn-secondary wf-unsafe-apply"
                      disabled={busy}
                      onClick={() => { void apply(issue); }}
                    >
                      {t('wf.unsafeApply')}
                    </button>
                  </div>
                ) : (
                  <div className="wf-unsafe-fix">
                    {waiting ? (
                      <p className="wf-unsafe-manual-reason">{t('wf.unsafeActivationExplain', issue.command)}</p>
                    ) : (
                      <>
                        <p className="wf-unsafe-manual">{t('wf.unsafeManual')}</p>
                        <p className="wf-unsafe-manual-reason">{issue.manual_fix}</p>
                      </>
                    )}
                    {issue.reason === 'unmodelled_program' && onApprove && (
                      <>
                        <pre className="qe-command">{commandLine(issue.command, issue.args)}</pre>
                        <button
                          type="button"
                          className="wf-btn-secondary wf-unsafe-apply"
                          disabled={busy}
                          onClick={() => { void approve(...approvalIssues.filter(other => sameStep(other, issue))); }}
                        >
                          {t('wf.unsafeApprove')}
                        </button>
                      </>
                    )}
                  </div>
                )
              )}
            </li>
          );
        })}
      </ul>
      {agentPrompt && (
        <div className="wf-unsafe-agent">
          <p className="wf-unsafe-agent-intro">{t('wf.unsafeAgentIntro')}</p>
          <pre className="wf-unsafe-diff wf-unsafe-prompt" aria-label={t('wf.unsafeAgentPromptLabel')}>{agentPrompt}</pre>
          <button type="button" className="wf-btn-secondary" onClick={() => { void copyPrompt(); }}>
            {copied ? t('wf.unsafeAgentCopied') : t('wf.unsafeAgentCopy')}
          </button>
        </div>
      )}
    </section>
    {warnings}
    </>
  );
}
