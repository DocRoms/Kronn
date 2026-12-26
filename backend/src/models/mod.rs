// Data models for the Kronn backend. Most domain types live in their own
// sub-modules (TD-20260417-models-monolith); this file holds the
// cross-cutting helpers + a handful of small viewer/response shapes that
// don't need a dedicated home, and re-exports each sub-module via
// `pub use *` so `use crate::models::*` keeps working at the call sites.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

pub mod activity;
pub mod agent_decisions;
pub mod agent_jobs;
pub mod agent_run;
pub mod agents;
pub mod artifact_portability;
pub mod bundle;
pub mod comfyui;
pub mod compare;
pub mod db;
pub mod dependencies;
pub mod discussion_scope;
pub mod discussion_weight;
pub mod discussions;
pub mod external_api_connection;
pub mod git;
pub mod github_connection;
pub mod learnings;
pub mod lite_llm;
pub mod live_pages;
pub mod mcp;
pub mod media;
pub mod model_catalog;
pub mod multiuser;
pub mod nvidia;
pub mod ollama;
pub mod orchestration;
pub mod planning;
pub mod projects;
pub mod quick;
pub mod security_scan;
pub mod setup;
pub mod shared_runs;
pub mod stats;
pub mod strong_confirm;
pub mod trust;
pub mod workflows;

pub use activity::*;
pub use agent_decisions::*;
pub use agent_jobs::*;
pub use agent_run::*;
pub use agents::*;
pub use artifact_portability::*;
pub use bundle::*;
pub use comfyui::*;
pub use compare::*;
pub use db::*;
pub use dependencies::*;
pub use discussion_weight::*;
pub use discussions::*;
pub use external_api_connection::*;
pub use git::*;
pub use github_connection::*;
pub use learnings::*;
pub use lite_llm::*;
pub use live_pages::*;
pub use mcp::*;
pub use media::*;
pub use model_catalog::*;
pub use multiuser::*;
pub use nvidia::*;
pub use ollama::*;
pub use orchestration::*;
pub use planning::*;
pub use projects::*;
pub use quick::*;
pub use security_scan::*;
pub use setup::*;
pub use shared_runs::*;
pub use stats::*;
pub use strong_confirm::*;
pub use trust::*;
pub use workflows::*;

/// Deserialize an optional field that distinguishes between absent, null, and present.
/// - Absent key → `None` (outer Option is None → use existing value)
/// - Explicit null → `Some(None)` (set to null)
/// - Present value → `Some(Some(value))` (set to value)
pub fn deserialize_optional_field<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

// ts-rs understands a Serde module with an explicit wire type. Only the
// decoder changes how a patch field is interpreted.
mod optional_field {
    use serde::{Serialize, Serializer};

    pub use super::deserialize_optional_field as deserialize;

    pub fn serialize<S: Serializer, T: Serialize>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.serialize(serializer)
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

// ─── AI Documentation Files (read-only viewer) ────────────────────────────

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct AiFileNode {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<AiFileNode>,
}

/// A file-system node exposed by the project source browser.
///
/// Kept separate from `AiFileNode` because source entries also carry Git
/// metadata while documentation nodes intentionally remain repository-agnostic.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct SourceFileNode {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SourceFileNode>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub git_ignored: bool,
}

/// One directory of the project source browser, and whether it is all of it.
///
/// KT-605 — the listing keeps a safety bound on how many entries one answer
/// carries, and until now that bound was silent: past it the walk simply
/// stopped and the missing files were indistinguishable from files that did
/// not exist. That is the failure Romuald spent a morning on. A bound is
/// defensible; hiding that it was reached is not.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct SourceDirectoryListing {
    pub entries: Vec<SourceFileNode>,
    /// Some entries were left out. Reported when the walk reached its bound,
    /// which it may do on a directory holding exactly the limit — erring
    /// towards "there may be more" rather than towards silence.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct AiFileContent {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct AiSearchResult {
    pub path: String,
    pub match_count: u32,
}

// ─── Generic API response wrappers ────────────────────────────────────────

