import type { WorkflowBlockerKind } from '../types/generated';

/** i18n key of each blocker kind: the label when a blocker carries no known reason. */
const BLOCKER_KIND_KEY: Record<WorkflowBlockerKind, string> = {
  validation_error: 'wf.blockerKind.validation_error',
  misconfigured_step: 'wf.blockerKind.misconfigured_step',
  human_approval: 'wf.blockerKind.human_approval',
  unsafe_interpolation: 'wf.blockerKind.unsafe_interpolation',
  missing_child: 'wf.blockerKind.missing_child',
  child_cycle: 'wf.blockerKind.child_cycle',
  collection_error: 'wf.blockerKind.collection_error',
};

/** i18n key of each reason code the readiness check and the Exec line check give. */
const BLOCKER_REASON_KEY: Record<string, string> = {
  unmodelled_program: 'wf.blockerReason.unmodelled_program',
  inline_code_interpolation: 'wf.blockerReason.inline_code_interpolation',
  option_position_interpolation: 'wf.blockerReason.option_position_interpolation',
  templated_executable: 'wf.blockerReason.templated_executable',
  malformed_placeholder: 'wf.blockerReason.malformed_placeholder',
  stdin_program: 'wf.blockerReason.stdin_program',
  stale_command: 'wf.blockerReason.stale_command',
  level_never_approves: 'wf.blockerReason.level_never_approves',
  repository_approval_required: 'wf.blockerReason.repository_approval_required',
  native_full_access_required: 'wf.blockerReason.native_full_access_required',
  native_full_level_required: 'wf.blockerReason.native_full_level_required',
  native_read_only_unsupported: 'wf.blockerReason.native_read_only_unsupported',
  decision_connection_unavailable: 'wf.blockerReason.decision_connection_unavailable',
  decision_model_not_installed: 'wf.blockerReason.decision_model_not_installed',
  decision_model_missing: 'wf.blockerReason.decision_model_missing',
  connection_agent_mismatch: 'wf.blockerReason.connection_agent_mismatch',
  model_unavailable: 'wf.blockerReason.model_unavailable',
  connection_missing: 'wf.blockerReason.connection_missing',
  sub_workflow_foreach_needs_worktree: 'wf.blockerReason.sub_workflow_foreach_needs_worktree',
  sub_workflow_foreach_needs_project: 'wf.blockerReason.sub_workflow_foreach_needs_project',
  sub_workflow_child_disabled: 'wf.blockerReason.sub_workflow_child_disabled',
  scripts_need_run_folder: 'wf.blockerReason.scripts_need_run_folder',
  sub_workflow_foreach_child_other_project: 'wf.blockerReason.sub_workflow_foreach_child_other_project',
};

/** The i18n key of why a step is blocked; a reason this build does not know falls back to its kind. */
export function blockerReasonKey(reason: string | null | undefined, kind: WorkflowBlockerKind): string {
  return reason && Object.hasOwn(BLOCKER_REASON_KEY, reason) ? BLOCKER_REASON_KEY[reason] : BLOCKER_KIND_KEY[kind];
}
