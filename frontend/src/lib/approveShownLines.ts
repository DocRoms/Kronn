import { workflows as workflowsApi } from './api';
import type { PendingApprovalLine, UpdateWorkflowRequest, WorkflowStep } from '../types/generated';

/**
 * KT-2127 — approves exactly the lines shown, through each owner workflow's
 * own human save, then re-enables `ids`. The lines are re-read first: when
 * they moved since they were shown, nothing is approved (`'changed'`).
 */
export async function approveShownLines(lines: PendingApprovalLine[], ids: string[]): Promise<'approved' | 'changed'> {
  const current = await workflowsApi.autoDisabled();
  const live = new Set(current.flatMap(item => item.pending_lines.map(line => line.approval_hash)));
  const shownHashes = new Set(lines.map(line => line.approval_hash));
  const changed = lines.some(line => !live.has(line.approval_hash))
    || current.some(item => (ids.includes(item.id) || lines.some(l => l.workflow_id === item.id))
      && item.pending_lines.some(line => !shownHashes.has(line.approval_hash)));
  if (changed) return 'changed';
  for (const owner of new Set(lines.map(line => line.workflow_id))) {
    const mine = lines.filter(line => line.workflow_id === owner);
    const workflow = await workflowsApi.get(owner);
    const approve = (chain: WorkflowStep[], onFailure: boolean) => chain.map(step => (
      mine.some(line => line.step === step.name && line.on_failure === onFailure)
        ? { ...step, exec_unmodelled_args_approved: true }
        : step
    ));
    const request: UpdateWorkflowRequest = {};
    if (mine.some(line => !line.on_failure)) request.steps = approve(workflow.steps, false);
    if (mine.some(line => line.on_failure)) request.on_failure = approve(workflow.on_failure ?? [], true);
    await workflowsApi.update(owner, request);
  }
  if (ids.length > 0) await workflowsApi.reenable(ids);
  return 'approved';
}