/// D11 (0.8.11) — machine-readable error category, so the frontend and the MCP
/// tools can branch on the KIND of failure instead of string-matching `error`.
/// Serialized as a stable snake_case string in `ApiResponse.error_code`.
/// Introduced incrementally: handlers opt in via `ApiResponse::err_coded`;
/// legacy `ApiResponse::err` leaves `error_code` unset (back-compatible).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ApiErrorCode {
    /// The requested resource does not exist (→ HTTP 404 semantics).
    NotFound,
    /// The request is malformed / fails a business rule (→ 400/422).
    Validation,
    /// The request conflicts with current state (→ 409).
    Conflict,
    /// An unexpected server-side failure (→ 500).
    Internal,
    /// A model the request assigns was just refused by its provider; the
    /// caller may confirm to keep it anyway.
    UnreachableModel,
    /// No audit starts without a briefing (KT-1192).
    BriefingRequired,
    /// The route returns a secret or destroys data and a strong confirmation is
    /// enrolled: the request must carry a valid code or grant (KT-1496).
    StrongConfirmationRequired,
    /// The call needs the strong confirmation and none is enrolled yet: the
    /// screen says to enrol an authenticator first (KT-2103).
    NotEnrolled,
    /// A raise of an access level needs the risk panel's confirmation
    /// (`acknowledged_risks`) (KT-2103).
    RaiseConfirmationRequired,
    /// A raise on a host whose vault protection is missing needs
    /// `acknowledged_vault_unprotected` (KT-2103).
    VaultUnprotectedAcknowledgementRequired,
    /// Too many wrong codes: the strong confirmation is locked for a while.
    ConfirmationLocked,
    /// An enrolment is waiting for its first code.
    EnrolmentPending,
    /// The access levels changed while a write was being confirmed: it would now
    /// raise an agent's access (KT-2103).
    AccessChanged,
    /// A batch delete is refused while a child's agent or command still runs:
    /// the screen names « Stop the batch » (KT-2209). A conflict (→ 409).
    BatchChildRunning,
    /// KT-2270 — the batch delete's other refusals, each a conflict (→ 409)
    /// whose `error_params` name the child. The batch changed during the checks.
    BatchChanged,
    /// A workflow run works in a child's worktree.
    BatchChildWorktreeInUse,
    /// A child's worktree holds work its removal would lose.
    BatchChildUnsavedWork,
    /// A child's worktree state cannot be read.
    BatchChildWorktreeUnreadable,
    /// An orphaned worker checkout of a child holds work.
    BatchChildOrphanCheckout,
    /// A child's worktree changed during the checks.
    BatchChildWorktreeChanged,
    /// A task execution of a child is unfinished or holds a checkout.
    BatchChildTaskExecution,
    /// A finished task checkout of a child cannot be released yet.
    BatchChildCheckoutHeld,
    /// An Isolated launch whose worktrees have no commit to start from (no git
    /// repository, no commit, an unknown base): the screen words it (KT-2270).
    IsolatedBaseUnresolved,
    /// KT-2339 — a SubWorkflow foreach in an enabled workflow that runs in no
    /// git worktree; `error_params.step` names the step.
    SubWorkflowForeachNeedsWorktree,
    /// The same foreach in a workflow with no project: no run of its own
    /// gets a worktree; `error_params.step` names the step.
    SubWorkflowForeachNeedsProject,
    /// A launch whose SubWorkflow step runs a disabled workflow;
    /// `error_params` name the `step` and the `child`.
    SubWorkflowChildDisabled,
    /// The row changed between the screen's read and its save (an agent's
    /// edit, an activation, a level's withdrawal): reload it (KT-2212).
    ChangedMeanwhile,
    /// An agent's install needs a program this host lacks; `error_params` name
    /// it (`program`, `url`) (KT-2332).
    AgentPrerequisiteMissing,
    /// The installer of an agent ran and failed; `error` is what it said (KT-2674).
    AgentInstallFailed,
    /// The first enrolment was sent without the Kronn admin secret (KT-2334).
    AdminSecretMissing,
    /// The admin secret sent is not the current one (KT-2334).
    AdminSecretWrong,
    /// Only a caller on this machine, or one with the operator token, may do
    /// this, or present a confirmation code for it (KT-2332).
    LocalOrTokenRequired,
    /// A launch whose agent is not installed or not enabled: nothing was
    /// created; `error_params.agents` names them (KT-2323).
    AgentsUnavailable,
    /// KT-1516 — a launch whose result could not be read back: its run may
    /// exist, so it was not retried; `error_params` name the `launch_id`.
    LaunchOutcomeUnknown,
    /// KT-2335 — a commit identity with one half only.
    CommitIdentityIncomplete,
    /// A commit name with `<`, `>`, a control character or over 200 characters.
    CommitNameInvalid,
    /// A commit e-mail that is not an address.
    CommitEmailInvalid,
    /// KT-2335 — an AI doc folder refused before the disk is read; `error_params`
    /// name the `folder` typed, and `max` the byte limit.
    DocsDirEmpty,
    DocsDirTooLong,
    DocsDirControl,
    DocsDirAbsolute,
    DocsDirParent,
    DocsDirInGit,
    DocsDirRoot,
    /// KT-2343 — an agent's new plugin description while the stored one is
    /// held back from it, too long to read masked.
    DescriptionTooLarge,
    /// KT-2343 — an agent's plugin description holding a mask marker (`***`)
    /// that is not the description it read: saved, the marker would replace
    /// the stored words.
    MaskedDescriptionEdited,
    /// KT-2343 — an agent's default header holding a mask marker (`***`)
    /// that is not the header it read masked: saved, the marker would
    /// replace the stored value.
    MaskedHeaderEdited,
    /// KT-2343 — a turn of the custom-API helper sent by a page loaded before
    /// the description was sent apart: the page must be reloaded.
    PageOutdated,
    /// KT-2343 — an agent's new plugin description while the stored one is
    /// held back from it (a config could not be decrypted).
    WithheldDescriptionEdited,
    /// KT-2340 — a project create refused before anything is written: no
    /// name, a name that gives no folder name, a folder that exists
    /// (`error_params.folder`), a parent folder missing (`folder`) or none
    /// configured, or a failure while creating it (`detail`).
    ProjectNameRequired,
    ProjectNameInvalid,
    ProjectFolderExists,
    ProjectParentMissing,
    ProjectNoParent,
    ProjectCreateFailed,
    /// KT-2377 — project registration, cloning and path changes. A known path travels as `folder`.
    ProjectPathParent,
    ProjectPathProtected,
    ProjectPathTaken,
    ProjectPathRequired,
    ProjectPathMissing,
    ProjectSaveFailed,
    ProjectMissing,
    ProjectReadFailed,
    ProjectCloneUrl,
    ProjectCloneName,
    ProjectCloneParent,
    ProjectCloneFailed,
    ProjectCloneSave,
    ProjectRemapUrl,
    ProjectRemapExists,
    /// KT-2340 — the agent a project create names cannot run it;
    /// `error_params.agent` is its label.
    BootstrapAgentCannotAudit,
    BootstrapAgentUnavailable,
    BootstrapAgentNotInstalled,
    BootstrapAgentDisabled,
    BootstrapAgentNoApiKey,
    BootstrapAgentNotSignedIn,
    /// KT-2355 — a plugin env name that is empty or holds `=` or a NUL byte, or
    /// a value that holds a NUL byte: nothing was stored.
    PluginEnvInvalid,
    /// KT-2377 — plugin settings. Launch argument limits carry `max` and `bytes`.
    PluginKeyMissing,
    PluginConfigMissing,
    PluginServerMissing,
    PluginProjectMissing,
    PluginInterfaceMissing,
    PluginLaunchChanged,
    PluginArgsLimit,
    PluginArgsMasked,
    PluginApiRequired,
    PluginApiName,
    PluginApiUrl,
    PluginApiInvalid,
    PluginPolicyInvalid,
    PluginReadFailed,
    PluginSaveFailed,
    PluginDeleteFailed,
    PluginCheckFailed,
    PluginScanFailed,
    PluginImportFailed,
    PluginContextMissing,
    PluginContextRead,
    PluginContextSave,
    /// KT-2370 — a contact add refused: what this user does next is worded by
    /// the interface. A bare invite code (an address, not a pairing code).
    ContactCodeBare,
    /// Not a pairing code, or an address no peer can be dialled at.
    ContactCodeInvalid,
    /// The code names a contact this side refused.
    ContactBlocked,
    /// P2P connections are off.
    ContactP2pOff,
    /// This instance has no invite code to give (exposure blocked, or a proxy
    /// with no public address).
    ContactInviteUnavailable,
    /// No Kronn answers at the code's address; `error_params.address` names it.
    ContactPeerUnreachable,
    /// The other Kronn refused the pairing.
    ContactPeerRefused,
    /// The local contact is absent, including after a confirmation prompt.
    ContactNotFound,
    /// The contact changed while the other Kronn was being asked.
    ContactNotStored,
    /// KT-2369 — a plain `kronn:` address on the network: only `kronns:`
    /// (TLS) is dialled between machines; `error_params.address` names it.
    ContactPlainAddress,
    /// KT-2369 — a join code of a room its host has not shared with this Kronn.
    RoomNotShared,
    /// KT-2369 — a message of a shared discussion older than 0.15.4: who wrote
    /// it cannot be told, so it is not edited.
    MessageOriginUnknown,
    DiscussionAssistant,
    DiscussionBatchDelete,
    DiscussionCreation,
    DiscussionDelete,
    DiscussionDirectives,
    DiscussionEmptyMessage,
    DiscussionEmptyNote,
    DiscussionFileCount,
    DiscussionFileDelete,
    DiscussionFileLink,
    DiscussionFileList,
    DiscussionFileMissing,
    DiscussionFilePending,
    DiscussionFileRead,
    DiscussionFileRequired,
    DiscussionFileSave,
    DiscussionKey,
    DiscussionMask,
    DiscussionMessageConflict,
    DiscussionMissing,
    DiscussionNoChange,
    DiscussionNoteMissing,
    DiscussionNoteSave,
    DiscussionQueue,
    DiscussionReadFailed,
    DiscussionRecovery,
    DiscussionReply,
    DiscussionResponseMissing,
    DiscussionRetry,
    DiscussionRevise,
    DiscussionSend,
    DiscussionShare,
    DiscussionSkill,
    DiscussionStop,
    DiscussionTargets,
    DiscussionTextLimit,
    DiscussionTitle,
    DiscussionUpdate,
    DiscussionVariablesUnavailable,
    DiscGitStatus,
    DiscGitWorkspace,
    DiscGitUnavailable,
    DiscGitPath,
    DiscGitDiff,
    DiscGitFiles,
    DiscGitMessage,
    DiscGitCommit,
    DiscGitBranch,
    DiscGitPush,
    DiscGitReview,
    DiscGitNotWorktree,
    DiscGitNoWorktree,
    DiscGitNoProject,
    DiscGitUnlock,
    DiscGitLocked,
    DiscGitNoBranch,
    DiscGitLock,
    DiscGitCheck,
    DiscGitStash,
    DiscGitCheckout,
    DiscGitRestoreState,
    DiscGitTestInactive,
    DiscGitRestore,
    DiscGitCommandEmpty,
    DiscGitAccess,
    DiscGitCommandRefused,
    DiscGitShutdown,
    DiscGitCommandFailed,
    DiscGitPullRequest,
    DiscGitTemplate,
    ConnectionRead,
    ConnectionCatalogReload,
    ConnectionCatalogSave,
    ConnectionList,
    ConnectionLocked,
    ConnectionSettings,
    ConnectionRemove,
    ConnectionKeyRemoval,
    PeerToken,
    PeerAgent,
    PeerSession,
    PeerConversation,
    PeerHeld,
    PeerRemoteOff,
    PeerJoin,
    PeerResumeToken,
    PeerExpected,
    PeerNextToken,
    PeerResume,
    PeerReturn,
    PeerLeaveFields,
    PeerLeave,
    PeerWait,
    PeerParticipants,
    PeerCreate,
    PeerContact,
    PeerLookup,
    PeerResolve,
    PeerShare,
    PeerFile,
    PeerModel,
    SetupDockerBind,
    SetupPublicOrigin,
    SetupProxyOrigin,
    SetupPlainHttp,
    SetupSave,
    SetupComplete,
    SetupKeyValue,
    SetupKeyMissing,
    SetupLocale,
    SetupContextMode,
    SetupCheckMode,
    SetupVoice,
    SetupAccess,
    SetupAccessUnchanged,
    SetupAccessSave,
    SetupSwitchOff,
    SetupLevelOff,
    SetupConcurrency,
    SetupConnectionTools,
    SetupTools,
    SetupColor,
    SetupCustomColor,
    SetupTiers,
    SetupThresholds,
    SetupOrigin,
    SetupTimezone,
    SetupHome,
    SetupImportKeys,
    SetupDatabase,
    SetupMemory,
    SetupBackupPath,
    SetupBackupFolder,
    SetupBackup,
    SetupCompact,
    SetupUpload,
    SetupMultipart,
    SetupArchive,
    SetupImport,
    SetupJson,
    SetupProxyReset,
    SetupReset,
    SetupResetFolder,
    SetupResetKeys,
    SetupResetConfig,
    SetupResetRestart,
    SetupDirectory,
    SetupKeyActive,
    SetupSetAside,
    SetupNewKey,
    SetupDeleteAside,
    SetupRecovery,
    SetupRestored,
    SetupRestore,
    SetupReencrypted,
    SetupReencrypt,
    SetupScheme,
    SetupOpen,
    SetupBrowse,
    SetupFallbackModel,
    SetupFallbackUnknown,
    SetupFallbackMode,
    SetupFallbackChain,
    SetupFallbackMedia,
    SetupFallbackAgent,
    SourceBind,
    SourceReply,
    SourceAuthor,
    SourceMentions,
    SourceSession,
    SourceLength,
    SourceLink,
    SourceConfirm,
    SourceTransferFields,
    SourceTransferLength,
    SourceTransfer,
    SourceStatus,
    SourceUnlink,
    SourceFind,
    SourceQuery,
    SourceSearch,
    SourceBindings,
    ProjectGitBlame,
    ProjectGitCommitDetail,
    ProjectGitBranches,
    ProjectGitOccupancy,
    ProjectGitTest,
    ProjectGitRunning,
    ProjectGitSwitch,
    ProjectGitBranchName,
    ProjectGitBranchCreate,
    ProjectGitSourcePath,
    ProjectList,
    ProjectScan,
    ProjectHiddenPath,
    ProjectProtectedDelete,
    ProjectRemoveFolder,
    ProjectRemove,
    ProjectRustRoots,
    ProjectHookLimit,
    ProjectWorktreeRoots,
    ProjectWarm,
    ProjectLinkedName,
    ProjectLinkedLocation,
    ProjectLinkedKind,
    ProjectLinkedMissing,
    ProjectLinkedLimit,
    ProjectLinkedBusy,
    ProjectLinkedCandidates,
    /// KT-2370 — a give-back before this side dialled the contact's address
    /// and the pairing held there.
    GiveBackUnproven,
    /// KT-2370 — nothing to give back to that contact.
    GiveBackNothing,
    /// KT-2410 — no chat with that contact yet, and it refuses the connection:
    /// re-pair it first; `error_params.contact` names it.
    ContactNeedsRepair,
    /// KT-2410 — no chat with that contact yet, and it is not accepted (a
    /// request, a pairing not confirmed, a refused contact);
    /// `error_params.contact` names it.
    ContactNotAccepted,
    /// KT-2332 — a stored run value not revealed: this Kronn's key is missing,
    /// the value is gone (expired, or its run deleted), or reading it failed
    /// (`error_params.detail`).
    SnapshotKeyUnavailable,
    VariableUnavailable,
    VariableRevealFailed,
    /// KT-2332 — a Quick Exec block lifted already (from another tab).
    QuickExecBlockAlreadyLifted,
    /// KT-2377 — the workflow wizard. Upper limits carry the maximum in `max`.
    WorkflowSaveNameLong,
    WorkflowSaveTooManySteps,
    WorkflowSaveStepsEmpty,
    WorkflowSaveTimeout,
    WorkflowSaveCalls,
    WorkflowSaveRevisits,
    WorkflowSaveKeepHours,
    WorkflowSaveKeepDays,
    WorkflowSaveVariables,
    WorkflowSaveTrigger,
    WorkflowSaveReferences,
    WorkflowScriptLimit,
    WorkflowScriptCheck,
    WorkflowStepSchema,
    WorkflowReadFailed,
    WorkflowEnableHuman,
    WorkflowEnableFailed,
    WorkflowShadowPromotion,
    WorkflowShadowRead,
    WorkflowProjectScope,
    WorkflowResources,
    WorkflowBindings,
    WorkflowBrowserHuman,
    WorkflowShadowHuman,
    WorkflowShadows,
    WorkflowConnections,
    WorkflowArtifactPath,
    WorkflowRecoveryStep,
    WorkflowAllowlist,
    WorkflowCommand,
    WorkflowQuickExec,
    WorkflowJsonData,
    WorkflowConcurrency,
    WorkflowForeach,
    WorkflowBaseRef,
    WorkflowChildVariables,
    WorkflowChildGraph,
    WorkflowScriptPin,
    WorkflowChildTarget,
    WorkflowSaveFailed,
    WorkflowDecisionScope,
    WorkflowDecisionRead,
    WorkflowStepPatch,
    WorkflowRetentionHuman,
    WorkflowDeleteBlocked,
    WorkflowDeleteFailed,
    WorkflowImportRead,
    WorkflowImportFailed,
    WorkflowRunRead,
    WorkflowRunCancel,
    WorkflowQuotaSwitch,
    WorkflowBatchRetry,
    WorkflowBatchDelete,
    WorkflowBatchStop,
    WorkflowMaskFailed,
    WorkflowRunDelete,
    /// KT-2377 — the workflow import preview and confirmation. Version carries
    /// `max`. Rejected prompts, commands and parent workflows carry `name`.
    WorkflowImportFile,
    WorkflowImportVersion,
    WorkflowImportArtifact,
    WorkflowImportOrigin,
    WorkflowImportCopy,
    WorkflowImportConnection,
    WorkflowImportSkills,
    WorkflowImportBindings,
    WorkflowImportSettings,
    WorkflowImportPrompt,
    WorkflowImportExec,
    WorkflowImportReferences,
    WorkflowImportExecReference,
    WorkflowImportChild,
    WorkflowImportSkillWrite,
    WorkflowImportBindingWrite,
    /// KT-2377 — creating or removing a test worktree for a run’s saved branch.
    TestWorktreeBranch,
    TestWorktreeProject,
    TestWorktreeParent,
    TestWorktreeCreate,
    TestWorktreeCleanup,
    /// KT-2672 — the run has a single checkout. A mismatch carries its actual
    /// `head` and `path`. An unverified directory is never offered for cleanup.
    TestWorktreeMismatch,
    TestWorktreeUnverified,
    /// KT-2377 — the profile, directive and skill editors. A long description carries `max`.
    InstructionMissing,
    InstructionBuiltin,
    InstructionSaveFailed,
    InstructionReloadFailed,
    InstructionPersonaFailed,
    InstructionSkillNameRequired,
    InstructionSkillNameInvalid,
    InstructionSkillDescriptionTooLong,
    InstructionProjectMissing,
    InstructionProjectReadFailed,
    InstructionToolsHumanOnly,
    InstructionSkillOriginFailed,
    InstructionWorkflowsFailed,
    InstructionDeleteFailed,
    InstructionHistoryFailed,
    InstructionRestoreFailed,
    InstructionUnlinkFailed,
    /// KT-2377 — validation and storage failures in the two quick editors.
    QuickNameInvalid,
    QuickPromptEmpty,
    QuickBatchSize,
    QuickCompareSize,
    QuickBatchName,
    QuickComparePrompt,
    QuickBatchProject,
    QuickBatchWorkspace,
    QuickLaunchApproval,
    QuickLaunchKey,
    QuickLaunchVariables,
    QuickLaunchFailed,
    QuickIsolatedCheck,
    QuickVariablesInvalid,
    QuickSkillsInvalid,
    QuickDirectivesInvalid,
    QuickModelInvalid,
    QuickConnectionInvalid,
    QuickSaveFailed,
    QuickMissing,
    QuickReadFailed,
    QuickDeleteFailed,
    QuickCurrentVersion,
    QuickImportInvalid,
    QuickExecCommandInvalid,
    QuickExecArgsInvalid,
    QuickExecTimeoutInvalid,
    QuickExecUnsafe,
    QuickExecProject,
    QuickExecApproval,
    QuickExecLoadFailed,
    QuickExecRunFailed,
    QuickExecVariablesFailed,
    QuickExecHumanOnly,
    QuickExecDecisionFailed,
    QuickExecChanged,
    QuickExecStale,
    QuickExecNotWaiting,
    QuickExecBatchEmpty,
    QuickExecBatchSize,
    QuickExecBatchDuplicate,
    /// KT-2329 — an export's `keep` list names something other than a
    /// Notify URL of the export.
    ExportKeepUnknown,
    /// KT-2329 — a Notify URL to keep changed since the export offered it
    /// (steps reordered or edited meanwhile).
    ExportKeepChanged,
    /// KT-2329 — a bridge caller asked an export to keep a Notify URL: only
    /// the user chooses that, in the export dialog (→ 403).
    ExportKeepForbidden,
    /// KT-2152 — two steps of a workflow share the name of a line the review
    /// shows, so which one was shown cannot be told; `error_params` name the
    /// `workflow` and the `step`.
    ApprovalStepAmbiguous,
    /// KT-2152 — a step the review would approve also runs a script waiting
    /// for its own approval, which only the workflow editor gives;
    /// `error_params` name the `workflow` and the `step`.
    ApprovalNeedsEditor,
    /// KT-1708 — `/resume` on an `Escalated` execution that parks no
    /// undelivered worker; `error_params.next_tool` names the call that works
    /// (`task_exec_reassign`, or `task_exec_cancel` when a checkpoint must be
    /// repaired first) and `recovery_action` the escalation's decision.
    ExecutionEscalated,
    /// KT-1485 — an attempt while the card Kronn posted for the same
    /// environment refusal twice on one candidate waits for its human;
    /// `error_params.key` names the card.
    EnvironmentArbitrationPending,
    /// KT-2377 — Gate decisions and manual resumes. A stale decision names the expected `gate`.
    RunGateNotWaiting,
    RunGateChanged,
    RunGateComment,
    RunGateDecision,
    RunGatePreStart,
    RunGateDecided,
    RunGateBusy,
    RunResumeDisabled,
    RunResumeFailed,
    /// KT-2088 — a Failed run resumed from its failed step, refused: a
    /// sub-workflow child (`error_params.parent_run_id` names the run to
    /// resume), a batch (`/retry`), a terminal stop, an owner's rejection, a
    /// compensation that ran, nothing kept to resume, a worktree gone
    /// (`error_params.path`), a pinned definition gone, or a step that may
    /// already have had its effect (`error_params.step`, `step_type`).
    RunResumeChild,
    RunResumeBatch,
    RunResumeTerminalStop,
    RunResumeOwnerStop,
    RunResumeCompensated,
    RunResumeNotResumable,
    RunResumeWorktreeGone,
    /// Another run holds the workflow's concurrency limit
    /// (`error_params.running`, `max`).
    RunResumeLimitReached,
    RunResumeDefinitionGone,
    RunResumeUncertainEffect,
    /// The run failed again since the resume request read it.
    RunResumeStale,
    /// A confirmation of a failed step's effect that names no failure.
    RunResumeOccurrenceRequired,
    /// KT-2088 — replaying a step whose external effect may already have
    /// happened is confirmed by a human only: an agent's resume asked it.
    RunResumeHumanConfirmationRequired,
    /// KT-2088 — what a resume would run again cannot be told
    /// (`error_params.step`): refused whatever the consent.
    RunResumeUnknownReplay,
    /// KT-2088 — a run relaunched from its start, refused: not failed,
    /// cancelled or stopped by a guard, a sub-workflow or batch run, already
    /// relaunched by a run still going (`run_id`), steps that may already have
    /// had their effect (`steps`), values no longer kept (`names`), secret
    /// values an agent may not carry over (`names`), or a human's view.
    RunRelaunchState,
    RunRelaunchChild,
    RunRelaunchAlready,
    RunRelaunchEffects,
    RunRelaunchValuesGone,
    RunRelaunchSecrets,
    RunRelaunchHumanOnly,
}

