// Transforms raw error objects/strings into user-friendly messages.
//
// Before: toast(String(e), 'error')  →  "TypeError: Cannot read property 'x' of undefined"
// After:  toast(userError(e), 'error')  →  "Une erreur est survenue. Réessayez."
//
// The function tries to extract a meaningful message from the error:
// 1. If it's an ApiResponse error string from the backend (e.g. "DB error: ..."), keep it
// 2. If it's a network error, translate to plain language
// 3. If it's gibberish (stack trace, TypeError), fall back to generic message

import { ApiRequestError } from './apiRequestError';
import type { ApiResponse } from './api';
import { getUILocale, t } from './i18n';

/** Its own sentences in the interface's language: callers have no `t`, the provider keeps the stored locale. */
const say = (key: string) => t(getUILocale(), key);

/** Known backend error prefixes that are already human-readable. */
const BACKEND_PREFIXES = [
  'Project path',
  'Directory does not exist',
  'A project with this path',
  'Invalid',
  'Workflow',
  'Quick prompt',
  // KT-1017 — inline-code refusals are long and carry the fix: keep them whole.
  'Quick Exec',
  'Action rapide CLI',
  'CLI quick action',
  'Exec step `',
  // Keep the entire diagnostic, including step names, across server versions.
  'Étape',
  'Step ',
  'Gate step “',
  'Recovery step “',
  'Recovery failed',
  'Discussion',
  'Unsupported',
  'Message too long',
  // KT-1529 — the refusal names the limit, the model and the fix: keep it whole.
  'Prompt too long',
  'partial_pending',
  // 0.8.6 — `api()` throws `Error("Server error (HTTP 422) — <body>")`
  // when axum's Json extractor rejects a payload (missing field, null
  // where non-Option, type mismatch). Pre-fix the `at line N column M`
  // substring tripped the "looks like stack trace" guard and the user
  // saw a generic "Une erreur est survenue. Réessayez." Keep these
  // verbatim so debugging is possible from the toast alone.
  'Server error (HTTP',
  // KT-263 — AI doc folder refusals name the path that broke containment.
  'AI doc folder',
];

/** A connection that never answered or broke: Chrome `Failed to fetch` / `network error`,
 *  Firefox `NetworkError`, Safari `Load failed` (KT-2386). */
const NETWORK_FAILURE = /failed to fetch|networkerror|network error|load failed|err_connection/i;

/** Extract a user-friendly error message from any thrown value. */
export function userError(e: unknown, fallback?: string): string {
  const raw = extractMessage(e);
  if (!raw) return fallback ?? genericError();

  // Backend ApiResponse errors are already readable
  if (BACKEND_PREFIXES.some(p => raw.startsWith(p))) return raw;

  // Network errors
  if (NETWORK_FAILURE.test(raw)) {
    return say('userError.network');
  }
  if (raw.includes('timeout') || raw.includes('Timeout')) {
    return say('userError.timeout');
  }
  if (raw.includes('413') || raw.includes('too large')) {
    return say('userError.tooLarge');
  }
  if (raw.includes('401') || raw.includes('Unauthorized')) {
    return say('userError.sessionExpired');
  }

  // If it looks like a backend message (short, no stack trace), keep it
  if (raw.length < 200 && !raw.includes('\n') && !raw.includes('at ')) {
    return raw;
  }

  // Gibberish — generic fallback
  return fallback ?? genericError();
}

/**
 * KT-2209 — a refusal the backend worded for the person (an API response
 * with `success: false`, below HTTP 500), shown whole however long it is:
 * `userError` would replace a long one, or one with "at " in a path, by the
 * generic message, and retrying would fail the same way.
 */
export function refusalMessage(e: unknown, fallback?: string): string {
  if (e instanceof ApiRequestError && e.body !== undefined && e.message.trim()) {
    return e.message.trim();
  }
  return userError(e, fallback);
}

/** A coded refusal's sentence: its key and the `error_params` it shows, in order.
 *  `count` names the one `tp` counts (shown as `{0}`, the others after it). */
interface CodedSentence { key: string; params: readonly string[]; count?: string }

/** KT-2270 — the refusals the interface words itself, by `error_code`, first sentence whose values came
 *  (English `error` for agents: docs/conventions/server-reason-codes.md); a Rust test checks `batch_*`. */
