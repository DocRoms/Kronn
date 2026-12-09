// KT-2212 — what a human activates is the whole execution of a Quick Exec, not
// its argv alone: the server refuses an activation whose program, arguments,
// variables (and their sources), timeout, output format or project changed
// since the human read them.
import type { ActivateQuickExecRequest, QuickExec } from '../types/generated';

/** The fields of a Quick Exec an activation is bound to. */
export type ReadExecution = Pick<
  QuickExec,
  'command' | 'args' | 'variables' | 'project_id' | 'timeout_secs' | 'output_format'
>;

/** The activation (or refusal) request for the execution as it was read. */
export function activationRequest(exec: ReadExecution): ActivateQuickExecRequest {
  return {
    command: exec.command,
    args: exec.args,
    variables: exec.variables,
    project_id: exec.project_id,
    timeout_secs: exec.timeout_secs,
    output_format: exec.output_format,
  };
}

/** Whether two reads of a Quick Exec are the same version: its last save and
 * its approvals and writer. A level's withdrawal changes the flags (and, since
 * KT-2212, the save time): either makes an open form reload the line. */
export function sameQuickExecVersion(
  a: Pick<QuickExec, 'updated_at' | 'unmodelled_args_approved' | 'approved_by_trust' | 'agent_written'>,
  b: Pick<QuickExec, 'updated_at' | 'unmodelled_args_approved' | 'approved_by_trust' | 'agent_written'>,
): boolean {
  const set = (flag: boolean | null | undefined) => flag === true;
  return a.updated_at === b.updated_at
    && set(a.unmodelled_args_approved) === set(b.unmodelled_args_approved)
    && set(a.approved_by_trust) === set(b.approved_by_trust)
    && set(a.agent_written) === set(b.agent_written);
}

/** The stable error code of a save refused because the line changed since it
 * was read (backend `ApiErrorCode::ChangedMeanwhile`). */
export const QE_CHANGED_MEANWHILE_CODE = 'changed_meanwhile';

/** A line an agent wrote, whatever its arguments: the human's decision is
 * whether to run this code at all, not whether the program treats values as
 * data. A run value in it changes nothing (KT-2212): a dummy `{{x}}` beside
 * agent code must not turn it into a « receives run values » line, collapsed
 * and sharing a checkbox with others. */
export function isAgentCode(exec: Pick<QuickExec, 'agent_written'> & Partial<Pick<QuickExec, 'args'>>): boolean {
  return exec.agent_written === true;
}