impl ApiErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApiErrorCode::NotFound => "not_found",
            ApiErrorCode::Validation => "validation",
            ApiErrorCode::Conflict => "conflict",
            ApiErrorCode::Internal => "internal",
            ApiErrorCode::UnreachableModel => "unreachable_model",
            ApiErrorCode::BriefingRequired => "briefing_required",
            ApiErrorCode::StrongConfirmationRequired => "strong_confirmation_required",
            ApiErrorCode::NotEnrolled => "not_enrolled",
            ApiErrorCode::RaiseConfirmationRequired => "raise_confirmation_required",
            ApiErrorCode::VaultUnprotectedAcknowledgementRequired => {
                "vault_unprotected_acknowledgement_required"
            }
            ApiErrorCode::ConfirmationLocked => "confirmation_locked",
            ApiErrorCode::EnrolmentPending => "enrolment_pending",
            ApiErrorCode::AccessChanged => "access_changed",
            ApiErrorCode::BatchChildRunning => "batch_child_running",
            ApiErrorCode::BatchChanged => "batch_changed",
            ApiErrorCode::BatchChildWorktreeInUse => "batch_child_worktree_in_use",
            ApiErrorCode::BatchChildUnsavedWork => "batch_child_unsaved_work",
            ApiErrorCode::BatchChildWorktreeUnreadable => "batch_child_worktree_unreadable",
            ApiErrorCode::BatchChildOrphanCheckout => "batch_child_orphan_checkout",
            ApiErrorCode::BatchChildWorktreeChanged => "batch_child_worktree_changed",
            ApiErrorCode::BatchChildTaskExecution => "batch_child_task_execution",
            ApiErrorCode::BatchChildCheckoutHeld => "batch_child_checkout_held",
            ApiErrorCode::IsolatedBaseUnresolved => "isolated_base_unresolved",
            ApiErrorCode::SubWorkflowForeachNeedsWorktree => "sub_workflow_foreach_needs_worktree",
            ApiErrorCode::SubWorkflowForeachNeedsProject => "sub_workflow_foreach_needs_project",
            ApiErrorCode::SubWorkflowChildDisabled => "sub_workflow_child_disabled",
            ApiErrorCode::ChangedMeanwhile => "changed_meanwhile",
            ApiErrorCode::AgentPrerequisiteMissing => "agent_prerequisite_missing",
            ApiErrorCode::AgentInstallFailed => "agent_install_failed",
            ApiErrorCode::AdminSecretMissing => "admin_secret_missing",
            ApiErrorCode::AdminSecretWrong => "admin_secret_wrong",
            ApiErrorCode::LocalOrTokenRequired => "local_or_token_required",
            ApiErrorCode::AgentsUnavailable => "agents_unavailable",
            ApiErrorCode::LaunchOutcomeUnknown => "launch_outcome_unknown",
            ApiErrorCode::CommitIdentityIncomplete => "commit_identity_incomplete",
            ApiErrorCode::CommitNameInvalid => "commit_name_invalid",
            ApiErrorCode::CommitEmailInvalid => "commit_email_invalid",
            ApiErrorCode::DocsDirEmpty => "docs_dir_empty",
            ApiErrorCode::DocsDirTooLong => "docs_dir_too_long",
            ApiErrorCode::DocsDirControl => "docs_dir_control",
            ApiErrorCode::DocsDirAbsolute => "docs_dir_absolute",
            ApiErrorCode::DocsDirParent => "docs_dir_parent",
            ApiErrorCode::DocsDirInGit => "docs_dir_in_git",
            ApiErrorCode::DocsDirRoot => "docs_dir_root",
            ApiErrorCode::DescriptionTooLarge => "description_too_large",
            ApiErrorCode::MaskedDescriptionEdited => "masked_description_edited",
            ApiErrorCode::MaskedHeaderEdited => "masked_header_edited",
            ApiErrorCode::PageOutdated => "page_outdated",
            ApiErrorCode::WithheldDescriptionEdited => "withheld_description_edited",
            ApiErrorCode::ProjectNameRequired => "project_name_required",
            ApiErrorCode::ProjectNameInvalid => "project_name_invalid",
            ApiErrorCode::ProjectFolderExists => "project_folder_exists",
            ApiErrorCode::ProjectParentMissing => "project_parent_missing",
            ApiErrorCode::ProjectNoParent => "project_no_parent",
            ApiErrorCode::ProjectCreateFailed => "project_create_failed",
            ApiErrorCode::ProjectPathParent => "project_path_parent",
            ApiErrorCode::ProjectPathProtected => "project_path_protected",
            ApiErrorCode::ProjectPathTaken => "project_path_taken",
            ApiErrorCode::ProjectPathRequired => "project_path_required",
            ApiErrorCode::ProjectPathMissing => "project_path_missing",
            ApiErrorCode::ProjectSaveFailed => "project_save_failed",
            ApiErrorCode::ProjectMissing => "project_missing",
            ApiErrorCode::ProjectReadFailed => "project_read_failed",
            ApiErrorCode::ProjectCloneUrl => "project_clone_url",
            ApiErrorCode::ProjectCloneName => "project_clone_name",
            ApiErrorCode::ProjectCloneParent => "project_clone_parent",
            ApiErrorCode::ProjectCloneFailed => "project_clone_failed",
            ApiErrorCode::ProjectCloneSave => "project_clone_save",
            ApiErrorCode::ProjectRemapUrl => "project_remap_url",
            ApiErrorCode::ProjectRemapExists => "project_remap_exists",
            ApiErrorCode::BootstrapAgentCannotAudit => "bootstrap_agent_cannot_audit",
            ApiErrorCode::BootstrapAgentUnavailable => "bootstrap_agent_unavailable",
            ApiErrorCode::BootstrapAgentNotInstalled => "bootstrap_agent_not_installed",
            ApiErrorCode::BootstrapAgentDisabled => "bootstrap_agent_disabled",
            ApiErrorCode::BootstrapAgentNoApiKey => "bootstrap_agent_no_api_key",
            ApiErrorCode::BootstrapAgentNotSignedIn => "bootstrap_agent_not_signed_in",
            ApiErrorCode::PluginEnvInvalid => "plugin_env_invalid",
            ApiErrorCode::PluginKeyMissing => "plugin_key_missing",
            ApiErrorCode::PluginConfigMissing => "plugin_config_missing",
            ApiErrorCode::PluginServerMissing => "plugin_server_missing",
            ApiErrorCode::PluginProjectMissing => "plugin_project_missing",
            ApiErrorCode::PluginInterfaceMissing => "plugin_interface_missing",
            ApiErrorCode::PluginLaunchChanged => "plugin_launch_changed",
            ApiErrorCode::PluginArgsLimit => "plugin_args_limit",
            ApiErrorCode::PluginArgsMasked => "plugin_args_masked",
            ApiErrorCode::PluginApiRequired => "plugin_api_required",
            ApiErrorCode::PluginApiName => "plugin_api_name",
            ApiErrorCode::PluginApiUrl => "plugin_api_url",
            ApiErrorCode::PluginApiInvalid => "plugin_api_invalid",
            ApiErrorCode::PluginPolicyInvalid => "plugin_policy_invalid",
            ApiErrorCode::PluginReadFailed => "plugin_read_failed",
            ApiErrorCode::PluginSaveFailed => "plugin_save_failed",
            ApiErrorCode::PluginDeleteFailed => "plugin_delete_failed",
            ApiErrorCode::PluginCheckFailed => "plugin_check_failed",
            ApiErrorCode::PluginScanFailed => "plugin_scan_failed",
            ApiErrorCode::PluginImportFailed => "plugin_import_failed",
            ApiErrorCode::PluginContextMissing => "plugin_context_missing",
            ApiErrorCode::PluginContextRead => "plugin_context_read",
            ApiErrorCode::PluginContextSave => "plugin_context_save",
            ApiErrorCode::ContactCodeBare => "contact_code_bare",
            ApiErrorCode::ContactCodeInvalid => "contact_code_invalid",
            ApiErrorCode::ContactBlocked => "contact_blocked",
            ApiErrorCode::ContactP2pOff => "contact_p2p_off",
            ApiErrorCode::ContactInviteUnavailable => "contact_invite_unavailable",
            ApiErrorCode::ContactPeerUnreachable => "contact_peer_unreachable",
            ApiErrorCode::ContactPeerRefused => "contact_peer_refused",
            ApiErrorCode::ContactNotFound => "contact_not_found",
            ApiErrorCode::ContactNotStored => "contact_not_stored",
            ApiErrorCode::ContactPlainAddress => "contact_plain_address",
            ApiErrorCode::RoomNotShared => "room_not_shared",
            ApiErrorCode::MessageOriginUnknown => "message_origin_unknown",
            ApiErrorCode::DiscussionAssistant => "discussion_assistant",
            ApiErrorCode::DiscussionBatchDelete => "discussion_batch_delete",
            ApiErrorCode::DiscussionCreation => "discussion_creation",
            ApiErrorCode::DiscussionDelete => "discussion_delete",
            ApiErrorCode::DiscussionDirectives => "discussion_directives",
            ApiErrorCode::DiscussionEmptyMessage => "discussion_empty_message",
            ApiErrorCode::DiscussionEmptyNote => "discussion_empty_note",
            ApiErrorCode::DiscussionFileCount => "discussion_file_count",
            ApiErrorCode::DiscussionFileDelete => "discussion_file_delete",
            ApiErrorCode::DiscussionFileLink => "discussion_file_link",
            ApiErrorCode::DiscussionFileList => "discussion_file_list",
            ApiErrorCode::DiscussionFileMissing => "discussion_file_missing",
            ApiErrorCode::DiscussionFilePending => "discussion_file_pending",
            ApiErrorCode::DiscussionFileRead => "discussion_file_read",
            ApiErrorCode::DiscussionFileRequired => "discussion_file_required",
            ApiErrorCode::DiscussionFileSave => "discussion_file_save",
            ApiErrorCode::DiscussionKey => "discussion_key",
            ApiErrorCode::DiscussionMask => "discussion_mask",
            ApiErrorCode::DiscussionMessageConflict => "discussion_message_conflict",
            ApiErrorCode::DiscussionMissing => "discussion_missing",
            ApiErrorCode::DiscussionNoChange => "discussion_no_change",
            ApiErrorCode::DiscussionNoteMissing => "discussion_note_missing",
            ApiErrorCode::DiscussionNoteSave => "discussion_note_save",
            ApiErrorCode::DiscussionQueue => "discussion_queue",
            ApiErrorCode::DiscussionReadFailed => "discussion_read_failed",
            ApiErrorCode::DiscussionRecovery => "discussion_recovery",
            ApiErrorCode::DiscussionReply => "discussion_reply",
            ApiErrorCode::DiscussionResponseMissing => "discussion_response_missing",
            ApiErrorCode::DiscussionRetry => "discussion_retry",
            ApiErrorCode::DiscussionRevise => "discussion_revise",
            ApiErrorCode::DiscussionSend => "discussion_send",
            ApiErrorCode::DiscussionShare => "discussion_share",
            ApiErrorCode::DiscussionSkill => "discussion_skill",
            ApiErrorCode::DiscussionStop => "discussion_stop",
            ApiErrorCode::DiscussionTargets => "discussion_targets",
            ApiErrorCode::DiscussionTextLimit => "discussion_text_limit",
            ApiErrorCode::DiscussionTitle => "discussion_title",
            ApiErrorCode::DiscussionUpdate => "discussion_update",
            ApiErrorCode::DiscussionVariablesUnavailable => "discussion_variables_unavailable",
            ApiErrorCode::DiscGitStatus => "disc_git_status",
            ApiErrorCode::DiscGitWorkspace => "disc_git_workspace",
            ApiErrorCode::DiscGitUnavailable => "disc_git_unavailable",
            ApiErrorCode::DiscGitPath => "disc_git_path",
            ApiErrorCode::DiscGitDiff => "disc_git_diff",
            ApiErrorCode::DiscGitFiles => "disc_git_files",
            ApiErrorCode::DiscGitMessage => "disc_git_message",
            ApiErrorCode::DiscGitCommit => "disc_git_commit",
            ApiErrorCode::DiscGitBranch => "disc_git_branch",
            ApiErrorCode::DiscGitPush => "disc_git_push",
            ApiErrorCode::DiscGitReview => "disc_git_review",
            ApiErrorCode::DiscGitNotWorktree => "disc_git_not_worktree",
            ApiErrorCode::DiscGitNoWorktree => "disc_git_no_worktree",
            ApiErrorCode::DiscGitNoProject => "disc_git_no_project",
            ApiErrorCode::DiscGitUnlock => "disc_git_unlock",
            ApiErrorCode::DiscGitLocked => "disc_git_locked",
            ApiErrorCode::DiscGitNoBranch => "disc_git_no_branch",
            ApiErrorCode::DiscGitLock => "disc_git_lock",
            ApiErrorCode::DiscGitCheck => "disc_git_check",
            ApiErrorCode::DiscGitStash => "disc_git_stash",
            ApiErrorCode::DiscGitCheckout => "disc_git_checkout",
            ApiErrorCode::DiscGitRestoreState => "disc_git_restore_state",
            ApiErrorCode::DiscGitTestInactive => "disc_git_test_inactive",
            ApiErrorCode::DiscGitRestore => "disc_git_restore",
            ApiErrorCode::DiscGitCommandEmpty => "disc_git_command_empty",
            ApiErrorCode::DiscGitAccess => "disc_git_access",
            ApiErrorCode::DiscGitCommandRefused => "disc_git_command_refused",
            ApiErrorCode::DiscGitShutdown => "disc_git_shutdown",
            ApiErrorCode::DiscGitCommandFailed => "disc_git_command_failed",
            ApiErrorCode::DiscGitPullRequest => "disc_git_pull_request",
            ApiErrorCode::DiscGitTemplate => "disc_git_template",
            ApiErrorCode::ConnectionRead => "connection_read",
            ApiErrorCode::ConnectionCatalogReload => "connection_catalog_reload",
            ApiErrorCode::ConnectionCatalogSave => "connection_catalog_save",
            ApiErrorCode::ConnectionList => "connection_list",
            ApiErrorCode::ConnectionLocked => "connection_locked",
            ApiErrorCode::ConnectionSettings => "connection_settings",
            ApiErrorCode::ConnectionRemove => "connection_remove",
            ApiErrorCode::ConnectionKeyRemoval => "connection_key_removal",
            ApiErrorCode::PeerToken => "peer_token",
            ApiErrorCode::PeerAgent => "peer_agent",
            ApiErrorCode::PeerSession => "peer_session",
            ApiErrorCode::PeerConversation => "peer_conversation",
            ApiErrorCode::PeerHeld => "peer_held",
            ApiErrorCode::PeerRemoteOff => "peer_remote_off",
            ApiErrorCode::PeerJoin => "peer_join",
            ApiErrorCode::PeerResumeToken => "peer_resume_token",
            ApiErrorCode::PeerExpected => "peer_expected",
            ApiErrorCode::PeerNextToken => "peer_next_token",
            ApiErrorCode::PeerResume => "peer_resume",
            ApiErrorCode::PeerReturn => "peer_return",
            ApiErrorCode::PeerLeaveFields => "peer_leave_fields",
            ApiErrorCode::PeerLeave => "peer_leave",
            ApiErrorCode::PeerWait => "peer_wait",
            ApiErrorCode::PeerParticipants => "peer_participants",
            ApiErrorCode::PeerCreate => "peer_create",
            ApiErrorCode::PeerContact => "peer_contact",
            ApiErrorCode::PeerLookup => "peer_lookup",
            ApiErrorCode::PeerResolve => "peer_resolve",
            ApiErrorCode::PeerShare => "peer_share",
            ApiErrorCode::PeerFile => "peer_file",
            ApiErrorCode::PeerModel => "peer_model",
            ApiErrorCode::SetupDockerBind => "setup_docker_bind",
            ApiErrorCode::SetupPublicOrigin => "setup_public_origin",
            ApiErrorCode::SetupProxyOrigin => "setup_proxy_origin",
            ApiErrorCode::SetupPlainHttp => "setup_plain_http",
            ApiErrorCode::SetupSave => "setup_save",
            ApiErrorCode::SetupComplete => "setup_complete",
            ApiErrorCode::SetupKeyValue => "setup_key_value",
            ApiErrorCode::SetupKeyMissing => "setup_key_missing",
            ApiErrorCode::SetupLocale => "setup_locale",
            ApiErrorCode::SetupContextMode => "setup_context_mode",
            ApiErrorCode::SetupCheckMode => "setup_check_mode",
            ApiErrorCode::SetupVoice => "setup_voice",
            ApiErrorCode::SetupAccess => "setup_access",
            ApiErrorCode::SetupAccessUnchanged => "setup_access_unchanged",
            ApiErrorCode::SetupAccessSave => "setup_access_save",
            ApiErrorCode::SetupSwitchOff => "setup_switch_off",
            ApiErrorCode::SetupLevelOff => "setup_level_off",
            ApiErrorCode::SetupConcurrency => "setup_concurrency",
            ApiErrorCode::SetupConnectionTools => "setup_connection_tools",
            ApiErrorCode::SetupTools => "setup_tools",
            ApiErrorCode::SetupColor => "setup_color",
            ApiErrorCode::SetupCustomColor => "setup_custom_color",
            ApiErrorCode::SetupTiers => "setup_tiers",
            ApiErrorCode::SetupThresholds => "setup_thresholds",
            ApiErrorCode::SetupOrigin => "setup_origin",
            ApiErrorCode::SetupTimezone => "setup_timezone",
            ApiErrorCode::SetupHome => "setup_home",
            ApiErrorCode::SetupImportKeys => "setup_import_keys",
            ApiErrorCode::SetupDatabase => "setup_database",
            ApiErrorCode::SetupMemory => "setup_memory",
            ApiErrorCode::SetupBackupPath => "setup_backup_path",
            ApiErrorCode::SetupBackupFolder => "setup_backup_folder",
            ApiErrorCode::SetupBackup => "setup_backup",
            ApiErrorCode::SetupCompact => "setup_compact",
            ApiErrorCode::SetupUpload => "setup_upload",
            ApiErrorCode::SetupMultipart => "setup_multipart",
            ApiErrorCode::SetupArchive => "setup_archive",
            ApiErrorCode::SetupImport => "setup_import",
            ApiErrorCode::SetupJson => "setup_json",
            ApiErrorCode::SetupProxyReset => "setup_proxy_reset",
            ApiErrorCode::SetupReset => "setup_reset",
            ApiErrorCode::SetupResetFolder => "setup_reset_folder",
            ApiErrorCode::SetupResetKeys => "setup_reset_keys",
            ApiErrorCode::SetupResetConfig => "setup_reset_config",
            ApiErrorCode::SetupResetRestart => "setup_reset_restart",
            ApiErrorCode::SetupDirectory => "setup_directory",
            ApiErrorCode::SetupKeyActive => "setup_key_active",
            ApiErrorCode::SetupSetAside => "setup_set_aside",
            ApiErrorCode::SetupNewKey => "setup_new_key",
            ApiErrorCode::SetupDeleteAside => "setup_delete_aside",
            ApiErrorCode::SetupRecovery => "setup_recovery",
            ApiErrorCode::SetupRestored => "setup_restored",
            ApiErrorCode::SetupRestore => "setup_restore",
            ApiErrorCode::SetupReencrypted => "setup_reencrypted",
            ApiErrorCode::SetupReencrypt => "setup_reencrypt",
            ApiErrorCode::SetupScheme => "setup_scheme",
            ApiErrorCode::SetupOpen => "setup_open",
            ApiErrorCode::SetupBrowse => "setup_browse",
            ApiErrorCode::SetupFallbackModel => "setup_fallback_model",
            ApiErrorCode::SetupFallbackUnknown => "setup_fallback_unknown",
            ApiErrorCode::SetupFallbackMode => "setup_fallback_mode",
            ApiErrorCode::SetupFallbackChain => "setup_fallback_chain",
            ApiErrorCode::SetupFallbackMedia => "setup_fallback_media",
            ApiErrorCode::SetupFallbackAgent => "setup_fallback_agent",
            ApiErrorCode::SourceBind => "source_bind",
            ApiErrorCode::SourceReply => "source_reply",
            ApiErrorCode::SourceAuthor => "source_author",
            ApiErrorCode::SourceMentions => "source_mentions",
            ApiErrorCode::SourceSession => "source_session",
            ApiErrorCode::SourceLength => "source_length",
            ApiErrorCode::SourceLink => "source_link",
            ApiErrorCode::SourceConfirm => "source_confirm",
            ApiErrorCode::SourceTransferFields => "source_transfer_fields",
            ApiErrorCode::SourceTransferLength => "source_transfer_length",
            ApiErrorCode::SourceTransfer => "source_transfer",
            ApiErrorCode::SourceStatus => "source_status",
            ApiErrorCode::SourceUnlink => "source_unlink",
            ApiErrorCode::SourceFind => "source_find",
            ApiErrorCode::SourceQuery => "source_query",
            ApiErrorCode::SourceSearch => "source_search",
            ApiErrorCode::SourceBindings => "source_bindings",
            ApiErrorCode::ProjectGitBlame => "project_git_blame",
            ApiErrorCode::ProjectGitCommitDetail => "project_git_commit_detail",
            ApiErrorCode::ProjectGitBranches => "project_git_branches",
            ApiErrorCode::ProjectGitOccupancy => "project_git_occupancy",
            ApiErrorCode::ProjectGitTest => "project_git_test",
            ApiErrorCode::ProjectGitRunning => "project_git_running",
            ApiErrorCode::ProjectGitSwitch => "project_git_switch",
            ApiErrorCode::ProjectGitBranchName => "project_git_branch_name",
            ApiErrorCode::ProjectGitBranchCreate => "project_git_branch_create",
            ApiErrorCode::ProjectGitSourcePath => "project_git_source_path",
            ApiErrorCode::ProjectList => "project_list",
            ApiErrorCode::ProjectScan => "project_scan",
            ApiErrorCode::ProjectHiddenPath => "project_hidden_path",
            ApiErrorCode::ProjectProtectedDelete => "project_protected_delete",
            ApiErrorCode::ProjectRemoveFolder => "project_remove_folder",
            ApiErrorCode::ProjectRemove => "project_remove",
            ApiErrorCode::ProjectRustRoots => "project_rust_roots",
            ApiErrorCode::ProjectHookLimit => "project_hook_limit",
            ApiErrorCode::ProjectWorktreeRoots => "project_worktree_roots",
            ApiErrorCode::ProjectWarm => "project_warm",
            ApiErrorCode::ProjectLinkedName => "project_linked_name",
            ApiErrorCode::ProjectLinkedLocation => "project_linked_location",
            ApiErrorCode::ProjectLinkedKind => "project_linked_kind",
            ApiErrorCode::ProjectLinkedMissing => "project_linked_missing",
            ApiErrorCode::ProjectLinkedLimit => "project_linked_limit",
            ApiErrorCode::ProjectLinkedBusy => "project_linked_busy",
            ApiErrorCode::ProjectLinkedCandidates => "project_linked_candidates",
            ApiErrorCode::GiveBackUnproven => "give_back_unproven",
            ApiErrorCode::GiveBackNothing => "give_back_nothing",
            ApiErrorCode::ContactNeedsRepair => "contact_needs_repair",
            ApiErrorCode::ContactNotAccepted => "contact_not_accepted",
            ApiErrorCode::SnapshotKeyUnavailable => "snapshot_key_unavailable",
            ApiErrorCode::VariableUnavailable => "variable_unavailable",
            ApiErrorCode::VariableRevealFailed => "variable_reveal_failed",
            ApiErrorCode::QuickExecBlockAlreadyLifted => "quick_exec_block_already_lifted",
            ApiErrorCode::WorkflowSaveNameLong => "workflow_save_name_long",
            ApiErrorCode::WorkflowSaveTooManySteps => "workflow_save_too_many_steps",
            ApiErrorCode::WorkflowSaveStepsEmpty => "workflow_save_steps_empty",
            ApiErrorCode::WorkflowSaveTimeout => "workflow_save_timeout",
            ApiErrorCode::WorkflowSaveCalls => "workflow_save_calls",
            ApiErrorCode::WorkflowSaveRevisits => "workflow_save_revisits",
            ApiErrorCode::WorkflowSaveKeepHours => "workflow_save_keep_hours",
            ApiErrorCode::WorkflowSaveKeepDays => "workflow_save_keep_days",
            ApiErrorCode::WorkflowSaveVariables => "workflow_save_variables",
            ApiErrorCode::WorkflowSaveTrigger => "workflow_save_trigger",
            ApiErrorCode::WorkflowSaveReferences => "workflow_save_references",
            ApiErrorCode::WorkflowScriptLimit => "workflow_script_limit",
            ApiErrorCode::WorkflowScriptCheck => "workflow_script_check",
            ApiErrorCode::WorkflowStepSchema => "workflow_step_schema",
            ApiErrorCode::WorkflowReadFailed => "workflow_read_failed",
            ApiErrorCode::WorkflowEnableHuman => "workflow_enable_human",
            ApiErrorCode::WorkflowEnableFailed => "workflow_enable_failed",
            ApiErrorCode::WorkflowShadowPromotion => "workflow_shadow_promotion",
            ApiErrorCode::WorkflowShadowRead => "workflow_shadow_read",
            ApiErrorCode::WorkflowProjectScope => "workflow_project_scope",
            ApiErrorCode::WorkflowResources => "workflow_resources",
            ApiErrorCode::WorkflowBindings => "workflow_bindings",
            ApiErrorCode::WorkflowBrowserHuman => "workflow_browser_human",
            ApiErrorCode::WorkflowShadowHuman => "workflow_shadow_human",
            ApiErrorCode::WorkflowShadows => "workflow_shadows",
            ApiErrorCode::WorkflowConnections => "workflow_connections",
            ApiErrorCode::WorkflowArtifactPath => "workflow_artifact_path",
            ApiErrorCode::WorkflowRecoveryStep => "workflow_recovery_step",
            ApiErrorCode::WorkflowAllowlist => "workflow_allowlist",
            ApiErrorCode::WorkflowCommand => "workflow_command",
            ApiErrorCode::WorkflowQuickExec => "workflow_quick_exec",
            ApiErrorCode::WorkflowJsonData => "workflow_json_data",
            ApiErrorCode::WorkflowConcurrency => "workflow_concurrency",
            ApiErrorCode::WorkflowForeach => "workflow_foreach",
            ApiErrorCode::WorkflowBaseRef => "workflow_base_ref",
            ApiErrorCode::WorkflowChildVariables => "workflow_child_variables",
            ApiErrorCode::WorkflowChildGraph => "workflow_child_graph",
            ApiErrorCode::WorkflowScriptPin => "workflow_script_pin",
            ApiErrorCode::WorkflowChildTarget => "workflow_child_target",
            ApiErrorCode::WorkflowSaveFailed => "workflow_save_failed",
            ApiErrorCode::WorkflowDecisionScope => "workflow_decision_scope",
            ApiErrorCode::WorkflowDecisionRead => "workflow_decision_read",
            ApiErrorCode::WorkflowStepPatch => "workflow_step_patch",
            ApiErrorCode::WorkflowRetentionHuman => "workflow_retention_human",
            ApiErrorCode::WorkflowDeleteBlocked => "workflow_delete_blocked",
            ApiErrorCode::WorkflowDeleteFailed => "workflow_delete_failed",
            ApiErrorCode::WorkflowImportRead => "workflow_import_read",
            ApiErrorCode::WorkflowImportFailed => "workflow_import_failed",
            ApiErrorCode::WorkflowRunRead => "workflow_run_read",
            ApiErrorCode::WorkflowRunCancel => "workflow_run_cancel",
            ApiErrorCode::WorkflowQuotaSwitch => "workflow_quota_switch",
            ApiErrorCode::WorkflowBatchRetry => "workflow_batch_retry",
            ApiErrorCode::WorkflowBatchDelete => "workflow_batch_delete",
            ApiErrorCode::WorkflowBatchStop => "workflow_batch_stop",
            ApiErrorCode::WorkflowMaskFailed => "workflow_mask_failed",
            ApiErrorCode::WorkflowRunDelete => "workflow_run_delete",
            ApiErrorCode::WorkflowImportFile => "workflow_import_file",
            ApiErrorCode::WorkflowImportVersion => "workflow_import_version",
            ApiErrorCode::WorkflowImportArtifact => "workflow_import_artifact",
            ApiErrorCode::WorkflowImportOrigin => "workflow_import_origin",
            ApiErrorCode::WorkflowImportCopy => "workflow_import_copy",
            ApiErrorCode::WorkflowImportConnection => "workflow_import_connection",
            ApiErrorCode::WorkflowImportSkills => "workflow_import_skills",
            ApiErrorCode::WorkflowImportBindings => "workflow_import_bindings",
            ApiErrorCode::WorkflowImportSettings => "workflow_import_settings",
            ApiErrorCode::WorkflowImportPrompt => "workflow_import_prompt",
            ApiErrorCode::WorkflowImportExec => "workflow_import_exec",
            ApiErrorCode::WorkflowImportReferences => "workflow_import_references",
            ApiErrorCode::WorkflowImportExecReference => "workflow_import_exec_reference",
            ApiErrorCode::WorkflowImportChild => "workflow_import_child",
            ApiErrorCode::WorkflowImportSkillWrite => "workflow_import_skill_write",
            ApiErrorCode::WorkflowImportBindingWrite => "workflow_import_binding_write",
            ApiErrorCode::TestWorktreeBranch => "test_worktree_branch",
            ApiErrorCode::TestWorktreeProject => "test_worktree_project",
            ApiErrorCode::TestWorktreeParent => "test_worktree_parent",
            ApiErrorCode::TestWorktreeCreate => "test_worktree_create",
            ApiErrorCode::TestWorktreeCleanup => "test_worktree_cleanup",
            ApiErrorCode::TestWorktreeMismatch => "test_worktree_mismatch",
            ApiErrorCode::TestWorktreeUnverified => "test_worktree_unverified",
            ApiErrorCode::InstructionMissing => "instruction_missing",
            ApiErrorCode::InstructionBuiltin => "instruction_builtin",
            ApiErrorCode::InstructionSaveFailed => "instruction_save_failed",
            ApiErrorCode::InstructionReloadFailed => "instruction_reload_failed",
            ApiErrorCode::InstructionPersonaFailed => "instruction_persona_failed",
            ApiErrorCode::InstructionSkillNameRequired => "instruction_skill_name_required",
            ApiErrorCode::InstructionSkillNameInvalid => "instruction_skill_name_invalid",
            ApiErrorCode::InstructionSkillDescriptionTooLong => {
                "instruction_skill_description_too_long"
            }
            ApiErrorCode::InstructionProjectMissing => "instruction_project_missing",
            ApiErrorCode::InstructionProjectReadFailed => "instruction_project_read_failed",
            ApiErrorCode::InstructionToolsHumanOnly => "instruction_tools_human_only",
            ApiErrorCode::InstructionSkillOriginFailed => "instruction_skill_origin_failed",
            ApiErrorCode::InstructionWorkflowsFailed => "instruction_workflows_failed",
            ApiErrorCode::InstructionDeleteFailed => "instruction_delete_failed",
            ApiErrorCode::InstructionHistoryFailed => "instruction_history_failed",
            ApiErrorCode::InstructionRestoreFailed => "instruction_restore_failed",
            ApiErrorCode::InstructionUnlinkFailed => "instruction_unlink_failed",
            ApiErrorCode::QuickNameInvalid => "quick_name_invalid",
            ApiErrorCode::QuickPromptEmpty => "quick_prompt_empty",
            ApiErrorCode::QuickBatchSize => "quick_batch_size",
            ApiErrorCode::QuickCompareSize => "quick_compare_size",
            ApiErrorCode::QuickBatchName => "quick_batch_name",
            ApiErrorCode::QuickComparePrompt => "quick_compare_prompt",
            ApiErrorCode::QuickBatchProject => "quick_batch_project",
            ApiErrorCode::QuickBatchWorkspace => "quick_batch_workspace",
            ApiErrorCode::QuickLaunchApproval => "quick_launch_approval",
            ApiErrorCode::QuickLaunchKey => "quick_launch_key",
            ApiErrorCode::QuickLaunchVariables => "quick_launch_variables",
            ApiErrorCode::QuickLaunchFailed => "quick_launch_failed",
            ApiErrorCode::QuickIsolatedCheck => "quick_isolated_check",
            ApiErrorCode::QuickVariablesInvalid => "quick_variables_invalid",
            ApiErrorCode::QuickSkillsInvalid => "quick_skills_invalid",
            ApiErrorCode::QuickDirectivesInvalid => "quick_directives_invalid",
            ApiErrorCode::QuickModelInvalid => "quick_model_invalid",
            ApiErrorCode::QuickConnectionInvalid => "quick_connection_invalid",
            ApiErrorCode::QuickSaveFailed => "quick_save_failed",
            ApiErrorCode::QuickMissing => "quick_missing",
            ApiErrorCode::QuickReadFailed => "quick_read_failed",
            ApiErrorCode::QuickDeleteFailed => "quick_delete_failed",
            ApiErrorCode::QuickCurrentVersion => "quick_current_version",
            ApiErrorCode::QuickImportInvalid => "quick_import_invalid",
            ApiErrorCode::QuickExecCommandInvalid => "quick_exec_command_invalid",
            ApiErrorCode::QuickExecArgsInvalid => "quick_exec_args_invalid",
            ApiErrorCode::QuickExecTimeoutInvalid => "quick_exec_timeout_invalid",
            ApiErrorCode::QuickExecUnsafe => "quick_exec_unsafe",
            ApiErrorCode::QuickExecProject => "quick_exec_project",
            ApiErrorCode::QuickExecApproval => "quick_exec_approval",
            ApiErrorCode::QuickExecLoadFailed => "quick_exec_load_failed",
            ApiErrorCode::QuickExecRunFailed => "quick_exec_run_failed",
            ApiErrorCode::QuickExecVariablesFailed => "quick_exec_variables_failed",
            ApiErrorCode::QuickExecHumanOnly => "quick_exec_human_only",
            ApiErrorCode::QuickExecDecisionFailed => "quick_exec_decision_failed",
            ApiErrorCode::QuickExecChanged => "quick_exec_changed",
            ApiErrorCode::QuickExecStale => "quick_exec_stale",
            ApiErrorCode::QuickExecNotWaiting => "quick_exec_not_waiting",
            ApiErrorCode::QuickExecBatchEmpty => "quick_exec_batch_empty",
            ApiErrorCode::QuickExecBatchSize => "quick_exec_batch_size",
            ApiErrorCode::QuickExecBatchDuplicate => "quick_exec_batch_duplicate",
            ApiErrorCode::ExportKeepUnknown => "export_keep_unknown",
            ApiErrorCode::ExportKeepChanged => "export_keep_changed",
            ApiErrorCode::ExportKeepForbidden => "export_keep_forbidden",
            ApiErrorCode::ApprovalStepAmbiguous => "approval_step_ambiguous",
            ApiErrorCode::ApprovalNeedsEditor => "approval_needs_editor",
            ApiErrorCode::ExecutionEscalated => "execution_escalated",
            ApiErrorCode::EnvironmentArbitrationPending => "environment_arbitration_pending",
            ApiErrorCode::RunGateNotWaiting => "run_gate_not_waiting",
            ApiErrorCode::RunGateChanged => "run_gate_changed",
            ApiErrorCode::RunGateComment => "run_gate_comment",
            ApiErrorCode::RunGateDecision => "run_gate_decision",
            ApiErrorCode::RunGatePreStart => "run_gate_pre_start",
            ApiErrorCode::RunGateDecided => "run_gate_decided",
            ApiErrorCode::RunGateBusy => "run_gate_busy",
            ApiErrorCode::RunResumeDisabled => "run_resume_disabled",
            ApiErrorCode::RunResumeFailed => "run_resume_failed",
            ApiErrorCode::RunResumeChild => "run_resume_child",
            ApiErrorCode::RunResumeBatch => "run_resume_batch",
            ApiErrorCode::RunResumeTerminalStop => "run_resume_terminal_stop",
            ApiErrorCode::RunResumeOwnerStop => "run_resume_owner_stop",
            ApiErrorCode::RunResumeCompensated => "run_resume_compensated",
            ApiErrorCode::RunResumeNotResumable => "run_resume_not_resumable",
            ApiErrorCode::RunResumeWorktreeGone => "run_resume_worktree_gone",
            ApiErrorCode::RunResumeLimitReached => "run_resume_limit_reached",
            ApiErrorCode::RunResumeDefinitionGone => "run_resume_definition_gone",
            ApiErrorCode::RunResumeUncertainEffect => "run_resume_uncertain_effect",
            ApiErrorCode::RunResumeStale => "run_resume_stale",
            ApiErrorCode::RunResumeOccurrenceRequired => "run_resume_occurrence_required",
            ApiErrorCode::RunResumeHumanConfirmationRequired => {
                "run_resume_human_confirmation_required"
            }
            ApiErrorCode::RunResumeUnknownReplay => "run_resume_unknown_replay",
            ApiErrorCode::RunRelaunchState => "run_relaunch_state",
            ApiErrorCode::RunRelaunchChild => "run_relaunch_child",
            ApiErrorCode::RunRelaunchAlready => "run_relaunch_already",
            ApiErrorCode::RunRelaunchEffects => "run_relaunch_effects",
            ApiErrorCode::RunRelaunchValuesGone => "run_relaunch_values_gone",
            ApiErrorCode::RunRelaunchSecrets => "run_relaunch_secrets",
            ApiErrorCode::RunRelaunchHumanOnly => "run_relaunch_human_only",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ApiResponse<T: Serialize> {
    pub success: bool,
    pub data: Option<T>,
    pub error: Option<String>,
    /// D11 — stable error category (see `ApiErrorCode`). Omitted from the wire
    /// when unset so legacy clients + untouched handlers are unaffected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// KT-2270 — the named values a coded error's localized sentence shows (a
    /// child's name); `error` already says them in English. Omitted when empty.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub error_params: std::collections::BTreeMap<String, String>,
    /// Something a successful write leaves to a human (KT-1017: Exec lines an
    /// agent wrote that wait for an approval). Omitted when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// Whether the workflow a write or read returns can start (KT-1138).
    /// Omitted for every other response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readiness: Option<WorkflowReadiness>,
    /// The id of the object an error is about, when the request named several
    /// (KT-2212: the line a batch activation stopped on), so the client names
    /// it as the human read it. Never part of `error`. Omitted when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_subject: Option<String>,
    /// What an import left to configure about connections (KT-2203), the
    /// structured form of the notice's sentences. Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connection_notes: Vec<ConnectionImportNote>,
}