const CODED_REFUSALS: Readonly<Record<string, readonly CodedSentence[]>> = {
  batch_child_running: [{ key: 'refusal.batchChildRunning', params: ['child'] }],
  batch_changed: [{ key: 'refusal.batchChanged', params: [] }],
  revisions_changed: [{ key: 'refusal.revisionsChanged', params: [] }],
  batch_child_worktree_in_use: [{ key: 'refusal.batchChildWorktreeInUse', params: ['child'] }],
  batch_child_unsaved_work: [{ key: 'refusal.batchChildUnsavedWork', params: ['child'] }],
  batch_child_worktree_unreadable: [{ key: 'refusal.batchChildWorktreeUnreadable', params: ['child'] }],
  batch_child_orphan_checkout: [{ key: 'refusal.batchChildOrphanCheckout', params: ['child'] }],
  batch_child_worktree_changed: [{ key: 'refusal.batchChildWorktreeChanged', params: ['child'] }],
  batch_child_task_execution: [
    { key: 'refusal.batchChildTaskExecution', params: ['executions', 'child'], count: 'executions' },
  ],
  batch_child_checkout_held: [
    { key: 'refusal.batchChildCheckoutHeldUntil', params: ['child', 'retry_after'] },
    { key: 'refusal.batchChildCheckoutHeld', params: ['child'] },
  ],
  isolated_base_unresolved: [{ key: 'refusal.isolatedBaseUnresolved', params: [] }],
  // KT-2332 — an agent install whose prerequisite (Node.js, uv, Homebrew) is missing.
  agent_prerequisite_missing: [{ key: 'refusal.agentPrerequisiteMissing', params: ['program', 'url'] }],
  // KT-2674 — the installer ran and failed: what it said is the detail.
  agent_install_failed: [{ key: 'refusal.agentInstallFailed', params: [] }],
  // KT-2334 — the first enrolment's admin secret: absent, or not the current one.
  admin_secret_missing: [{ key: 'refusal.adminSecretMissing', params: [] }],
  admin_secret_wrong: [{ key: 'refusal.adminSecretWrong', params: [] }],
  // KT-2332 — opening Docker from a card, or a confirmation code, from a caller neither local nor with the token.
  local_or_token_required: [{ key: 'refusal.localOrTokenRequired', params: [] }],
  // KT-2335 — a commit identity, and an AI doc folder refused before the disk is read.
  commit_identity_incomplete: [{ key: 'refusal.commitIdentityIncomplete', params: [] }],
  commit_name_invalid: [{ key: 'refusal.commitNameInvalid', params: [] }],
  commit_email_invalid: [{ key: 'refusal.commitEmailInvalid', params: [] }],
  docs_dir_empty: [{ key: 'refusal.docsDirEmpty', params: [] }],
  docs_dir_too_long: [{ key: 'refusal.docsDirTooLong', params: ['max'] }],
  docs_dir_control: [{ key: 'refusal.docsDirControl', params: [] }],
  docs_dir_absolute: [{ key: 'refusal.docsDirAbsolute', params: ['folder'] }],
  docs_dir_parent: [{ key: 'refusal.docsDirParent', params: ['folder'] }],
  docs_dir_in_git: [{ key: 'refusal.docsDirInGit', params: ['folder'] }],
  docs_dir_root: [{ key: 'refusal.docsDirRoot', params: [] }],
  // KT-2340 — a project create refused before anything is written, and the agent it names.
  project_name_required: [{ key: 'refusal.projectNameRequired', params: [] }],
  project_name_invalid: [{ key: 'refusal.projectNameInvalid', params: [] }],
  project_folder_exists: [{ key: 'refusal.projectFolderExists', params: ['folder'] }],
  project_parent_missing: [{ key: 'refusal.projectParentMissing', params: ['folder'] }],
  project_no_parent: [{ key: 'refusal.projectNoParent', params: [] }],
  project_create_failed: [{ key: 'refusal.projectCreateFailed', params: ['detail'] }],
  // KT-2377 — project registration, cloning and path changes.
  project_path_parent: [{ key: 'refusal.projectPathParent', params: [] }],
  project_path_protected: [{ key: 'refusal.projectPathProtected', params: [] }],
  project_path_taken: [{ key: 'refusal.projectPathTaken', params: [] }],
  project_path_required: [{ key: 'refusal.projectPathRequired', params: [] }],
  project_path_missing: [{ key: 'refusal.projectPathMissing', params: ['folder'] }],
  project_save_failed: [{ key: 'refusal.projectSaveFailed', params: [] }],
  project_missing: [{ key: 'refusal.projectMissing', params: [] }],
  project_read_failed: [{ key: 'refusal.projectReadFailed', params: [] }],
  project_clone_url: [{ key: 'refusal.projectCloneUrl', params: [] }],
  project_clone_name: [{ key: 'refusal.projectCloneName', params: [] }],
  project_clone_parent: [{ key: 'refusal.projectCloneParent', params: [] }],
  project_clone_failed: [{ key: 'refusal.projectCloneFailed', params: ['detail'] }],
  project_clone_save: [{ key: 'refusal.projectCloneSave', params: ['folder'] }],
  project_remap_url: [{ key: 'refusal.projectRemapUrl', params: [] }],
  project_remap_exists: [{ key: 'refusal.projectRemapExists', params: ['folder'] }],
  bootstrap_agent_cannot_audit: [{ key: 'refusal.bootstrapAgentCannotAudit', params: ['agent'] }],
  bootstrap_agent_unavailable: [{ key: 'refusal.bootstrapAgentUnavailable', params: ['agent'] }],
  bootstrap_agent_not_installed: [{ key: 'refusal.bootstrapAgentNotInstalled', params: ['agent'] }],
  bootstrap_agent_disabled: [{ key: 'refusal.bootstrapAgentDisabled', params: ['agent'] }],
  bootstrap_agent_no_api_key: [{ key: 'refusal.bootstrapAgentNoApiKey', params: ['agent'] }],
  bootstrap_agent_not_signed_in: [{ key: 'refusal.bootstrapAgentNotSignedIn', params: ['agent'] }],
  // KT-2339 — an enabled workflow whose SubWorkflow foreach runs in no git worktree.
  sub_workflow_foreach_needs_worktree: [{ key: 'refusal.subWorkflowForeachNeedsWorktree', params: ['step'] }],
  sub_workflow_foreach_needs_project: [{ key: 'refusal.subWorkflowForeachNeedsProject', params: ['step'] }],
  sub_workflow_child_disabled: [{ key: 'refusal.subWorkflowChildDisabled', params: ['step', 'child'] }],
  // KT-2355 — a plugin env no launch may carry (an empty name, `=` or a NUL byte).
  plugin_env_invalid: [{ key: 'refusal.pluginEnvInvalid', params: [] }],
  // KT-2377 — plugin settings, including the custom API editor.
  plugin_key_missing: [{ key: 'refusal.pluginKeyMissing', params: [] }],
  plugin_config_missing: [{ key: 'refusal.pluginConfigMissing', params: [] }],
  plugin_server_missing: [{ key: 'refusal.pluginServerMissing', params: [] }],
  plugin_project_missing: [{ key: 'refusal.pluginProjectMissing', params: [] }],
  plugin_interface_missing: [{ key: 'refusal.pluginInterfaceMissing', params: [] }],
  plugin_launch_changed: [{ key: 'refusal.pluginLaunchChanged', params: [] }],
  plugin_args_limit: [{ key: 'refusal.pluginArgsLimit', params: ['max', 'bytes'] }],
  plugin_args_masked: [{ key: 'refusal.pluginArgsMasked', params: [] }],
  plugin_api_required: [{ key: 'refusal.pluginApiRequired', params: [] }],
  plugin_api_name: [{ key: 'refusal.pluginApiName', params: [] }],
  plugin_api_url: [{ key: 'refusal.pluginApiUrl', params: [] }],
  plugin_api_invalid: [{ key: 'refusal.pluginApiInvalid', params: [] }],
  plugin_policy_invalid: [{ key: 'refusal.pluginPolicyInvalid', params: [] }],
  plugin_read_failed: [{ key: 'refusal.pluginReadFailed', params: [] }],
  plugin_save_failed: [{ key: 'refusal.pluginSaveFailed', params: [] }],
  plugin_delete_failed: [{ key: 'refusal.pluginDeleteFailed', params: [] }],
  plugin_check_failed: [{ key: 'refusal.pluginCheckFailed', params: [] }],
  plugin_scan_failed: [{ key: 'refusal.pluginScanFailed', params: [] }],
  plugin_import_failed: [{ key: 'refusal.pluginImportFailed', params: [] }],
  plugin_context_missing: [{ key: 'refusal.pluginContextMissing', params: [] }],
  plugin_context_read: [{ key: 'refusal.pluginContextRead', params: [] }],
  plugin_context_save: [{ key: 'refusal.pluginContextSave', params: [] }],
  masked_description_edited: [{ key: 'refusal.maskedDescriptionEdited', params: [] }],
  masked_header_edited: [{ key: 'refusal.maskedHeaderEdited', params: [] }],
  description_too_large: [{ key: 'refusal.descriptionTooLarge', params: [] }],
  withheld_description_edited: [{ key: 'refusal.withheldDescriptionEdited', params: [] }],
  // KT-2370 — a contact add: what this user does next.
  contact_code_bare: [{ key: 'refusal.contactCodeBare', params: [] }],
  contact_code_invalid: [{ key: 'refusal.contactCodeInvalid', params: [] }],
  contact_blocked: [{ key: 'refusal.contactBlocked', params: [] }],
  contact_p2p_off: [{ key: 'refusal.contactP2pOff', params: [] }],
  contact_invite_unavailable: [{ key: 'refusal.contactInviteUnavailable', params: [] }],
  contact_peer_unreachable: [{ key: 'refusal.contactPeerUnreachable', params: ['address'] }],
  contact_peer_refused: [{ key: 'refusal.contactPeerRefused', params: [] }],
  contact_not_found: [{ key: 'refusal.contactNotFound', params: [] }],
  contact_not_stored: [{ key: 'refusal.contactNotStored', params: [] }],
  // KT-2369 — a plain kronn: address beyond this machine, and the shared-room refusals.
  contact_plain_address: [{ key: 'refusal.contactPlainAddress', params: ['address'] }],
  room_not_shared: [{ key: 'refusal.roomNotShared', params: [] }],
  message_origin_unknown: [{ key: 'refusal.messageOriginUnknown', params: [] }],
  give_back_unproven: [{ key: 'refusal.giveBackUnproven', params: [] }],
  give_back_nothing: [{ key: 'refusal.giveBackNothing', params: [] }],
  // KT-2410 — « Chat » with no chat yet, for a contact that is not accepted.
  contact_needs_repair: [{ key: 'refusal.contactNeedsRepair', params: ['contact'] }],
  contact_not_accepted: [{ key: 'refusal.contactNotAccepted', params: ['contact'] }],
  // KT-2332 — a run value not revealed, and a Quick Exec block lifted already (another tab).
  snapshot_key_unavailable: [{ key: 'refusal.snapshotKeyUnavailable', params: [] }],
  variable_unavailable: [{ key: 'refusal.variableUnavailable', params: [] }],
  variable_reveal_failed: [{ key: 'refusal.variableRevealFailed', params: ['detail'] }],
  quick_exec_block_already_lifted: [{ key: 'refusal.quickExecBlockAlreadyLifted', params: [] }],
  workflow_save_name_long: [{ key: 'refusal.workflowSaveNameLong', params: ['max'] }],
  workflow_save_too_many_steps: [{ key: 'refusal.workflowSaveTooManySteps', params: ['max'] }],
  workflow_save_steps_empty: [{ key: 'refusal.workflowSaveStepsEmpty', params: [] }],
  workflow_save_timeout: [{ key: 'refusal.workflowSaveTimeout', params: [] }],
  workflow_save_calls: [{ key: 'refusal.workflowSaveCalls', params: [] }],
  workflow_save_revisits: [{ key: 'refusal.workflowSaveRevisits', params: [] }],
  workflow_save_keep_hours: [{ key: 'refusal.workflowSaveKeepHours', params: ['max'] }],
  workflow_save_keep_days: [{ key: 'refusal.workflowSaveKeepDays', params: ['max'] }],
  workflow_save_variables: [{ key: 'refusal.workflowSaveVariables', params: [] }],
  workflow_save_trigger: [{ key: 'refusal.workflowSaveTrigger', params: [] }],
  workflow_save_references: [{ key: 'refusal.workflowSaveReferences', params: [] }],
  workflow_script_limit: [{ key: 'refusal.workflowScriptLimit', params: ['max'] }],
  disc_git_status: [{ key: 'refusal.discGitStatus', params: [] }],
  disc_git_workspace: [{ key: 'refusal.discGitWorkspace', params: [] }],
  disc_git_unavailable: [{ key: 'refusal.discGitUnavailable', params: [] }],
  disc_git_path: [{ key: 'refusal.discGitPath', params: [] }],
  disc_git_diff: [{ key: 'refusal.discGitDiff', params: [] }],
  disc_git_files: [{ key: 'refusal.discGitFiles', params: [] }],
  disc_git_message: [{ key: 'refusal.discGitMessage', params: [] }],
  disc_git_commit: [{ key: 'refusal.discGitCommit', params: [] }],
  disc_git_branch: [{ key: 'refusal.discGitBranch', params: [] }],
  disc_git_push: [{ key: 'refusal.discGitPush', params: [] }],
  disc_git_review: [{ key: 'refusal.discGitReview', params: [] }],
  disc_git_not_worktree: [{ key: 'refusal.discGitNotWorktree', params: [] }],
  disc_git_no_worktree: [{ key: 'refusal.discGitNoWorktree', params: [] }],
  disc_git_no_project: [{ key: 'refusal.discGitNoProject', params: [] }],
  disc_git_unlock: [{ key: 'refusal.discGitUnlock', params: [] }],
  disc_git_locked: [{ key: 'refusal.discGitLocked', params: [] }],
  disc_git_no_branch: [{ key: 'refusal.discGitNoBranch', params: [] }],
  disc_git_lock: [{ key: 'refusal.discGitLock', params: [] }],
  disc_git_check: [{ key: 'refusal.discGitCheck', params: [] }],
  disc_git_stash: [{ key: 'refusal.discGitStash', params: [] }],
  disc_git_checkout: [{ key: 'refusal.discGitCheckout', params: [] }],
  disc_git_restore_state: [{ key: 'refusal.discGitRestoreState', params: ['branch'] }],
  disc_git_test_inactive: [{ key: 'refusal.discGitTestInactive', params: [] }],
  disc_git_restore: [{ key: 'refusal.discGitRestore', params: ['branch'] }],
  disc_git_command_empty: [{ key: 'refusal.discGitCommandEmpty', params: [] }],
  disc_git_access: [{ key: 'refusal.discGitAccess', params: [] }],
  disc_git_command_refused: [{ key: 'refusal.discGitCommandRefused', params: [] }],
  disc_git_shutdown: [{ key: 'refusal.discGitShutdown', params: [] }],
  disc_git_command_failed: [{ key: 'refusal.discGitCommandFailed', params: [] }],
  disc_git_pull_request: [{ key: 'refusal.discGitPullRequest', params: [] }],
  disc_git_template: [{ key: 'refusal.discGitTemplate', params: [] }],
  connection_read: [{ key: 'refusal.connectionRead', params: [] }],
  connection_catalog_reload: [{ key: 'refusal.connectionCatalogReload', params: [] }],
  connection_catalog_save: [{ key: 'refusal.connectionCatalogSave', params: [] }],
  connection_list: [{ key: 'refusal.connectionList', params: [] }],
  connection_locked: [{ key: 'refusal.connectionLocked', params: [] }],
  connection_settings: [{ key: 'refusal.connectionSettings', params: [] }],
  connection_remove: [{ key: 'refusal.connectionRemove', params: [] }],
  connection_key_removal: [{ key: 'refusal.connectionKeyRemoval', params: [] }],
  peer_token: [{ key: 'refusal.peerToken', params: [] }],
  peer_agent: [{ key: 'refusal.peerAgent', params: [] }],
  peer_session: [{ key: 'refusal.peerSession', params: [] }],
  peer_conversation: [{ key: 'refusal.peerConversation', params: [] }],
  peer_held: [{ key: 'refusal.peerHeld', params: [] }],
  peer_remote_off: [{ key: 'refusal.peerRemoteOff', params: [] }],
  peer_join: [{ key: 'refusal.peerJoin', params: [] }],
  peer_resume_token: [{ key: 'refusal.peerResumeToken', params: [] }],
  peer_expected: [{ key: 'refusal.peerExpected', params: [] }],
  peer_next_token: [{ key: 'refusal.peerNextToken', params: [] }],
  peer_resume: [{ key: 'refusal.peerResume', params: [] }],
  peer_return: [{ key: 'refusal.peerReturn', params: [] }],
  peer_leave_fields: [{ key: 'refusal.peerLeaveFields', params: [] }],
  peer_leave: [{ key: 'refusal.peerLeave', params: [] }],
  peer_wait: [{ key: 'refusal.peerWait', params: [] }],
  peer_participants: [{ key: 'refusal.peerParticipants', params: [] }],
  peer_create: [{ key: 'refusal.peerCreate', params: [] }],
  peer_contact: [{ key: 'refusal.peerContact', params: [] }],
  peer_lookup: [{ key: 'refusal.peerLookup', params: [] }],
  peer_resolve: [{ key: 'refusal.peerResolve', params: [] }],
  peer_share: [{ key: 'refusal.peerShare', params: [] }],
  peer_file: [{ key: 'refusal.peerFile', params: [] }],
  peer_model: [{ key: 'refusal.peerModel', params: ['max'] }],
  setup_docker_bind: [{ key: 'refusal.setupDockerBind', params: [] }],
  setup_public_origin: [{ key: 'refusal.setupPublicOrigin', params: [] }],
  setup_proxy_origin: [{ key: 'refusal.setupProxyOrigin', params: [] }],
  setup_plain_http: [{ key: 'refusal.setupPlainHttp', params: [] }],
  setup_save: [{ key: 'refusal.setupSave', params: [] }],
  setup_complete: [{ key: 'refusal.setupComplete', params: [] }],
  setup_key_value: [{ key: 'refusal.setupKeyValue', params: [] }],
  setup_key_missing: [{ key: 'refusal.setupKeyMissing', params: [] }],
  setup_locale: [{ key: 'refusal.setupLocale', params: [] }],
  setup_context_mode: [{ key: 'refusal.setupContextMode', params: [] }],
  setup_check_mode: [{ key: 'refusal.setupCheckMode', params: [] }],
  setup_voice: [{ key: 'refusal.setupVoice', params: [] }],
  setup_access: [{ key: 'refusal.setupAccess', params: [] }],
  setup_access_unchanged: [{ key: 'refusal.setupAccessUnchanged', params: [] }],
  setup_access_save: [{ key: 'refusal.setupAccessSave', params: [] }],
  setup_switch_off: [{ key: 'refusal.setupSwitchOff', params: [] }],
  setup_level_off: [{ key: 'refusal.setupLevelOff', params: [] }],
  setup_concurrency: [{ key: 'refusal.setupConcurrency', params: [] }],
  setup_connection_tools: [{ key: 'refusal.setupConnectionTools', params: [] }],
  setup_tools: [{ key: 'refusal.setupTools', params: [] }],
  setup_color: [{ key: 'refusal.setupColor', params: [] }],
  setup_custom_color: [{ key: 'refusal.setupCustomColor', params: [] }],
  setup_tiers: [{ key: 'refusal.setupTiers', params: [] }],
  setup_thresholds: [{ key: 'refusal.setupThresholds', params: [] }],
  setup_origin: [{ key: 'refusal.setupOrigin', params: [] }],
  setup_timezone: [{ key: 'refusal.setupTimezone', params: [] }],
  setup_home: [{ key: 'refusal.setupHome', params: [] }],
  setup_import_keys: [{ key: 'refusal.setupImportKeys', params: [] }],
  setup_database: [{ key: 'refusal.setupDatabase', params: [] }],
  setup_memory: [{ key: 'refusal.setupMemory', params: [] }],
  setup_backup_path: [{ key: 'refusal.setupBackupPath', params: [] }],
  setup_backup_folder: [{ key: 'refusal.setupBackupFolder', params: [] }],
  setup_backup: [{ key: 'refusal.setupBackup', params: [] }],
  setup_compact: [{ key: 'refusal.setupCompact', params: [] }],
  setup_upload: [{ key: 'refusal.setupUpload', params: [] }],
  setup_multipart: [{ key: 'refusal.setupMultipart', params: [] }],
  setup_archive: [{ key: 'refusal.setupArchive', params: [] }],
  setup_import: [{ key: 'refusal.setupImport', params: [] }],
  setup_json: [{ key: 'refusal.setupJson', params: [] }],
  setup_proxy_reset: [{ key: 'refusal.setupProxyReset', params: [] }],
  setup_reset: [{ key: 'refusal.setupReset', params: [] }],
  setup_reset_folder: [{ key: 'refusal.setupResetFolder', params: [] }],
  setup_reset_keys: [{ key: 'refusal.setupResetKeys', params: [] }],
  setup_reset_config: [{ key: 'refusal.setupResetConfig', params: [] }],
  setup_reset_restart: [{ key: 'refusal.setupResetRestart', params: [] }],
  setup_directory: [{ key: 'refusal.setupDirectory', params: [] }],
  setup_key_active: [{ key: 'refusal.setupKeyActive', params: [] }],
  setup_set_aside: [{ key: 'refusal.setupSetAside', params: [] }],
  setup_new_key: [{ key: 'refusal.setupNewKey', params: [] }],
  setup_delete_aside: [{ key: 'refusal.setupDeleteAside', params: [] }],
  setup_recovery: [{ key: 'refusal.setupRecovery', params: [] }],
  setup_restored: [{ key: 'refusal.setupRestored', params: [] }],
  setup_restore: [{ key: 'refusal.setupRestore', params: [] }],
  setup_reencrypted: [{ key: 'refusal.setupReencrypted', params: [] }],
  setup_reencrypt: [{ key: 'refusal.setupReencrypt', params: [] }],
  setup_scheme: [{ key: 'refusal.setupScheme', params: [] }],
  setup_open: [{ key: 'refusal.setupOpen', params: [] }],
  setup_browse: [{ key: 'refusal.setupBrowse', params: [] }],
  setup_fallback_model: [{ key: 'refusal.setupFallbackModel', params: [] }],
  setup_fallback_unknown: [{ key: 'refusal.setupFallbackUnknown', params: [] }],
  setup_fallback_mode: [{ key: 'refusal.setupFallbackMode', params: [] }],
  setup_fallback_chain: [{ key: 'refusal.setupFallbackChain', params: [] }],
  setup_fallback_media: [{ key: 'refusal.setupFallbackMedia', params: [] }],
  setup_fallback_agent: [{ key: 'refusal.setupFallbackAgent', params: [] }],
  source_bind: [{ key: 'refusal.sourceBind', params: [] }],
  source_reply: [{ key: 'refusal.sourceReply', params: [] }],
  source_author: [{ key: 'refusal.sourceAuthor', params: [] }],
  source_mentions: [{ key: 'refusal.sourceMentions', params: [] }],
  source_session: [{ key: 'refusal.sourceSession', params: [] }],
  source_length: [{ key: 'refusal.sourceLength', params: ['agent', 'session'] }],
  source_link: [{ key: 'refusal.sourceLink', params: [] }],
  source_confirm: [{ key: 'refusal.sourceConfirm', params: [] }],
  source_transfer_fields: [{ key: 'refusal.sourceTransferFields', params: [] }],
  source_transfer_length: [{ key: 'refusal.sourceTransferLength', params: ['agent', 'session', 'discussion'] }],
  source_transfer: [{ key: 'refusal.sourceTransfer', params: [] }],
  source_status: [{ key: 'refusal.sourceStatus', params: [] }],
  source_unlink: [{ key: 'refusal.sourceUnlink', params: [] }],
  source_find: [{ key: 'refusal.sourceFind', params: [] }],
  source_query: [{ key: 'refusal.sourceQuery', params: [] }],
  source_search: [{ key: 'refusal.sourceSearch', params: [] }],
  source_bindings: [{ key: 'refusal.sourceBindings', params: [] }],
  project_git_blame: [{ key: 'refusal.projectGitBlame', params: [] }],
  project_git_commit_detail: [{ key: 'refusal.projectGitCommitDetail', params: [] }],
  project_git_branches: [{ key: 'refusal.projectGitBranches', params: [] }],
  project_git_occupancy: [{ key: 'refusal.projectGitOccupancy', params: [] }],
  project_git_test: [{ key: 'refusal.projectGitTest', params: [] }],
  project_git_running: [{ key: 'refusal.projectGitRunning', params: [] }],
  project_git_switch: [{ key: 'refusal.projectGitSwitch', params: [] }],
  project_git_branch_name: [{ key: 'refusal.projectGitBranchName', params: [] }],
  project_git_branch_create: [{ key: 'refusal.projectGitBranchCreate', params: [] }],
  project_git_source_path: [{ key: 'refusal.projectGitSourcePath', params: [] }],
  project_list: [{ key: 'refusal.projectList', params: [] }],
  project_scan: [{ key: 'refusal.projectScan', params: [] }],
  project_hidden_path: [{ key: 'refusal.projectHiddenPath', params: [] }],
  project_protected_delete: [{ key: 'refusal.projectProtectedDelete', params: [] }],
  project_remove_folder: [{ key: 'refusal.projectRemoveFolder', params: [] }],
  project_remove: [{ key: 'refusal.projectRemove', params: [] }],
  project_rust_roots: [{ key: 'refusal.projectRustRoots', params: [] }],
  project_hook_limit: [{ key: 'refusal.projectHookLimit', params: ['hook', 'max'] }],
  project_worktree_roots: [{ key: 'refusal.projectWorktreeRoots', params: [] }],
  project_warm: [{ key: 'refusal.projectWarm', params: [] }],
  project_linked_name: [{ key: 'refusal.projectLinkedName', params: ['position'] }],
  project_linked_location: [{ key: 'refusal.projectLinkedLocation', params: ['position'] }],
  project_linked_kind: [{ key: 'refusal.projectLinkedKind', params: ['position'] }],
  project_linked_missing: [{ key: 'refusal.projectLinkedMissing', params: ['name', 'folder'] }],
  project_linked_limit: [{ key: 'refusal.projectLinkedLimit', params: ['max'] }],
  project_linked_busy: [{ key: 'refusal.projectLinkedBusy', params: [] }],
  project_linked_candidates: [{ key: 'refusal.projectLinkedCandidates', params: [] }],
  discussion_assistant: [{ key: 'refusal.discussionAssistant', params: [] }],
  discussion_batch_delete: [{ key: 'refusal.discussionBatchDelete', params: [] }],
  discussion_creation: [{ key: 'refusal.discussionCreation', params: [] }],
  discussion_delete: [{ key: 'refusal.discussionDelete', params: [] }],
  discussion_directives: [{ key: 'refusal.discussionDirectives', params: ['pairs'] }],
  discussion_empty_message: [{ key: 'refusal.discussionEmptyMessage', params: [] }],
  discussion_empty_note: [{ key: 'refusal.discussionEmptyNote', params: [] }],
  discussion_file_count: [{ key: 'refusal.discussionFileCount', params: ['max'] }],
  discussion_file_delete: [{ key: 'refusal.discussionFileDelete', params: [] }],
  discussion_file_link: [{ key: 'refusal.discussionFileLink', params: [] }],
  discussion_file_list: [{ key: 'refusal.discussionFileList', params: [] }],
  discussion_file_missing: [{ key: 'refusal.discussionFileMissing', params: [] }],
  discussion_file_pending: [{ key: 'refusal.discussionFilePending', params: ['max'] }],
  discussion_file_read: [{ key: 'refusal.discussionFileRead', params: [] }],
  discussion_file_required: [{ key: 'refusal.discussionFileRequired', params: [] }],
  discussion_file_save: [{ key: 'refusal.discussionFileSave', params: [] }],
  discussion_key: [{ key: 'refusal.discussionKey', params: [] }],
  discussion_mask: [{ key: 'refusal.discussionMask', params: [] }],
  discussion_message_conflict: [{ key: 'refusal.discussionMessageConflict', params: [] }],
  discussion_missing: [{ key: 'refusal.discussionMissing', params: [] }],
  discussion_no_change: [{ key: 'refusal.discussionNoChange', params: [] }],
  discussion_note_missing: [{ key: 'refusal.discussionNoteMissing', params: [] }],
  discussion_note_save: [{ key: 'refusal.discussionNoteSave', params: [] }],
  discussion_queue: [{ key: 'refusal.discussionQueue', params: [] }],
  discussion_read_failed: [{ key: 'refusal.discussionReadFailed', params: [] }],
  discussion_recovery: [{ key: 'refusal.discussionRecovery', params: [] }],
  discussion_reply: [{ key: 'refusal.discussionReply', params: [] }],
  discussion_response_missing: [{ key: 'refusal.discussionResponseMissing', params: [] }],
  discussion_retry: [{ key: 'refusal.discussionRetry', params: [] }],
  discussion_revise: [{ key: 'refusal.discussionRevise', params: [] }],
  discussion_send: [{ key: 'refusal.discussionSend', params: [] }],
  discussion_share: [{ key: 'refusal.discussionShare', params: [] }],
  discussion_skill: [{ key: 'refusal.discussionSkill', params: [] }],
  discussion_stop: [{ key: 'refusal.discussionStop', params: [] }],
  discussion_targets: [{ key: 'refusal.discussionTargets', params: [] }],
  discussion_text_limit: [{ key: 'refusal.discussionTextLimit', params: ['max'] }],
  discussion_title: [{ key: 'refusal.discussionTitle', params: ['max'] }],
  discussion_update: [{ key: 'refusal.discussionUpdate', params: [] }],
  discussion_variables_unavailable: [{ key: 'refusal.discussionVariablesUnavailable', params: [] }],
  workflow_script_check: [{ key: 'refusal.workflowScriptCheck', params: [] }],
  workflow_step_schema: [{ key: 'refusal.workflowStepSchema', params: [] }],
  workflow_read_failed: [{ key: 'refusal.workflowReadFailed', params: [] }],
  workflow_enable_human: [{ key: 'refusal.workflowEnableHuman', params: [] }],
  workflow_enable_failed: [{ key: 'refusal.workflowEnableFailed', params: [] }],
  workflow_shadow_promotion: [{ key: 'refusal.workflowShadowPromotion', params: [] }],
  workflow_shadow_read: [{ key: 'refusal.workflowShadowRead', params: [] }],
  workflow_project_scope: [{ key: 'refusal.workflowProjectScope', params: [] }],
  workflow_resources: [{ key: 'refusal.workflowResources', params: [] }],
  workflow_bindings: [{ key: 'refusal.workflowBindings', params: [] }],
  workflow_browser_human: [{ key: 'refusal.workflowBrowserHuman', params: [] }],
  workflow_shadow_human: [{ key: 'refusal.workflowShadowHuman', params: [] }],
  workflow_shadows: [{ key: 'refusal.workflowShadows', params: [] }],
  workflow_connections: [{ key: 'refusal.workflowConnections', params: [] }],
  workflow_artifact_path: [{ key: 'refusal.workflowArtifactPath', params: [] }],
  workflow_recovery_step: [{ key: 'refusal.workflowRecoveryStep', params: [] }],
  workflow_allowlist: [{ key: 'refusal.workflowAllowlist', params: [] }],
  workflow_command: [{ key: 'refusal.workflowCommand', params: [] }],
  workflow_quick_exec: [{ key: 'refusal.workflowQuickExec', params: [] }],
  workflow_json_data: [{ key: 'refusal.workflowJsonData', params: ['max'] }],
  workflow_concurrency: [{ key: 'refusal.workflowConcurrency', params: [] }],
  workflow_foreach: [{ key: 'refusal.workflowForeach', params: [] }],
  workflow_base_ref: [{ key: 'refusal.workflowBaseRef', params: [] }],
  workflow_child_variables: [{ key: 'refusal.workflowChildVariables', params: [] }],
  workflow_child_graph: [{ key: 'refusal.workflowChildGraph', params: [] }],
  workflow_script_pin: [{ key: 'refusal.workflowScriptPin', params: [] }],
  workflow_child_target: [{ key: 'refusal.workflowChildTarget', params: [] }],
  workflow_save_failed: [{ key: 'refusal.workflowSaveFailed', params: [] }],
  workflow_decision_scope: [{ key: 'refusal.workflowDecisionScope', params: [] }],
  workflow_decision_read: [{ key: 'refusal.workflowDecisionRead', params: [] }],
  workflow_step_patch: [{ key: 'refusal.workflowStepPatch', params: [] }],
  workflow_retention_human: [{ key: 'refusal.workflowRetentionHuman', params: [] }],
  workflow_delete_blocked: [{ key: 'refusal.workflowDeleteBlocked', params: ['count'] }],
  workflow_delete_failed: [{ key: 'refusal.workflowDeleteFailed', params: [] }],
  workflow_import_read: [{ key: 'refusal.workflowImportRead', params: [] }],
  workflow_import_failed: [{ key: 'refusal.workflowImportFailed', params: [] }],
  workflow_run_read: [{ key: 'refusal.workflowRunRead', params: [] }],
  workflow_run_cancel: [{ key: 'refusal.workflowRunCancel', params: [] }],
  workflow_quota_switch: [{ key: 'refusal.workflowQuotaSwitch', params: [] }],
  workflow_batch_retry: [{ key: 'refusal.workflowBatchRetry', params: [] }],
  workflow_batch_delete: [{ key: 'refusal.workflowBatchDelete', params: [] }],
  workflow_batch_stop: [{ key: 'refusal.workflowBatchStop', params: [] }],
  workflow_mask_failed: [{ key: 'refusal.workflowMaskFailed', params: [] }],
  workflow_run_delete: [{ key: 'refusal.workflowRunDelete', params: [] }],
  workflow_import_file: [{ key: 'refusal.workflowImportFile', params: [] }],
  export_folder: [{ key: 'refusal.exportFolder', params: [] }],
  export_needs_kronn: [{ key: 'refusal.exportNeedsKronn', params: ['version'] }],
  workflow_import_version: [{ key: 'refusal.workflowImportVersion', params: ['max'] }],
  workflow_import_artifact: [{ key: 'refusal.workflowImportArtifact', params: [] }],
  workflow_import_origin: [{ key: 'refusal.workflowImportOrigin', params: [] }],
  workflow_import_copy: [{ key: 'refusal.workflowImportCopy', params: [] }],
  workflow_import_connection: [{ key: 'refusal.workflowImportConnection', params: [] }],
  workflow_import_skills: [{ key: 'refusal.workflowImportSkills', params: [] }],
  workflow_import_bindings: [{ key: 'refusal.workflowImportBindings', params: [] }],
  workflow_import_settings: [{ key: 'refusal.workflowImportSettings', params: [] }],
  workflow_import_prompt: [{ key: 'refusal.workflowImportPrompt', params: ['name'] }],
  workflow_import_exec: [{ key: 'refusal.workflowImportExec', params: ['name'] }],
  workflow_import_references: [{ key: 'refusal.workflowImportReferences', params: [] }],
  workflow_import_exec_reference: [{ key: 'refusal.workflowImportExecReference', params: [] }],
  workflow_import_child: [{ key: 'refusal.workflowImportChild', params: ['name'] }],
  workflow_import_skill_write: [{ key: 'refusal.workflowImportSkillWrite', params: [] }],
  workflow_import_binding_write: [{ key: 'refusal.workflowImportBindingWrite', params: [] }],
  test_worktree_branch: [{ key: 'refusal.testWorktreeBranch', params: [] }],
  test_worktree_project: [{ key: 'refusal.testWorktreeProject', params: [] }],
  test_worktree_parent: [{ key: 'refusal.testWorktreeParent', params: [] }],
  test_worktree_create: [{ key: 'refusal.testWorktreeCreate', params: [] }],
  test_worktree_cleanup: [{ key: 'refusal.testWorktreeCleanup', params: [] }],
  test_worktree_mismatch: [{ key: 'refusal.testWorktreeMismatch', params: ['head'] }],
  test_worktree_unverified: [{ key: 'refusal.testWorktreeUnverified', params: [] }],
  // KT-2377 — Gate decisions and manual resumes.
  run_gate_not_waiting: [{ key: 'refusal.runGateNotWaiting', params: [] }],
  run_gate_changed: [{ key: 'refusal.runGateChanged', params: ['gate'] }],
  run_gate_comment: [{ key: 'refusal.runGateComment', params: [] }],
  run_gate_decision: [{ key: 'refusal.runGateDecision', params: [] }],
  run_gate_pre_start: [{ key: 'refusal.runGatePreStart', params: [] }],
  run_gate_decided: [{ key: 'refusal.runGateDecided', params: [] }],
  run_gate_busy: [{ key: 'refusal.runGateBusy', params: [] }],
  run_resume_disabled: [{ key: 'refusal.runResumeDisabled', params: [] }],
  run_resume_failed: [{ key: 'refusal.runResumeFailed', params: [] }],
  run_resume_human_confirmation_required: [{ key: 'refusal.runResumeHumanConfirmationRequired', params: [] }],
  instruction_missing: [{ key: 'refusal.instructionMissing', params: [] }],
  instruction_builtin: [{ key: 'refusal.instructionBuiltin', params: [] }],
  instruction_save_failed: [{ key: 'refusal.instructionSaveFailed', params: [] }],
  instruction_reload_failed: [{ key: 'refusal.instructionReloadFailed', params: [] }],
  instruction_persona_failed: [{ key: 'refusal.instructionPersonaFailed', params: [] }],
  instruction_skill_name_required: [{ key: 'refusal.instructionSkillNameRequired', params: [] }],
  instruction_skill_name_invalid: [{ key: 'refusal.instructionSkillNameInvalid', params: [] }],
  instruction_skill_description_too_long: [{ key: 'refusal.instructionSkillDescriptionTooLong', params: ['max'] }],
  instruction_project_missing: [{ key: 'refusal.instructionProjectMissing', params: [] }],
  instruction_project_read_failed: [{ key: 'refusal.instructionProjectReadFailed', params: [] }],
  instruction_tools_human_only: [{ key: 'refusal.instructionToolsHumanOnly', params: [] }],
  instruction_skill_origin_failed: [{ key: 'refusal.instructionSkillOriginFailed', params: [] }],
  instruction_workflows_failed: [{ key: 'refusal.instructionWorkflowsFailed', params: [] }],
  instruction_delete_failed: [{ key: 'refusal.instructionDeleteFailed', params: [] }],
  instruction_history_failed: [{ key: 'refusal.instructionHistoryFailed', params: [] }],
  instruction_restore_failed: [{ key: 'refusal.instructionRestoreFailed', params: [] }],
  instruction_unlink_failed: [{ key: 'refusal.instructionUnlinkFailed', params: [] }],
  quick_name_invalid: [{ key: 'refusal.quickNameInvalid', params: ['max'] }],
  quick_prompt_empty: [{ key: 'refusal.quickPromptEmpty', params: [] }],
  quick_batch_size: [{ key: 'refusal.quickBatchSize', params: ['max'] }],
  quick_compare_size: [{ key: 'refusal.quickCompareSize', params: ['max'] }],
  quick_batch_name: [{ key: 'refusal.quickBatchName', params: [] }],
  quick_compare_prompt: [{ key: 'refusal.quickComparePrompt', params: [] }],
  quick_batch_project: [{ key: 'refusal.quickBatchProject', params: [] }],
  quick_batch_workspace: [{ key: 'refusal.quickBatchWorkspace', params: [] }],
  quick_launch_approval: [{ key: 'refusal.quickLaunchApproval', params: [] }],
  quick_launch_key: [{ key: 'refusal.quickLaunchKey', params: [] }],
  quick_launch_variables: [{ key: 'refusal.quickLaunchVariables', params: [] }],
  quick_launch_failed: [{ key: 'refusal.quickLaunchFailed', params: [] }],
  quick_isolated_check: [{ key: 'refusal.quickIsolatedCheck', params: [] }],
  quick_variables_invalid: [{ key: 'refusal.quickVariablesInvalid', params: [] }],
  quick_skills_invalid: [{ key: 'refusal.quickSkillsInvalid', params: [] }],
  quick_directives_invalid: [{ key: 'refusal.quickDirectivesInvalid', params: [] }],
  quick_model_invalid: [{ key: 'refusal.quickModelInvalid', params: ['max'] }],
  quick_connection_invalid: [{ key: 'refusal.quickConnectionInvalid', params: [] }],
  quick_save_failed: [{ key: 'refusal.quickSaveFailed', params: [] }],
  quick_missing: [{ key: 'refusal.quickMissing', params: [] }],
  quick_read_failed: [{ key: 'refusal.quickReadFailed', params: [] }],
  quick_delete_failed: [{ key: 'refusal.quickDeleteFailed', params: [] }],
  quick_current_version: [{ key: 'refusal.quickCurrentVersion', params: ['version'] }],
  quick_import_invalid: [{ key: 'refusal.quickImportInvalid', params: [] }],
  quick_api_load_failed: [{ key: 'refusal.quickApiLoadFailed', params: [] }],
  quick_api_plugin: [{ key: 'refusal.quickApiPlugin', params: [] }],
  quick_api_connection: [{ key: 'refusal.quickApiConnection', params: [] }],
  quick_api_endpoint: [{ key: 'refusal.quickApiEndpoint', params: [] }],
  quick_api_run_failed: [{ key: 'refusal.quickApiRunFailed', params: [] }],
  quick_api_variables_failed: [{ key: 'refusal.quickApiVariablesFailed', params: [] }],
  media_prompt: [{ key: 'refusal.mediaPrompt', params: [] }],
  media_duration: [{ key: 'refusal.mediaDuration', params: ['max'] }],
  media_resolution: [{ key: 'refusal.mediaResolution', params: ['choices'] }],
  media_connection: [{ key: 'refusal.mediaConnection', params: [] }],
  media_connection_read: [{ key: 'refusal.mediaConnectionRead', params: [] }],
  media_model_changed: [{ key: 'refusal.mediaModelChanged', params: [] }],
  media_references: [{ key: 'refusal.mediaReferences', params: [] }],
  media_options: [{ key: 'refusal.mediaOptions', params: [] }],
  media_request_key: [{ key: 'refusal.mediaRequestKey', params: [] }],
  media_queue_failed: [{ key: 'refusal.mediaQueueFailed', params: [] }],
  media_job_missing: [{ key: 'refusal.mediaJobMissing', params: [] }],
  media_job_read: [{ key: 'refusal.mediaJobRead', params: [] }],
  media_estimate: [{ key: 'refusal.mediaEstimate', params: [] }],
  asset_missing: [{ key: 'refusal.assetMissing', params: [] }],
  asset_invalid: [{ key: 'refusal.assetInvalid', params: [] }],
  asset_too_large: [{ key: 'refusal.assetTooLarge', params: ['limit'] }],
  asset_space_full: [{ key: 'refusal.assetSpaceFull', params: ['used', 'limit'] }],
  asset_disk_full: [{ key: 'refusal.assetDiskFull', params: ['free'] }],
  asset_read_only: [{ key: 'refusal.assetReadOnly', params: [] }],
  asset_person_only: [{ key: 'refusal.assetPersonOnly', params: [] }],
  asset_failed: [{ key: 'refusal.assetFailed', params: [] }],
  doc_file_read: [{ key: 'refusal.docFileRead', params: [] }],
  source_path: [{ key: 'refusal.sourcePath', params: [] }],
  source_folder: [{ key: 'refusal.sourceFolder', params: [] }],
  source_exclusion_limit: [{ key: 'refusal.sourceExclusionLimit', params: ['max'] }],
  source_exclusion_path: [{ key: 'refusal.sourceExclusionPath', params: [] }],
  source_exclusion_save: [{ key: 'refusal.sourceExclusionSave', params: [] }],
  source_file_read: [{ key: 'refusal.sourceFileRead', params: [] }],
  source_search_limit: [{ key: 'refusal.sourceSearchLimit', params: ['max'] }],
  learning_read: [{ key: 'refusal.learningRead', params: [] }],
  learning_missing: [{ key: 'refusal.learningMissing', params: [] }],
  learning_not_pending: [{ key: 'refusal.learningNotPending', params: [] }],
  learning_evidence: [{ key: 'refusal.learningEvidence', params: [] }],
  learning_document: [{ key: 'refusal.learningDocument', params: [] }],
  learning_fact: [{ key: 'refusal.learningFact', params: [] }],
  learning_preference: [{ key: 'refusal.learningPreference', params: [] }],
  learning_project: [{ key: 'refusal.learningProject', params: [] }],
  learning_update: [{ key: 'refusal.learningUpdate', params: [] }],
  learning_promote: [{ key: 'refusal.learningPromote', params: [] }],
  learning_reload: [{ key: 'refusal.learningReload', params: [] }],
  bundle_model: [{ key: 'refusal.bundleModel', params: [] }],
  bundle_id: [{ key: 'refusal.bundleId', params: [] }],
  bundle_duplicate: [{ key: 'refusal.bundleDuplicate', params: [] }],
  bundle_api_name: [{ key: 'refusal.bundleApiName', params: [] }],
  bundle_base_url: [{ key: 'refusal.bundleBaseUrl', params: [] }],
  bundle_api: [{ key: 'refusal.bundleApi', params: [] }],
  bundle_structure: [{ key: 'refusal.bundleStructure', params: [] }],
  bundle_reference: [{ key: 'refusal.bundleReference', params: [] }],
  bundle_definition: [{ key: 'refusal.bundleDefinition', params: [] }],
  bundle_save: [{ key: 'refusal.bundleSave', params: [] }],
  contact_read: [{ key: 'refusal.contactRead', params: [] }],
  contact_offer: [{ key: 'refusal.contactOffer', params: [] }],
  contact_repair: [{ key: 'refusal.contactRepair', params: [] }],
  contact_connect: [{ key: 'refusal.contactConnect', params: [] }],
  contact_save: [{ key: 'refusal.contactSave', params: [] }],
  contact_restore: [{ key: 'refusal.contactRestore', params: [] }],
  contact_chat: [{ key: 'refusal.contactChat', params: [] }],
  contact_delete: [{ key: 'refusal.contactDelete', params: [] }],
  contact_ping: [{ key: 'refusal.contactPing', params: [] }],
  contact_address: [{ key: 'refusal.contactAddress', params: [] }],
  audit_read: [{ key: 'refusal.auditRead', params: [] }],
  audit_busy: [{ key: 'refusal.auditBusy', params: [] }],
  audit_disputes: [{ key: 'refusal.auditDisputes', params: [] }],
  audit_repository: [{ key: 'refusal.auditRepository', params: [] }],
  audit_no_run: [{ key: 'refusal.auditNoRun', params: [] }],
  audit_incomplete: [{ key: 'refusal.auditIncomplete', params: [] }],
  audit_agent_busy: [{ key: 'refusal.auditAgentBusy', params: [] }],
  audit_wrong_project: [{ key: 'refusal.auditWrongProject', params: [] }],
  audit_no_discussion: [{ key: 'refusal.auditNoDiscussion', params: [] }],
  audit_discussion_pending: [{ key: 'refusal.auditDiscussionPending', params: [] }],
  audit_validation: [{ key: 'refusal.auditValidation', params: [] }],
  audit_bootstrap: [{ key: 'refusal.auditBootstrap', params: [] }],
  audit_evidence: [{ key: 'refusal.auditEvidence', params: [] }],
  audit_confirmation: [{ key: 'refusal.auditConfirmation', params: [] }],
  audit_attest: [{ key: 'refusal.auditAttest', params: [] }],
  audit_restore: [{ key: 'refusal.auditRestore', params: [] }],
  audit_checkout: [{ key: 'refusal.auditCheckout', params: [] }],
  audit_context: [{ key: 'refusal.auditContext', params: [] }],
  audit_baseline: [{ key: 'refusal.auditBaseline', params: [] }],
  audit_human: [{ key: 'refusal.auditHuman', params: [] }],
  audit_latest: [{ key: 'refusal.auditLatest', params: [] }],
  audit_interrupted: [{ key: 'refusal.auditInterrupted', params: [] }],
  audit_kind: [{ key: 'refusal.auditKind', params: [] }],
  audit_step_missing: [{ key: 'refusal.auditStepMissing', params: ['step'] }],
  audit_step_done: [{ key: 'refusal.auditStepDone', params: ['step'] }],
  audit_target_missing: [{ key: 'refusal.auditTargetMissing', params: ['target'] }],
  audit_template: [{ key: 'refusal.auditTemplate', params: ['target'] }],
  audit_target_read: [{ key: 'refusal.auditTargetRead', params: [] }],
  audit_override: [{ key: 'refusal.auditOverride', params: [] }],
  audit_accept: [{ key: 'refusal.auditAccept', params: [] }],
  docker_list: [{ key: 'refusal.dockerList', params: [] }],
  docker_root: [{ key: 'refusal.dockerRoot', params: [] }],
  docker_compose: [{ key: 'refusal.dockerCompose', params: [] }],
  docker_services: [{ key: 'refusal.dockerServices', params: [] }],
  docker_service: [{ key: 'refusal.dockerService', params: ['service'] }],
  docker_logs: [{ key: 'refusal.dockerLogs', params: [] }],
  docker_socket: [{ key: 'refusal.dockerSocket', params: [] }],
  docker_action: [{ key: 'refusal.dockerAction', params: [] }],
  compare_create: [{ key: 'refusal.compareCreate', params: [] }],
  compare_read: [{ key: 'refusal.compareRead', params: [] }],
  compare_score: [{ key: 'refusal.compareScore', params: [] }],
  compare_prompts: [{ key: 'refusal.comparePrompts', params: [] }],
  compare_user_prompt: [{ key: 'refusal.compareUserPrompt', params: [] }],
  compare_answers: [{ key: 'refusal.compareAnswers', params: [] }],
  compare_connection: [{ key: 'refusal.compareConnection', params: [] }],
  compare_judge: [{ key: 'refusal.compareJudge', params: [] }],
  compare_improve: [{ key: 'refusal.compareImprove', params: [] }],
  seed_read: [{ key: 'refusal.seedRead', params: [] }],
  seed_paths: [{ key: 'refusal.seedPaths', params: [] }],
  seed_check: [{ key: 'refusal.seedCheck', params: [] }],
  seed_save: [{ key: 'refusal.seedSave', params: [] }],
  seed_reload: [{ key: 'refusal.seedReload', params: [] }],
  seed_candidates: [{ key: 'refusal.seedCandidates', params: [] }],
  audit_docs_root: [{ key: 'refusal.auditDocsRoot', params: [] }],
  audit_cleanup: [{ key: 'refusal.auditCleanup', params: [] }],
  audit_drift: [{ key: 'refusal.auditDrift', params: [] }],
  audit_acknowledge_human: [{ key: 'refusal.auditAcknowledgeHuman', params: [] }],
  audit_acknowledge: [{ key: 'refusal.auditAcknowledge', params: [] }],
  debt_read: [{ key: 'refusal.debtRead', params: [] }],
  debt_decision: [{ key: 'refusal.debtDecision', params: [] }],
  debt_task: [{ key: 'refusal.debtTask', params: [] }],
  debt_chat: [{ key: 'refusal.debtChat', params: [] }],
  debt_agents: [{ key: 'refusal.debtAgents', params: [] }],
  comfy_list: [{ key: 'refusal.comfyList', params: [] }],
  comfy_slot: [{ key: 'refusal.comfySlot', params: [] }],
  comfy_save: [{ key: 'refusal.comfySave', params: [] }],
  comfy_address: [{ key: 'refusal.comfyAddress', params: [] }],
  comfy_denoise: [{ key: 'refusal.comfyDenoise', params: [] }],
  comfy_steps: [{ key: 'refusal.comfySteps', params: [] }],
  comfy_guidance: [{ key: 'refusal.comfyGuidance', params: [] }],
  comfy_family: [{ key: 'refusal.comfyFamily', params: [] }],
  catalog_read: [{ key: 'refusal.catalogRead', params: [] }],
  catalog_refresh: [{ key: 'refusal.catalogRefresh', params: [] }],
  catalog_saved: [{ key: 'refusal.catalogSaved', params: [] }],
  catalog_deleted: [{ key: 'refusal.catalogDeleted', params: [] }],
  user_file_read: [{ key: 'refusal.userFileRead', params: [] }],
  user_file_name: [{ key: 'refusal.userFileName', params: [] }],
  user_file_missing: [{ key: 'refusal.userFileMissing', params: [] }],
  user_file_size: [{ key: 'refusal.userFileSize', params: [] }],
  user_file_write: [{ key: 'refusal.userFileWrite', params: [] }],
  user_file_delete: [{ key: 'refusal.userFileDelete', params: [] }],
  media_reference_range: [{ key: 'refusal.mediaReferenceRange', params: [] }],
  media_reference_changed: [{ key: 'refusal.mediaReferenceChanged', params: [] }],
  media_reference_maximum: [{ key: 'refusal.mediaReferenceMaximum', params: ['max'] }],
  media_reference_save: [{ key: 'refusal.mediaReferenceSave', params: [] }],
  shared_run_read: [{ key: 'refusal.sharedRunRead', params: [] }],
  shared_run_missing: [{ key: 'refusal.sharedRunMissing', params: [] }],
  shared_outcome: [{ key: 'refusal.sharedOutcome', params: [] }],
  briefing_save: [{ key: 'refusal.briefingSave', params: [] }],
  briefing_start: [{ key: 'refusal.briefingStart', params: [] }],
  briefing_defaults: [{ key: 'refusal.briefingDefaults', params: [] }],
  briefing_rules: [{ key: 'refusal.briefingRules', params: [] }],
  discussion_action_read: [{ key: 'refusal.discussionActionRead', params: [] }],
  discussion_action_missing: [{ key: 'refusal.discussionActionMissing', params: [] }],
  discussion_action_cancel: [{ key: 'refusal.discussionActionCancel', params: [] }],
  discussion_action_agents: [{ key: 'refusal.discussionActionAgents', params: [] }],
  discussion_action_launch: [{ key: 'refusal.discussionActionLaunch', params: [] }],
  preview_empty: [{ key: 'refusal.previewEmpty', params: [] }],
  preview_variables: [{ key: 'refusal.previewVariables', params: [] }],
  preview_failed: [{ key: 'refusal.previewFailed', params: [] }],
  preview_missing: [{ key: 'refusal.previewMissing', params: [] }],
  preview_read: [{ key: 'refusal.previewRead', params: [] }],
  dependency_scan: [{ key: 'refusal.dependencyScan', params: [] }],
  dependency_interval: [{ key: 'refusal.dependencyInterval', params: [] }],
  dependency_save: [{ key: 'refusal.dependencySave', params: [] }],
  docs_migrate: [{ key: 'refusal.docsMigrate', params: [] }],
  resource_publish: [{ key: 'refusal.resourcePublish', params: [] }],
  resource_values_to_choose: [{ key: 'refusal.resourceValuesToChoose', params: [] }],
  resource_align_human: [{ key: 'refusal.resourceAlignHuman', params: [] }],
  resource_import: [{ key: 'refusal.resourceImport', params: [] }],
  resource_approve: [{ key: 'refusal.resourceApprove', params: [] }],
  resource_skill_use: [{ key: 'refusal.resourceSkillUse', params: [] }],
  resource_skill_copy: [{ key: 'refusal.resourceSkillCopy', params: [] }],
  audit_cancel_pending: [{ key: 'refusal.auditCancelPending', params: [] }],
  audit_cancel_files: [{ key: 'refusal.auditCancelFiles', params: [] }],
  tour_discussion: [{ key: 'refusal.tourDiscussion', params: [] }],
  discussion_imports: [{ key: 'refusal.discussionImports', params: [] }],
  discussion_import_file: [{ key: 'refusal.discussionImportFile', params: [] }],
  discussion_import: [{ key: 'refusal.discussionImport', params: [] }],
  ollama_catalog: [{ key: 'refusal.ollamaCatalog', params: [] }],
  ollama_model: [{ key: 'refusal.ollamaModel', params: [] }],
  ollama_name_limit: [{ key: 'refusal.ollamaNameLimit', params: ['max'] }],
  ollama_context_min: [{ key: 'refusal.ollamaContextMin', params: ['min'] }],
  ollama_context_max: [{ key: 'refusal.ollamaContextMax', params: ['max'] }],
  ollama_context_save: [{ key: 'refusal.ollamaContextSave', params: [] }],
  desktop_port_read: [{ key: 'refusal.desktopPortRead', params: [] }],
  desktop_port_range: [{ key: 'refusal.desktopPortRange', params: ['min', 'max'] }],
  desktop_port_save: [{ key: 'refusal.desktopPortSave', params: [] }],
  desktop_port_reload: [{ key: 'refusal.desktopPortReload', params: [] }],
  question_read: [{ key: 'refusal.questionRead', params: [] }],
  question_answer: [{ key: 'refusal.questionAnswer', params: [] }],
  question_decline: [{ key: 'refusal.questionDecline', params: [] }],
  question_comment: [{ key: 'refusal.questionComment', params: [] }],
  doc_export_unavailable: [{ key: 'refusal.docExportUnavailable', params: [] }],
  doc_export: [{ key: 'refusal.docExport', params: [] }],
  api_log_read: [{ key: 'refusal.apiLogRead', params: [] }],
  api_log_mask: [{ key: 'refusal.apiLogMask', params: [] }],
  api_log_purge: [{ key: 'refusal.apiLogPurge', params: [] }],
  assistant_read: [{ key: 'refusal.assistantRead', params: [] }],
  assistant_update: [{ key: 'refusal.assistantUpdate', params: [] }],
  provenance_read: [{ key: 'refusal.provenanceRead', params: [] }],
  provenance_confirm: [{ key: 'refusal.provenanceConfirm', params: [] }],
  revalidation_plan: [{ key: 'refusal.revalidationPlan', params: [] }],
  audit_validate_docs: [{ key: 'refusal.auditValidateDocs', params: [] }],
  audit_proof_save: [{ key: 'refusal.auditProofSave', params: [] }],
  fallback_read: [{ key: 'refusal.fallbackRead', params: [] }],
  fallback_chain: [{ key: 'refusal.fallbackChain', params: [] }],
  fallback_save: [{ key: 'refusal.fallbackSave', params: [] }],
  monitor_selection: [{ key: 'refusal.monitorSelection', params: [] }],
  monitor_read: [{ key: 'refusal.monitorRead', params: [] }],
  disk_read: [{ key: 'refusal.diskRead', params: [] }],
  backup_confirm: [{ key: 'refusal.backupConfirm', params: [] }],
  backup_memory: [{ key: 'refusal.backupMemory', params: [] }],
  disk_purge: [{ key: 'refusal.diskPurge', params: [] }],
  credential_revoke: [{ key: 'refusal.credentialRevoke', params: [] }],
  credential_rotate: [{ key: 'refusal.credentialRotate', params: [] }],
  credential_read: [{ key: 'refusal.credentialRead', params: [] }],
  credential_proof: [{ key: 'refusal.credentialProof', params: [] }],
  template_install: [{ key: 'refusal.templateInstall', params: [] }],
  template_plan: [{ key: 'refusal.templatePlan', params: [] }],
  template_reinstall: [{ key: 'refusal.templateReinstall', params: [] }],
  skill_scan_read: [{ key: 'refusal.skillScanRead', params: [] }],
  skill_scan_incomplete: [{ key: 'refusal.skillScanIncomplete', params: [] }],
  workflow_step_fields: [{ key: 'refusal.workflowStepFields', params: [] }],
  agent_toggle: [{ key: 'refusal.agentToggle', params: [] }],
  artifact_preview: [{ key: 'refusal.artifactPreview', params: [] }],
  artifact_origin: [{ key: 'refusal.artifactOrigin', params: [] }],
  artifact_import: [{ key: 'refusal.artifactImport', params: [] }],
  briefing_document: [{ key: 'refusal.briefingDocument', params: [] }],
  discussion_info: [{ key: 'refusal.discussionInfo', params: [] }],
  weight_empty: [{ key: 'refusal.weightEmpty', params: [] }],
  weight_limit: [{ key: 'refusal.weightLimit', params: ['max'] }],
  weight_read: [{ key: 'refusal.weightRead', params: [] }],
  nvidia_models: [{ key: 'refusal.nvidiaModels', params: [] }],
  nvidia_model: [{ key: 'refusal.nvidiaModel', params: [] }],
  nvidia_key: [{ key: 'refusal.nvidiaKey', params: [] }],
  provider_quota: [{ key: 'refusal.providerQuota', params: [] }],
  worker_catalog: [{ key: 'refusal.workerCatalog', params: [] }],
  worker_reassign: [{ key: 'refusal.workerReassign', params: [] }],
  agent_files_save: [{ key: 'refusal.agentFilesSave', params: [] }],
  agent_files_cleanup: [{ key: 'refusal.agentFilesCleanup', params: [] }],
  commit_policy_read: [{ key: 'refusal.commitPolicyRead', params: [] }],
  unlock_invalid: [{ key: 'refusal.unlockInvalid', params: [] }],
  preferences_read: [{ key: 'refusal.preferencesRead', params: [] }],
  preferences_invalid: [{ key: 'refusal.preferencesInvalid', params: [] }],
  preferences_save: [{ key: 'refusal.preferencesSave', params: [] }],
  activity_read: [{ key: 'refusal.activityRead', params: [] }],
  debt_tasks: [{ key: 'refusal.debtTasks', params: [] }],
  telemetry_coverage: [{ key: 'refusal.telemetryCoverage', params: [] }],
  token_cost: [{ key: 'refusal.tokenCost', params: [] }],
  default_todo_read: [{ key: 'refusal.defaultTodoRead', params: [] }],
  default_todo_install: [{ key: 'refusal.defaultTodoInstall', params: [] }],
  plugin_preview: [{ key: 'refusal.pluginPreview', params: [] }],
  plugin_import_secret: [{ key: 'refusal.pluginImportSecret', params: [] }],
  validation_access_save: [{ key: 'refusal.validationAccessSave', params: [] }],
  rtk_missing: [{ key: 'refusal.rtkMissing', params: [] }],
  artifact_export: [{ key: 'refusal.artifactExport', params: [] }],
  audit_estimate_read: [{ key: 'refusal.auditEstimateRead', params: [] }],
  discovery_connection: [{ key: 'refusal.discoveryConnection', params: [] }],
  important_read: [{ key: 'refusal.importantRead', params: [] }],
  clip_order_read: [{ key: 'refusal.clipOrderRead', params: [] }],
  github_connection: [{ key: 'refusal.githubConnection', params: [] }],
  skill_migration: [{ key: 'refusal.skillMigration', params: [] }],
  template_merge: [{ key: 'refusal.templateMerge', params: [] }],
  usage_read: [{ key: 'refusal.usageRead', params: [] }],
  quick_exec_command_invalid: [{ key: 'refusal.quickExecCommandInvalid', params: [] }],
  quick_exec_args_invalid: [{ key: 'refusal.quickExecArgsInvalid', params: ['max'] }],
  quick_exec_timeout_invalid: [{ key: 'refusal.quickExecTimeoutInvalid', params: ['max'] }],
  quick_exec_unsafe: [{ key: 'refusal.quickExecUnsafe', params: [] }],
  quick_exec_project: [{ key: 'refusal.quickExecProject', params: [] }],
  quick_exec_approval: [{ key: 'refusal.quickExecApproval', params: [] }],
  quick_exec_load_failed: [{ key: 'refusal.quickExecLoadFailed', params: [] }],
  quick_exec_run_failed: [{ key: 'refusal.quickExecRunFailed', params: [] }],
  quick_exec_variables_failed: [{ key: 'refusal.quickExecVariablesFailed', params: [] }],
  quick_exec_human_only: [{ key: 'refusal.quickExecHumanOnly', params: [] }],
  quick_exec_decision_failed: [{ key: 'refusal.quickExecDecisionFailed', params: [] }],
  quick_exec_changed: [{ key: 'refusal.quickExecChanged', params: [] }],
  quick_exec_stale: [{ key: 'refusal.quickExecStale', params: [] }],
  quick_exec_not_waiting: [{ key: 'refusal.quickExecNotWaiting', params: [] }],
  quick_exec_batch_empty: [{ key: 'refusal.quickExecBatchEmpty', params: [] }],
  quick_exec_batch_size: [{ key: 'refusal.quickExecBatchSize', params: ['requested', 'max'] }],
  quick_exec_batch_duplicate: [{ key: 'refusal.quickExecBatchDuplicate', params: [] }],
  changed_meanwhile: [{ key: 'refusal.changedMeanwhile', params: [] }],
  // KT-2580 — an export asked to keep nothing, what changed since it was shown, or by no person.
  export_keep_unknown: [{ key: 'refusal.exportKeepUnknown', params: [] }],
  export_keep_changed: [{ key: 'refusal.exportKeepChanged', params: [] }],
  export_keep_forbidden: [{ key: 'refusal.exportKeepForbidden', params: [] }],
  not_enrolled: [{ key: 'refusal.notEnrolled', params: [] }],
  // KT-2152 — a line the review cannot approve as shown: two steps share its
  // name, or its step also waits on a script only the editor approves.
  approval_step_ambiguous: [{ key: 'refusal.approvalStepAmbiguous', params: ['workflow', 'step'] }],
  approval_needs_editor: [{ key: 'refusal.approvalNeedsEditor', params: ['workflow', 'step'] }],
  // KT-2088 — a Failed run resumed from its failed step, refused.
  run_resume_child: [{ key: 'refusal.runResumeChild', params: ['parent_run_id'] }],
  run_resume_batch: [{ key: 'refusal.runResumeBatch', params: [] }],
  run_resume_terminal_stop: [{ key: 'refusal.runResumeTerminalStop', params: [] }],
  run_resume_owner_stop: [{ key: 'refusal.runResumeOwnerStop', params: [] }],
  run_resume_compensated: [{ key: 'refusal.runResumeCompensated', params: [] }],
  run_resume_not_resumable: [{ key: 'refusal.runResumeNotResumable', params: [] }],
  run_resume_worktree_gone: [
    { key: 'refusal.runResumeWorktreeGoneKept', params: ['path', 'branches'] },
    { key: 'refusal.runResumeWorktreeGone', params: ['path'] },
  ],
  run_resume_limit_reached: [{ key: 'refusal.runResumeLimitReached', params: ['running', 'max'] }],
  run_resume_definition_gone: [{ key: 'refusal.runResumeDefinitionGone', params: [] }],
  run_resume_uncertain_effect: [{ key: 'refusal.runResumeUncertainEffect', params: ['step', 'step_type'] }],
  run_resume_stale: [{ key: 'refusal.runResumeStale', params: [] }],
  run_resume_occurrence_required: [{ key: 'refusal.runResumeOccurrenceRequired', params: [] }],
  run_resume_unknown_replay: [{ key: 'refusal.runResumeUnknownReplay', params: ['step'] }],
  run_relaunch_state: [{ key: 'refusal.runRelaunchState', params: [] }],
  run_relaunch_child: [{ key: 'refusal.runRelaunchChild', params: [] }],
  run_relaunch_already: [{ key: 'refusal.runRelaunchAlready', params: ['run_id'] }],
  run_relaunch_effects: [{ key: 'refusal.runRelaunchEffects', params: ['steps'] }],
  run_relaunch_values_gone: [{ key: 'refusal.runRelaunchValuesGone', params: ['names'] }],
  run_relaunch_secrets: [{ key: 'refusal.runRelaunchSecrets', params: ['names'] }],
  run_relaunch_human_only: [{ key: 'refusal.runRelaunchHumanOnly', params: [] }],
};

