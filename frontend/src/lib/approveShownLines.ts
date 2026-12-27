import { workflows as workflowsApi } from './api';
import { ApiRequestError } from './apiRequestError';
import type { PendingApprovalLine } from '../types/generated';

/** The server's refusal of a list that moved since it was shown (`ApiErrorCode::ChangedMeanwhile`). */
const CHANGED = 'changed_meanwhile';

/**
 * KT-2127, KT-2152 — approves exactly the lines shown, then enables `ids`, in
 * one request: one strong confirmation for the whole list. The server checks
 * the lines are still the ones shown; when they moved, nothing is approved
 * (`'changed'`).
 */
export async function approveShownLines(lines: Pick<PendingApprovalLine, 'workflow_id' | 'step' | 'on_failure' | 'approval_hash'>[], ids: string[]): Promise<'approved' | 'changed'> {
  try {
    await workflowsApi.approveLines({
      lines: lines.map(({ workflow_id, step, on_failure, approval_hash }) => ({ workflow_id, step, on_failure, approval_hash })),
      ids,
    });
  } catch (error) {
    if (error instanceof ApiRequestError && error.code === CHANGED) return 'changed';
    throw error;
  }
  return 'approved';
}