impl<T: Serialize> ApiResponse<T> {
    pub fn ok(data: T) -> Self {
        Self {
            success: true,
            data: Some(data),
            error: None,
            error_code: None,
            error_params: std::collections::BTreeMap::new(),
            notice: None,
            readiness: None,
            error_subject: None,
            connection_notes: Vec::new(),
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            success: false,
            data: None,
            error: Some(msg.into()),
            error_code: None,
            error_params: std::collections::BTreeMap::new(),
            notice: None,
            readiness: None,
            error_subject: None,
            connection_notes: Vec::new(),
        }
    }

    /// Error response with a machine-readable category. Prefer this over `err`
    /// in new/updated handlers so the frontend + MCP can branch on the kind.
    pub fn err_coded(code: ApiErrorCode, msg: impl Into<String>) -> Self {
        Self {
            success: false,
            data: None,
            error: Some(msg.into()),
            error_code: Some(code.as_str().to_string()),
            error_params: std::collections::BTreeMap::new(),
            notice: None,
            readiness: None,
            error_subject: None,
            connection_notes: Vec::new(),
        }
    }

    /// The same error with the values its code's sentence names.
    pub fn with_error_params(mut self, params: std::collections::BTreeMap<String, String>) -> Self {
        self.error_params = params;
        self
    }