/** Whether the interface words this refusal itself (its code is in the table). */
export function isLocalizedRefusal(e: unknown): boolean {
  return e instanceof ApiRequestError && !!e.code && Object.hasOwn(CODED_REFUSALS, e.code);
}

/** A coded refusal in the stored interface language, for a caller with no `t`
 *  (a stream refused before it opened). */
export function storedLocaleRefusal(e: unknown): string {
  const locale = getUILocale();
  return localizedRefusal(e, (key, ...args) => t(locale, key, ...args), undefined, locale);
}

/** Keep the caller's fallback when talking to an older server. */
export function refusalWithFallback(error: unknown, t?: Translate, fallback?: string): string {
  if (isLocalizedRefusal(error)) return t ? localizedRefusal(error, t) : storedLocaleRefusal(error);
  return fallback ?? (error instanceof Error ? error.message : String(error));
}

export const settingsRefusal = refusalWithFallback;

/** The named values a coded refusal's sentence shows (`error_params`), when the body has them. */
export function refusalParams(e: unknown): Record<string, string> {
  const params = e instanceof ApiRequestError
    ? (e.body as Partial<ApiResponse<unknown>> | undefined)?.error_params
    : undefined;
  if (typeof params !== 'object' || params === null || Array.isArray(params)) return {};
  return Object.fromEntries(
    Object.entries(params).filter((entry): entry is [string, string] => typeof entry[1] === 'string'),
  );
}

/** The server's own text of a refusal, exactly as received (« Details »), when it sent one. */
export function refusalDetail(e: unknown): string | null {
  if (!(e instanceof ApiRequestError) || e.body === undefined) return null;
  const error = (e.body as Partial<ApiResponse<unknown>>).error;
  return typeof error === 'string' && error.trim() ? error : null;
}

type Translate = (key: string, ...args: (string | number)[]) => string;
type TranslatePlural = (key: string, count: number, ...args: (string | number)[]) => string;

/** KT-2377 — the run routes share lookup and validation codes with unrelated
 *  endpoints. Only a Gate decision can name a refused return step. */
export function runActionRefusal(
  action: 'choices' | 'decision' | 'resume',
  error: unknown,
  t: Translate,
  tp?: TranslatePlural,
  locale?: string,
): string {
  if (error instanceof ApiRequestError && error.code === 'not_found') return t('refusal.runActionMissing');
  if (action === 'choices') return t('refusal.runGateChoices');
  if (error instanceof ApiRequestError) {
    if (error.code === 'internal') return t(action === 'resume' ? 'refusal.runResumeFailed' : 'refusal.runGateSave');
    if (action === 'resume' && error.code === 'conflict') return t('refusal.runResumeFailed');
    if (error.code === 'validation') {
      if (action === 'resume') return t('refusal.runResumeRequest');
      const { target } = refusalParams(error);
      if (target) return t('refusal.runGateTarget', target);
    }
  }
  return localizedRefusal(error, t, tp, locale);
}