    /// The same response with a notice for whoever made the write.
    pub fn with_notice(mut self, notice: Option<String>) -> Self {
        self.notice = notice;
        self
    }

    /// The same response naming the object its error is about.
    pub fn with_error_subject(mut self, subject: impl Into<String>) -> Self {
        self.error_subject = Some(subject.into());
        self
    }

    /// The same response with the connections an import left to configure.
    pub fn with_connection_notes(mut self, notes: Vec<ConnectionImportNote>) -> Self {
        self.connection_notes = notes;
        self
    }

    /// The same response with the readiness of the workflow it carries.
    pub fn with_readiness(mut self, readiness: Option<WorkflowReadiness>) -> Self {
        self.readiness = readiness;
        self
    }
}

/// Paginated API response — wraps a list with total count + page info.
#[derive(Debug, Serialize)]
pub struct PaginatedResponse<T: Serialize> {
    pub items: Vec<T>,
    pub total: u32,
    pub page: u32,
    pub per_page: u32,
}

/// Query params for paginated endpoints.
///
/// IMPORTANT: `page` defaults to 0 as a sentinel for "no pagination requested".
/// Callers (e.g. `api::discussions::list`) extract `Query<PaginationQuery>` and
/// only paginate when `page > 0` — a bare `GET /api/discussions` returns
/// everything (we hit a regression on 2026-04-13 where defaulting `page` to 1
/// silently capped >50-item lists). Pre-axum-0.8 the same intent was expressed
/// via `Option<Query<…>>`, but axum 0.8 dropped `OptionalFromRequestParts` for
/// `Query`, so we use the `0` sentinel instead.
#[derive(Debug, Deserialize, Default)]
pub struct PaginationQuery {
    #[serde(default)]
    pub page: u32,
    #[serde(default = "default_per_page")]
    pub per_page: u32,
}