/** A time a refusal names, in the interface's language: the day too when it is not today. */
function refusalTime(iso: string, locale: string): string | undefined {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return undefined;
  const today = at.toDateString() === new Date().toDateString();
  return today
    ? at.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })
    : at.toLocaleString(locale, { dateStyle: 'short', timeStyle: 'short' });
}

/** Project creation and cloning retain their original validation code for a protected path. */
export function projectLocationRefusal(error: unknown, t: Translate): string {
  if (error instanceof ApiRequestError && error.code === 'validation'
    && refusalParams(error)['reason'] === 'project_path_protected') {
    return t('refusal.projectPathProtected');
  }
  return localizedRefusal(error, t);
}

/** A refusal in the interface's language when its code is known, else `refusalMessage`.
 *  A server that sends fewer values than every sentence shows (an older one) keeps its own. */
export function localizedRefusal(
  e: unknown,
  t: Translate,
  tp?: TranslatePlural,
  locale = 'en',
): string {
  const summary = localizedRefusalSummary(e, t, tp, locale);
  const detail = needsRefusalDetail(e) ? refusalDetail(e) : null;
  return detail && detail !== summary ? `${summary}\n${detail}` : summary;
}

/** Keep the diagnostic visible when it identifies a particular step,
 *  command, skill version, Git operation or file problem. */
const REFUSALS_WITH_DETAIL = new Set([
  'audit_cancel_files', 'provenance_confirm', 'revalidation_plan', 'audit_validate_docs', 'fallback_chain', 'template_install', 'template_plan', 'template_reinstall', 'workflow_step_fields', 'artifact_preview', 'artifact_origin', 'artifact_import', 'export_folder', 'briefing_document', 'agent_files_cleanup', 'artifact_export', 'skill_migration', 'template_merge',
  'compare_create', 'compare_score', 'compare_connection', 'seed_paths', 'seed_check', 'seed_candidates', 'audit_docs_root', 'comfy_list', 'comfy_slot', 'comfy_denoise', 'comfy_steps', 'comfy_guidance', 'comfy_family', 'catalog_refresh', 'briefing_rules', 'discussion_action_agents', 'discussion_action_launch', 'docs_migrate', 'resource_publish', 'resource_import', 'resource_approve', 'resource_skill_use', 'resource_skill_copy',
  'audit_disputes', 'audit_repository', 'audit_validation', 'audit_bootstrap', 'audit_attest', 'audit_restore', 'audit_checkout', 'docker_services', 'docker_logs', 'docker_socket', 'docker_action',
  'bundle_model', 'bundle_id', 'bundle_duplicate', 'bundle_api_name', 'bundle_base_url', 'bundle_api', 'bundle_structure', 'bundle_reference', 'bundle_definition',
  'media_connection', 'media_references', 'media_options',
  'setup_complete', 'setup_compact', 'setup_new_key', 'setup_recovery', 'setup_restore', 'setup_reencrypt',
  'setup_import', 'setup_archive',
  'project_protected_delete', 'project_remove_folder', 'project_worktree_roots',
  'project_warm', 'project_linked_busy', 'project_linked_kind', 'project_scan',
  'setup_fallback_model', 'setup_fallback_chain', 'setup_tiers', 'setup_browse',
  'discussion_skill', 'discussion_file_save', 'discussion_targets',
  'workflow_bindings', 'workflow_shadows', 'workflow_connections', 'workflow_artifact_path',
  'workflow_recovery_step', 'workflow_allowlist', 'workflow_command', 'workflow_quick_exec',
  'workflow_json_data', 'workflow_foreach', 'workflow_base_ref', 'workflow_child_variables',
  'workflow_child_graph', 'workflow_script_pin', 'workflow_child_target', 'workflow_step_patch',
  'workflow_resources', 'workflow_concurrency',
]);