fn default_per_page() -> u32 {
    50
}

// ─── Context Files (uploaded file context for discussions) ────────────────

/// Provenance recorded by Kronn for an asset produced by an AI media job.
///
/// Its presence is the attestation used by clients to label an asset as AI
/// generated. Ordinary uploads never receive inferred provenance.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ContextFileAiGeneration {
    pub model: String,
    pub prompt: String,
    /// Length read from the produced file's header, not the one requested:
    /// a 5 s request came back as 5042 ms. Absent when it could not be read.
    pub duration_ms: Option<u64>,
    /// Cost as declared by the provider for this generation. Absent when none
    /// was declared: never a guessed or zero price.
    pub cost_usd: Option<f64>,
    /// Billed on the user's own provider key rather than through the
    /// connection's credit.
    pub is_byok: bool,
}

/// A file uploaded as context for a discussion.
/// Content is extracted to text at upload time and stored in DB.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ContextFile {
    pub id: String,
    pub discussion_id: String,
    pub filename: String,
    pub mime_type: String,
    pub original_size: u64,
    pub extracted_size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_path: Option<String>,
    /// The message this file is attached to. `None` = pending (still staged in
    /// the composer) or a legacy disc-wide file. Always serialized (even when
    /// null) so the frontend can split pending-vs-attached without ambiguity.
    pub message_id: Option<String>,
    /// Present only when this file is the recorded output of a completed AI
    /// media job. `None` means "no attested AI provenance", never "probably
    /// human" based on a filename or MIME-type heuristic.
    pub ai_generation: Option<ContextFileAiGeneration>,
    /// The asset this picture was taken OUT of — a frame decoded from a clip
    /// of the same discussion. It is not an AI generation and must never be
    /// labelled as one: nothing was produced, a picture was extracted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted_from_asset_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Response after uploading a context file.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UploadContextFileResponse {
    pub file: ContextFile,
    /// Suggested skill IDs based on file extension
    pub suggested_skills: Vec<String>,
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "tests.rs"]
pub mod tests;

#[cfg(all(test, feature = "full-tests"))]
mod wire_contract_tests;