export function needsRefusalDetail(e: unknown): boolean {
  return e instanceof ApiRequestError && !!e.code
    && (e.code.startsWith('disc_git_') || e.code.startsWith('project_git_') || REFUSALS_WITH_DETAIL.has(e.code));
}

/** For views that render the server detail separately. */
export function localizedRefusalSummary(
  e: unknown,
  t: Translate,
  tp?: TranslatePlural,
  locale = 'en',
): string {
  if (!(e instanceof ApiRequestError) || !e.code || !Object.hasOwn(CODED_REFUSALS, e.code)) {
    return refusalMessage(e);
  }
  const given = refusalParams(e);
  for (const { key, params, count } of CODED_REFUSALS[e.code]) {
    const values = params.map(name => (name === 'retry_after' && given[name] !== undefined
      ? refusalTime(given[name], locale)
      : given[name]));
    if (values.some(value => value === undefined)) continue;
    if (count === undefined) {
      const summary = t(key, ...(values as string[]));
      const step = given['step'];
      return step && needsRefusalDetail(e) ? t('refusal.workflowAtStep', step, summary) : summary;
    }
    const counted = Number(given[count]);
    if (!Number.isInteger(counted) || counted < 0) continue;
    const others = params.flatMap((name, index) => (name === count ? [] : [values[index] as string]));
    return tp ? tp(key, counted, ...others) : t(`${key}.other`, counted, ...others);
  }
  return refusalMessage(e);
}

function genericError(): string {
  return say('userError.generic');
}

function extractMessage(e: unknown): string {
  if (!e) return '';
  if (typeof e === 'string') return e.trim();
  if (e instanceof Error) return e.message.trim();
  if (typeof e === 'object' && e !== null) {
    const obj = e as Record<string, unknown>;
    if (typeof obj['message'] === 'string') return obj['message'].trim();
    if (typeof obj['error'] === 'string') return obj['error'].trim();
  }
  try { return String(e).trim(); } catch { return ''; }
}
