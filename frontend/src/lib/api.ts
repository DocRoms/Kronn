import type { AcceptDataFormats, AcceptAuditStepResponse, ActivateQuickExecBatchLine, ApproveWorkflowLinesRequest, ActivateQuickExecRequest, ArtifactBundle, AuditLatest, ArtifactImportRequest, ArtifactImportPreview, ArtifactImportResult, AuditRunCost, AuditStepInfo, AuditRecentActivity, AuditTokenBreakdown, EmbedOriginsChange, LiftQuickExecBinaryBlockRequest, QuickExecBinaryBlock, QuickExecPendingApproval } from '../types/generated';
import type { BriefingDetectedDoc, BriefingDocsAnswers, BriefingProjectAnswers, BriefingProjectRules, CrossAuditEstimate, LinkedRepoDocStatus, SavedBriefing } from '../types/generated';
import type { ActivityOverview, WorkerConnectivity, WorkersConfig } from '../types/generated';
import type { PublishRequest, PublishResult, RoomPublication } from '../types/generated';
import type { BackupInventory, BackupPurgeItem, CompactNowResult, DatabaseDiskReport, DiskWorktrees, RetentionProgress } from '../types/generated';
import type { ComfyUiConfig, ApproveGraph, GraphDetail, GraphPastRun, GraphSummary, InspectGraph, InspectedGraph, SaveGraph, ComfyUiStatus, ExternalApiConnection, SetComfyUiSlotsRequest, SetComfyUiSettingsRequest, SetComfyUiModelFamilyRequest } from '../types/generated';
import type {
  DecideScopeRequest, DiscussionProjectGrant, DiscussionScope, GrantDiscussionProjectRequest, LeftOutProject,
  RevokeDiscussionProjectRequest, RevokeWorkflowScopeRequest, ScopeAccess, SetWorkflowScopeRequest, WorkflowScope,
} from '../types/generated';
import type { DocProvenanceReport } from '../types/generated';
import type {
  ClearAgentTrustRequest, SetTrustRequest, TrustAuditEntry, TrustEnrolment, TrustOverview, TrustProofView, TrustRecoveryCodes,
  TrustScopeView,
} from '../types/generated';
import type { TemplateReinstallRequest, TemplateReinstallPlan, TemplateReinstallReport, MergeBase, TemplateMergeAccepted, TemplateMergeAcceptRequest, TemplateMergeRequest, TemplateMergeView } from '../types/generated';
import { readTextAttachmentPreview } from './textAttachmentPreview';
import { dispositionFilename } from './downloadBlob';
import { getUILocale, t as translate } from './i18n';
import type { StrongGrant } from '../types/generated';
import type {
  AssistantConversation,
  AssistantKind,
  UpdateAssistantConversationRequest,
  DiscussionWeightConfig,
  ProjectGithubConnection,
  SetProjectGithubConnectionRequest,
  DiscussionWeightsResponse,
  DiscussionImportProvenance,
  SetupStatus,
  SetScanPathsRequest,
  BrowseListing,
  SaveApiKeyRequest,
  ApiKeyDisplay,
  ApiKeysResponse,
  Project,
  ApproveProjectRepositoryResourceRequest,
  ImportProjectRepositoryResourceRequest,
  ProjectRepositoryResourceKind,
  ProjectRepositoryResourceMutation,
  ProjectRepositoryResources,
  ProjectRepositorySettings,
  PublishedRepositoryBundle,
  PublishRepositoryBundleRequest,
  RepositoryBundleContent,
  ProjectSkillFile,
  ProjectUsedSkill,
  PublishProjectRepositoryResourceRequest,
  RepositoryNativeSkillRequest,
  SkillMigrationPlan,
  SkillMigrationRequest,
  SkillMigrationResult,
  RepositoryResourceComparison,
  ProjectDockerAction,
  ProjectDockerLogs,
  ProjectDockerRunningSummary,
  ProjectDockerStatus,
  LinkedRepo,
  DetectedRepo,
  McpDefinition,
  McpMissingRuntime,
  McpOverview,
  ApiAccessPolicy,
  ExportKeepPreview,
  ExportKeepRequest,
  OpenedExport,
  McpConfigDisplay,
  McpProbeResponse,
  McpRescanReport,
  McpTestAllResponse,
  McpTokenCheckAllResponse,
  McpTokenCheckResult,
  InviteResponse,
  MessageSearchHit,
  DiscLinkRequest,
  DiscSourceDetail,
  DiscSessionStatusResponse,
  McpEnvEntry,
  CustomApiPayload,
  UpdateCustomSpecResponse,
  CleanupOrphanEnvResponse,
  CreateMcpConfigRequest,
  UpdateMcpConfigRequest,
  LinkMcpConfigRequest,
  PluginBundleSelectionRequest,
  PluginBundlePreview,
  ExportPluginBundleRequest,
  ImportPluginBundleRequest,
  ImportBundlePreview,
  ImportPluginBundleReport,
  Discussion,
  DiscussionDetail,
  DiscussionPoll,
  DiscussionMonitorItem,
  DiscussionNativeAgentMode,
  DiscussionAgentHandoffMode,
  DiscussionExecutionVariableRetention,
  DiscussionAction,
  LaunchDiscussionActionRequest,
  LaunchLivePageActionRequest,
  LivePageAction,
  LivePageActionTrust,
  LivePageActionTrustState,
  DefaultTodoStatus,
  DiscussionMeta,
  WsMessage,
  DiscussionSession,
  DiscussionWorkspace,
  ParticipantView,
  CreateDiscussionRequest,
  PromptVariable,
  SendMessageRequest,
  ReviseMessageRequest,
  MessageAcceptedReceipt,
  MessageRevisionReceipt,
  RetryAgentDispatchResponse,
  OrchestrationRequest,
  AgentDetection,
  AgentReadiness,
  AgentReadinessRequest,
  RtkVersionInfo,
  AgentType,
  ContactView,
  NetworkInfo,
  FormerRooms,
  DetectedIp,
  TokenUsageSummary,
  DbInfo,
  DbUsage,
  DbCompaction,
  SetAgentAccessRequest,
  SetAgentFallbackRequest,
  SetConnectionFallbackRequest,
  DiscussionFallback,
  AgentFallback,
  FallbackMode,
  FallbackOverview,
  Cooldown,
  SetAgentMentionColorRequest,
  AgentsConfig,
  AgentEffectiveAccess,
  McpContextEntry,
  DiscoveredHostMcp,
  AdoptHostMcpRequest,
  AiAuditStatus,
  AuditKind,
  AuditProgress,
  LaunchAuditRequest,
  BootstrapProjectRequest,
  BootstrapProjectResponse,
  CloneProjectRequest,
  CloneProjectResponse,
  CloneAndRemapRequest,
  CloneAndRemapResponse,
  DiscoverReposRequest,
  DiscoverReposResponse,
  Workflow, WorkflowChanges, WorkflowRevision, WorkflowRevisionSummary,
  WorkflowStep,
  WorkflowSummary,
  UnsafeExecStep,
  WorkflowReadiness,
  AutoDisabledWorkflow,
  ExecLineCheck,
  ExecLineCheckRequest,
  ExecScriptFileStatus,
  ExecScriptStatusRequest,
  RunDeletion,
  WorkflowRun,
  BatchRunSummary,
  BatchDeleteKept,
  BatchCompareDetails,
  CreateAdHocCompareRequest,
  CreateAdHocCompareResponse,
  StartBatchCompareJudgeRequest,
  StartBatchCompareJudgeResponse,
  StartBatchCompareImprovementRequest,
  StartBatchCompareImprovementResponse,
  StepResult,
  CreateWorkflowRequest,
  UpdateWorkflowRequest,
  PreviewTransformDataRequest,
  PreviewTransformDataResponse,
  TestCollectApiDataRequest,
  TestApiCallResponse,
  BundleResponse,
  AgentUsageSummary,
  Skill,
  SkillSecurityStatus,
  SkillVersion,
  CreateSkillRequest,
  AgentProfile,
  CreateProfileRequest,
  Directive,
  CreateDirectiveRequest,
  ServerConfigPublic,
  AiFileNode,
  AiFileContent,
  AiSearchResult,
  GitBlameResponse,
  GitCommitDetail,
  GitCommitPatch,
  GitBranchesResponse,
  GitStatusResponse,
  DependencyUpdateSummary,
  AuditEvidenceResponse,
  AuditTimelineData,
  ValidationState,
  ContextAuditResponse,
  ModelTier,
  ModelTiersConfig,
  DriftCheckResponse,
  CitationDriftResponse,
  RevalidateAuditRequest,
  RevalidationPlan,
  ValidateVersionOutcome,
  TdTasksOutcome,
  TdReviewList,
  TdDecisionItem,
  TdDecideOutcome,
  TdDecideRequest,
  TdTalk,
  TdTalkRequest,
  TdTalkStart,
  SectionCitations,
  AddContactResult,
  WorkflowSuggestion,
  ContextFile,
  UploadContextFileResponse,
  ImportResult,
  ImportDiscussionRequest,
  ImportDiscussionReport,
  TestStepRequest,
  QuickPrompt,
  CreateQuickPromptRequest,
  QuickPromptVersion,
  QuickPromptVersionMetrics,
  QuickApi,
  CreateQuickApiRequest,
  RunQuickApiRequest,
  RunQuickApiResponse,
  ImportQuickApiRequest,
  BatchRunQuickApiRequest,
  BatchRunQuickApiResponse,
  QuickExec,
  CreateQuickExecRequest,
  RunQuickExecRequest,
  RunQuickExecResponse,
  ImportQuickExecRequest,
  OllamaHealthResponse,
  OllamaModelsResponse,
  OllamaRegistryResponse,
  SetOllamaContextOverrideResponse,
  NvidiaModelsResponse,
  NvidiaProbeResponse,
  DecideRunRequest,
  DecideRunResponse,
  RelaunchPlan,
  RelaunchRunRequest,
  RelaunchRunResponse,
  ResumeInterruptedRequest,
  ActiveRunSummary,
  StepAgentOverride,
  QuotaAgentRequirements,
  SwitchQuotaAgentResponse,
  ImportWorkflowRequest,
  ConnectionImportNote,
  WorkflowImportPreview,
  ImportQuickPromptRequest,
  VersionCheck,
  DbBackupResponse,
  HttpUsageDay,
  UsageReport,
  Learning,
  LearningStatus,
  LearningProposeRequest,
  ProposeResult,
  AddPlanningBlockerRequest,
  CreatePlanningTaskRequest,
  DiscussionPlan,
  LinkPlanningDiscussionRequest,
  PlanningTaskChange,
  PlanningTaskDetail,
  PlanningTaskListResponse,
  PlanningTaskPriority,
  PlanningTaskStatus,
  PlanningProposal,
  ProposalDecisionRequest,
  ProposalDecisionResponse,
  ProposalListResponse,
  RemovePlanningBlockerRequest,
  AssignPlanningTaskRequest,
  UnassignPlanningTaskRequest,
  UpdatePlanningDodItemRequest,
  UpdatePlanningTaskRequest,
  UpdateProjectRequest,
  TelemetryCoverage,
  DiscussionTokenCost,
  CreateLivePageRequest,
  LivePage,
  LivePageDataDelta,
  LivePageDatasetRefresh,
  DecidePageGateRequest,
  LivePageApproval,
  PageGateDecision,
  LivePageDetail,
  LivePageDiscussionLink,
  LivePagePublication,
  LivePageSplit, SplitLivePageRequest,
  LivePageRevision,
  LivePageHistory,
  LivePageRevisionSummary,
  LivePagesHistory,
  LivePageWorkflowLink, LivePageResource, PromoteShadowRequest, StepShadowComparison,
  StepArtifactCount, StepArtifactFolder, StepArtifactMade, StepArtifactMosaic,
  LivePagesCapability,
  PublishLivePageRequest,
  PublishLivePageResult,
  LivePageDatasetUsage,
  DeleteLivePageDatasetResult,
  UpdateLivePageDatasetRequest,
  UpdateLivePageDatasetResult,
  UpdateLivePageHtmlRequest,
  UpdateLivePageRequest,
  LinkLivePageDiscussionRequest,
  CampaignTaskCandidate as GeneratedCampaignTaskCandidate,
  CampaignReviewer,
  CampaignWorkerSelection,
  ExecutionDiscussionLink,
  IntegrationStrategy,
  OrchestrationRun,
  PrincipalAttention as GeneratedPrincipalAttention,
  TaskExecution,
  TaskWorkerCatalogue,
  TaskExecutionDetail,
  TaskExecutionObservability,
  ValidationSpec,
  ExternalApiConnectionPreset,
  SharedRun,
  RunOutcome,
  VideoSequence,
  DiscussionNoteListResponse,
  DiscussionListItem,
  SourceDirectoryListing,
  DiscussionQuestion,
  DiscussionQuestionList,
  GrantRole,
  HumanCredential,
  ImportantCategory,
  ImportantMessageList,
  AnswerDiscussionQuestionRequest,
  AnswerDiscussionQuestionsRequest,
  AnsweredDiscussionQuestions,
  CommentDiscussionQuestionRequest,
  DeclineDiscussionQuestionRequest,
  ReopenDiscussionQuestionRequest,
  ProviderQuotaState,
} from '../types/generated';
import { ApiRequestError } from './apiRequestError';
import { isLocalizedRefusal, storedLocaleRefusal } from './userError';
import { CONFIRMATION_LOCKED, registerGrantMinter, strongFetch, withStrongConfirm } from './strongConfirm';
import { closeCodeWindow, registerWindowCloser, WINDOW_HEADER } from './strongCodeWindow';
import { rememberAccessPolicies, rememberLaunchReviews, rememberPluginConfigs, rememberSubjectNames } from './strongActions';
import { looksLikeBackendDown, reportBackendSuspect } from './backendReachability';
import { isGatewayStatus, noteBackendAnswered, noteSuspectedOutage, recordServerError } from './notifications';

import type { SafetyCheckRequest, SafetyWarning, CronPreview, CronPreviewRequest } from '../types/generated';
import type { AgentFilesPolicy, LaneSeedCandidate, ProjectLaneSeeds, ProjectWorkspace, ProjectValidationsAccess, ValidationsAccess, BriefingDefaults, MigrateDocsResponse, ProjectAgentFiles, ProjectDocsLocation, ReencryptResponse, RecoveryStatus, StartNewKeyResponse, ProjectCommitPolicy } from '../types/generated';
import type {
  CatalogModelEntry,
  DeleteManualModelRequest,
  DiscSearchScope,
  MediaBatchView,
  MediaOffer,
  Asset, AssetAdded, AssetChange, AssetDetails, AssetLimits, AssetPage, AssetSelectionFacts, AssetTagCount, AssetsDeleted, AssetUsage, OlderGenerations, OlderImport,
  MediaLocalLimit,
  MediaFramePosition,
  MediaJobOutput,
  MediaReferenceMode,
  MediaModelCapabilities,
  SetAllowedMediaModels,
  SetMediaReferenceLimitRequest,
  UsableMediaModels,
  ModelCatalogSnapshot,
  ModelCatalogView,
  RefreshModelCatalogRequest,
  UpsertManualModelRequest,
} from '../types/generated';
import type { DiscoverKeysResponse, TestModeEnterResult, TestModeExitResponse } from '../types/extensions';

// ─── Auth token ──────────────────────────────────────────────────────────────

// Security note: localStorage is accessible to any JS on the page (XSS risk).
// For self-hosted/Tauri desktop deployments this is acceptable.
// For public-facing deployments, consider httpOnly cookies instead.
//
// localStorage isn't present in every environment this module is imported into
// (vitest's isolated runs before the DOM env attaches, SSR, etc.). Guard so a
// module-load read never throws — falls back to in-memory only. In a real
// browser / Tauri webview localStorage always exists, so behaviour is unchanged.
const _ls: Storage | undefined = typeof localStorage !== 'undefined' ? localStorage : undefined;

const SHARED_GET_WINDOW_MS = 2_000;
const STARTUP_GET_CACHE_PATHS = new Set([
  '/config/server',
  '/skills',
  '/agents',
  '/config/agent-access',
]);
interface SharedGetEntry {
  promise: Promise<unknown>;
}
const sharedGets = new Map<string, SharedGetEntry>();

function clearSharedGets(): void {
  sharedGets.clear();
}

function retainSettledStartupGet(path: string): boolean {
  return STARTUP_GET_CACHE_PATHS.has(path)
    || /^\/discussions\/[^/]+\/native-agent$/.test(path);
}

function sharedGet<T>(
  key: string,
  request: () => Promise<T>,
  retainAfterResolution = false,
): Promise<T> {
  const existing = sharedGets.get(key);
  if (existing) return existing.promise as Promise<T>;

  const entry: SharedGetEntry = {
    promise: request(),
  };
  sharedGets.set(key, entry);
  void entry.promise.then(
    () => {
      if (sharedGets.get(key) !== entry) return;
      if (!retainAfterResolution) {
        sharedGets.delete(key);
        return;
      }
      globalThis.setTimeout(() => {
        if (sharedGets.get(key) === entry) sharedGets.delete(key);
      }, SHARED_GET_WINDOW_MS);
    },
    () => {
      if (sharedGets.get(key) === entry) sharedGets.delete(key);
    },
  );
  return entry.promise as Promise<T>;
}

let _authToken: string | null = _ls?.getItem('kronn_auth_token') ?? null;

export function setAuthToken(token: string | null) {
  clearSharedGets();
  closeCodeWindow();
  _authToken = token;
  if (token) {
    _ls?.setItem('kronn_auth_token', token);
  } else {
    _ls?.removeItem('kronn_auth_token');
  }
}

export function getAuthToken(): string | null {
  return _authToken;
}

/** Build auth headers for fetch/EventSource */
export function authHeaders(): Record<string, string> {
  const h: Record<string, string> = {};
  if (_authToken) h['Authorization'] = `Bearer ${_authToken}`;
  return h;
}

// ─── API base URL (empty = same origin, set for Tauri desktop mode) ─────────

/** Resolved once: Tauri injects the backend URL, web mode uses relative paths */
let _apiBase = '';

export function setApiBase(base: string) {
  clearSharedGets();
  _apiBase = base.replace(/\/$/, ''); // strip trailing slash
}

export function getApiBase(): string {
  return _apiBase;
}

/** `/trust` and the routes under it, never a sibling such as `/trusted-…`. */
export function isTrustRoute(path: string): boolean {
  return path === '/trust' || path.startsWith('/trust/') || path.startsWith('/trust?');
}

// ─── Shared SSE stream parser ────────────────────────────────────────────────

/** An HTTP refusal and an error event can carry the same named parameters. */
function streamRefusal(body: { error_code?: unknown }, reason: string): ApiRequestError | null {
  if (typeof body.error_code !== 'string') return null;
  const coded = new ApiRequestError(reason, body.error_code, body);
  return isLocalizedRefusal(coded) ? coded : null;
}

/** Keep the HTTP status for uncoded reasons. A JSON-encoded reason such as
 *  a revision conflict is handled separately by the caller. */
async function sseHttpError(res: Response): Promise<string | ApiRequestError> {
  const base = `HTTP ${res.status}`;
  if (res.ok) return base;
  try {
    const body = await res.clone().json() as { error?: unknown; error_code?: unknown };
    const reason = typeof body?.error === 'string' ? body.error.trim() : '';
    // A refusal the interface words itself reads in its language.
    const refusal = body && streamRefusal(body, reason);
    if (refusal) return refusal;
    return reason && !reason.startsWith('{') ? `${base}: ${reason}` : base;
  } catch {
    return base;
  }
}

/** What a stream carries, for the words of its lost connection (KT-2386): a
 *  run or a debate goes on server-side without its reader; a download, a step
 *  test, and a send or a launch Kronn has not confirmed yet do not. */
type StreamKind = 'run' | 'download' | 'stepTest' | 'send' | 'revise' | 'launch' | 'debate';

const LOST_STREAM_KEYS: Readonly<Record<StreamKind, string>> = {
  run: 'stream.runLost',
  download: 'stream.downloadLost',
  stepTest: 'stream.stepTestLost',
  send: 'stream.sendLost',
  revise: 'stream.reviseLost',
  launch: 'stream.launchLost',
  debate: 'stream.debateLost',
};

/** What a lost stream of this kind means for the person, in the interface language. */
const lostStreamText = (kind: StreamKind) => translate(getUILocale(), LOST_STREAM_KEYS[kind]);

/** JSON.parse's own type: each stream reads the fields its events carry. */
type SSEPayload = ReturnType<typeof JSON.parse>;

/** KT-2386 — the one SSE reader of every stream: an event's type, and a line
 *  a network read cut in two, carry over to the next read. Throws what the body throws. */
async function readSSE(body: ReadableStream<Uint8Array>, onEvent: (type: string, data: SSEPayload) => void) {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let eventType = '';
  const readLine = (line: string) => {
    if (line.startsWith('event:')) {
      eventType = line.slice(6).trim();
    } else if (line.startsWith('data:')) {
      try {
        onEvent(eventType, JSON.parse(line.slice(5).trim()));
      } catch { /* ignore non-JSON */ }
    } else if (line.trim() === '') {
      eventType = '';
    }
  };
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });
    const lines = buffer.split('\n');
    buffer = lines.pop() ?? '';
    lines.forEach(readLine);
  }
  buffer += decoder.decode();
  if (buffer.trim()) buffer.split('\n').forEach(readLine);
}

async function parseSSEStream(
  res: Response,
  handlers: {
    onEvent: (type: string, data: unknown) => void;
    onDone: () => void;
    onError: (error: string) => void;
    onRefusal?: (error: ApiRequestError) => void;
  },
  /** Read when the stream is lost: a send is a run only once Kronn confirmed it. */
  kind: StreamKind | (() => StreamKind) = 'run',
) {
  if (!res.ok || !res.body) {
    const error = await sseHttpError(res);
    if (typeof error === 'string') handlers.onError(error);
    else if (handlers.onRefusal) handlers.onRefusal(error);
    else handlers.onError(storedLocaleRefusal(error));
    return;
  }

  let terminalEventSeen = false;
  try {
    await readSSE(res.body, (type, data) => {
      handlers.onEvent(type, data);
      if (['done', 'complete', 'run_done', 'success', 'error'].includes(type)) {
        terminalEventSeen = true;
      }
    });
  } catch (e: unknown) {
    if (e instanceof DOMException && e.name === 'AbortError') { handlers.onDone(); return; }
    // A connection reset mid-body (Chrome `network error`, Safari `Load failed`) is a lost stream too.
    if (!terminalEventSeen) {
      console.warn('SSE stream broke before a terminal event:', e);
      handlers.onError(lostStreamText(typeof kind === 'function' ? kind() : kind));
      return;
    }
  }

  if (terminalEventSeen) {
    handlers.onDone();
  } else {
    // The raw cause stays for developers; the person reads what it means for them.
    console.warn('SSE stream closed before a terminal event; the operation closed before completion.');
    handlers.onError(lostStreamText(typeof kind === 'function' ? kind() : kind));
  }
}

/**
 * Initiate a fetch for SSE and parse the stream. Handles AbortSignal and common error patterns.
 * Returns null if aborted before response.
 */
/** Union of fields that any audit / partial-audit / full-audit SSE
 *  event might carry. Each field is optional because the same handler
 *  branches on `type` and only reads the subset relevant to that
 *  event. Using a typed union (instead of `any`) lets the callsites
 *  cast once at function entry and TS still complains if a typo
 *  invents a non-existent field. The runtime payload comes from
 *  `parseSSEStream` which JSON-parses the `data:` line — we don't
 *  validate shape, the cast trusts the backend (which we own).
 */
/** Terminal payload of a partial refresh (matrix v2). */
/** KT-1168 — terminal of « Revalider l'audit »: re-anchoring alone, or the
 *  bounded agent pass (same contract as a partial audit). */
export type RevalidationDoneInfo =
  | { kind: 'deterministic'; status: 'clean' | 'todo'; reanchored: number }
  | { kind: 'agent'; info: PartialDoneInfo };

export interface PartialDoneInfo {
  status: 'complete' | 'interrupted' | 'no_change';
  discussionId: string | null;
  /** Every done follows a mandatory audit_runs insert — non-null for ALL
   *  three statuses (an abort carries no payload at all). */
  auditRunId: string;
  succeededSteps: number[];
  unchangedSteps: number[];
  failedSteps: number[];
}

const PARTIAL_DONE_STATUSES = ['complete', 'interrupted', 'no_change'] as const;
const isStepList = (v: unknown): v is number[] =>
  Array.isArray(v) && v.every((s) => Number.isInteger(s) && (s as number) > 0);

/** Runtime validation of the partial `done` payload against the matrix-v2
 *  contract. A payload that fails ANY invariant is refused (error string) —
 *  never coerced into a success:
 *  - the three lists partition `requestedSteps` exactly (disjoint, complete);
 *  - `complete`  ⇒ succeeded non-empty, failed empty, discussion + run ids;
 *  - `no_change` ⇒ only unchanged non-empty (re-verified, the run completed);
 *    a discussion unless the validation came back (KT-1207);
 *  - `interrupted` ⇒ failed non-empty; a discussion only for done steps. */
function parsePartialDone(
  p: Record<string, unknown>,
  requestedSteps: number[],
): PartialDoneInfo | string {
  const status = p['status'];
  if (typeof status !== 'string'
      || !(PARTIAL_DONE_STATUSES as readonly string[]).includes(status)) {
    return `Malformed audit done event: status=${JSON.stringify(status ?? null)}`;
  }
  const lists = {
    succeededSteps: p['succeeded_steps'],
    unchangedSteps: p['unchanged_steps'],
    failedSteps: p['failed_steps'],
  };
  for (const [name, v] of Object.entries(lists)) {
    if (!isStepList(v)) return `Malformed audit done event: ${name} is not a step list`;
  }
  const succeeded = lists.succeededSteps as number[];
  const unchanged = lists.unchangedSteps as number[];
  const failed = lists.failedSteps as number[];

  const all = [...succeeded, ...unchanged, ...failed];
  if (new Set(all).size !== all.length) {
    return 'Malformed audit done event: step lists overlap';
  }
  const requested = new Set(requestedSteps);
  if (all.length !== requested.size || !all.every((s) => requested.has(s))) {
    return 'Malformed audit done event: step lists do not partition the requested steps';
  }

  const discussionId = typeof p['discussion_id'] === 'string' && p['discussion_id'] !== ''
    ? p['discussion_id'] : null;
  const auditRunId = typeof p['audit_run_id'] === 'string' && p['audit_run_id'] !== ''
    ? p['audit_run_id'] : null;
  // Every done follows a mandatory audit_runs insert — a missing run id is
  // an incomplete payload whatever the status.
  if (auditRunId === null) {
    return 'Malformed audit done event: missing audit_run_id';
  }
  switch (status as PartialDoneInfo['status']) {
    case 'complete':
      if (succeeded.length === 0 || failed.length > 0) {
        return 'Malformed audit done event: complete requires succeeded steps and no failures';
      }
      if (discussionId === null) {
        return 'Malformed audit done event: complete requires a validation discussion';
      }
      break;
    case 'no_change':
      if (succeeded.length > 0 || failed.length > 0 || unchanged.length === 0) {
        return 'Malformed audit done event: no_change requires an all-unchanged partition';
      }
      break;
    case 'interrupted':
      if (failed.length === 0) {
        return 'Malformed audit done event: interrupted requires failed steps';
      }
      if (discussionId !== null && succeeded.length + unchanged.length === 0) {
        return 'Malformed audit done event: an interrupted run without done steps cannot carry a discussion';
      }
      break;
  }
  return {
    status: status as PartialDoneInfo['status'],
    discussionId,
    auditRunId,
    succeededSteps: succeeded,
    unchangedSteps: unchanged,
    failedSteps: failed,
  };
}

interface AuditSseEvent {
  step?: number;
  /** Sequential 1-based position within a PARTIAL selection (drift refresh) —
   *  `step` stays the canonical pipeline index there ("Étape 8/3" bug). */
  progress?: number;
  total?: number;
  total_steps?: number;
  /** Canonical (resolved) partial steps carried by `start` — the terminal
   *  partition is validated against this list, not the raw request. */
  requested_steps?: number[];
  /** Non-terminal `warning` event payload (post-commit baseline failure). */
  message?: string;
  file?: string;
  text?: string;
  success?: boolean;
  installed?: boolean;
  error?: string;
  /** Typed kind of an `error` event (KT-1324: `agents_unverified`,
   *  `agents_still_running`); the text stays for the human. */
  error_code?: string;
  discussion_id?: string;
  template_was_installed?: boolean;
  /** Terminal status carried by the done event (`complete` | `interrupted` | `no_change`). */
  status?: string;
  audit_run_id?: string;
  /** `step_progress` event: the running step's headline parts. */
  breakdown?: AuditTokenBreakdown;
  /** `activity` event: the running step's latest actions, already sanitized. */
  recent?: AuditRecentActivity;
  succeeded_steps?: number[];
  unchanged_steps?: number[];
  failed_steps?: number[];
  // 0.8.3 (#272) — legacy-docs migration report. Emitted ONCE in
  // Phase 1 when a user-curated docs/ was detected and moved to
  // docs/legacy/. Frontend renders a toast + the moved entries list.
  migrated?: boolean;
  skip_reason?: string;
  moved_entries?: string[];
  moved_count?: number;
  // 0.8.3 (#274) — per-step instrumentation (carried by `step_done`)
  // and audit-wide start timestamp (carried by `start`). Tokens are
  // the `.max(input + output)` for the step (Claude reports
  // cumulative usage); duration_ms is wallclock for the step;
  // total_tokens is the running sum across steps. started_at is an
  // ISO-8601 timestamp surfaced once on the `start` event so the
  // frontend can compute live elapsed without local-clock drift.
  // `null` (KT-927): the agent reported no usage — unknown, never 0.
  tokens?: number | null;
  duration_ms?: number;
  total_tokens?: number | null;
  started_at?: string;
  // 0.8.3 (#281) — live step progress + tool-call events fired
  // mid-step (Claude stream-json only). step_tokens = current
  // step's max(input+output); total_tokens_so_far = running sum
  // including the current step's latest reading. tool = name of
  // the tool the agent just started calling.
  step_tokens?: number;
  total_tokens_so_far?: number;
  tool?: string;
  /** The step's tool-call count, sent by agents whose tools are read off the
   *  run (HTTP, ACP) rather than off their stream (KT-950). */
  calls?: number;
  // 0.8.3 root-cause fix — `step_warning` is emitted when the CLI
  // exited 0 but the step's target_file is empty / suspiciously
  // small (e.g. agent crashed mid-Write). The step FAILS honestly and
  // the file is never overwritten; the frontend surfaces a per-step
  // banner. `repaired_from_template` is legacy (new runs always send
  // false) — kept so historical recap rows still parse.
  reason?: string;
  repaired_from_template?: boolean;
}

export interface LegacyDocsMigrationReport {
  migrated: boolean;
  skip_reason: string;
  moved_entries: string[];
  moved_count: number;
}

async function fetchAndParseSSE(
  url: string,
  options: { method: string; headers: Record<string, string>; body?: string; signal?: AbortSignal },
  handlers: {
    onEvent: (type: string, data: unknown) => void;
    onDone: () => void;
    onError: (error: string) => void;
    onRefusal?: (error: ApiRequestError) => void;
  },
  onResponse?: (res: Response) => void,
  kind: StreamKind | (() => StreamKind) = 'run',
) {
  const res = await fetch(url, options).catch(e => {
    if (e.name === 'AbortError') { handlers.onDone(); return null; }
    throw e;
  });
  if (!res) return;

  if (onResponse) onResponse(res);

  await parseSSEStream(res, handlers, kind);
}

// ─── Generic API wrapper ────────────────────────────────────────────────────

export interface ApiResponse<T> {
  success: boolean;
  data: T | null;
  error: string | null;
  error_code?: string;
  /** KT-2270 — the named values a coded error's sentence shows (a child's name, a time). */
  error_params?: Record<string, string>;
  /** KT-2203 — what an import left to configure about connections. */
  connection_notes?: ConnectionImportNote[];
}

/** KT-2203 — the imported workflow, and what the import left to configure
 *  about connections (the server reads it from what it stored). */
export interface ImportWorkflowResult {
  workflow: Workflow;
  connection_notes: ConnectionImportNote[];
}

/**
 * Tells the notification store what an answer means. Returns, for a failure
 * worth a notification (a 5xx that is not a gateway answer), the call that
 * records it once the body — the server's own message — has been read.
 */
function reportAnswer(status: number, method: string, path: string): ((message: string) => void) | undefined {
  if (isGatewayStatus(status)) {
    noteSuspectedOutage();
    return undefined;
  }
  noteBackendAnswered();
  if (status < 500) return undefined;
  return message => recordServerError({ status, method, path, message });
}

async function api<T>(
  method: string,
  path: string,
  body?: unknown,
  signal?: AbortSignal,
  /** Reads what a successful answer carries besides its data (a write). */
  onAnswer?: (json: ApiResponse<T>) => void,
): Promise<T> {
  const headers: Record<string, string> = { ...authHeaders() };
  // Distinguish "no body" (undefined — e.g. GET, or POST with no payload)
  // from a falsy-but-real body. `if (body)` dropped `false`/`0`/`""`, so a
  // `Json<bool>` endpoint received an empty body and 422'd — that's why
  // DISABLING the continual-learning toggle (POST `false`) failed while
  // enabling (POST `true`) worked. Only `undefined` means "send nothing".
  const hasBody = body !== undefined;
  if (hasBody) headers['Content-Type'] = 'application/json';

  const execute = async (extra: Record<string, string> = {}): Promise<T> => {
    let res: Response;
    try {
      // KT-1496's gate is handled one level up, by `withStrongConfirm` on the
      // thrown ApiRequestError: its retry threads the grant through `extra`.
      res = await fetch(`${_apiBase}/api${path}`, {
        method,
        headers: { ...headers, ...extra },
        ...(hasBody && { body: JSON.stringify(body) }),
        ...(signal && { signal }),
      });
    } catch (error) {
      if (looksLikeBackendDown(error)) {
        noteSuspectedOutage();
        reportBackendSuspect();
      }
      throw error;
    }

    // KT-1684 — the one place that feeds the bell's notifications: a gateway
    // answer is a suspected outage, any other 5xx a grouped server error, and
    // an answer that is neither means the backend is there.
    const reportedFailure = reportAnswer(res.status, method, path);

    const contentType = res.headers.get('content-type') ?? '';
    if (!contentType.includes('application/json')) {
      if (looksLikeBackendDown(undefined, res.status)) reportBackendSuspect();
      // 0.8.5 — when axum's `Json<T>` extractor rejects a request
      // (missing field, unknown enum variant, type mismatch), it
      // returns 422 with `Content-Type: text/plain` and the actual
      // deserialization failure in the body. Pre-fix we threw away
      // the body and surfaced a bare "Server error (HTTP 422)" with
      // zero actionable info — exactly what tripped the QP-Improver
      // agent on the JIRA helper during 0.8.4 dogfooding. Same path
      // also covers gateway-style 5xx HTML bodies; we cap at 500
      // chars so a 10MB nginx error page doesn't drown the toast.
      const responseBody = await res.text().catch(() => '');
      const trimmed = responseBody.trim();
      const suffix = trimmed ? ` — ${trimmed.slice(0, 500)}` : '';
      reportedFailure?.(trimmed);
      throw new Error(`Server error (HTTP ${res.status})${suffix}`);
    }

    const json: ApiResponse<T> = await res.json();

    if (!json.success) {
      if (res.status >= 500) {
        reportedFailure?.(json.error ?? '');
        throw new ApiRequestError(`Server error (HTTP ${res.status}) — ${json.error ?? 'Unknown API error'}`, json.error_code);
      }
      throw new ApiRequestError(json.error ?? 'Unknown API error', json.error_code, json);
    }

    onAnswer?.(json);
    return json.data as T;
  };

  if (method === 'GET' && !hasBody && !signal) {
    const authorization = headers['Authorization'] ?? '';
    return sharedGet(
      `${_apiBase}/api${path}\n${authorization}`,
      execute,
      retainSettledStartupGet(path),
    );
  }
  if (method !== 'GET') clearSharedGets();
  // The trust routes take their code in the body, from their own dialog: a
  // grant would not reach them (`protection` leaves `/api/trust` open).
  if (isTrustRoute(path)) return trustCall(method, path, execute);
  // KT-1496: a route that returns a secret or destroys data asks for the strong
  // confirmation when one is enrolled; the owner types the code in a dialog and
  // the same request is sent again with it.
  return withStrongConfirm(method, `/api${path}`, extra => execute(extra), body);
}

/** A change of a level or of the authenticator, or a lockout, ends every code
 *  still valid on the server (KT-2152): this tab's countdown goes with it. A
 *  call refused for any other reason leaves it alone. */
async function trustCall<T>(method: string, path: string, call: () => Promise<T>): Promise<T> {
  try {
    const data = await call();
    if (method !== 'GET' && !path.startsWith('/trust/quick-exec-blocks')) closeCodeWindow();
    return data;
  } catch (error) {
    if (error instanceof ApiRequestError && error.code === CONFIRMATION_LOCKED) closeCodeWindow();
    throw error;
  }
}

// KT-1496: the code the owner types buys a single-use grant for the one call
// that asked, so the code itself never travels with the protected request.
// Not through `api()`: a wrong code answers with the same "confirmation
// required" code, which must reach the dialog, not open another one.
registerGrantMinter(async (method, path, code) => {
  const res = await fetch(`${_apiBase}/api/trust/grants`, {
    method: 'POST',
    headers: { ...authHeaders(), 'Content-Type': 'application/json' },
    body: JSON.stringify({ method, path, code }),
  });
  const json = await res.json().catch(() => /* not JSON: the status is reported below */ null) as ApiResponse<StrongGrant> | null;
  // The code keeps the dialog's wording in the interface's language (KT-2332).
  if (!json?.success || !json.data) {
    throw new ApiRequestError(json?.error ?? `Grant refused (HTTP ${res.status})`, json?.error_code, json ?? undefined);
  }
  return json.data;
});
registerWindowCloser(token => {
  // Best effort: the server ends it by itself at its term.
  void fetch(`${_apiBase}/api/trust/code-window`, {
    method: 'DELETE',
    headers: { ...authHeaders(), [WINDOW_HEADER]: token },
  }).catch(() => /* ends by itself at its term */ undefined);
});

// ─── Setup ──────────────────────────────────────────────────────────────────

export const setup = {
  getStatus: () => api<SetupStatus>('GET', '/setup/status'),
  setScanPaths: (req: SetScanPathsRequest) => api<void>('POST', '/setup/scan-paths', req),
  /**
   * GET /api/setup/browse: server-visible roots, or children of the supplied path.
   */
  browse: (path?: string) =>
    api<BrowseListing>('GET', path ? `/setup/browse?path=${encodeURIComponent(path)}` : '/setup/browse'),
  complete: () => api<void>('POST', '/setup/complete'),
  reset: () => api<void>('POST', '/setup/reset').then(closeCodeWindow),
};

export const version = {
  /** `GET /api/version/check` — current+latest pair for the auto-update
   *  banner. Backend caches 6h so a UI tab burst doesn't fan out to
   *  GitHub; safe to call from `useEffect` on every mount. */
  check: () => api<VersionCheck>('GET', '/version/check'),
};

export interface HealthInfo {
  ok: boolean;
  version: string;
  host_os: string;
  /** True when the backend runs inside the Docker container. The UI uses it
   *  to gate the agent Install button: under Docker an install lands in the
   *  container (not the host), so the UI points to the host-side `kronn` CLI
   *  instead. Native (Tauri/CLI) → false → Install works on the host. */
  in_docker: boolean;
}

/** KT-1658 — the attention center: everything running in Kronn, derived on read. */
export const activity = {
  overview: () => api<ActivityOverview>('GET', '/activity'),
  resumeWorker: (executionId: string, dispatchId: string) =>
    api<boolean>('POST', `/activity/workers/${encodeURIComponent(executionId)}/resume/${encodeURIComponent(dispatchId)}`),
};

export const health = {
  /** `GET /api/health` — unauthed and NOT enveloped (raw JSON), so it bypasses
   *  the `api<T>()` `{success,data}` unwrap. */
  get: async (): Promise<HealthInfo> => {
    const headers = { ...authHeaders() };
    return sharedGet(
      `${_apiBase}/api/health\n${headers['Authorization'] ?? ''}`,
      async () => {
        const res = await fetch(`${_apiBase}/api/health`, { headers });
        return res.json() as Promise<HealthInfo>;
      },
      true,
    );
  },
};

// ─── Config ─────────────────────────────────────────────────────────────────

/** Mirrors the backend `DesktopPortInfo` (api/desktop_port.rs). */
export interface DesktopPortInfo { saved: number | null; current: number; min: number; max: number }

/** LAN/Tailscale exposure state (the "Allow connections from other devices"
 *  toggle). Mirrors the backend `NetworkExposure` (api/setup.rs) — defined here
 *  rather than generated because the struct carries a qualified-path field that
 *  ts-rs skips. */
export interface NetworkExposure {
  exposed: boolean;
  restart_required: boolean;
  /** Running in Docker: exposure comes from `KRONN_BIND`, the toggle is inert. */
  in_docker: boolean;
  /** `KRONN_BIND` in force (Docker only), when set. */
  kronn_bind: string | null;
  port: number;
  reachable_ips: DetectedIp[];
  /** A network access token is in force (auth on and a token stored). */
  auth_token_set: boolean;
  /** A TLS-terminating proxy on this machine is declared (Settings or env). */
  tls_terminated_by_proxy: boolean;
  /** The declaration comes from the environment: Settings cannot withdraw it. */
  tls_declared_by_env: boolean;
  /** The proxy's public `https://` origin, the address invites advertise. */
  public_origin: string | null;
  /** The config asks for exposure nothing encrypts: Kronn started on loopback instead. */
  plain_http_blocked: boolean;
  /** Only in the reply to a declaration: the token the local UI must keep. */
  issued_auth_token?: string | null;
}

export const config = {
  getTokens: () => api<ApiKeysResponse>('GET', '/config/tokens'),
  saveApiKey: (req: SaveApiKeyRequest) => api<ApiKeyDisplay>('POST', '/config/api-keys', req),
  deleteApiKey: (id: string) => api<void>('DELETE', `/config/api-keys/${id}`),
  activateApiKey: (id: string) => api<void>('POST', `/config/api-keys/${id}/activate`),
  syncAgentTokens: () => api<string[]>('POST', '/config/sync-agent-tokens'),
  discoverKeys: () => api<DiscoverKeysResponse>('POST', '/config/discover-keys'),
  toggleTokenOverride: (provider: string) => api<boolean>('POST', '/config/toggle-token-override', provider),
  getLanguage: () => api<string>('GET', '/config/language'),
  saveLanguage: (lang: string) => api<void>('POST', '/config/language', lang),
  /** UI locale of the React frontend — persisted backend-side so it survives
   *  Tauri WebView2 localStorage wipes. */
  getUiLanguage: () => api<string>('GET', '/config/ui-language'),
  saveUiLanguage: (lang: string) => api<void>('POST', '/config/ui-language', lang),
  /** STT model ("onnx-community/whisper-tiny" etc.). null = never set. */
  getSttModel: () => api<string | null>('GET', '/config/stt-model'),
  saveSttModel: (modelId: string) => api<void>('POST', '/config/stt-model', modelId),
  /** TTS voices keyed by output language code. */
  getTtsVoices: () => api<Record<string, string>>('GET', '/config/tts-voices'),
  saveTtsVoice: (lang: string, voiceId: string) =>
    api<void>('POST', '/config/tts-voice', { lang, voice_id: voiceId }),
  /** KT-972 — interface preferences mirrored server-side (see lib/uiPreferences). */
  getUiPreferences: () => api<Record<string, string>>('GET', '/ui-preferences'),
  saveUiPreferences: (values: Record<string, string>) => api<void>('PUT', '/ui-preferences', values),
  /** Global context (markdown) injected into discussions. */
  getGlobalContext: () => api<string>('GET', '/config/global-context'),
  saveGlobalContext: (content: string) => api<void>('POST', '/config/global-context', content),
  /** When to inject: "always" | "no_project" | "never". */
  getGlobalContextMode: () => api<string>('GET', '/config/global-context-mode'),
  saveGlobalContextMode: (mode: string) => api<void>('POST', '/config/global-context-mode', mode),
  /** 0.8.7 anti-hallucination mode: "off" | "warn" | "enforce". */
  getAntiHallucinationMode: () => api<string>('GET', '/config/anti-hallucination-mode'),
  saveAntiHallucinationMode: (mode: string) => api<void>('POST', '/config/anti-hallucination-mode', mode),
  getContinualLearningEnabled: () => api<boolean>('GET', '/config/continual-learning-enabled'),
  saveContinualLearningEnabled: (enabled: boolean) =>
    api<void>('POST', '/config/continual-learning-enabled', enabled),
  getScanPaths: () => api<string[]>('GET', '/config/scan-paths'),
  setScanPaths: (paths: string[]) => api<void>('POST', '/config/scan-paths', { paths }),
  /** Sites every Live Page of this Kronn may embed content from (`data-kronn-embed`). */
  getEmbedOrigins: () => api<string[]>('GET', '/config/embed-origins'),
  /** Allow and revoke sites in one change; returns the new list. */
  changeEmbedOrigins: (change: EmbedOriginsChange) => api<string[]>('POST', '/config/embed-origins', change),
  getScanIgnore: () => api<string[]>('GET', '/config/scan-ignore'),
  setScanIgnore: (patterns: string[]) => api<void>('POST', '/config/scan-ignore', patterns),
  /** Default AI doc folder, relative to every project root (KT-263); null = historical detection. */
  getDefaultDocsDir: () => api<string | null>('GET', '/config/default-docs-dir'),
  saveDefaultDocsDir: (dir: string | null) => api<string | null>('POST', '/config/default-docs-dir', dir),
  /** Settings > Workers: the default review-round limit of every launch path (KT-1345). */
  getWorkers: () => api<WorkersConfig>('GET', '/config/workers'),
  saveWorkers: (workers: WorkersConfig) => api<WorkersConfig>('POST', '/config/workers', workers),
  /** The host's KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS (seconds), or null: it only fills an unset bound. */
  getFirstBuildEnvSecs: () => api<number | null>('GET', '/config/workers/first-build-env-secs'),
  getScanDepth: () => api<number>('GET', '/config/scan-depth'),
  setScanDepth: (depth: number) => api<number>('POST', '/config/scan-depth', depth),
  getAgentAccess: () => api<AgentsConfig>('GET', '/config/agent-access'),
  getAgentAccessEffective: () => api<AgentEffectiveAccess[]>('GET', '/config/agent-access/effective'),
  setAgentAccess: (req: SetAgentAccessRequest) => api<void>('POST', '/config/agent-access', req),
  setAgentConcurrency: (req: { agent: AgentType; concurrency: number | null }) => api<void>('POST', '/config/agent-concurrency', req),
  /** KT-1693 — every mode row that has a fallback, and the cooldowns still running. */
  getAgentFallback: () => api<FallbackOverview>('GET', '/config/agent-fallback'),
  clearAgentCooldown: (row: Cooldown) =>
    api<boolean>('POST', '/config/agent-fallback/clear-cooldown', row),
  /** Sets the whole chain of agents that take over, in order, when this one is unavailable (empty cuts it); a loop, an over-long chain or a broader access is refused with the reason. */
  setAgentFallback: (req: SetAgentFallbackRequest) =>
    api<FallbackOverview>('POST', '/config/agent-fallback', req),
  /** KT-1706 — sets (or, with `null`, removes) the fallback of the image or video mode of ComfyUI (`local:comfyui`) or of a named connection (its id); a loop, an over-long chain or another kind of mode is refused with the reason. */
  setConnectionFallback: (req: SetConnectionFallbackRequest) =>
    api<FallbackOverview>('POST', '/config/connection-fallback', req),
  /** Kronn tool executor switch of an HTTP agent (KT-1600): `false` = off, `null` = the default (on). */
  setAgentTools: (req: { agent: AgentType; enabled: boolean | null }) => api<void>('POST', '/config/agent-tools', req),
  setAgentMentionColor: (req: SetAgentMentionColorRequest) =>
    api<void>('POST', '/config/agent-mention-color', req),
  getModelTiers: () => api<ModelTiersConfig>('GET', '/config/model-tiers'),
  setModelTiers: (tiers: ModelTiersConfig) => api<void>('POST', '/config/model-tiers', tiers),
  dbInfo: () => api<DbInfo>('GET', '/config/db-info'),
  /** Where the database's weight sits, one entry per table. Measured with
   *  `dbstat` on demand — never on page load, since it reads the b-trees.
   *  `sizeOnly` skips that walk and answers the file sizes with no table. */
  dbUsage: (options: { sizeOnly?: boolean } = {}) =>
    api<DbUsage>('GET', options.sizeOnly ? '/config/db-usage?tables=false' : '/config/db-usage'),
  /** SQLite online-backup snapshot. Backend writes to
   *  `<data_dir>/backups/kronn-YYYYMMDD-HHMMSS.db`. Returns the
   *  resulting path so the Settings UI can toast it. */
  dbBackup: () => api<DbBackupResponse>('POST', '/db/backup'),
  /** VACUUM: gives freed pages back to the disk. Pauses database writes for
   *  its duration and is refused while a workflow run is in progress. */
  dbCompact: () => api<DbCompaction>('POST', '/db/compact'),
  /** `warning` is set when this machine's recovery.key could not be bundled
   *  (it does not protect the key in use): the exported secrets then cannot be
   *  read elsewhere. */
  exportData: async (): Promise<{ blob: Blob; warning: string | null }> => {
    const res = await strongFetch(`${_apiBase}/api/config/export`, {
      headers: authHeaders(),
    }, '/api/config/export');
    if (!res.ok) throw new Error(`Export failed: ${res.status}`);
    return { blob: await res.blob(), warning: res.headers?.get?.('X-Kronn-Export-Warning') ?? null };
  },
  importData: async (file: File): Promise<ImportResult> => {
    const form = new FormData();
    form.append('file', file);
    const res = await strongFetch(`${_apiBase}/api/config/import`, {
      method: 'POST',
      headers: authHeaders(),
      body: form,
    }, '/api/config/import');
    if (!res.ok) throw new Error(`Import failed: ${res.status}`);
    const json = await res.json();
    if (json.error_code && json.error) throw new ApiRequestError(json.error, json.error_code, json);
    if (json.error) throw new Error(json.error);
    return json.data;
  },
  getNetworkExposure: () => api<NetworkExposure>('GET', '/config/network-exposure'),
  getDesktopPort: () => api<DesktopPortInfo>('GET', '/config/desktop-port'),
  setDesktopPort: (port: number) => api<DesktopPortInfo>('POST', '/config/desktop-port', { port }),
  /** Exposing over plain HTTP is refused by the backend (409) unless a TLS proxy is declared:
   *  declare it in the same call or before. Absent declaration fields are left as they are. */
  setNetworkExposure: (
    exposed: boolean,
    proxy?: { tls_terminated_by_proxy?: boolean; public_origin?: string },
  ) => api<NetworkExposure>('POST', '/config/network-exposure', { exposed, ...proxy }),
  /** P2 recovery passphrase — the encryption key wrapped under an Argon2id
   *  passphrase, so MCP secrets survive total machine/keychain loss. */
  getRecoveryStatus: () => api<RecoveryStatus>('GET', '/config/recovery/status'),
  /** Deletes a kept `config.toml.corrupt.<ts>`; the backend checks again that
   *  every credential in it is verified, and the strong confirmation applies (KT-1594). */
  deleteSetAsideFile: (name: string) =>
    api<void>('DELETE', `/config/recovery/set-aside-files/${encodeURIComponent(name)}`),
  /** Returns the recovery code the user MUST save off-machine. */
  // Replacing an existing passphrase requires the current one (KT-1007).
  setRecovery: (passphrase: string, currentPassphrase?: string, replaceUnverified?: boolean) => api<{ recovery_code: string }>('POST', '/config/recovery/set', {
    passphrase,
    ...(currentPassphrase ? { current_passphrase: currentPassphrase } : {}),
    ...(replaceUnverified ? { replace_unverified: true } : {}),
  }),
  /** Restores the encryption key when the token subsystem is locked. `recoveryCode`
   *  optional — omitted, the local recovery sidecar is used. */
  restoreRecovery: (passphrase: string, recoveryCode?: string) =>
    api<void>('POST', '/config/recovery/restore', { passphrase, recovery_code: recoveryCode || null }),
  /** Re-encrypts secrets imported from another machine under this instance's
   *  key, with that machine's passphrase (the instance key never changes). */
  reencryptImported: (passphrase: string, recoveryCode?: string) =>
    api<ReencryptResponse>('POST', '/config/recovery/reencrypt', { passphrase, recovery_code: recoveryCode || null }),
  /** Key lost for good: keeps the locked secrets in a file, removes them and
   *  starts a new key (discussions, projects and workflows stay). */
  startNewKey: () => api<StartNewKeyResponse>('POST', '/config/recovery/start-new-key'),
  getServerConfig: () => api<ServerConfigPublic>('GET', '/config/server'),
  /** Batch storage weight for the discussions currently on screen. Sparse:
   * an id that holds nothing is absent from `weights`. Never call this to
   * "get everything" — the endpoint refuses an unbounded request. */
  discussionWeights: (discussionIds: string[]) =>
    api<DiscussionWeightsResponse>(
      'GET',
      `/discussion-weights?discussion_ids=${encodeURIComponent(discussionIds.join(','))}`,
    ),
  setServerConfig: (req: { domain?: string; max_concurrent_agents?: number; agent_stall_timeout_min?: number; agent_global_timeout_min?: number; local_agent_global_timeout_min?: number; pseudo?: string; avatar_email?: string; bio?: string; debug_mode?: boolean; discussion_notes_enabled?: boolean; default_model_tier?: 'economy' | 'default' | 'reasoning'; default_summary_strategy?: 'OnDemand' | 'Off'; citation_line_numbers?: boolean; agent_handoffs_enabled?: boolean; agent_handoff_paid_limit?: number; agent_handoff_paid_unlimited?: boolean; agent_handoff_blocked_agents?: AgentType[]; discussion_weight?: DiscussionWeightConfig; execution_variable_retention_days?: number; run_payload_retention_days?: number; run_payload_keep_last_runs?: number; workflow_revisions_kept?: number; run_payload_scheduled_days?: number; run_step_output_max_kib?: number; disk_launch_min_free_gib?: number; disk_sweep_idle_hours?: number; disk_stalled_build_days?: number; disk_worktree_warn_count?: number; disk_worktree_warn_gib?: number; lane_seeds_copy_enabled?: boolean; lane_seeds_adopt_suggested?: boolean; lane_seeds_strong_confirm?: boolean; strong_code_valid_secs?: number; p2p_enabled?: boolean; frontend_origins?: string[]; timezone?: string }) => api<void>('POST', '/config/server', req),
  regenerateAuthToken: () => api<string>('POST', '/config/auth-token/regenerate'),
};

// ─── Contacts ───────────────────────────────────────────────────────────────

export const contacts = {
  /** KT-2369 — each contact with how its link travels (TLS, plain on loopback or not). */
  list: () => api<ContactView[]>('GET', '/contacts'),
  add: (invite_code: string) => api<AddContactResult>('POST', '/contacts', { invite_code }),
  delete: (id: string) => api<void>('DELETE', `/contacts/${id}`),
  inviteCode: () => api<string>('GET', '/contacts/invite-code'),
  // A pairing code (invite code + fresh secret, KT-1650): the only thing that
  // lets another instance add this one as a contact. It pairs a NEW contact;
  // with a `contactId` it is issued for that existing contact (a re-pair) and
  // pairs only it.
  pairingCode: (contactId?: string) =>
    api<string>('POST', '/contacts/pairing-offer', contactId ? { contact_id: contactId } : {}),
  ping: (id: string) => api<boolean>('GET', `/contacts/${id}/ping`),
  networkInfo: () => api<NetworkInfo>('GET', '/contacts/network-info'),
  // KT-2370 — a deleted contact's discussions, offered to the contact paired
  // again under its invite code; given back only by `giveBack` (asks the code).
  formerRooms: () => api<FormerRooms[]>('GET', '/contacts/former-rooms'),
  giveBack: (id: string) => api<string[]>('POST', `/contacts/${encodeURIComponent(id)}/give-back`),
  /** KT-2371 — a chat with this contact, created already shared with it: the new discussion's id. */
  startChat: (id: string) => api<string>('POST', `/contacts/${encodeURIComponent(id)}/chat`),
  /** KT-2448 — a Gravatar image fetched by the backend, `null` when Gravatar
   *  cannot be reached (204): the browser never requests gravatar.com itself.
   *  Any other status (401, 5xx) throws: it says nothing about the avatar. */
  gravatar: async (hash: string, size: number): Promise<Blob | null> => {
    const res = await fetch(`${_apiBase}/api/gravatar/${hash}?s=${size}`, {
      headers: { ...authHeaders() },
    });
    if (res.status === 200) return res.blob();
    if (res.status === 204) return null;
    throw new Error(`avatar: HTTP ${res.status}`);
  },
};

// ─── Projects ───────────────────────────────────────────────────────────────

// `POST /api/projects/:id/migrate-docs` answers with the generated
// MigrateDocsResponse; a failed migration is an API error, not a status.
export type { MigrateDocsResponse, MigrateDocsStatus } from '../types/generated';

export const projects = {
  // The names a strong-confirmation dialog shows (KT-2332).
  list: () => api<Project[]>('GET', '/projects').then(list => {
    rememberSubjectNames('project', list);
    return list;
  }),
  get: (id: string) => api<Project>('GET', `/projects/${id}`).then(project => {
    rememberSubjectNames('project', project ? [project] : []);
    return project;
  }),
  /** KT-1896 — the fields a list changes in place: the favourite. */
  update: (id: string, request: UpdateProjectRequest) =>
    api<Project>('PATCH', `/projects/${encodeURIComponent(id)}`, request),
  /** Where Kronn writes this project's agent files (KT-971). */
  agentFiles: (id: string) =>
    api<ProjectAgentFiles>('GET', `/projects/${encodeURIComponent(id)}/agent-files`),
  validationsAccess: (id: string) =>
    api<ProjectValidationsAccess>('GET', `/projects/${encodeURIComponent(id)}/validations-access`),
  setValidationsAccess: (id: string, access: ValidationsAccess) =>
    api<ProjectValidationsAccess>('PUT', `/projects/${encodeURIComponent(id)}/validations-access`, { access }),
  /** KT-2295 — whether a trust level may open Docker to this project's validations. */
  setValidationsTrustDocker: (id: string, trustDocker: boolean) =>
    api<ProjectValidationsAccess>('PUT', `/projects/${encodeURIComponent(id)}/validations-access`, { trust_docker: trustDocker }),
  /** KT-1750 — what the repository says about who commits and whether to sign off, and what Kronn commits with. */
  commitPolicy: (id: string) =>
    api<ProjectCommitPolicy>('GET', `/projects/${encodeURIComponent(id)}/commit-policy`),
  /** The project's worktree hooks, lane warm-up and commit settings (null: none stored). */
  workspace: (id: string) =>
    api<ProjectWorkspace | null>('GET', `/projects/${encodeURIComponent(id)}/workspace`),
  /** The Rust workspace roots the lane warm-up finds (`.` for the root); empty for another stack. */
  laneWarmRustRoots: (id: string) =>
    api<string[]>('GET', `/projects/${encodeURIComponent(id)}/lane-warm/rust-roots`),
  /** Replaces the whole workspace settings: send every part back (an empty one clears them). */
  setWorkspace: (id: string, workspace: ProjectWorkspace | null) =>
    api<boolean>('PUT', `/projects/${encodeURIComponent(id)}/workspace`, workspace),
  /** Gitignored paths copied into each task worktree, with the last seeding (KT-1438). */
  laneSeeds: (id: string) =>
    api<ProjectLaneSeeds>('GET', `/projects/${encodeURIComponent(id)}/lane-seeds`),
  /** Replaces the list; a secret-looking path comes back in `needs_confirmation` until confirmed. */
  setLaneSeeds: (id: string, seeds: string[], confirmSecretPaths: string[] = []) =>
    api<ProjectLaneSeeds>('PUT', `/projects/${encodeURIComponent(id)}/lane-seeds`, { seeds, confirm_secret_paths: confirmSecretPaths }),
  /** Gitignored directories the project's tracked code references. */
  laneSeedCandidates: (id: string) =>
    api<LaneSeedCandidate[]>('GET', `/projects/${encodeURIComponent(id)}/lane-seeds/candidates`),
  setAgentFiles: (id: string, policy: AgentFilesPolicy) =>
    api<ProjectAgentFiles>('PUT', `/projects/${encodeURIComponent(id)}/agent-files`, { policy }),
  /** Where the project keeps its AI doc, and its own override (KT-263). */
  docsLocation: (id: string) =>
    api<ProjectDocsLocation>('GET', `/projects/${encodeURIComponent(id)}/docs-location`),
  setDocsLocation: (id: string, dir: string | null) =>
    api<ProjectDocsLocation>('PUT', `/projects/${encodeURIComponent(id)}/docs-location`, { dir }),
  repositoryResources: (id: string) =>
    api<ProjectRepositoryResources>('GET', `/projects/${encodeURIComponent(id)}/repository-resources`),
  /** KT-2202 — where the project publishes, and whether a save publishes again. */
  saveRepositorySettings: (id: string, settings: ProjectRepositorySettings) =>
    api<ProjectRepositorySettings>('PUT', `/projects/${encodeURIComponent(id)}/repository-resources/settings`, settings),
  /** KT-2202 — the text of a bundle the repository tracks, to import it. */
  repositoryBundleContent: (id: string, path: string) =>
    api<RepositoryBundleContent>('GET', `/projects/${encodeURIComponent(id)}/repository-bundles/content?path=${encodeURIComponent(path)}`),
  /** Writes the version of this Kronn over a bundle the repository tracks, where it sits. */
  publishRepositoryBundle: (id: string, request: PublishRepositoryBundleRequest) =>
    api<PublishedRepositoryBundle>('POST', `/projects/${encodeURIComponent(id)}/repository-bundles/publish`, request),
  /** The diffs behind one listed resource, built when its Compare sheet opens:
   *  the listing itself only says that the two sides differ. */
  repositoryResourceComparison: (id: string, kind: ProjectRepositoryResourceKind, resourceId: string) =>
    api<RepositoryResourceComparison>(
      'GET',
      `/projects/${encodeURIComponent(id)}/repository-resources/comparison?kind=${encodeURIComponent(kind)}&id=${encodeURIComponent(resourceId)}`,
    ),
  publishRepositoryResource: (id: string, request: PublishProjectRepositoryResourceRequest) =>
    api<ProjectRepositoryResourceMutation>('POST', `/projects/${encodeURIComponent(id)}/repository-resources/publish`, request),
  /** `onNotes`: the connections the imported resource is left to be given. */
  importRepositoryResource: (
    id: string, request: ImportProjectRepositoryResourceRequest, onNotes?: (notes: ConnectionImportNote[]) => void,
  ) => api<ProjectRepositoryResourceMutation>(
    'POST', `/projects/${encodeURIComponent(id)}/repository-resources/import`, request, undefined,
    json => onNotes?.(json.connection_notes ?? []),
  ),
  approveRepositoryResource: (id: string, request: ApproveProjectRepositoryResourceRequest) =>
    api<ProjectRepositoryResourceMutation>('POST', `/projects/${encodeURIComponent(id)}/repository-resources/approve`, request),
  /** Every project's used skills that `default_skill_ids` do not tell — the
   *  native skills "Use in Kronn" pointed at and the ones Kronn published —
   *  for the Automation page's Skills type. */
  usedSkills: () => api<ProjectUsedSkill[]>('GET', '/projects/used-skills'),
  /** KT-2385 — the folder a created or cloned project goes in: its own once the
   *  name (or the clone URL) gives one; null while Kronn has none. */
  newFolder: (typed: { name?: string; url?: string } = {}) => {
    const query = new URLSearchParams();
    if (typed.name?.trim()) query.set('name', typed.name.trim());
    if (typed.url?.trim()) query.set('url', typed.url.trim());
    const qs = query.toString();
    return api<string | null>('GET', `/projects/new-folder${qs ? `?${qs}` : ''}`);
  },
  /** The `SKILL.md` of one of those, read from the repository when its sheet
   *  opens. */
  usedSkillFile: (id: string, relativePath: string) =>
    api<ProjectSkillFile>(
      'GET',
      `/projects/${encodeURIComponent(id)}/repository-resources/skills/content?relative_path=${encodeURIComponent(relativePath)}`,
    ),
  useNativeSkill: (id: string, request: RepositoryNativeSkillRequest) =>
    api<ProjectRepositoryResourceMutation>('POST', `/projects/${encodeURIComponent(id)}/repository-resources/skills/use`, request),
  copyNativeSkill: (id: string, request: RepositoryNativeSkillRequest) =>
    api<ProjectRepositoryResourceMutation>('POST', `/projects/${encodeURIComponent(id)}/repository-resources/skills/copy`, request),
  /** "Migrate everything to .agents/skills": the recap first (read-only)… */
  skillMigrationPlan: (id: string) =>
    api<SkillMigrationPlan>('GET', `/projects/${encodeURIComponent(id)}/repository-resources/skills/migration`),
  /** …then the move, with the version the user chose for each conflict. It
   *  writes to the working tree and never commits. */
  migrateSkills: (id: string, request: SkillMigrationRequest) =>
    api<SkillMigrationResult>('POST', `/projects/${encodeURIComponent(id)}/repository-resources/skills/migrate`, request),
  dockerStatus: (id: string) => api<ProjectDockerStatus>('GET', `/projects/${id}/docker`),
  dockerRunning: () => api<ProjectDockerRunningSummary>('GET', '/projects/docker-running'),
  dockerAction: (id: string, action: ProjectDockerAction, service?: string) =>
    api<ProjectDockerStatus>('POST', `/projects/${id}/docker`, { action, service: service ?? null }),
  dockerLogs: (id: string, service: string, tail = 200) =>
    api<ProjectDockerLogs>('GET', `/projects/${id}/docker/logs?service=${encodeURIComponent(service)}&tail=${tail}`),
  scan: () => api<DetectedRepo[]>('POST', '/projects/scan'),
  /** "Hide" in Detect repositories (KT-1684): the scan never offers this path again. */
  hideScanned: (path: string) => api<void>('POST', '/projects/scan/hide', { path }),
  create: (repo: DetectedRepo) => api<Project>('POST', '/projects', repo),
  addFolder: (req: { path: string; name?: string }) => api<Project>('POST', '/projects/add-folder', req),
  bootstrap: (req: BootstrapProjectRequest) => api<BootstrapProjectResponse>('POST', '/projects/bootstrap', req),
  /** Migrate the project's legacy `ai/` directory to the new `docs/`
   *  convention (`ai/index.md` → `docs/AGENTS.md`, internal refs rewritten,
   *  optional symlink for retro-compat). Idempotent — re-running on an
   *  already-migrated project returns `status: "already_migrated"`. */
  migrateDocs: (id: string, req: { create_symlink?: boolean }) =>
    api<MigrateDocsResponse>('POST', `/projects/${id}/migrate-docs`, req),
  delete: (id: string, hard?: boolean) => api<void>('DELETE', `/projects/${id}${hard ? '?hard=true' : ''}`),
  /** Template v2 merge into an already-documented repo (KT-1172): the
   *  read-only correspondence table, computed on the checkout. */
  templateMergePlan: (id: string) =>
    api<TemplateMergeView>('GET', `/projects/${encodeURIComponent(id)}/template-merge/plan`),
  /** Apply the merge in its worktree; a second call resumes the same worktree. */
  templateMergeStart: (id: string, base: MergeBase) =>
    api<TemplateMergeView>('POST', `/projects/${encodeURIComponent(id)}/template-merge`, { base } satisfies TemplateMergeRequest),
  /** Commit only these proposed files on the merge branch. */
  templateMergeAccept: (id: string, paths: string[]) =>
    api<TemplateMergeAccepted>('POST', `/projects/${encodeURIComponent(id)}/template-merge/accept`, { paths } satisfies TemplateMergeAcceptRequest),
  /** Drop the merge worktree; the checkout is untouched. */
  templateMergeDiscard: (id: string) =>
    api<void>('DELETE', `/projects/${encodeURIComponent(id)}/template-merge`),
  /** KT-1166 — what reinstalling the template files would replace (read-only). */
  templateReinstallPlan: (id: string) =>
    api<TemplateReinstallPlan>('GET', `/projects/${encodeURIComponent(id)}/template-reinstall/plan`),
  /** Back up, then replace the template's own files; refused while an audit runs. */
  templateReinstall: (id: string, paths: string[]) =>
    api<TemplateReinstallReport>('POST', `/projects/${encodeURIComponent(id)}/template-reinstall`, { paths } satisfies TemplateReinstallRequest),
  clone: (req: CloneProjectRequest) => api<CloneProjectResponse>('POST', '/projects/clone', req),
  discoverRepos: (req?: DiscoverReposRequest) => api<DiscoverReposResponse>('POST', '/projects/discover-repos', req ?? { source_ids: [] }),
  installTemplate: (id: string) => api<AiAuditStatus>('POST', `/projects/${id}/install-template`),
  /** 0.8.7 — check whether the anti-hallu canonical section is present
   *  in `docs/AGENTS.md`. Frontend uses this to decide between the
   *  "✓ Anti-hallu v1" badge (present) and the "⚠ inject" CTA. */
  antiHalluStatus: (id: string) =>
    api<{ present: boolean; audit_date?: string | null; file_exists: boolean }>(
      'GET',
      `/projects/${id}/anti-hallu/status`,
    ),
  /** 0.8.7 — inject the anti-hallu canonical section into `docs/AGENTS.md`.
   *  Idempotent. Returns `result: "inserted" | "refreshed" | "noop" | "missing"`. */
  injectAntiHallu: (id: string) =>
    api<{ status: 'ok' | 'error'; result: 'inserted' | 'refreshed' | 'noop' | 'missing'; error?: string }>(
      'POST',
      `/projects/${id}/anti-hallu/inject`,
    ),
  /** 0.8.7 — re-sync the redirector files (CLAUDE.md, GEMINI.md, …) from
   *  the binary templates into the project. Idempotent : already-present
   *  files are NOT overwritten. */
  syncRedirectors: (id: string) =>
    api<{ status: 'ok' | 'partial'; created: string[]; already_present: string[]; failed: string[] }>(
      'POST',
      `/projects/${id}/redirectors/sync`,
    ),
  auditInfo: (id: string) => api<{ files: { path: string; filled: boolean }[]; todos: { file: string; line: number; text: string }[] }>('GET', `/projects/${id}/audit-info`),
  contextAudit: (id: string) => api<ContextAuditResponse>('GET', `/projects/${id}/context-audit`),
  acceptContextBaseline: (id: string) =>
    api<ContextAuditResponse>('POST', `/projects/${id}/context-audit/baseline`),
  auditEvidence: (id: string) => api<AuditEvidenceResponse>('GET', `/projects/${id}/audit-evidence`),
  attestDocumentation: (id: string) =>
    api<AuditEvidenceResponse>('POST', `/projects/${id}/audit-attestation`, { confirmed: true }),
  /** Bring back a `docs/.kronn.json` another commit carries (never overwrites). */
  restoreAuditState: (id: string, commit: string) =>
    api<AuditEvidenceResponse>('POST', `/projects/${id}/audit-state/restore`, { commit }),
  /** Recent runs, their steps and the branch's recorded audits, in one request. */
  auditTimeline: (id: string) => api<AuditTimelineData>('GET', `/projects/${id}/audit-timeline`),
  validateAudit: (id: string) => api<AiAuditStatus>('POST', `/projects/${id}/validate-audit`),
  /** KT-1122 — the server's verdict on validating the latest run (the one parser). */
  validationState: (id: string) => api<ValidationState>('GET', `/projects/${id}/validation-state`),
  markBootstrapped: (id: string) => api<AiAuditStatus>('POST', `/projects/${id}/mark-bootstrapped`),
  cancelAudit: (id: string) => api<AiAuditStatus>('POST', `/projects/${id}/cancel-audit`),
  /** KT-1131 — a human accepts a failed step of the latest interrupted run. */
  acceptAuditStep: (id: string, runId: string, step: number, reason: string | null, overrideUnsound?: boolean) =>
    api<AcceptAuditStepResponse>('POST', `/projects/${id}/audit-runs/${runId}/steps/${step}/accept`, {
      reason,
      ...(overrideUnsound ? { override_unsound: true } : {}),
    }),
  /** KT-1134 — settle runs no worker runs any more and release an orphaned lease. */
  auditRunsCleanup: () => api<number>('POST', '/audit-runs/cleanup'),
  /**
   * Returns the live progress of an in-flight audit for this project, or
   * `null` when nothing is running. Polled by ProjectCard every 2 s when a
   * local checkpoint indicates an audit was in-flight before navigation —
   * the server-side process keeps running regardless of the SSE client.
   */
  auditStatus: (id: string) => api<AuditProgress | null>('GET', `/projects/${id}/audit-status`),
  /**
   * 0.8.3 (#288) — fleet-wide list of audits currently in progress
   * across every project. Powers the Projets nav badge and the
   * activity bell (KT-1658). Returns `[]` when nothing is running.
   */
  auditStatusAll: () => api<AuditProgress[]>('GET', '/audit-status'),
  /**
   * 0.8.3 (#311) — fetch the most-recent resumable audit run for the
   * project, or `null`. Resumable = status='Interrupted'. Used by
   * ProjectCard to flip the "Lancer l'audit" button to "Reprendre Step
   * N/M" and pass `resume_run_id` in the launch request — the server
   * derives the kind + checkpoint from that row, so the frontend never
   * grafts a stale selector kind onto a resumed run.
   */
  auditResumable: (id: string) =>
    api<{
      id: string;
      kind: AuditKind;
      /** KT-931 — the NUMBER of steps that succeeded, not a position in the
       *  chain: a step that failed in the middle leaves later ones done. */
      last_completed_step: number;
      /** KT-931 — the steps a resume re-runs (failed or never run), 1-based.
       *  Absent from a backend that predates it. */
      steps_to_redo?: number[];
      started_at: string;
      /** KT-1320 — how the run was launched: a retry or a resume runs on the
       *  same agent, tier and connection unless the human picks another. */
      agent_type?: string;
      tier?: string;
      connection_id?: string;
      requested_model?: string;
      /** KT-1199 — the run is the one a colleague committed in the
       *  repository, not a row of this instance: the launch adopts it. */
      from_repository?: boolean;
    } | null>(
      'GET', `/projects/${id}/audit-resumable`,
    ),
  /** Newest run of any status, newest Completed run, steps a resume redoes
   *  and whether the lease is orphaned (KT-1210). */
  auditLatest: (id: string) =>
    api<AuditLatest>('GET', `/projects/${id}/audit-latest`),
  /**
   * 0.8.4 (#298) — recent audit history (Full + sub-audits combined),
   * newest first. Powers the chip strip on the recap panel so the user
   * can switch between past audits and see each one's per-step
   * breakdown. Server-capped at 20 entries.
   */
  auditHistory: (id: string) =>
    api<Array<{
      id: string;
      project_id: string;
      kind: string;
      agent_type: string;
      started_at: string;
      ended_at?: string | null;
      duration_ms?: number | null;
      status: string;
      td_total: number;
      health_score?: number | null;
    }>>('GET', `/projects/${id}/audit-history`),
  /**
   * 0.8.4 (#298) — per-step metrics for the audit recap panel.
   * Returns one row per step (1..N) with duration_ms, step_tokens,
   * cumulative_tokens, cli_success + the optional step_warning. Empty
   * Vec for legacy runs (pre-0.8.4) or runs with no recorded steps.
   */
  /** KT-977 — the Full audit's steps in run order, known before any run. KT-1603: targets sit under the project's docs root. */
  auditSteps: (projectId: string) =>
    api<AuditStepInfo[]>('GET', `/audit/steps?project_id=${encodeURIComponent(projectId)}`),
  /** KT-1084 — an audit run's tokens and cost per phase (briefing, audit, validation) and in total. */
  auditRunCost: (runId: string) => api<AuditRunCost>('GET', `/audit-runs/${runId}/cost`),
  auditRunSteps: (runId: string) =>
    api<Array<{
      audit_run_id: string;
      step_index: number;
      file_label: string;
      started_at: string;
      ended_at?: string | null;
      duration_ms?: number | null;
      step_tokens?: number | null;
      cumulative_tokens?: number | null;
      cli_success: boolean;
      step_warning?: string | null;
      step_repaired_from_template: boolean;
      unchanged?: boolean;
      accepted_at?: string | null;
      accepted_by?: string | null;
      accepted_reason?: string | null;
    }>>('GET', `/audit-runs/${runId}/steps`),
  /**
   * 0.8.4 (#294) — cross-agent memory source bindings.
   * Returns every disc currently bound to a (source_agent, source_session_id)
   * pair. The DiscussionsPage sidebar fetches this once at mount to
   * decorate disc rows with a "bound to X" badge + drive the source-filter
   * dropdown. A binding is not an import — see `discImports` (KT-74).
   */
  discSources: () =>
    api<Array<{
      disc_id: string;
      source_agent: string;
      source_session_id: string;
      imported_at?: string | null;
      diverged_at?: string | null;
    }>>('GET', '/disc/sources'),
  /**
   * KT-74 — provenance of discussions imported from a portable bundle. A
   * bundle exported before the envelope carried an identity yields null
   * pseudo/avatar: a real import by an unknown person, which the UI shows
   * without an author rather than filling in a placeholder.
   */
  discImports: () =>
    api<DiscussionImportProvenance[]>('GET', '/disc/imports'),
  /**
   * 0.8.4 (#294) — per-disc source binding + full history chain.
   * Used by ChatHeader tooltip to render "first owned by CC sess A,
   * then Cursor sess B, …".
   */
  discSourceDetail: (id: string) =>
    api<{
      current?: {
        disc_id: string;
        source_agent: string;
        source_session_id: string;
        imported_at?: string | null;
        diverged_at?: string | null;
      } | null;
      history: Array<{
        source_agent: string;
        source_session_id: string;
        linked_at: string;
        unlinked_at?: string | null;
      }>;
    }>('GET', `/discussions/${id}/source`),
  checkDrift: (id: string) => api<DriftCheckResponse>('GET', `/projects/${id}/drift`),
  /** KT-1207 — « Vérifié, inchangé »: these stale sections still hold. */
  acknowledgeDrift: (id: string, sections: string[], shownPaths: { doc: string; section: string; path: string }[] = []) =>
    api<DriftCheckResponse>('POST', `/projects/${id}/drift/acknowledge`, { sections, shown_paths: shownPaths }),
  citationDrift: (id: string) => api<CitationDriftResponse>('GET', `/projects/${id}/citation-drift`),
  acknowledgeCitations: (id: string, doc: string) =>
    api<SectionCitations>('POST', `/projects/${id}/citation-drift/acknowledge`, { doc }),
  /** KT-1079 — docs a human validated, and those Kronn changed since. */
  docProvenance: (id: string, detail = false) =>
    api<DocProvenanceReport>('GET', `/projects/${id}/doc-provenance${detail ? '?detail=true' : ''}`),
  /** KT-1079 — « Confirmer »: an empty list confirms every doc to reconfirm. */
  confirmDocProvenance: (id: string, docs: string[]) =>
    api<DocProvenanceReport>('POST', `/projects/${id}/doc-provenance/confirm`, { docs }),
  /** KT-1489 — « Valider cette version »: no agent; refused with the citations to correct when some are broken. */
  validateCurrentDocs: (id: string) =>
    api<ValidateVersionOutcome>('POST', `/projects/${id}/validate-current-docs`),
  /** KT-1168 — what « Revalider l'audit » would do, computed without writing. */
  revalidationPlan: (id: string) => api<RevalidationPlan>('GET', `/projects/${id}/revalidation`),
  getBriefing: (id: string) => api<string | null>('GET', `/projects/${id}/briefing`),
  setBriefing: (id: string, notes: string | null) => api<void>('PUT', `/projects/${id}/briefing`, { notes }),
  /** KT-1196 — the saved briefing as the form's answers; `null` before the first save. */
  savedBriefing: (id: string) => api<SavedBriefing | null>('GET', `/projects/${id}/briefing/answers`),
  startBriefing: (id: string, agent: AgentType, tier?: ModelTier) =>
    api<{ discussion_id: string }>('POST', `/projects/${id}/start-briefing`, { agent, tier }),
  /**
   * 0.8.4 (#285) — désagentified briefing. POST the 6 answers and
   * the server writes `docs/briefing.md` + persists DB notes without
   * spawning a discussion / LLM call. Coexists with `startBriefing`.
   */
  saveBriefing: (id: string, form: {
    purpose: string; team: string; maturity: string;
    dependencies: string; traps: string; additional: string;
    /** KT-1173 — closed project cards, written to `docs/project.md` by the audit. */
    project?: BriefingProjectAnswers;
    /** KT-1167 — after a successful Full audit, turn the TDs into Kronn tasks. */
    td_to_tasks?: boolean;
    /** KT-1183 — experimental cross-agent audit: 2 or 3 agents, empty = off. */
    cross_audit_agents?: AgentType[];
    /** KT-999 — documentation locations, their state and sources of truth. */
    existing_docs?: BriefingDocsAnswers;
    /** KT-1193 — rules and bans, written to the coding-rules doc and checked by the audit. */
    project_rules?: BriefingProjectRules;
    /** KT-1192 — the AI doc folder, relative to the project root. */
    docs_dir?: string;
    /** KT-1192 — the human's explicit choice to move existing docs to `legacy/`. */
    move_existing_to_legacy?: boolean;
  }) => api<boolean>('POST', `/projects/${id}/save-briefing`, form),
  /** KT-1183 — the cross-agent audit's cost range, scaled from the last measured run. */
  crossAuditEstimate: (id: string, agents: number) =>
    api<CrossAuditEstimate>('GET', `/projects/${id}/audit/cross-estimate?agents=${agents}`),
  /** KT-999 — documentation locations found in the repository, with their last commit date. */
  briefingDocs: (id: string) => api<BriefingDetectedDoc[]>('GET', `/projects/${id}/briefing/docs`),
  /** KT-999 — a location typed by hand; rejected (400) outside the repository or when missing. */
  checkBriefingDoc: (id: string, path: string) =>
    api<BriefingDetectedDoc>('POST', `/projects/${id}/briefing/docs/check`, { path }),
  /** KT-1192 — the pre-filled « Dossier de la documentation IA ». */
  briefingDefaults: (id: string) =>
    api<BriefingDefaults>('GET', `/projects/${encodeURIComponent(id)}/briefing-defaults`),
  /** KT-1167 — the project's TD sheets as Kronn tasks; a re-click creates nothing. */
  convertTdTasks: (id: string) => api<TdTasksOutcome>('POST', `/projects/${id}/audit/td-tasks`),
  /** KT-982 — the review of the audit's tech-debt sheets. */
  auditTds: (id: string) => api<TdReviewList>('GET', `/projects/${id}/audit/tds`),
  decideTds: (id: string, items: TdDecisionItem[]) =>
    api<TdDecideOutcome>('POST', `/projects/${id}/audit/tds/decide`, { items } satisfies TdDecideRequest),
  createTdTask: (id: string, tdId: string) =>
    api<TdTasksOutcome>('POST', `/projects/${id}/audit/tds/${encodeURIComponent(tdId)}/task`),
  tdTalk: (id: string, tdId: string) =>
    api<TdTalk>('GET', `/projects/${id}/audit/tds/${encodeURIComponent(tdId)}/talk`),
  startTdTalk: (id: string, tdId: string, request: TdTalkRequest) =>
    api<TdTalkStart>('POST', `/projects/${id}/audit/tds/${encodeURIComponent(tdId)}/talk`, request),
  setDefaultSkills: (id: string, skillIds: string[]) => api<boolean>('PUT', `/projects/${id}/default-skills`, skillIds),
  setDefaultProfile: (id: string, profileId: string | null) => api<boolean>('PUT', `/projects/${id}/default-profile`, { profile_id: profileId }),
  /** 0.8.3 — Replace the project's linked_repos list. The backend
   *  validates kind ∈ {api, iac, design, shared-lib, docs, other},
   *  non-empty name + location, max 20 entries. Atomic replace —
   *  no per-row CRUD. */
  setLinkedRepos: (id: string, repos: LinkedRepo[]) => api<boolean>('PUT', `/projects/${id}/linked-repos`, repos),
  /** Whether this project's agents receive a GitHub token (D2). Never returns a token. */
  githubConnection: (id: string) =>
    api<ProjectGithubConnection>('GET', `/projects/${encodeURIComponent(id)}/github`),
  setGithubConnection: (id: string, body: SetProjectGithubConnectionRequest) =>
    api<ProjectGithubConnection>('PUT', `/projects/${encodeURIComponent(id)}/github`, body),
  refreshGithubScope: (id: string) =>
    api<ProjectGithubConnection>('POST', `/projects/${encodeURIComponent(id)}/github/scope`),
  /** 0.8.6 (#27) — autocomplete picker source. Returns OTHER
   *  Kronn-known projects (excluding the current one) sorted by
   *  proximity (same-parent dir first, then alphabetical). Free-text
   *  location entry stays supported for off-Kronn repos. */
  /** KT-999 — the AI doc each linked repo really has. */
  linkedReposDocs: (id: string) => api<LinkedRepoDocStatus[]>('GET', `/projects/${id}/linked-repos/docs`),
  linkedReposCandidates: (id: string) =>
    api<Array<{ id: string; name: string; path: string; proximity_hint: string }>>('GET', `/projects/${id}/linked-repos/candidates`),
  listAiFiles: (id: string) => api<AiFileNode[]>('GET', `/projects/${id}/ai-files`),
  readAiFile: (id: string, path: string) => api<AiFileContent>('GET', `/projects/${id}/ai-file?path=${encodeURIComponent(path)}`),
  searchAiFiles: (id: string, q: string) => api<AiSearchResult[]>('GET', `/projects/${id}/ai-search?q=${encodeURIComponent(q)}`),
  /** KT-605 — one directory at a time. `path` absent is the root; `shallow`
   *  returns that level's entries with their own children left unlisted, which
   *  is what the tree asks for when a folder is opened. Without them the
   *  endpoint walked the whole repository on every call and stopped, silently,
   *  at `MAX_SOURCE_FILES`. */
  listSourceFiles: (id: string, shallow = false, path?: string) => {
    const query = new URLSearchParams();
    if (shallow) query.set('shallow', 'true');
    if (path) query.set('path', path);
    const suffix = query.toString();
    return api<SourceDirectoryListing>(
      'GET',
      `/projects/${id}/source-files${suffix ? `?${suffix}` : ''}`,
    );
  },
  readSourceFile: (id: string, path: string) => api<AiFileContent>('GET', `/projects/${id}/source-file?path=${encodeURIComponent(path)}`),
  searchSourceFiles: (id: string, q: string) => api<AiSearchResult[]>('GET', `/projects/${id}/source-search?q=${encodeURIComponent(q)}`),
  getSourceExclusions: (id: string) => api<string[]>('GET', `/projects/${id}/source-exclusions`),
  setSourceExclusions: (id: string, paths: string[]) =>
    api<string[]>('PUT', `/projects/${id}/source-exclusions`, paths),
  gitBlame: (id: string, path: string) => api<GitBlameResponse>('GET', `/projects/${id}/git-blame?path=${encodeURIComponent(path)}`),
  /** KT-67 — the commit behind an annotated line: metadata, message and the
   *  branches containing it. Never the patch: this feeds a popover, and a merge
   *  commit's diff would be megabytes. */
  gitCommitDetail: (id: string, sha: string) =>
    api<GitCommitDetail>('GET', `/projects/${id}/git-commit?sha=${encodeURIComponent(sha)}`),
  /** KT-75 — the commit's own patch (parent → commit), for the temporary tab. */
  gitCommitPatch: (id: string, sha: string) =>
    api<GitCommitPatch>('GET', `/projects/${id}/git-commit-patch?sha=${encodeURIComponent(sha)}`),
  gitBranches: (id: string) => api<GitBranchesResponse>('GET', `/projects/${id}/git-branches`),
  gitSwitchBranch: (id: string, branch: string) =>
    api<{ branch: string }>('POST', `/projects/${id}/git-switch`, { branch }),
  gitStatus: (
    id: string,
    refreshLanguages = false,
    commitOffset?: number,
    commitLimit?: number,
    skipPrLookup = false,
  ) => {
    const query = new URLSearchParams();
    if (refreshLanguages) query.set('refresh', 'true');
    if (skipPrLookup) query.set('skip_pr_lookup', 'true');
    if (commitOffset != null) query.set('commit_offset', String(commitOffset));
    if (commitLimit != null) query.set('commit_limit', String(commitLimit));
    const suffix = query.size > 0 ? `?${query.toString()}` : '';
    return api<GitStatusResponse>('GET', `/projects/${id}/git-status${suffix}`);
  },
  dependencyUpdates: (id: string, refresh = false) =>
    api<DependencyUpdateSummary>('GET', `/projects/${id}/dependency-updates${refresh ? '?refresh=true' : ''}`),
  setDependencyMonitoring: (id: string, intervalDays: number | null) =>
    api<{ interval_days: number | null }>(
      'PUT',
      `/projects/${id}/dependency-updates`,
      { interval_days: intervalDays },
    ),
  gitDiff: (id: string, path: string, committed = false) => api<{ path: string; diff: string }>('GET', `/projects/${id}/git-diff?path=${encodeURIComponent(path)}${committed ? '&committed=true' : ''}`),
  gitCreateBranch: (id: string, req: { name: string }) => api<{ branch: string }>('POST', `/projects/${id}/git-branch`, req),
  gitCommit: (id: string, req: { files: string[]; message: string; amend?: boolean; sign?: boolean }) => api<{ hash: string; message: string }>('POST', `/projects/${id}/git-commit`, req),
  gitPush: (id: string) => api<{ success: boolean; message: string }>('POST', `/projects/${id}/git-push`, {}),
  createPr: (id: string, req: { title: string; body?: string; base?: string }) => api<{ url: string }>('POST', `/projects/${id}/git-pr`, req),
  prTemplate: (id: string) => api<{ template: string; source: string }>('GET', `/projects/${id}/pr-template`),
  exec: (id: string, command: string) => api<{ stdout: string; stderr: string; exit_code: number }>('POST', `/projects/${id}/exec`, { command }),
  remapPath: (id: string, path: string) => api<void>('POST', `/projects/${id}/remap-path`, { path }),
  // Recover a project whose path no longer resolves: re-clone its repo_url
  // locally (using the linked Git credentials) and re-point the project at
  // the clone. `parent_dir` optional — the server picks an existing location.
  cloneAndRemap: (id: string, req: CloneAndRemapRequest = { parent_dir: null }) =>
    api<CloneAndRemapResponse>('POST', `/projects/${id}/clone-and-remap`, req),

  /** Stream a partial re-audit for stale sections via SSE */
  partialAuditStream: async (
    id: string,
    req: { agent: AgentType; tier?: ModelTier; steps: number[]; connection_id?: string; model?: string; accept_unverified_agents?: boolean },
    handlers: {
      onStepStart: (step: number, total: number, file: string) => void;
      onChunk: (text: string, step: number) => void;
      onStepDone: (step: number, success: boolean) => void;
      /** A fully-successful partial creates a validation discussion scoped
       * to the refreshed sections (A5) — fired before `done`. */
      onValidationCreated?: (discussionId: string) => void;
      /** A step whose target did not change after all gates passed —
       * additive; the step still closes with its own step_done. */
      onStepUnchanged?: (step: number, file: string) => void;
      /** The running step's latest actions, at most once a second. */
      onActivity?: (step: number, recent: AuditRecentActivity) => void;
      /** NON-terminal per-step failure: the step closes with its own
       * `step_done failed` and the loop continues — never terminal cleanup. */
      onStepError?: (error: string, step?: number) => void;
      /** NON-terminal warning after a committed run (e.g. baseline write
       * failed post-Completed) — `done` still follows and stays coherent. */
      onWarning?: (message: string) => void;
      /** The briefing asks for the cross-agent audit, but a partial refresh
       * runs every step single-agent. Informational, fired after `start`. */
      onSingleAgent?: () => void;
      /** Typed terminal payload (matrix v2): `complete` | `interrupted` |
       * `no_change` + the exact requested-steps partition. Undefined on a
       * user abort (fetch cancelled before any done event). */
      onDone: (info?: PartialDoneInfo) => void;
      /** TERMINAL: the stream is over after this fires — onDone is sealed
       * and never follows (no double cleanup). `errorCode` is the backend's
       * typed kind of the refusal, when it sends one. */
      onError: (error: string, errorCode?: string) => void;
    },
    signal?: AbortSignal,
  ) => {
    let finished = false;
    // Canonical step list carried by the `start` event: the backend
    // de-positionalizes/dedups the requested steps against the baseline
    // (reorder re-route by ai_file), so the terminal partition is defined
    // over THIS list, never over the raw `req.steps`.
    let canonicalSteps: number[] | null = null;
    const done = (info?: PartialDoneInfo) => {
      if (!finished) { finished = true; handlers.onDone(info); }
    };
    // Terminal error: seal `finished` so the stream-close onDone is a no-op —
    // onError owns the cleanup, a second callback would double the toasts.
    const fail = (error: string, errorCode?: string) => {
      if (finished) return;
      finished = true;
      // The code is passed only when the backend sent one.
      if (errorCode === undefined) handlers.onError(error);
      else handlers.onError(error, errorCode);
    };

    await fetchAndParseSSE(
      `${_apiBase}/api/projects/${id}/partial-audit`,
      { method: 'POST', headers: { 'Content-Type': 'application/json', ...authHeaders() }, body: JSON.stringify(req), ...(signal && { signal }) },
      {
        onEvent: (type, payload) => {
          const p = payload as AuditSseEvent;
          switch (type) {
            case 'start': {
              const rs = (payload as Record<string, unknown>)['requested_steps'];
              if (isStepList(rs)) canonicalSteps = rs;
              break;
            }
            case 'step_start': handlers.onStepStart((p.progress ?? p.step) as number, p.total as number, p.file as string); break;
            case 'chunk': handlers.onChunk(p.text as string, p.step as number); break;
            case 'step_done': handlers.onStepDone(p.step as number, p.success as boolean); break;
            case 'validation_created': handlers.onValidationCreated?.(p.discussion_id as string); break;
            case 'step_unchanged': handlers.onStepUnchanged?.(p.step as number, p.file as string); break;
            case 'activity':
              if (typeof p.step === 'number' && p.recent && Array.isArray(p.recent.entries)) handlers.onActivity?.(p.step, p.recent);
              break;
            // NON-terminal: the step closes with its own `step_done failed`
            // and the pipeline continues — terminal cleanup here would race
            // the `done interrupted` that follows.
            case 'step_error': handlers.onStepError?.(p.error ?? 'Step error', p.step); break;
            case 'warning': handlers.onWarning?.(p.message ?? 'Audit warning'); break;
            case 'single_agent': handlers.onSingleAgent?.(); break;
            case 'done': {
              // Runtime-validated: a malformed terminal payload must never
              // read as success.
              if (canonicalSteps === null) {
                fail('Malformed audit stream: done before start');
                break;
              }
              const info = parsePartialDone(payload as Record<string, unknown>, canonicalSteps);
              if (typeof info === 'string') { fail(info); }
              else { done(info); }
              break;
            }
            case 'error': fail(p.error ?? 'Unknown error', p.error_code); break;
          }
        },
        // Stream closure: a user abort stays the clean no-payload done; an
        // EOF WITHOUT a terminal event (backend crash, proxy cut) must not
        // read as a normal ending — the terminal seal cannot be bypassed by
        // simply closing the socket.
        onDone: () => {
          if (signal?.aborted) { done(); return; }
          fail('Audit stream closed before a terminal event');
        },
        onError: fail,
      },
    );
  },
  /** KT-1168 — « Revalider l'audit »: re-anchors moved citations, then runs
   * the owning audit steps of the broken sections (partial pipeline). A
   * relaunch resumes: the backend recomputes the plan every time. */
  revalidateAuditStream: async (
    id: string,
    req: RevalidateAuditRequest & { deterministic_only?: boolean },
    handlers: {
      onReanchored?: (doc: string, count: number) => void;
      onStepStart?: (step: number, total: number, file: string) => void;
      onStepDone?: (step: number, success: boolean) => void;
      onWarning?: (message: string) => void;
      /** TERMINAL: the run was stopped; nothing else follows. */
      onCancelled: () => void;
      /** TERMINAL. Undefined on a user abort. */
      onDone: (info?: RevalidationDoneInfo) => void;
      /** TERMINAL. `errorCode` is the backend's typed kind of the refusal. */
      onError: (error: string, errorCode?: string) => void;
    },
    signal?: AbortSignal,
  ) => {
    let finished = false;
    let canonicalSteps: number[] | null = null;
    const seal = (f: () => void) => { if (!finished) { finished = true; f(); } };
    await fetchAndParseSSE(
      `${_apiBase}/api/projects/${id}/revalidate-audit`,
      { method: 'POST', headers: { 'Content-Type': 'application/json', ...authHeaders() }, body: JSON.stringify(req), ...(signal && { signal }) },
      {
        onEvent: (type, payload) => {
          const p = payload as Record<string, unknown>;
          switch (type) {
            case 'start':
              if (isStepList(p['requested_steps'])) canonicalSteps = p['requested_steps'];
              break;
            case 'reanchored':
              handlers.onReanchored?.(String(p['doc'] ?? ''), Number(p['count'] ?? 0));
              break;
            case 'step_start':
              handlers.onStepStart?.(Number(p['progress'] ?? p['step']), Number(p['total']), String(p['file'] ?? ''));
              break;
            case 'step_done': handlers.onStepDone?.(Number(p['step']), p['success'] === true); break;
            case 'warning': handlers.onWarning?.(String(p['message'] ?? 'Revalidation warning')); break;
            case 'cancelled': seal(handlers.onCancelled); break;
            case 'done': {
              if (p['status'] === 'clean' || p['status'] === 'todo') {
                const status = p['status'];
                seal(() => handlers.onDone({ kind: 'deterministic', status, reanchored: Number(p['reanchored'] ?? 0) }));
                break;
              }
              if (canonicalSteps === null) { seal(() => handlers.onError('Malformed revalidation stream: done before start')); break; }
              const info = parsePartialDone(p, canonicalSteps);
              if (typeof info === 'string') seal(() => handlers.onError(info));
              else seal(() => handlers.onDone({ kind: 'agent', info }));
              break;
            }
            case 'error': {
              const message = String(p['error'] ?? 'Unknown error');
              // The code is passed only when the backend sent one.
              if (typeof p['error_code'] === 'string') seal(() => handlers.onError(message, p['error_code'] as string));
              else seal(() => handlers.onError(message));
              break;
            }
          }
        },
        onDone: () => {
          if (signal?.aborted) { seal(() => handlers.onDone()); return; }
          seal(() => handlers.onError('Revalidation stream closed before a terminal event'));
        },
        onError: (error) => seal(() => handlers.onError(error)),
      },
    );
  },
  /** Stream the full audit (template + audit + validation discussion) via SSE */
  fullAuditStream: async (
    id: string,
    req: LaunchAuditRequest,
    handlers: {
      onTemplateInstalled: (installed: boolean) => void;
      onLegacyDocsMigrated?: (report: LegacyDocsMigrationReport) => void;
      /**
       * 0.8.3 (#274) — first event in the audit loop. Carries the
       * total step count + the wallclock start so the frontend can
       * show a live elapsed counter. Optional for backwards compat —
       * callers that haven't upgraded just don't see the new UX.
       */
      onAuditStart?: (totalSteps: number, startedAt: string) => void;
      onStepStart: (step: number, total: number, file: string) => void;
      onChunk: (text: string, step: number) => void;
      /**
       * 0.8.3 (#274) — extended with per-step tokens, duration and
       * the running total. Existing callers (single-arg + step
       * only) keep working because the tuple is positional-extended.
       */
      onStepDone: (
        step: number,
        success: boolean,
        tokens?: number | null,
        durationMs?: number,
        totalTokens?: number | null,
      ) => void;
      /**
       * 0.8.3 (#281) — live token counter during a step. Fires every
       * time the agent emits a `Usage` event in its stream-json. The
       * frontend uses this to tick the `💬 X tk` chip in real time
       * rather than waiting for `step_done` (which can be 30-120s on
       * a heavy step). Optional for backwards compat.
       */
      onStepProgress?: (step: number, stepTokens: number, totalTokensSoFar: number, breakdown?: AuditTokenBreakdown) => void;
      /**
       * 0.8.3 (#281) — agent started calling a tool (Read, Glob,
       * Bash, mcp__...). Frontend surfaces the name as a chip so
       * the user knows what the agent is busy doing during the
       * step. Optional for backwards compat.
       */
      onToolCall?: (step: number, tool: string, calls?: number) => void;
      /** The running step's latest actions, at most once a second. */
      onActivity?: (step: number, recent: AuditRecentActivity) => void;
      /**
       * 0.8.3 root-cause fix — backend detected that this step's
       * `target_file` is empty / truncated despite the CLI exiting 0.
       * The step fails honestly and the file is never touched —
       * re-running the step is the only repair path; the frontend
       * surfaces the warning. Optional for backwards-compat.
       */
      onStepWarning?: (step: number, file: string, reason: string, repaired: boolean) => void;
      /** KT-1130 — the step checked its target and found it already up to
       * date: neither written nor failed. Its `step_done` follows. */
      onStepUnchanged?: (step: number, file: string) => void;
      /** NON-terminal per-step failure (spawn error): the step closes with
       * its own `step_done success=false` and the loop continues. */
      onStepError?: (error: string, step?: number) => void;
      /** NON-terminal run-level warning (e.g. drift baseline write failed)
       * — a coherent `done interrupted` still follows. */
      onWarning?: (message: string) => void;
      onValidationCreated: (discussionId: string) => void;
      /** `status` is `complete` or `interrupted`. An interrupted run may still
       * carry a `discussionId` (KT-931): the validation of its successful steps. */
      onDone: (discussionId: string | null, templateWasInstalled: boolean, status?: string) => void;
      /** TERMINAL: the stream is over after this fires — onDone is sealed
       * and never follows (no double cleanup). `errorCode` is the backend's
       * typed kind of the refusal, when it sends one. */
      onError: (error: string, errorCode?: string) => void;
    },
    signal?: AbortSignal,
  ) => {
    let finished = false;
    const done = (discId: string | null, tmpl: boolean, status?: string) => {
      if (finished) return;
      finished = true;
      // The status is only passed when the backend sent one: callers and
      // tests that predate it keep seeing the two-argument call.
      if (status === undefined) handlers.onDone(discId, tmpl);
      else handlers.onDone(discId, tmpl, status);
    };
    // Terminal error: seal `finished` so the stream-close onDone is a no-op
    // — onError owns the cleanup, a second callback would double the toasts.
    const fail = (error: string, errorCode?: string) => {
      if (finished) return;
      finished = true;
      // The code is passed only when the backend sent one.
      if (errorCode === undefined) handlers.onError(error);
      else handlers.onError(error, errorCode);
    };

    await fetchAndParseSSE(
      `${_apiBase}/api/projects/${id}/full-audit`,
      { method: 'POST', headers: { 'Content-Type': 'application/json', ...authHeaders() }, body: JSON.stringify(req), ...(signal && { signal }) },
      {
        onEvent: (type, payload) => {
          const p = payload as AuditSseEvent;
          switch (type) {
            case 'template_installed': handlers.onTemplateInstalled(p.installed as boolean); break;
            // 0.8.3 (#272) — pre-audit legacy docs migration. Emitted
            // at most once per run, BEFORE the 9-step audit loop.
            // The handler is optional so older callers compile without
            // changes; when present, the frontend shows a toast +
            // list of moved entries so the user sees that their
            // hand-curated docs survived and where they live now.
            case 'legacy_docs_migrated':
              handlers.onLegacyDocsMigrated?.({
                migrated: p.migrated ?? false,
                skip_reason: p.skip_reason ?? '',
                moved_entries: p.moved_entries ?? [],
                moved_count: p.moved_count ?? 0,
              });
              break;
            // 0.8.3 (#274) — first event in the audit loop. Carries
            // the wallclock start (ISO-8601) + total step count so
            // the frontend can compute a live elapsed counter without
            // local-clock drift. Optional handler keeps backwards-
            // compat with callers that don't show the new chip.
            case 'start':
              handlers.onAuditStart?.(
                (p.total_steps ?? p.total ?? 0) as number,
                (p.started_at ?? new Date().toISOString()) as string,
              );
              break;
            case 'step_start': handlers.onStepStart((p.progress ?? p.step) as number, p.total as number, p.file as string); break;
            case 'chunk': handlers.onChunk(p.text as string, p.step as number); break;
            case 'step_done':
              handlers.onStepDone(
                p.step as number,
                p.success as boolean,
                p.tokens,
                p.duration_ms,
                p.total_tokens,
              );
              break;
            case 'step_progress':
              // 0.8.3 (#281) — live token tick. Both fields are
              // numbers but we guard for type safety in case a
              // future backend version omits one.
              if (typeof p.step === 'number' && typeof p.step_tokens === 'number') {
                const soFar = (p.total_tokens_so_far as number | undefined) ?? 0;
                if (p.breakdown) handlers.onStepProgress?.(p.step, p.step_tokens, soFar, p.breakdown);
                else handlers.onStepProgress?.(p.step, p.step_tokens, soFar);
              }
              break;
            case 'tool_call':
              if (typeof p.step === 'number' && typeof p.tool === 'string') {
                if (typeof p.calls === 'number') handlers.onToolCall?.(p.step, p.tool, p.calls);
                else handlers.onToolCall?.(p.step, p.tool);
              }
              break;
            case 'activity':
              if (typeof p.step === 'number' && p.recent && Array.isArray(p.recent.entries)) handlers.onActivity?.(p.step, p.recent);
              break;
            case 'step_warning':
              // 0.8.3 root-cause fix — emitted when the step's
              // target_file is empty/truncated. The backend never
              // rewrites the file (re-running the step is the only
              // repair path); the frontend just surfaces the alert so
              // the user sees the partial failure rather than a
              // silent green tick.
              if (typeof p.step === 'number' && typeof p.file === 'string') {
                handlers.onStepWarning?.(
                  p.step,
                  p.file,
                  p.reason ?? 'Step output looks incomplete',
                  p.repaired_from_template ?? false,
                );
              }
              break;
            case 'step_unchanged':
              if (typeof p.step === 'number' && typeof p.file === 'string') handlers.onStepUnchanged?.(p.step, p.file);
              break;
            // NON-terminal: the step closes with its own `step_done
            // success=false` and the pipeline continues — terminal cleanup
            // here would race the `done interrupted` that follows.
            case 'step_error': handlers.onStepError?.(p.error ?? 'Step error', p.step); break;
            case 'warning': handlers.onWarning?.(p.message ?? 'Audit warning'); break;
            case 'validation_created': handlers.onValidationCreated(p.discussion_id as string); break;
            case 'done': done(p.discussion_id ?? null, p.template_was_installed ?? false, p.status); break;
            case 'error': fail(p.error ?? 'Unknown error', p.error_code); break;
          }
        },
        // Same closure rule as the partial stream: abort = clean done, EOF
        // without a terminal event = terminal failure.
        onDone: () => {
          if (signal?.aborted) { done(null, false); return; }
          fail('Audit stream closed before a terminal event');
        },
        onError: fail,
      },
    );
  },
};

// ─── Agents ─────────────────────────────────────────────────────────────────

export const agents = {
  detect: () => api<AgentDetection[]>('GET', '/agents'),
  versionCheck: () => api<AgentDetection[]>('POST', '/agents/version-check'),
  quotaStates: () => api<ProviderQuotaState[]>('GET', '/orchestration/provider-quotas'),
  rearmQuota: (provider: AgentType, idempotencyKey: string) =>
    api<boolean>('POST', `/orchestration/provider-quotas/${encodeURIComponent(provider)}/rearm`, { confirmed: true, idempotency_key: idempotencyKey }),
  install: (agentType: AgentType) => api<string>('POST', '/agents/install', agentType),
  uninstall: (agentType: AgentType) => api<string>('POST', '/agents/uninstall', agentType),
  toggle: (agentType: AgentType) => api<boolean>('POST', '/agents/toggle', agentType),
  readiness: (request: AgentReadinessRequest) =>
    api<AgentReadiness[]>('POST', '/agents/readiness', request),
  /** Transport state of the HTTP agents a draft names (KT-1154), probed and cached 30 s server-side. */
  reachability: (targets: ReachabilityTarget[]) =>
    api<TargetReachability[]>('POST', '/agents/reachability', { targets }),
};

export interface ReachabilityTarget {
  agent_type: AgentType;
  connection_id?: string | null;
}

export interface TargetReachability {
  agent_type: AgentType;
  connection_id: string | null;
  /** `null` for an agent without an address Kronn probes. */
  connectivity: WorkerConnectivity | null;
}

// ─── MCPs ───────────────────────────────────────────────────────────────────

/** What a strong-confirmation dialog shows of the plugins: their names, the
 *  launches to approve, which ones the CLI files get (KT-2332, KT-2355). */
function rememberPluginOverview(overview: McpOverview | null | undefined) {
  rememberSubjectNames('plugin', overview?.configs?.map(config => ({ id: config.id, name: config.label || config.server_name })));
  // An access policy belongs to the plugin's server (KT-2342).
  rememberSubjectNames('plugin', overview?.servers?.map(server => ({ id: server.id, name: server.name })));
  rememberAccessPolicies(overview?.access_policies);
  rememberLaunchReviews(overview?.configs?.map(config => config.launch_review));
  rememberPluginConfigs(overview?.configs);
}

export const mcps = {
  installPlaywrightBrowser: (packageName: string) =>
    api<boolean>('POST', '/mcps/playwright/install-browser', { package: packageName }),
  overview: () => api<McpOverview>('GET', '/mcps').then(overview => {
    rememberPluginOverview(overview);
    return overview;
  }),
  projectEnvironmentNames: (projectId: string) =>
    api<string[]>('GET', `/mcps/project-environment-names/${encodeURIComponent(projectId)}`),
  registry: (q?: string) => api<McpDefinition[]>('GET', `/mcps/registry${q ? `?q=${encodeURIComponent(q)}` : ''}`),
  /** Catalogue plugins whose programs (`npx`, `uvx`…) this machine lacks. */
  missingRuntimes: () => api<McpMissingRuntime[]>('GET', '/mcps/registry/missing-runtimes'),
  refresh: (dryRun = false) =>
    api<McpRescanReport>('POST', `/mcps/refresh${dryRun ? '?dry_run=true' : ''}`).then(report => {
      rememberPluginOverview(report?.overview);
      return report;
    }),
  testAll: () => api<McpTestAllResponse>('POST', '/mcps/test-all'),
  /** KT-1692 — probe one connection's token now (rate-limited server side). */
  checkToken: (configId: string) =>
    api<McpTokenCheckResult>('POST', `/mcps/configs/${encodeURIComponent(configId)}/check-token`),
  /** KT-1692 — "Check all": probe every connection that has a test endpoint. */
  checkTokens: () => api<McpTokenCheckAllResponse>('POST', '/mcps/check-tokens'),
  previewBundle: (request: PluginBundleSelectionRequest) =>
    api<PluginBundlePreview>('POST', '/mcps/bundles/preview', request),
  exportBundle: async (
    request: ExportPluginBundleRequest,
  ): Promise<{ filename: string; blob: Blob }> => {
    const response = await strongFetch(`${_apiBase}/api/mcps/bundles/export`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(request),
    }, '/api/mcps/bundles/export');
    if (!response.ok) {
      let message = `Export failed (${response.status})`;
      try {
        const payload = await response.json();
        if (typeof payload?.error === 'string') message = payload.error;
      } catch {
        // Keep the status fallback for non-JSON proxy failures.
      }
      throw new Error(message);
    }
    return {
      filename: dispositionFilename(response.headers.get('content-disposition'), 'plugins.kronn-plugins.json'),
      blob: await response.blob(),
    };
  },
  previewImportBundle: (request: ImportPluginBundleRequest) =>
    api<ImportBundlePreview>('POST', '/mcps/bundles/import-preview', request),
  importBundle: (request: ImportPluginBundleRequest) =>
    api<ImportPluginBundleReport>('POST', '/mcps/bundles/import', request),
  createConfig: (req: CreateMcpConfigRequest) => api<McpConfigDisplay>('POST', '/mcps/configs', req),
  updateConfig: (id: string, req: UpdateMcpConfigRequest) => api<McpConfigDisplay>('PATCH', `/mcps/configs/${id}`, req),
  probeConfig: (id: string) => api<McpProbeResponse>('POST', `/mcps/configs/${id}/probe`),
  /** KT-2355 — approve the launch the screen showed, named by its digest. */
  approveLaunch: (id: string, digest: string) =>
    api<McpConfigDisplay>('POST', `/mcps/configs/${encodeURIComponent(id)}/approve-launch`, { digest }),
  /** KT-1026 — set (or remove, with `null`) which agents may call a plugin. */
  setAccessPolicy: (serverId: string, policy: ApiAccessPolicy | null) =>
    api<ApiAccessPolicy | null>('PUT', `/mcps/servers/${encodeURIComponent(serverId)}/access-policy`, { policy }),
  /** 0.8.6 — update an existing Custom API plugin's spec
   *  (name/base_url/description/docs_url/fields/endpoints). Server_id
   *  is preserved so configs and workflow `ApiCall` refs stay valid.
   *  Encrypted env per-config is NOT touched here — see Settings → APIs
   *  for the env-edit drawer. Backend rejects non-custom server_ids. */
  updateCustomSpec: (serverId: string, payload: CustomApiPayload) =>
    api<UpdateCustomSpecResponse>('PUT', `/mcps/custom/${encodeURIComponent(serverId)}`, payload),
  /** 0.8.6 (#60) — remove orphan env keys (left behind by a field
   *  rename / removal) from every config linked to this server. The
   *  list of keys to remove comes from the response of a preceding
   *  `updateCustomSpec` call. */
  cleanupOrphanEnv: (serverId: string, keys: string[]) =>
    api<CleanupOrphanEnvResponse>('POST', `/mcps/custom/${encodeURIComponent(serverId)}/cleanup-orphan-env`, { keys }),
  /** 0.8.6 (#63) — Path B import. Frontend reads the user's `.json` file
   *  via `FileReader`, parses to JSON, POSTs the parsed payload. */
  importPluginFile: (payload: CustomApiPayload) =>
    api<McpConfigDisplay>('POST', '/mcps/custom/import-file', payload),
  deleteConfig: (id: string) => api<void>('DELETE', `/mcps/configs/${id}`),
  setConfigProjects: (id: string, req: LinkMcpConfigRequest) => api<void>('PATCH', `/mcps/configs/${id}/projects`, req),
  revealSecrets: (id: string) => api<McpEnvEntry[]>('POST', `/mcps/configs/${id}/reveal`),
  /** Scan host CLI config files for MCPs declared outside Kronn (Phase 1: read-only). */
  hostDiscovery: () => api<DiscoveredHostMcp[]>('GET', '/mcps/host-discovery'),
  /** Phase 2: adopt a host-declared MCP into the Kronn registry (no host-file mutation). */
  adoptHost: (req: AdoptHostMcpRequest) => api<McpConfigDisplay>('POST', '/mcps/host-discovery/adopt', req),
  // MCP context files
  listContexts: (projectId: string) => api<McpContextEntry[]>('GET', `/mcps/context/${projectId}`),
  getContext: (projectId: string, slug: string) => api<McpContextEntry>('GET', `/mcps/context/${projectId}/${slug}`),
  updateContext: (projectId: string, slug: string, content: string) => api<void>('PUT', `/mcps/context/${projectId}/${slug}`, { content }),
};

// ─── Discussions ────────────────────────────────────────────────────────────

/** Result of the unified "join by code" (`POST /discussions/peer-join`). The
 *  backend resolves the token LOCAL or cross-instance transparently. */
/** Mirror of the backend `RecentMessagePreview` (disc_invite.rs). `preview` is
 *  the body trimmed to ~400 chars; fetch full text via the disc itself. */
export interface RecentMessagePreview {
  sort_order: number;
  role: string;
  agent_type: string | null;
  timestamp: string;
  preview: string;
}

export interface PeerJoinResult {
  disc_id: string;
  session_pk: number;
  peer_count: number;
  disc_title: string;
  recent_messages: RecentMessagePreview[];
  next_steps: string;
}

/** Stable per-browser id used as the `session_id` when a human joins a disc by
 *  code from the web UI (the join API is shared with CLI agents, which supply
 *  their own session id). Persisted so re-joining the same disc is idempotent
 *  server-side rather than spawning phantom participants. */
function webSessionId(): string {
  const KEY = 'kronn:webSessionId';
  try {
    let id = localStorage.getItem(KEY);
    if (!id) {
      id = (crypto?.randomUUID?.() ?? `web-${Date.now()}-${Math.random().toString(16).slice(2)}`);
      localStorage.setItem(KEY, id);
    }
    return id;
  } catch {
    // No localStorage (SSR / tests): a per-call id is fine, just not idempotent.
    return crypto?.randomUUID?.() ?? `web-${Date.now()}`;
  }
}

/** KT-1111 — kept conversations of the configuration assistants. One is
 *  created with `discussions.create({ assistant })`; deleting one is
 *  `discussions.delete`: the link goes with the discussion. */
export const assistantConversations = {
  list: (filter: {
    kind?: AssistantKind;
    target_id?: string | null;
    unattached?: boolean;
    include_unattached?: boolean;
    pending_ids?: string[];
    unattached_step?: string | null;
    target_step?: string | null;
    plugin_id?: string | null;
  } = {}) => {
    const query = new URLSearchParams();
    if (filter.kind) query.set('kind', filter.kind);
    if (filter.target_id) query.set('target_id', filter.target_id);
    if (filter.unattached) query.set('unattached', 'true');
    if (filter.include_unattached) query.set('include_unattached', 'true');
    if (filter.pending_ids?.length) query.set('pending_ids', filter.pending_ids.join(','));
    if (filter.unattached_step) query.set('unattached_step', filter.unattached_step);
    if (filter.target_step) query.set('target_step', filter.target_step);
    if (filter.plugin_id) query.set('plugin_id', filter.plugin_id);
    const qs = query.toString();
    return api<AssistantConversation[]>('GET', `/assistant-conversations${qs ? `?${qs}` : ''}`);
  },
  update: (discussionId: string, patch: UpdateAssistantConversationRequest) =>
    api<AssistantConversation>('PATCH', `/assistant-conversations/${encodeURIComponent(discussionId)}`, patch),
};

export const discussions = {
  monitor: (ids: string[], signal?: AbortSignal) => api<DiscussionMonitorItem[]>(
    'GET', `/discussions/monitor?ids=${encodeURIComponent(ids.join(','))}`, undefined, signal,
  ),
  /** KT-595 — `DiscussionListItem` is `Discussion` plus `pending_question_count`,
   *  so a room waiting on a decision says so in the list, before it is opened. */
  list: () => api<DiscussionListItem[]>('GET', '/discussions'),
  /** 2026-06-24 — disc ids with an in-flight agent run RIGHT NOW, server-side
   *  (incl. background/batch children). Polled so a run still working after you
   *  navigate away keeps showing as running, instead of looking dead. */
  getRunning: () => api<string[]>('GET', '/discussions/running'),
  get: (id: string) => api<Discussion & Partial<Pick<DiscussionDetail,
    'active_agent_dispatches'
    | 'active_workflow_steps'
    | 'workflow_step_authors'
    | 'message_targets'
    | 'partial_response'
    | 'peer_messages'
    | 'relayed_by'
    | 'undelivered'
    | 'not_stored'
    | 'unknown_refusal'
    | 'received_from'
    | 'unknown_origin'
    | 'share_pending'
    | 'host_unknown'
  >>>(
    'GET',
    `/discussions/${id}`,
  ),
  /** The detail only when it changed since `revision`; `detail` is null otherwise. */
  poll: (id: string, revision?: string | null) => api<DiscussionPoll>(
    'GET',
    `/discussions/${id}/poll${revision ? `?revision=${encodeURIComponent(revision)}` : ''}`,
  ),
  create: (req: CreateDiscussionRequest) => api<Discussion>('POST', '/discussions', req),
  /** Where the server kept the worktree it could not remove, if it did (KT-2084). */
  delete: (id: string) => api<string | null>('DELETE', `/discussions/${id}`),
  update: (id: string, body: { title?: string; archived?: boolean; pinned?: boolean; skill_ids?: string[]; profile_ids?: string[]; directive_ids?: string[]; project_id?: string | null; tier?: ModelTier; agent?: AgentType; connection_id?: string | null; model?: string | null; summary_strategy?: 'Auto' | 'OnDemand' | 'Off'; no_agent?: boolean; agent_handoffs_disabled?: boolean; agent_handoffs_unlimited?: boolean; attach_agents?: AgentType[]; execution_variable_retention_days?: number | null }) => api<void>('PATCH', `/discussions/${id}`, body),
  nativeAgentMode: (id: string) =>
    api<DiscussionNativeAgentMode>('GET', `/discussions/${id}/native-agent`),
  agentHandoffMode: (id: string) =>
    api<DiscussionAgentHandoffMode>('GET', `/discussions/${id}/agent-handoffs`),
  executionVariableRetention: (id: string) =>
    api<DiscussionExecutionVariableRetention>('GET', `/discussions/${id}/execution-variable-retention`),
  /** KT-1693 — what this discussion overrides, per mode (a mode with no override follows the agent's default). */
  fallback: (id: string) => api<DiscussionFallback>('GET', `/discussions/${id}/fallback`),
  /** Overrides one mode: `null` removes the override (back to the default); `[]` cuts the fallback on that mode; a refused chain rejects with its reason. */
  setFallback: (id: string, mode: FallbackMode, chainOverride: AgentFallback[] | null) =>
    api<DiscussionFallback>('PUT', `/discussions/${id}/fallback`, { mode, chain_override: chainOverride }),
  share: (id: string, contactIds: string[]) => api<string>('POST', `/discussions/${id}/share`, { contact_ids: contactIds }),
  /** KT-2371 — the contact leaves the members; the members left. */
  unshare: (id: string, contactId: string) =>
    api<string[]>('DELETE', `/discussions/${id}/share/${encodeURIComponent(contactId)}`),
  /** Unified "join by code": paste any `kr-join-…` token and the backend
   *  resolves it LOCAL or cross-instance. If it isn't a local room, the backend
   *  asks our accepted contacts (claim-by-token) and mirrors the disc back over
   *  the WS federation (~0.5–8 s), then binds. The single await covers that
   *  whole resolution — the caller just shows a "resolving…" state until it
   *  returns the (mirrored) disc. */
  peerJoin: (token: string) =>
    api<PeerJoinResult>('POST', '/discussions/peer-join', {
      token: token.trim(),
      agent_type: 'Custom',
      session_id: webSessionId(),
    }),
  /** Disc metadata incl. the server's `poll_policy` — the UI derives its
   *  presence thresholds from it instead of hardcoding the pacing cap. */
  meta: (id: string) => api<DiscussionMeta>('GET', `/discussions/${id}/meta`),
  /** KT-1108 — the discussion's runs in progress, as their live frames. */
  runProgress: (id: string) => api<WsMessage[]>('GET', `/discussions/${encodeURIComponent(id)}/run-progress`),
  follows: (id: string) =>
    api<{
      id: string; kind: 'pr' | 'run'; number: string; url: string; alias: string;
      checked_at: string | null; unavailable: boolean; verdict: string | null;
    }[]>('GET', `/discussions/${encodeURIComponent(id)}/follows`),
  stopFollow: (id: string, follow: string) =>
    api<boolean>('DELETE', `/discussions/${encodeURIComponent(id)}/follows/${encodeURIComponent(follow)}`),
  /** 0.8.6 phase 2 — list active+paused participants of a disc.
   *  Powers the header chips + `[+ Inviter]` button. `left` sessions
   *  are excluded server-side (audit history only). */
  participants: (id: string) =>
    api<(ParticipantView | DiscussionSession)[]>('GET', `/discussions/${id}/participants`),
  /** 0.8.6 phase 2 — mint a one-shot invite token bound to this disc.
   *  Returns the PLAIN token (only place it ever appears outside the
   *  agent's tool-call wire) + the human-readable instruction the
   *  copy-paste modal displays. Each call yields a fresh token, so
   *  inviting N peers = N calls. TTL 10 min. */
  // Shape comes from the backend's `InviteResponse` (ts-rs), so the handoff
  // wording can change server-side without a frontend release.
  invitePeer: (id: string) =>
    api<InviteResponse>('POST', `/discussions/${id}/invite-peer`, {}),
  /** KT-65 — message-level search across every discussion. Filters combine
   *  with AND; the backend clamps the limit and caps the offset, so the caller
   *  pages instead of asking for the whole history. */
  searchMessages: (params: {
    q: string;
    discussionId?: string;
    projectId?: string;
    author?: string;
    since?: string;
    until?: string;
    limit?: number;
    offset?: number;
    scope?: DiscSearchScope;
  }) => {
    const query = new URLSearchParams({ q: params.q });
    // Omitted means `all`, which is what the backend defaults to: an older
    // caller keeps the behaviour it had.
    if (params.scope && params.scope !== 'all') query.set('scope', params.scope);
    if (params.discussionId) query.set('discussion_id', params.discussionId);
    if (params.projectId) query.set('project_id', params.projectId);
    if (params.author) query.set('author', params.author);
    if (params.since) query.set('since', params.since);
    if (params.until) query.set('until', params.until);
    if (params.limit != null) query.set('limit', String(params.limit));
    if (params.offset != null) query.set('offset', String(params.offset));
    return api<MessageSearchHit[]>('GET', `/disc/search/messages?${query.toString()}`);
  },
  sourceDetail: (id: string) =>
    api<DiscSourceDetail>('GET', `/discussions/${id}/source`),
  linkSourceSession: (request: DiscLinkRequest) =>
    api<boolean>('POST', '/disc/link', request),
  unlinkSourceSession: (discId: string) =>
    api<boolean>('POST', '/disc/unlink', { disc_id: discId }),
  sourceSessionStatus: (sourceAgent: string, sourceSessionId: string) => {
    const query = new URLSearchParams({
      source_agent: sourceAgent,
      source_session_id: sourceSessionId,
    });
    return api<DiscSessionStatusResponse>('GET', `/disc/session-status?${query.toString()}`);
  },
  exportDiscussion: async (id: string): Promise<{ filename: string; blob: Blob }> => {
    const response = await fetch(`/api/discussions/${encodeURIComponent(id)}/export`, {
      credentials: 'same-origin',
      headers: authHeaders(),
    });
    if (!response.ok) throw new Error(`Export failed (${response.status})`);
    return {
      filename: dispositionFilename(response.headers.get('content-disposition'), `discussion-${id}.kronn-discussion.json`),
      blob: await response.blob(),
    };
  },
  importDiscussion: (request: ImportDiscussionRequest) =>
    api<ImportDiscussionReport>('POST', '/discussions/import', request),
  /** Seed or reopen the deterministic, agentless discussion used by the tour. */
  ensureTourDemo: () =>
    api<{ discussion_id: string; created: boolean; prompt: string }>('POST', '/tour/demo-discussion', {}),
  /** Abort the currently-running agent on this discussion. Backend kills the
   *  child process and saves a partial response with an "⏹️ Interrompu" footer. */
  stop: (id: string) => api<{ cancelled: boolean }>('POST', `/discussions/${id}/stop`, {}),
  /** Stop one exact durable reply without cancelling its queued/running siblings. */
  stopDispatch: (id: string, dispatchId: string) => api<{
    cancelled: boolean;
    dispatch_id: string;
    still_awaiting: boolean;
  }>('POST', `/discussions/${id}/agent-dispatches/${dispatchId}/stop`, {}),
  /** Force-recover a pending partial_response (the recovered Agent message
   *  is inserted with the in-flight start timestamp). Used by the "Dismiss
   *  partial" CTA when the user wants to retype on a still-recovering disc
   *  without waiting for the WS event. */
  dismissPartial: (id: string) =>
    api<{ recovered: boolean }>('POST', `/discussions/${id}/dismiss-partial`, {}),

  /** Stream SSE helper shared by sendMessage and run. */
  _streamSSE: async (
    url: string,
    body: unknown | null,
    onChunk: (text: string) => void,
    onDone: () => void,
    onError: (error: string, refusal?: ApiRequestError) => void,
    signal?: AbortSignal,
    onStart?: () => void,
    onLog?: (text: string) => void,
    onAccepted?: (receipt: MessageAcceptedReceipt) => void,
    onRevised?: (receipt: MessageRevisionReceipt) => void,
    /** A send or a revision is not sent until its receipt: a lost stream before it says so. */
    awaits?: 'send' | 'revise',
  ) => {
    let finished = false;
    let receipt = false;
    // The discussion can display the translated sentence verbatim without
    // running it through network-error heuristics a second time.
    const onRefusal = (error: ApiRequestError) => onError(storedLocaleRefusal(error), error);
    const done = () => { if (!finished) { finished = true; onDone(); } };

    const hdrs: Record<string, string> = { ...authHeaders() };
    if (body) hdrs['Content-Type'] = 'application/json';

    await fetchAndParseSSE(
      url,
      { method: 'POST', headers: hdrs, ...(body ? { body: JSON.stringify(body) } : {}), ...(signal && { signal }) },
      {
        onEvent: (type, payload) => {
          const parsed = payload as {
            text?: string;
            error?: string;
            error_code?: string;
            message_id?: string;
            sort_order?: number;
            duplicate?: boolean;
            description_masked?: boolean;
            event_id?: string;
            revision?: string;
            dispatch_job_id?: string | null;
            dropped_targets?: number;
          };
          if (type === 'chunk' && parsed.text !== undefined) {
            onChunk(parsed.text);
          } else if (type === 'log' && parsed.text !== undefined) {
            if (onLog) onLog(parsed.text);
          } else if (
            type === 'accepted'
            && parsed.message_id !== undefined
            && parsed.sort_order !== undefined
          ) {
            receipt = true;
            onAccepted?.({
              message_id: parsed.message_id,
              sort_order: parsed.sort_order,
              duplicate: parsed.duplicate ?? false,
              // KT-2343 — only with the custom-API helper's description.
              ...(typeof parsed.description_masked === 'boolean'
                ? { description_masked: parsed.description_masked }
                : {}),
            });
          } else if (
            type === 'message_revised'
            && parsed.event_id !== undefined
            && parsed.message_id !== undefined
            && parsed.revision !== undefined
            && parsed.sort_order !== undefined
          ) {
            receipt = true;
            onRevised?.({
              event_id: parsed.event_id,
              message_id: parsed.message_id,
              revision: parsed.revision,
              sort_order: parsed.sort_order,
              duplicate: parsed.duplicate ?? false,
              dispatch_job_id: parsed.dispatch_job_id ?? null,
              dropped_targets: parsed.dropped_targets ?? 0,
            });
          } else if (type === 'done') {
            done();
          } else if (type === 'error') {
            const reason = parsed.error ?? 'Unknown error';
            const refusal = streamRefusal(parsed, reason);
            if (refusal) onRefusal(refusal);
            else onError(reason);
          }
        },
        onDone: done,
        onError,
        onRefusal,
      },
      // Response headers only mean the SSE stream opened. Persistence is
      // confirmed separately by the `accepted` event.
      () => { if (onStart) onStart(); },
      () => (awaits && !receipt ? awaits : 'run'),
    );
  },

  // ── Discussion-scoped git operations ──
  workspaces: (id: string) =>
    api<DiscussionWorkspace[]>('GET', `/discussions/${id}/workspaces`),
  gitStatus: (
    id: string,
    workspaceId?: string,
    commitOffset?: number,
    commitLimit?: number,
  ) => {
    const query = new URLSearchParams();
    if (workspaceId) query.set('workspace_id', workspaceId);
    if (commitOffset != null) query.set('commit_offset', String(commitOffset));
    if (commitLimit != null) query.set('commit_limit', String(commitLimit));
    const suffix = query.size > 0 ? `?${query.toString()}` : '';
    return api<GitStatusResponse>('GET', `/discussions/${id}/git-status${suffix}`);
  },
  gitDiff: (id: string, path: string, committed = false, workspaceId?: string) => {
    const query = new URLSearchParams({ path });
    if (committed) query.set('committed', 'true');
    if (workspaceId) query.set('workspace_id', workspaceId);
    return api<{ path: string; diff: string }>('GET', `/discussions/${id}/git-diff?${query.toString()}`);
  },
  gitCommit: (id: string, req: { files: string[]; message: string; amend?: boolean; sign?: boolean }, workspaceId?: string) =>
    api<{ hash: string; message: string }>('POST', `/discussions/${id}/git-commit`, { ...req, workspace_id: workspaceId }),
  gitPush: (id: string, workspaceId?: string) =>
    api<{ success: boolean; message: string }>('POST', `/discussions/${id}/git-push`, { workspace_id: workspaceId }),
  createPr: (id: string, req: { title: string; body?: string; base?: string }, workspaceId?: string) =>
    api<{ url: string }>('POST', `/discussions/${id}/git-pr`, { ...req, workspace_id: workspaceId }),
  prTemplate: (id: string, workspaceId?: string) =>
    api<{ template: string; source: string }>('GET', `/discussions/${id}/pr-template${workspaceId ? `?workspace_id=${encodeURIComponent(workspaceId)}` : ''}`),
  // KT-2353 — the room's « Publier N PR » card.
  publication: (id: string) => api<RoomPublication>('GET', `/discussions/${id}/publication`),
  publish: (id: string, req: PublishRequest) =>
    api<PublishResult[]>('POST', `/discussions/${id}/publication/publish`, req),
  requestPublishCard: (id: string) => api<boolean>('POST', `/discussions/${id}/publication/card`, {}),
  exec: (id: string, command: string, workspaceId?: string) =>
    api<{ stdout: string; stderr: string; exit_code: number }>('POST', `/discussions/${id}/exec`, { command, workspace_id: workspaceId }),
  worktreeUnlock: (id: string) => api<string>('POST', `/discussions/${id}/worktree-unlock`, {}),
  worktreeLock: (id: string) => api<string>('POST', `/discussions/${id}/worktree-lock`, {}),
  // High-level "try this version in my IDE" flow — orchestrates unlock +
  // checkout + optional stash. The response envelope carries either success
  // or a structured preflight blocker (worktree dirty, main dirty, detached
  // HEAD) that the UI matches on `status` to pick the right modal.
  testModeEnter: (id: string, opts?: { stash_dirty?: boolean; force?: boolean }) =>
    api<TestModeEnterResult>('POST', `/discussions/${id}/test-mode/enter`, opts ?? {}),
  testModeExit: (id: string) =>
    api<TestModeExitResponse>('POST', `/discussions/${id}/test-mode/exit`, {}),

  // ── Context Files ──
  listContextFiles: (id: string) => api<ContextFile[]>('GET', `/discussions/${id}/context-files`),
  deleteContextFile: (id: string, fileId: string) => api<void>('DELETE', `/discussions/${id}/context-files/${fileId}`),
  /** Pin all pending (composer-staged) files of a discussion to a message.
   *  Used by the creation popup to attach uploads to the first message —
   *  the in-disc composer links implicitly at send time. */
  linkPendingContextFiles: (id: string, messageId: string) =>
    api<number>('POST', `/discussions/${id}/context-files/link-pending`, { message_id: messageId }),
  /** Fetch an uploaded image's raw bytes (auth'd) so the UI can render a
   *  thumbnail via an object URL — `<img src>` can't carry auth headers. */
  contextFileBlob: async (id: string, fileId: string): Promise<Blob> => {
    const res = await fetch(`${_apiBase}/api/discussions/${id}/context-files/${fileId}/content`, {
      headers: { ...authHeaders() },
    });
    if (!res.ok) throw new Error(`Failed to load attachment (${res.status})`);
    return res.blob();
  },
  /** Decode only a bounded UTF-8 preview; full downloads use contextFileBlob. */
  contextFileTextPreview: async (id: string, fileId: string, signal?: AbortSignal) => {
    const res = await fetch(`${_apiBase}/api/discussions/${id}/context-files/${fileId}/content`, {
      headers: { ...authHeaders() },
      ...(signal && { signal }),
    });
    if (!res.ok) throw new Error(`Failed to load attachment (${res.status})`);
    return readTextAttachmentPreview(res.body);
  },
  /** The order a discussion's clips play in as one film (Assets > Editor). */
  videoSequence: (id: string) => api<VideoSequence>('GET', `/discussions/${id}/video-sequence`),
  setVideoSequence: (id: string, fileIds: string[], excludedIds: string[]) =>
    api<VideoSequence>('PUT', `/discussions/${id}/video-sequence`, { file_ids: fileIds, excluded_ids: excludedIds }),
  /** `extractedFromAssetId` marks a frame decoded out of a clip of the same
   *  discussion: the server then gives it its OWN transcript message, so it
   *  never waits to be pinned to the next thing the user sends. */
  uploadContextFile: async (
    id: string,
    file: File,
    extractedFromAssetId?: string,
  ): Promise<UploadContextFileResponse> => {
    const form = new FormData();
    form.append('file', file);
    if (extractedFromAssetId) form.append('extracted_from_asset_id', extractedFromAssetId);
    const res = await fetch(`${_apiBase}/api/discussions/${id}/context-files`, {
      method: 'POST',
      headers: { ...authHeaders() },
      body: form,
    });
    // A too-large upload (413) or other framework-level rejection has no JSON
    // body — calling res.json() then throws an opaque parse error that surfaces
    // as a generic toast. Surface the status so userError() maps it ("413" →
    // "fichier trop volumineux").
    if (!res.ok) {
      const response = await res.json().catch(() => /* not JSON: the status is reported below */ null);
      if (response?.error_code) throw new ApiRequestError(response.error ?? 'Upload failed', response.error_code, response);
      throw new Error(response?.error || `Upload failed (HTTP ${res.status})`);
    }
    const json = await res.json();
    if (!json.success) throw new ApiRequestError(json.error ?? 'Upload failed', json.error_code, json);
    return json.data;
  },

  /** KT-580 — the notes of a discussion, for a human. The route existed to
   *  serve `disc_note_list` to agents; nothing on this side ever called it,
   *  so an agent could read a room's notes properly and its author could not. */
  notes: (id: string, cursor?: number) => api<DiscussionNoteListResponse>(
    'GET',
    `/discussions/${encodeURIComponent(id)}/notes${cursor == null ? '' : `?cursor=${cursor}`}`,
  ),

  /** KT-580 — write a note from the notes panel. Rides the ordinary send
   *  endpoint with `channel: 'note'`, which is the path already proven not to
   *  wake an agent or consume a handoff; the stream it returns carries nothing
   *  for a note, so the callbacks resolve it and stop there. */
  sendNote: (id: string, content: string) => new Promise<void>((resolve, reject) => {
    discussions.sendMessageStream(
      id,
      { content, channel: 'note' } as SendMessageRequest,
      () => {},
      () => resolve(),
      (error: string) => reject(new Error(error)),
    );
  }),

  /** Rewrite a note in place. Deliberately not the turn revision: that one
   *  refuses anything but the last User message and wakes the agent again. */
  reviseNote: (id: string, messageId: string, content: string) => api<string>(
    'PATCH',
    `/discussions/${encodeURIComponent(id)}/notes/${encodeURIComponent(messageId)}`,
    { content },
  ),

  /** KT-619 — the important steering cards of a discussion, in transcript
   *  order. `category` narrows the list; the counter reads `total_all`, which
   *  stays the discussion-wide count so the chip does not drop while a filter
   *  is active. */
  importantMessages: (id: string, category?: ImportantCategory) => api<ImportantMessageList>(
    'GET',
    `/discussions/${encodeURIComponent(id)}/important`
      + (category ? `?category=${encodeURIComponent(category)}` : ''),
  ),

  /** KT-1270 — the projects this room reaches besides its own, the pending
   *  access requests of its agents, and the journal. */
  scope: (id: string) => api<DiscussionScope>(
    'GET',
    `/discussions/${encodeURIComponent(id)}/scope`,
  ),

  /** Open a project (or every project) to the room. Every project in write
   *  needs the typed confirmation and the fingerprint of the scope shown. */
  grantScope: (id: string, request: GrantDiscussionProjectRequest) => api<DiscussionProjectGrant>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/scope/grants`,
    request,
  ),

  /** KT-1971 — the granted projects a Claude Code launch of the room leaves
   *  closed (its sandbox carries only so many), `candidate` granted too when
   *  given: what the « Accès » panel warns about before a grant is saved. */
  scopeLeftOut: (id: string, candidate: { project_id: string; access: ScopeAccess } | null) => api<LeftOutProject[]>(
    'GET',
    `/discussions/${encodeURIComponent(id)}/scope/left-out`
      + (candidate
        ? `?project_id=${encodeURIComponent(candidate.project_id)}&access=${encodeURIComponent(candidate.access)}`
        : ''),
  ),

  revokeScope: (id: string, grantId: string, request: RevokeDiscussionProjectRequest) => api<DiscussionScope>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/scope/grants/${encodeURIComponent(grantId)}/revoke`,
    request,
  ),

  /** Approve an agent's request, at most at the access it asked for. */
  approveScopeRequest: (id: string, requestId: string, request: DecideScopeRequest) => api<DiscussionScope>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/scope/requests/${encodeURIComponent(requestId)}/approve`,
    request,
  ),

  declineScopeRequest: (id: string, requestId: string, request: DecideScopeRequest) => api<DiscussionScope>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/scope/requests/${encodeURIComponent(requestId)}/decline`,
    request,
  ),

  /** KT-595 — the arbitration questions of a discussion, pending and past.
   *  Polled, so the backend checks the room exists without loading its
   *  transcript. */
  questions: (id: string) => api<DiscussionQuestionList>(
    'GET',
    `/discussions/${encodeURIComponent(id)}/questions`,
  ),

  /** KT-595 — answer one. `idempotency_key` makes a retry after a lost
   *  response return the same answer instead of writing a second one: this
   *  posts a durable message in the room, and a decision must not be recorded
   *  twice because a click was repeated. */
  answerQuestion: (
    id: string,
    questionId: string,
    request: AnswerDiscussionQuestionRequest,
  ) => api<DiscussionQuestion>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/questions/${encodeURIComponent(questionId)}/answer`,
    request,
  ),

  /** #1076 — answer several cards at once: the agent that asked takes one turn
   *  with all of them. A refused card is named in `errors`. */
  answerQuestions: (id: string, request: AnswerDiscussionQuestionsRequest) => api<AnsweredDiscussionQuestions>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/questions/answers`,
    request,
  ),

  /** Refuse an arbitration instead of answering it. Same idempotency contract:
   *  a refusal posts a durable message and dispatches to the asker, so a
   *  repeated click must not record it twice. Without a `reason` (absent,
   *  empty or blank) the server only closes the card as `cancelled`: nobody
   *  is told and nothing resumes (KT-1955). */
  declineQuestion: (
    id: string,
    questionId: string,
    request: DeclineDiscussionQuestionRequest,
  ) => api<DiscussionQuestion>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/questions/${encodeURIComponent(questionId)}/decline`,
    request,
  ),
  /** KT-2588 — puts a card its author withdrew back to pending, under a new
   *  revision. It decides nothing. */
  reopenQuestion: (
    id: string,
    questionId: string,
    request: ReopenDiscussionQuestionRequest,
  ) => api<DiscussionQuestion>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/questions/${encodeURIComponent(questionId)}/reopen`,
    request,
  ),

  /** Say something about a question without deciding it: the asker receives it
   *  like an answer and the question stays pending. Same idempotency contract. */
  commentQuestion: (
    id: string,
    questionId: string,
    request: CommentDiscussionQuestionRequest,
  ) => api<DiscussionQuestion>(
    'POST',
    `/discussions/${encodeURIComponent(id)}/questions/${encodeURIComponent(questionId)}/comment`,
    request,
  ),

  /** Remove one message payload while preserving its timeline tombstone. */
  deleteMessage: (id: string, messageId: string) => api<void>(
    'DELETE',
    `/discussions/${encodeURIComponent(id)}/messages/${encodeURIComponent(messageId)}`,
  ),

  /** Atomically edit a User turn, archive its trailing replies and resend. */
  reviseMessageStream: (
    id: string,
    req: ReviseMessageRequest,
    onChunk: (text: string) => void,
    onDone: () => void,
    onError: (error: string, refusal?: ApiRequestError) => void,
    signal?: AbortSignal,
    onStart?: () => void,
    onLog?: (text: string) => void,
    onRevised?: (receipt: MessageRevisionReceipt) => void,
  ) => discussions._streamSSE(
    `${_apiBase}/api/discussions/${id}/messages/revise`,
    req,
    onChunk,
    onDone,
    onError,
    signal,
    onStart,
    onLog,
    undefined,
    onRevised,
    'revise',
  ),

  /** Send a user message then stream the agent response. */
  sendMessageStream: (
    id: string,
    req: SendMessageRequest,
    onChunk: (text: string) => void,
    onDone: () => void,
    onError: (error: string, refusal?: ApiRequestError) => void,
    signal?: AbortSignal,
    onStart?: () => void,
    onLog?: (text: string) => void,
    onAccepted?: (receipt: MessageAcceptedReceipt) => void,
  ) => discussions._streamSSE(
    `${_apiBase}/api/discussions/${id}/messages`,
    req,
    onChunk,
    onDone,
    onError,
    signal,
    onStart,
    onLog,
    onAccepted,
    undefined,
    'send',
  ),

  /** Trigger agent on existing messages (used after create). */
  runAgent: (
    id: string,
    onChunk: (text: string) => void,
    onDone: () => void,
    onError: (error: string, refusal?: ApiRequestError) => void,
    signal?: AbortSignal,
    onLog?: (text: string) => void,
    idempotencyKey?: string,
    onStart?: () => void,
  ) => discussions._streamSSE(
    `${_apiBase}/api/discussions/${id}/run`,
    idempotencyKey ? { idempotency_key: idempotencyKey } : null,
    onChunk,
    onDone,
    onError,
    signal,
    onStart,
    onLog,
  ),

  /** Retry one failed target from a multi-agent turn without replaying siblings. */
  retryAgentDispatch: (
    id: string,
    dispatchId: string,
    idempotencyKey: string,
  ) => api<RetryAgentDispatchResponse>(
    'POST',
    `/discussions/${id}/agent-dispatches/retry`,
    { dispatch_id: dispatchId, idempotency_key: idempotencyKey },
  ),

  /** Launch multi-agent orchestration debate. */
  orchestrate: async (
    id: string,
    req: OrchestrationRequest,
    handlers: {
      onSystem: (text: string) => void;
      onRound: (round: number, total: number) => void;
      onAgentStart: (agent: string, agentType: string, round: number | string) => void;
      onChunk: (text: string, agent: string, agentType: string, round: number | string) => void;
      onAgentDone: (agent: string, agentType: string, round: number | string) => void;
      onDone: () => void;
      onError: (error: string) => void;
    },
    signal?: AbortSignal,
  ) => {
    let finished = false;
    // KT-2386 — the debate said its last word (`done` or `error`); an end without it is a lost connection.
    let ended = false;
    const done = () => { if (!finished) { finished = true; handlers.onDone(); } };
    const lost = (cause: unknown) => {
      console.warn('Debate stream lost before its last event:', cause);
      handlers.onError(lostStreamText('debate'));
    };

    const res = await fetch(`${_apiBase}/api/discussions/${id}/orchestrate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(req),
      ...(signal && { signal }),
    }).catch(e => {
      if (e.name === 'AbortError') { done(); return null; }
      handlers.onError(String(e));
      return null;
    });
    if (!res) return;

    if (!res.ok || !res.body) {
      handlers.onError(`HTTP ${res.status}`);
      return;
    }

    try {
      await readSSE(res.body, (eventType, p) => {
        switch (eventType) {
          case 'system': handlers.onSystem(p.text); break;
          case 'round': handlers.onRound(p.round, p.total); break;
          case 'agent_start': handlers.onAgentStart(p.agent, p.agent_type, p.round); break;
          case 'chunk': handlers.onChunk(p.text, p.agent, p.agent_type, p.round); break;
          case 'agent_done': handlers.onAgentDone(p.agent, p.agent_type, p.round); break;
          case 'done': ended = true; done(); break;
          case 'error': ended = true; handlers.onError(p.error ?? 'Unknown error'); break;
        }
      });
    } catch (e: unknown) {
      if (e instanceof DOMException && e.name === 'AbortError') { done(); return; }
      if (!ended) { lost(e); return; }
    }

    if (ended) done();
    else lost('the stream closed');
  },
};

/** Durable, human-gated actions proposed by an agent inside a discussion.
 * The backend validates and persists the typed action when the source message
 * is inserted; the frontend only reads this registry and launches by id. */
export const discussionActions = {
  list: (discussionId: string) =>
    api<DiscussionAction[]>('GET', `/discussions/${encodeURIComponent(discussionId)}/actions`),
  get: (actionId: string) =>
    api<DiscussionAction>('GET', `/discussion-actions/${encodeURIComponent(actionId)}`),
  cancel: (actionId: string) =>
    api<DiscussionAction>('POST', `/discussion-actions/${encodeURIComponent(actionId)}/cancel`, {}),
  launch: (actionId: string, request: LaunchDiscussionActionRequest) =>
    api<DiscussionAction>('POST', `/discussion-actions/${encodeURIComponent(actionId)}/launch`, request),
};

export interface PlanningTaskListFilters {
  search?: string;
  status?: PlanningTaskStatus;
  priority?: PlanningTaskPriority;
  projectId?: string;
  discussionId?: string;
  tag?: string;
  withDiscussion?: boolean;
  cursor?: number;
  limit?: number;
  /** `false` skips the per-project and General counts when only `total` is read. */
  withCounts?: boolean;
}

export const planning = {
  list: (filters: PlanningTaskListFilters = {}) => {
    const query = new URLSearchParams();
    if (filters.search) query.set('search', filters.search);
    if (filters.status) query.set('status', filters.status);
    if (filters.priority) query.set('priority', filters.priority);
    if (filters.projectId) query.set('project_id', filters.projectId);
    if (filters.discussionId) query.set('discussion_id', filters.discussionId);
    if (filters.tag) query.set('tag', filters.tag);
    if (filters.withDiscussion !== undefined) {
      query.set('with_discussion', String(filters.withDiscussion));
    }
    if (filters.cursor !== undefined) query.set('cursor', String(filters.cursor));
    if (filters.limit !== undefined) query.set('limit', String(filters.limit));
    if (filters.withCounts !== undefined) query.set('with_counts', String(filters.withCounts));
    const suffix = query.size > 0 ? `?${query.toString()}` : '';
    return api<PlanningTaskListResponse>('GET', `/planning/tasks${suffix}`);
  },
  get: (taskId: string) =>
    api<PlanningTaskDetail>('GET', `/planning/tasks/${encodeURIComponent(taskId)}`),
  create: (request: CreatePlanningTaskRequest) =>
    api<PlanningTaskDetail>('POST', '/planning/tasks', request),
  update: (taskId: string, request: UpdatePlanningTaskRequest) =>
    api<PlanningTaskDetail>(
      'PATCH',
      `/planning/tasks/${encodeURIComponent(taskId)}`,
      request,
    ),
  updateDod: (
    taskId: string,
    dodId: string,
    request: UpdatePlanningDodItemRequest,
  ) =>
    api<PlanningTaskDetail>(
      'PATCH',
      `/planning/tasks/${encodeURIComponent(taskId)}/dod/${encodeURIComponent(dodId)}`,
      request,
    ),
  linkDiscussion: (taskId: string, request: LinkPlanningDiscussionRequest) =>
    api<DiscussionPlan>(
      'POST',
      `/planning/tasks/${encodeURIComponent(taskId)}/discussions`,
      request,
    ),
  addBlocker: (taskId: string, request: AddPlanningBlockerRequest) =>
    api<PlanningTaskDetail>(
      'POST',
      `/planning/tasks/${encodeURIComponent(taskId)}/blockers`,
      request,
    ),
  removeBlocker: (
    taskId: string,
    blockerTaskId: string,
    request: RemovePlanningBlockerRequest = {},
  ) => api<PlanningTaskDetail>(
    'DELETE',
    `/planning/tasks/${encodeURIComponent(taskId)}/blockers/${encodeURIComponent(blockerTaskId)}`,
    request,
  ),
  /** KT-154 — put an agent on a task (idempotent on its typed identity). */
  assign: (taskId: string, request: AssignPlanningTaskRequest) =>
    api<PlanningTaskDetail>(
      'POST',
      `/planning/tasks/${encodeURIComponent(taskId)}/assignees`,
      request,
    ),
  unassign: (taskId: string, request: UnassignPlanningTaskRequest) =>
    api<PlanningTaskDetail>(
      'DELETE',
      `/planning/tasks/${encodeURIComponent(taskId)}/assignees`,
      request,
    ),
  discussionPlan: (discussionId: string) =>
    api<DiscussionPlan>('GET', `/discussions/${encodeURIComponent(discussionId)}/plan`),
  proposals: (discussionId: string, pendingOnly = true) => {
    const query = new URLSearchParams({
      discussion_id: discussionId,
      pending_only: String(pendingOnly),
    });
    return api<ProposalListResponse>('GET', `/planning/proposals?${query.toString()}`);
  },
  proposal: (proposalId: string) =>
    api<PlanningProposal>(
      'GET',
      `/planning/proposals/${encodeURIComponent(proposalId)}`,
    ),
  decideProposalItem: (
    proposalId: string,
    itemId: string,
    request: ProposalDecisionRequest,
  ) =>
    api<ProposalDecisionResponse>(
      'POST',
      `/planning/proposals/${encodeURIComponent(proposalId)}/items/${encodeURIComponent(itemId)}/decision`,
      request,
    ),
  changes: (discussionId: string, since?: string) => {
    const suffix = since ? `?since=${encodeURIComponent(since)}` : '';
    return api<PlanningTaskChange[]>(
      'GET',
      `/discussions/${encodeURIComponent(discussionId)}/plan/changes${suffix}`,
    );
  },
};

// ─── Workflows ─────────────────────────────────────────────────────────────

/** The query of an export: the cited objects it leaves out (KT-2206), and what
 *  the buttons of an Artifact run that it adds (KT-2673). */
const exportQuery = (exclude: string[], include: string[] = []) => {
  const query = new URLSearchParams();
  if (exclude.length > 0) query.set('exclude', exclude.join(','));
  if (include.length > 0) query.set('include', include.join(','));
  return query.size > 0 ? `?${query}` : '';
};

/** KT-2580 — the masked values of an export, by place, and the file that keeps some. */
export const exportsApi = {
  preview: (request: ExportKeepRequest) => api<ExportKeepPreview>('POST', '/exports/preview', request),
  /** KT-1820 — the file left: the formats shown with it become those of their datasets. */
  acceptFormats: (request: AcceptDataFormats) => api<number>('POST', '/exports/formats', request),
  /** The strong confirmation is always asked: the path stands for the content and the choices shown. */
  kept: async (request: ExportKeepRequest, approval: string, fallback: string): Promise<{ filename: string; blob: Blob }> => {
    const path = `/api/exports/${encodeURIComponent(approval)}/kept`;
    const response = await strongFetch(`${_apiBase}${path}`, {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      credentials: 'same-origin',
      body: JSON.stringify(request),
    }, path);
    if (!response.ok) throw await exportRefusal(response);
    return {
      filename: dispositionFilename(response.headers.get('content-disposition'), fallback),
      blob: await response.blob(),
    };
  },
  /** KT-2202 — the same export as a zip of files a person can review. */
  folder: async (exported: Blob): Promise<{ filename: string; blob: Blob }> => {
    const response = await fetch(`${_apiBase}/api/exports/folder`, {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: exported,
    });
    if (!response.ok || !response.headers.get('content-type')?.includes('zip')) throw await exportRefusal(response);
    return {
      filename: dispositionFilename(response.headers.get('content-disposition'), 'export.zip'),
      blob: await response.blob(),
    };
  },
  /** A zip (`zip`), or the files of a folder by path, as the JSON the imports read. */
  open: async (files: { path: string; file: File }[]): Promise<string> => {
    const form = new FormData();
    for (const { path, file } of files) form.append(path, file);
    const response = await fetch(`${_apiBase}/api/exports/open`, { method: 'POST', headers: { ...authHeaders() }, body: form });
    const json = await response.json().catch(() => /* not JSON: the status is reported below */ null) as ApiResponse<OpenedExport> | null;
    if (!json?.data) {
      if (json?.error) throw new ApiRequestError(json.error, json.error_code, json);
      throw new Error(`Import failed (${response.status})`);
    }
    return json.data.content;
  },
};

/** Why an export was refused: a coded refusal, which the dialog words, or its status. */
async function exportRefusal(response: Response): Promise<Error> {
  let json: Partial<ApiResponse<unknown>> | null = null;
  try { json = await response.json(); } catch { /* a plain-text answer */ }
  if (json && typeof json.error === 'string') return new ApiRequestError(json.error, json.error_code, json);
  return new Error(`Export failed (${response.status})`);
}

export const workflows = {
  list: () => api<WorkflowSummary[]>('GET', '/workflows'),
  get: (id: string) => api<Workflow>('GET', `/workflows/${id}`),
  /** KT-1017 — Exec command lines refused at run time, with suggested rewrites. */
  unsafeSteps: (id: string) => api<UnsafeExecStep[]>('GET', `/workflows/${id}/unsafe-steps`),
  /** KT-1138 — whether the saved workflow, its sub-workflows and rollbacks can start. */
  readiness: (id: string) => api<WorkflowReadiness>('GET', `/workflows/${id}/readiness`),
  /** KT-1270 — the projects this workflow's runs reach, and whether the human
   *  validation still holds (any change to the workflow suspends it). */
  scope: (id: string) => api<WorkflowScope>('GET', `/workflows/${encodeURIComponent(id)}/scope`),
  setScope: (id: string, request: SetWorkflowScopeRequest) =>
    api<WorkflowScope>('PUT', `/workflows/${encodeURIComponent(id)}/scope`, request),
  /** Withdraw one project (or all, `project_id: null`); always available. */
  revokeScope: (id: string, request: RevokeWorkflowScopeRequest) =>
    api<WorkflowScope>('POST', `/workflows/${encodeURIComponent(id)}/scope/revoke`, request),
  /** KT-1017 — whether a command line sends run values to an unmodelled program. */
  execLineCheck: (req: ExecLineCheckRequest) => api<ExecLineCheck>('POST', '/exec/line-check', req),
  /** KT-918 — where each declared script file stands against its approved hash. */
  execScriptStatus: (req: ExecScriptStatusRequest) =>
    api<ExecScriptFileStatus[]>('POST', '/workflows/exec-scripts/status', req),
  create: (req: CreateWorkflowRequest) => api<Workflow>('POST', '/workflows', req),
  /** 0.8.3 — atomic bundle creation. POSTs a payload with optional
   *  `quick_prompts` / `quick_apis` / `custom_apis` sections plus a
   *  `workflow` section that may reference them via `@bundle:<id>`
   *  sentinels. The server creates everything in a single SQLite
   *  transaction — rollback on any failure, no orphan rows. Drives
   *  the `KRONN:BUNDLE_READY` chat signal flow. */
  // KT-1017 — an agent's chat proposal is an agent save; the wizard's own
  // decomposed preset is the human's.
  createBundle: (req: unknown) => api<BundleResponse>('POST', '/workflows/bundle', req),
  createHumanBundle: (req: unknown) => api<BundleResponse>('POST', '/workflows/bundle/human', req),
  createAgentProposal: (req: unknown) => api<Workflow>('POST', '/workflows/agent-proposal', req),
  update: (id: string, req: UpdateWorkflowRequest) => api<Workflow>('PUT', `/workflows/${id}`, req),
  /** KT-1037 — workflows Kronn disabled on its own, awaiting a human review. */
  autoDisabled: () => api<AutoDisabledWorkflow[]>('GET', '/workflows/auto-disabled'),
  /** KT-1037 — a human enables one workflow or several after review. */
  reenable: (ids: string[]) => api<Workflow[]>('POST', '/workflows/reenable', { ids }),
  /** KT-2089 — what agents changed since a human last had the workflow running. */
  changes: (id: string) => api<WorkflowChanges>('GET', `/workflows/${id}/changes`),
  /** KT-2522 — every saved version of a workflow, newest first. */
  revisions: (id: string) => api<WorkflowRevisionSummary[]>('GET', `/workflows/${id}/revisions`),
  revision: (id: string, revision: number) => api<WorkflowRevision>('GET', `/workflows/${id}/revisions/${revision}`),
  restoreRevision: (id: string, revision: number) => api<Workflow>('POST', `/workflows/${id}/revisions/${revision}/restore`),
  deleteRevision: (id: string, revision: number) => api<void>('DELETE', `/workflows/${id}/revisions/${revision}`),
  /** KT-2089 — enables what `changes` was read for, refused if it changed since. */
  reenableReviewed: (changes: WorkflowChanges) => api<Workflow[]>('POST', '/workflows/reenable', {
    ids: changes.reenable.map(item => item.id),
    reviewed: { workflow_id: changes.workflow_id, revision: changes.revision },
  }),
  /** KT-2152 — approves the lines the review showed and enables `ids`, under one strong confirmation. */
  approveLines: (req: ApproveWorkflowLinesRequest) => api<Workflow[]>('POST', '/workflows/approve-lines', req),
  delete: (id: string) => api<void>('DELETE', `/workflows/${id}`),
  trigger: (id: string) => api<WorkflowRun>('POST', `/workflows/${id}/trigger`),
  promoteShadow: (id: string, req: PromoteShadowRequest) => api<Workflow>('POST', `/workflows/${id}/shadow/promote`, req),
  /** KT-1459 — per step that ran shadows, the main execution beside what each shadow was and produced. */
  stepShadows: (id: string, runId: string) => api<StepShadowComparison[]>('GET', `/workflows/${id}/runs/${runId}/step-shadows`),
  /** KT-1990 — the Artifact of one execution of a step (`shadowId` null for the main one): made once, opened after. */
  makeStepArtifact: (id: string, runId: string, resultIndex: number, shadowId: string | null) =>
    api<StepArtifactMade>('POST', `/workflows/${id}/runs/${runId}/step-artifacts`, { result_index: resultIndex, shadow_id: shadowId }),
  /** KT-1990 — the Artifacts of a step's renders, made where missing, main first then shadows in start order. */
  stepArtifactMosaic: (id: string, runId: string, resultIndex: number) =>
    api<StepArtifactMosaic>('POST', `/workflows/${id}/runs/${runId}/step-artifacts/mosaic`, { result_index: resultIndex }),
  /** KT-1990 — how many library Artifacts deleting one run (or every run) takes with it. */
  stepArtifactCount: (id: string, runId?: string) =>
    api<StepArtifactCount>('GET', `/workflows/${id}/step-artifacts/count${runId ? `?run_id=${encodeURIComponent(runId)}` : ''}`),

  /** Trigger with SSE streaming for real-time progress.
   *  0.6.0 UX pass — accepts optional `variables` payload for workflows
   *  declaring manual launch variables. Required-but-empty values
   *  surface as a "Variable « X » est obligatoire…" SSE error. */
  triggerStream: async (
    id: string,
    onStepStart: (data: { step_name: string; step_index: number; total_steps: number }) => void,
    onStepDone: (data: StepResult) => void,
    onRunDone: (data: { status: string }) => void,
    /** `refusal`: a launch refused on the workflow's configuration, coded (KT-2339).
     *  `lost`: the connection broke, not the run; with its id, Kronn keeps running it (KT-2386). */
    onError: (
      error: string,
      refusal?: { code: string; params: Record<string, string> },
      lost?: { runId: string | null },
    ) => void,
    signal?: AbortSignal,
    variables?: Record<string, string>,
    /** Live agent stdout chunks for the step currently in flight. Optional
     *  — older callers ignore them; the workflow live view uses them to
     *  render the in-progress step's output as it streams (no more
     *  60s of "spinner with no content" UX). */
    onStepProgress?: (text: string) => void,
    /** Fires once at the start with the freshly-created run_id. Optional.
     *  Used by the live view to surface a "⏹ Stop" button that calls
     *  `cancelRun(workflow_id, run_id)` — without the run_id the live
     *  view can't address the run it's watching. */
    onRunStart?: (runId: string) => void,
  ) => {
    const headers: Record<string, string> = { ...authHeaders() };
    let body: string | undefined;
    if (variables && Object.keys(variables).length > 0) {
      headers['Content-Type'] = 'application/json';
      body = JSON.stringify({ variables });
    }
    let runId: string | null = null;
    let ended = false;
    const lost = (cause: unknown) => {
      console.warn('Workflow trigger stream lost before its last event:', cause);
      onError(lostStreamText(runId ? 'run' : 'launch'), undefined, { runId });
    };
    const res = await fetch(`${_apiBase}/api/workflows/${id}/trigger`, {
      method: 'POST',
      headers,
      ...(body !== undefined && { body }),
      ...(signal && { signal }),
    }).catch(e => {
      if (e.name !== 'AbortError') lost(e);
      return null;
    });
    if (!res) return;
    if (!res.ok || !res.body) { onError(`HTTP ${res.status}`); return; }

    try {
      await readSSE(res.body, (eventType, parsed) => {
        if (eventType === 'run_start') {
          runId = parsed.run_id || null;
          onRunStart?.(parsed.run_id ?? '');
        }
        else if (eventType === 'step_start') onStepStart(parsed);
        else if (eventType === 'step_progress' && onStepProgress) onStepProgress(parsed.text ?? '');
        else if (eventType === 'step_done') onStepDone(parsed);
        else if (eventType === 'run_done') { ended = true; onRunDone(parsed); }
        else if (eventType === 'error') {
          ended = true;
          const refusal = typeof parsed.error_code === 'string'
            ? { code: parsed.error_code as string, params: (parsed.error_params ?? {}) as Record<string, string> }
            : undefined;
          onError(parsed.error ?? 'Unknown error', refusal);
        }
      });
    } catch (e: unknown) {
      if (e instanceof DOMException && e.name === 'AbortError') return;
      if (!ended) lost(e);
      return;
    }
    if (!ended) lost('the stream closed');
  },

  listRuns: (id: string, limit?: number, offset?: number, completeGroup = false, hideNoOp = false) => {
    const params: string[] = [];
    if (limit != null) {
      params.push(`limit=${encodeURIComponent(limit)}`, `offset=${encodeURIComponent(offset ?? 0)}`);
      if (completeGroup) params.push('complete_group=true');
    }
    if (hideNoOp) params.push('hide_no_op=true');
    const query = params.length > 0 ? `?${params.join('&')}` : '';
    return api<WorkflowRun[]>('GET', `/workflows/${id}/runs${query}`);
  },
  /** KT-1100 — `hideNoOp` leaves out the runs that changed nothing. */
  countRuns: (id: string, hideNoOp = false) =>
    api<number>('GET', `/workflows/${id}/runs/count${hideNoOp ? '?hide_no_op=true' : ''}`),
  getRun: (id: string, runId: string) => api<WorkflowRun>('GET', `/workflows/${id}/runs/${runId}`),
  deleteRun: (id: string, runId: string) => api<RunDeletion>('DELETE', `/workflows/${id}/runs/${runId}`),
  deleteAllRuns: (id: string) => api<RunDeletion>('DELETE', `/workflows/${id}/runs`),
  /** Stop a Running workflow run. Cascades to child batch discs (each running
   *  agent gets its own cancel token triggered). Idempotent. */
  cancelRun: (id: string, runId: string) =>
    api<{ run_cancelled: boolean; child_discs_cancelled: number }>(
      'POST', `/workflows/${id}/runs/${runId}/cancel`, {}
    ),
  /** A2 — resume an Interrupted run (backend restart/crash). Atomic claim
   *  backend-side: a double-click gets one resume + one error. */
  /** KT-2088 — a Failed run resumes from its failed step; `failure_occurrence`
   *  binds the request to the failure the caller read. */
  resumeRun: (
    runId: string,
    request: ResumeInterruptedRequest = { retry_uncertain_effect: false },
  ) =>
    api<{ run_id: string; new_status: string }>(
      'POST', `/workflow-runs/${runId}/resume`, request
    ),
  /** KT-2088 — what a finished run had, read before it starts again. */
  relaunchPlan: (runId: string) => api<RelaunchPlan>('GET', `/workflow-runs/${encodeURIComponent(runId)}/relaunch`),
  relaunchRun: (runId: string, request: RelaunchRunRequest) =>
    api<RelaunchRunResponse>('POST', `/workflow-runs/${encodeURIComponent(runId)}/relaunch`, request),
  /** KT-1657 — every unfinished run; a run paused on a provider quota
   *  carries `quota.wake_at`. */
  activeRuns: () => api<ActiveRunSummary[]>('GET', '/workflows/active-runs'),
  quotaAgentRequirements: (runId: string) =>
    api<QuotaAgentRequirements>('GET', `/workflow-runs/${runId}/quota-agent`),
  /** KT-1657 — move the refused step of a quota-paused run to another
   *  installed agent (the run keeps waiting; resume it or let the provider
   *  re-check wake it). */
  switchQuotaAgent: (runId: string, choice: StepAgentOverride) =>
    api<SwitchQuotaAgentResponse>('POST', `/workflow-runs/${runId}/quota-agent`, choice),
  /** 0.7.0 Phase 4 — submit operator's decision on a paused (Gate) run.
   *  `decision` ∈ "approve" | "request_changes" | "reject".
   *  `comment` is required for request_changes (the agent needs feedback).
   *  Returns the new run status (Running on approve / request_changes,
   *  Failed on reject). The actual continuation runs in the background. */
  /** KT-1043 — the Security settings a run on this host would refuse. */
  safetyCheck: (request: SafetyCheckRequest) =>
    api<SafetyWarning[]>('POST', '/workflows/safety-check', request),
  /** KT-1103 — the zone a schedule is read in and its next 3 firings. */
  cronPreview: (request: CronPreviewRequest) =>
    api<CronPreview>('POST', '/workflows/cron-preview', request),
  /** The steps the waiting gate offers on "Request changes", default first,
   *  from the revision the run executes (what `decideRun` accepts). */
  runGateChoices: (id: string, runId: string) =>
    api<string[]>('GET', `/workflows/${id}/runs/${runId}/gate-choices`),
  decideRun: (id: string, runId: string, payload: DecideRunRequest) =>
    api<DecideRunResponse>(
      'POST', `/workflows/${id}/runs/${runId}/decide`, payload
    ),
  /** 0.7.0 — create an isolated test worktree on a run's preserved branch.
   *  The agent committed locally but couldn't push (pre-push hook, no auth, …);
   *  this hands the operator a path they can `cd` into to verify the work
   *  without touching their main checkout. Each run has one test worktree,
   *  reused only at the requested commit. Ask before calling `deleteTestWorktree`. */
  createTestWorktree: (id: string, runId: string, branchIndex?: number) =>
    api<{ worktree_path: string; branch_name: string; head_sha: string }>(
      'POST', `/workflows/${id}/runs/${runId}/test-worktree`,
      branchIndex != null ? { branch_index: branchIndex } : {},
    ),
  deleteTestWorktree: (id: string, runId: string) =>
    api<void>('DELETE', `/workflows/${id}/runs/${runId}/test-worktree`),
  /** 0.7.0 UX pass — export a single workflow as a self-contained JSON.
   *  Triggers a browser file download via Content-Disposition. Different
   *  contract from the regular `api()` helper (binary-style response,
   *  not the {success, data} envelope), so we bypass it. */
  exportWorkflow: async (id: string, exclude: string[] = [], include: string[] = []): Promise<{ filename: string; blob: Blob }> => {
    // KT-2206 — `exclude`: the objects the steps cite that the file leaves out.
    const r = await fetch(`/api/workflows/${id}/export${exportQuery(exclude, include)}`, { credentials: 'same-origin' });
    if (!r.ok) throw await exportRefusal(r);
    const filename = dispositionFilename(r.headers.get('content-disposition'), `workflow-${id}.kronn-workflow.json`);
    return { filename, blob: await r.blob() };
  },
  /** 0.7.0 UX pass — import a workflow from a previously-exported JSON. */
  importWorkflow: async (payload: ImportWorkflowRequest): Promise<ImportWorkflowResult> => {
    let notes: ConnectionImportNote[] = [];
    const workflow = await api<Workflow>('POST', '/workflows/import', payload, undefined, json => {
      notes = json.connection_notes ?? [];
    });
    return { workflow, connection_notes: notes };
  },
  /** KT-2329 — a copy made as the MCP `workflow_clone` makes one: the workflow's
   *  own export imported back (fresh ids, the ids its texts cite kept), renamed
   *  and disabled. */
  clone: async (id: string, name: string, projectId: string | null): Promise<Workflow> => {
    const r = await fetch(`/api/workflows/${id}/export?follow_cited=false`, { credentials: 'same-origin' });
    if (!r.ok) throw new Error(`Export failed (${r.status})`);
    const { workflow } = await workflows.importWorkflow({ content: await r.text(), project_id: projectId, keep_pasted: true });
    return workflows.update(workflow.id, { name, enabled: false });
  },
  /** KT-1446 — what importing this file does with its custom skills. Read-only. */
  previewImport: (payload: ImportWorkflowRequest) =>
    api<WorkflowImportPreview>('POST', '/workflows/import/preview', payload),
  /** Dry-run preview of a BatchQuickPrompt step: returns parsed items, sample
   *  rendered prompt, QP info, errors. NO discussion is created. */
  testBatchStep: (req: { step: WorkflowStep; mock_previous_output?: string | null; previous_step_name?: string | null }) =>
    api<BatchPreview>('POST', '/workflows/test-batch-step', req),
  /** Pure JSONPath extraction on a client-provided JSON sample — no network,
   *  no DB. Drives the wizard's live preview box so users can refine their
   *  path without re-hitting the API. Returns a 200 even on invalid path
   *  (error goes into the `error` field for inline display). */
  testExtract: (req: { sample: unknown; path: string; fallback?: unknown; fail_on_empty?: boolean }) =>
    api<{ value: unknown; value_type: string; is_empty: boolean; error: string | null }>(
      'POST', '/workflow-steps/test-extract', req,
    ),
  /** Run an ApiCall step end-to-end (real HTTP, real auth) and return the
   *  structured envelope. Drives the wizard's "Tester" button. */
  testApiCall: (req: { step: WorkflowStep; project_id: string }) =>
    api<TestApiCallResponse>(
      'POST', '/workflow-steps/test-api-call', req,
    ),
  /** Execute every saved Quick API of a CollectApiData step and return the
   *  exact aggregate envelope. The sample only lives in wizard memory. */
  testCollectApiData: (req: TestCollectApiDataRequest) =>
    api<TestApiCallResponse>(
      'POST', '/workflow-steps/test-collect-api-data', req,
    ),
  /** Preview the exact deterministic TransformData runtime against pasted
   *  mock/real JSON. No DB, network, agent or workflow run is involved. */
  previewTransformData: (req: PreviewTransformDataRequest) =>
    api<PreviewTransformDataResponse>(
      'POST', '/workflow-steps/preview-transform-data', req,
    ),
  suggestions: (projectId: string) => api<WorkflowSuggestion[]>('GET', `/projects/${projectId}/workflow-suggestions`),
  /** Batch runs with parent workflow meta (name + run sequence) — feeds the
   *  sidebar pastille that jumps from a batch group back to its spawning workflow. */
  listBatchRunSummaries: () => api<BatchRunSummary[]>('GET', '/workflow-runs/batch-summaries'),
  /** Persist or reopen a free cross-run discussion comparison. */
  createAdHocComparison: (request: CreateAdHocCompareRequest) =>
    api<CreateAdHocCompareResponse>('POST', '/comparisons', request),
  /** Delete a batch workflow run AND all its child discussions atomically.
   *  Returns the count of discussions actually deleted. */
  deleteBatchRun: (runId: string) =>
    // KT-2209 — `kept_worktrees` / `kept_branches` (absent when empty): each
    // child worktree or branch left on disk, with why, in English; `kept`
    // (KT-2270): the same items with their reason as a code; `notes`: what
    // releasing a child's finished task checkouts says otherwise.
    api<{
      run_id: string;
      discussions_deleted: number;
      kept_worktrees?: string[];
      kept_branches?: string[];
      notes?: string[];
      kept?: BatchDeleteKept[];
    }>('DELETE', `/workflow-runs/${runId}`),
  /** Re-run the durable agent+tier+connection matrix with today's model mapping. */
  retryBatchRun: (runId: string) =>
    api<BatchRunResponse>('POST', `/workflow-runs/${runId}/retry`),
  /** KT-2209 — « Stop the batch »: its running agents are stopped and no
   *  pending child is admitted afterwards. */
  stopBatchRun: (runId: string) =>
    api<{ run_cancelled: boolean; child_discs_cancelled: number }>(
      'POST', `/workflow-runs/${runId}/cancel`, {}
    ),
  /** Rankings + independent human/AI quality evaluations for a Compare run. */
  getBatchCompareDetails: (runId: string) =>
    api<BatchCompareDetails>('GET', `/workflow-runs/${runId}/compare-details`),
  updateBatchCompareManualScore: (runId: string, discussionId: string, score: number | null) =>
    api<BatchCompareDetails>(
      'PUT',
      `/workflow-runs/${runId}/compare-details/${discussionId}/manual`,
      { score },
    ),
  startBatchCompareJudge: (runId: string, request: StartBatchCompareJudgeRequest) =>
    api<StartBatchCompareJudgeResponse>('POST', `/workflow-runs/${runId}/compare-judge`, request),
  startBatchCompareImprovement: (runId: string, request: StartBatchCompareImprovementRequest) =>
    api<StartBatchCompareImprovementResponse>('POST', `/workflow-runs/${runId}/compare-improve`, request),

  /** Test a single step with mock context (SSE streaming, dry-run by default) */
  testStepStream: async (
    req: TestStepRequest,
    onStepStart: (data: { step_name: string; step_index: number; total_steps: number }) => void,
    onStepDone: (data: StepResult) => void,
    onRunDone: (data: { status: string }) => void,
    onError: (error: string) => void,
    signal?: AbortSignal,
    onProgress?: (text: string) => void,
  ) => {
    const res = await fetch(`${_apiBase}/api/workflows/test-step`, {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify(req),
      ...(signal && { signal }),
    }).catch(e => {
      if (e.name !== 'AbortError') onError(String(e));
      return null;
    });
    if (!res) return;
    if (!res.ok || !res.body) { onError(`HTTP ${res.status}`); return; }

    await parseSSEStream(res, {
      onEvent: (type, data) => {
        if (type === 'step_start') onStepStart(data as { step_name: string; step_index: number; total_steps: number });
        else if (type === 'step_progress' && onProgress) onProgress((data as { text: string }).text);
        else if (type === 'step_done') onStepDone(data as StepResult);
        else if (type === 'run_done') onRunDone(data as { status: string });
        else if (type === 'error') onError((data as { error: string }).error ?? 'Unknown error');
      },
      onDone: () => {},
      onError,
    }, 'stepTest');
  },
};

export interface ExecutionVariableMetadata {
  id: string;
  resolved_at: string;
  expires_at: string | null;
  purged: boolean;
  provenance: Array<{
    name: string;
    source: 'user_input' | 'kronn_context' | 'project_env';
    source_ref: string | null;
    effective_source_ref: string;
    overridden: boolean;
  }>;
}

export interface ExecutionVariablePreviewResponse {
  run_kind: 'preview';
  run_id: string;
  metadata: ExecutionVariableMetadata;
}

export const executionVariables = {
  preview: (projectId: string | null | undefined, variables: PromptVariable[]) =>
    api<ExecutionVariablePreviewResponse>('POST', '/execution-context/preview', {
      project_id: projectId ?? null,
      variables,
    }),
  metadata: (runKind: string, runId: string) =>
    api<ExecutionVariableMetadata>('GET', `/execution-context/${encodeURIComponent(runKind)}/${encodeURIComponent(runId)}`),
  reveal: (runKind: string, runId: string, variable: string) =>
    api<string>('POST', `/execution-context/${encodeURIComponent(runKind)}/${encodeURIComponent(runId)}/reveal`, { variable }),
  extend: (runKind: string, runId: string, days: number) =>
    api<void>('POST', `/execution-context/${encodeURIComponent(runKind)}/${encodeURIComponent(runId)}/extend`, { days }),
};

// ─── Pages vivantes (0.10.0) ──────────────────────────────────────────────

export const pages = {
  /** KT-2206 — `exclude`: the objects the steps cite that the file leaves out. */
  exportArtifact: (id: string, exclude: string[] = []) => api<ArtifactBundle>('GET',
    `/pages/${encodeURIComponent(id)}/export${exportQuery(exclude)}`),
  previewImport: (request: ArtifactImportRequest) => api<ArtifactImportPreview>('POST', '/pages/import/preview', request),
  importArtifact: (request: ArtifactImportRequest) => api<ArtifactImportResult>('POST', '/pages/import', request),
  capability: () => api<LivePagesCapability>('GET', '/pages/capability'),
  list: (projectId?: string) => api<LivePage[]>(
    'GET',
    `/pages${projectId ? `?project_id=${encodeURIComponent(projectId)}` : ''}`,
  ),
  get: (id: string) => api<LivePageDetail>('GET', `/pages/${encodeURIComponent(id)}`),
  state: (id: string, projectId: string | null, action: { op: 'load' } | { op: 'clear'; if_version?: string } | { op: 'save'; json: string; if_version?: string }) =>
    api<{ json: string | null; version: string; limit: number }>('POST', `/pages/${encodeURIComponent(id)}/state`, { project_id: projectId ?? '', ...action }),
  /** KT-2523 — runs the workflow that fills this data, or says who has to agree. */
  refreshDataset: (id: string, dataset: string, confirmed?: string, remember = false) => api<LivePageDatasetRefresh>(
    'POST', `/pages/${encodeURIComponent(id)}/datasets/${encodeURIComponent(dataset)}/refresh`,
    confirmed ? { confirmed, remember } : {}),
  /** KT-2774 — what the page asked of a Gate: decided when a person agreed to it before, or for the card. */
  decideGate: (id: string, request: DecidePageGateRequest) => api<PageGateDecision>(
    'POST', `/pages/${encodeURIComponent(id)}/gate-decisions`, request),
  approvals: (id: string) => api<LivePageApproval[]>('GET', `/pages/${encodeURIComponent(id)}/approvals`),
  revokeApproval: (id: string, approvalId: string) => api<boolean>(
    'DELETE', `/pages/${encodeURIComponent(id)}/approvals/${encodeURIComponent(approvalId)}`),
  /** What changed since data revision `since` for a view showing HTML revision `revisionId`. */
  data: (id: string, since: number, revisionId: string) => api<LivePageDataDelta>(
    'GET',
    `/pages/${encodeURIComponent(id)}/data?since=${since}&revision=${encodeURIComponent(revisionId)}`,
  ),
  /** KT-2772 — the revisions it keeps, and what keeping only `keep` would remove. */
  history: (id: string, keep?: number | 'follow') => {
    const asked = keep === 'follow' ? '?follow=true' : keep === undefined ? '' : `?keep=${keep}`;
    return api<LivePageHistory>('GET', `/pages/${encodeURIComponent(id)}/history${asked}`);
  },
  /** `null` follows the setting, 0 keeps them all. Applied at once, when what goes is what `seen` names. */
  keepRevisions: (id: string, kept: number | null, seen: string) => api<LivePageHistory>('PUT', `/pages/${encodeURIComponent(id)}/history`, { kept, seen }),
  removeRevisions: (id: string, before: number, seen: string) => api<LivePageHistory>('POST', `/pages/${encodeURIComponent(id)}/history/remove`, { before, seen }),
  allHistory: (keep?: number) => api<LivePagesHistory>('GET', `/page-history${keep === undefined ? '' : `?keep=${keep}`}`),
  keepAllRevisions: (kept: number, seen: string) => api<LivePagesHistory>('PUT', '/page-history', { kept, seen }),
  revisions: (id: string) => api<LivePageRevisionSummary[]>('GET', `/pages/${encodeURIComponent(id)}/revisions`),
  revision: (id: string, revisionId: string) =>
    api<LivePageRevision>('GET', `/pages/${encodeURIComponent(id)}/revisions/${encodeURIComponent(revisionId)}`),
  /** A file of one revision, or a library file its page may name (`kronn-asset:<id>`). */
  file: async (id: string, revisionId: string, path: string): Promise<Blob> => {
    const query = new URLSearchParams({ path, revision: revisionId });
    const res = await fetch(`${_apiBase}/api/pages/${encodeURIComponent(id)}/files?${query}`, { headers: { ...authHeaders() } });
    if (!res.ok) throw Object.assign(new Error(`Failed to load the file (${res.status})`), { status: res.status });
    return res.blob();
  },
  workflows: (id: string) => api<LivePageWorkflowLink[]>('GET', `/pages/${encodeURIComponent(id)}/workflows`),
  resources: (id: string) => api<LivePageResource[]>('GET', `/pages/${encodeURIComponent(id)}/resources`),
  publications: (id: string) => api<LivePagePublication[]>('GET', `/pages/${encodeURIComponent(id)}/publications`),
  discussions: (id: string) => api<LivePageDiscussionLink[]>('GET', `/pages/${encodeURIComponent(id)}/discussions`),
  create: (request: CreateLivePageRequest) => api<LivePageDetail>('POST', '/pages', request),
  update: (id: string, request: UpdateLivePageRequest) =>
    api<LivePageDetail>('PATCH', `/pages/${encodeURIComponent(id)}`, request),
  delete: (id: string) => api<void>('DELETE', `/pages/${encodeURIComponent(id)}`),
  /** KT-1990 — the run folders of the library: Artifacts made from step executions. */
  runFolders: () => api<StepArtifactFolder[]>('GET', '/step-artifacts'),
  /** KT-1990 — « Delete the folder »: the run's Artifacts, the run stays. */
  deleteRunFolder: (runId: string) =>
    api<StepArtifactCount>('DELETE', `/workflow-runs/${encodeURIComponent(runId)}/step-artifacts`),
  linkDiscussion: (id: string, request: LinkLivePageDiscussionRequest) =>
    api<LivePageDiscussionLink[]>('POST', `/pages/${encodeURIComponent(id)}/discussions`, request),
  unlinkDiscussion: (id: string, discussionId: string) =>
    api<void>('DELETE', `/pages/${encodeURIComponent(id)}/discussions/${encodeURIComponent(discussionId)}`),
  updateHtml: (id: string, request: UpdateLivePageHtmlRequest) =>
    api<LivePageRevision>('PUT', `/pages/${encodeURIComponent(id)}/html`, request),
  /** What is heavy in the HTML and the data goes to files; without `apply`, only said. */
  split: (id: string, request: SplitLivePageRequest) =>
    api<LivePageSplit>('POST', `/pages/${encodeURIComponent(id)}/split`, request),
  datasetUsage: (id: string) =>
    api<LivePageDatasetUsage[]>('GET', `/pages/${encodeURIComponent(id)}/dataset-usage`),
  deleteDataset: (id: string, name: string, force = false) =>
    api<DeleteLivePageDatasetResult>(
      'DELETE',
      `/pages/${encodeURIComponent(id)}/datasets/${encodeURIComponent(name)}${force ? '?force=true' : ''}`,
    ),
  updateDataset: (id: string, name: string, request: UpdateLivePageDatasetRequest) =>
    api<UpdateLivePageDatasetResult>('PATCH', `/pages/${encodeURIComponent(id)}/datasets/${encodeURIComponent(name)}`, request),
  publish: (id: string, request: PublishLivePageRequest) =>
    api<PublishLivePageResult>('POST', `/pages/${encodeURIComponent(id)}/publish`, request),
  actions: (id: string) =>
    api<LivePageAction[]>('GET', `/pages/${encodeURIComponent(id)}/actions`),
  actionLaunches: (id: string) =>
    api<LivePageAction[]>('GET', `/pages/${encodeURIComponent(id)}/action-launches`),
  getAction: (actionId: string) =>
    api<LivePageAction>('GET', `/live-page-actions/${encodeURIComponent(actionId)}`),
  cancelAction: (actionId: string) =>
    api<LivePageAction>('POST', `/live-page-actions/${encodeURIComponent(actionId)}/cancel`, {}),
  launchAction: (actionId: string, request: LaunchLivePageActionRequest) =>
    api<LivePageAction>('POST', `/live-page-actions/${encodeURIComponent(actionId)}/launch`, request),
  actionPrefill: (actionId: string, bindings: Record<string, string>) =>
    api<Record<string, string>>('POST', `/live-page-actions/${encodeURIComponent(actionId)}/prefill`, { bindings }),
  actionTrusts: (id: string) =>
    api<LivePageActionTrustState[]>('GET', `/pages/${encodeURIComponent(id)}/action-trusts`),
  trustAction: (actionId: string, fingerprint: string) =>
    api<LivePageActionTrust>('POST', `/live-page-actions/${encodeURIComponent(actionId)}/trust`, { fingerprint }),
  revokeActionTrust: (actionId: string) =>
    api<boolean>('DELETE', `/live-page-actions/${encodeURIComponent(actionId)}/trust`),
  defaultTodo: () => api<DefaultTodoStatus>('GET', '/defaults/todo'),
  installDefaultTodo: () => api<DefaultTodoStatus>('POST', '/defaults/todo/install', {}),
};

// ─── Quick Prompts ─────────────────────────────────────────────────────────

export interface BatchItem {
  title: string;
  /** Values rendered into the Quick Prompt's template. The prompt itself is
   *  never sent per item — the template owns it, and the substitution happens
   *  at execution from these values. */
  variables?: Record<string, string>;
}

export interface BatchPreview {
  sample_items: string[];
  total_items: number;
  capped_at: number;
  max_items_allowed: number;
  quick_prompt_id: string | null;
  quick_prompt_name: string | null;
  quick_prompt_icon: string | null;
  quick_prompt_agent: string | null;
  first_variable_name: string | null;
  /** First sample item's rendered prompt — kept for backward compat.
   *  Prefer `sample_rendered_prompts` for the per-item view. */
  sample_rendered_prompt: string | null;
  /** Rendered prompt for each sample item (same length & order as sample_items). */
  sample_rendered_prompts: string[];
  workspace_mode: string;
  wait_for_completion: boolean;
  errors: string[];
  /** Non-blocking warnings: dry-run succeeded but config would bite at runtime
   *  (e.g. {{steps.X.data}} against a FreeText step). Shown in orange. */
  warnings: string[];
}

export interface BatchRunRequest {
  items: BatchItem[];
  batch_name: string;
  project_id?: string | null;
  /** "Direct" (default) or "Isolated" — per-child git worktree. */
  workspace_mode?: string | null;
}

export interface BatchRunResponse {
  run_id: string;
  discussion_ids: string[];
  batch_total: number;
  /** Non-fatal SharedRun projection failures — the batch itself succeeded,
   *  but the corresponding RunStatusCard may fail to rehydrate for these. */
  shared_run_warnings?: string[];
}

export const quickPrompts = {
  list: () => api<QuickPrompt[]>('GET', '/quick-prompts'),
  create: (req: CreateQuickPromptRequest) => api<QuickPrompt>('POST', '/quick-prompts', req),
  update: (id: string, req: CreateQuickPromptRequest) => api<QuickPrompt>('PUT', `/quick-prompts/${id}`, req),
  setPinned: (id: string, pinned: boolean) =>
    api<QuickPrompt>('PATCH', `/quick-prompts/${id}`, { pinned }),
  delete: (id: string) => api<void>('DELETE', `/quick-prompts/${id}`),
  /** Workflow steps that name it — they fail on their next run once it is gone. */
  usage: (id: string) => api<number>('GET', `/quick-prompts/${id}/usage`),
  /**
   * Create N child discussions from a Quick Prompt + list of rendered prompts.
   * The frontend pre-renders each template (via the existing renderTemplate
   * helper) and posts a flat list of {title, prompt} tuples. Returns the
   * batch run id + the list of child discussion ids — the caller then fires
   * `POST /discussions/:id/run` on each one to start the agents.
   */
  batchRun: (qpId: string, req: BatchRunRequest) =>
    api<BatchRunResponse>('POST', `/quick-prompts/${qpId}/batch`, req),
  /**
   * Compare-agents fan-out — same prompt across N agents in parallel
   * (one disc per agent, all under one batch group). Mirrors `batchRun`
   * but the variation axis is the agent, not the input. Cf.
   * `project_qp_compare_agents` memory.
   */
  compareAgents: (
    qpId: string,
    req: {
      prompt: string;
      variables?: Record<string, string>;
      batch_name: string;
      targets: Array<{ agent: AgentType; tier: ModelTier; connection_id?: string }>;
      project_id?: string;
    },
  ) => api<BatchRunResponse>('POST', `/quick-prompts/${qpId}/compare-agents`, req),
  /** 0.7.0 UX pass — export a single QP as JSON file download. */
  exportQp: async (id: string): Promise<{ filename: string; blob: Blob }> => {
    const r = await fetch(`/api/quick-prompts/${id}/export`, { credentials: 'same-origin' });
    if (!r.ok) throw new Error(`Export failed (${r.status})`);
    const filename = dispositionFilename(r.headers.get('content-disposition'), `quick-prompt-${id}.kronn-qp.json`);
    return { filename, blob: await r.blob() };
  },
  importQp: (payload: ImportQuickPromptRequest, onNotes?: (notes: ConnectionImportNote[]) => void) =>
    api<QuickPrompt>('POST', '/quick-prompts/import', payload, undefined, json => onNotes?.(json.connection_notes ?? [])),
  /** 0.8.5 — full version history, newest first. Empty array for legacy
   *  QPs that pre-date 0.8.5 (no snapshot was seeded). */
  history: (id: string) => api<QuickPromptVersion[]>('GET', `/quick-prompts/${id}/history`),
  /** 0.8.5 — per-version aggregated launch metrics (avg tokens, avg
   *  duration, avg cost). One row per version that has ≥ 1 launch. */
  metrics: (id: string) => api<QuickPromptVersionMetrics[]>('GET', `/quick-prompts/${id}/metrics`),
  /** 0.8.5 — delete an archived QP version. Refused on the current
   *  (highest) version_index by the backend. Discussions stamped with
   *  the deleted version have their lineage cleared (lost attribution,
   *  the disc itself stays). */
  deleteVersion: (id: string, versionIndex: number) =>
    api<boolean>('DELETE', `/quick-prompts/${id}/versions/${versionIndex}`),
};

// ─── Quick APIs (0.6.0) ─────────────────────────────────────────────────────
// Mirror of `quickPrompts` for HTTP call templates. Same CRUD shape; the
// `runQa` endpoint executes the saved QuickApi standalone with the user-supplied
// variables and returns the parsed envelope (or the error message on failure).

export const quickApis = {
  list: () => api<QuickApi[]>('GET', '/quick-apis'),
  create: (req: CreateQuickApiRequest) => api<QuickApi>('POST', '/quick-apis', req),
  update: (id: string, req: CreateQuickApiRequest) => api<QuickApi>('PUT', `/quick-apis/${id}`, req),
  setPinned: (id: string, pinned: boolean) =>
    api<QuickApi>('PATCH', `/quick-apis/${id}`, { pinned }),
  delete: (id: string) => api<void>('DELETE', `/quick-apis/${id}`),
  /** Workflow steps that name it — they fail on their next run once it is gone. */
  usage: (id: string) => api<number>('GET', `/quick-apis/${id}/usage`),
  runQa: (id: string, req: RunQuickApiRequest) =>
    api<RunQuickApiResponse>('POST', `/quick-apis/${id}/run`, req),
  batchRunQa: (id: string, req: BatchRunQuickApiRequest) =>
    api<BatchRunQuickApiResponse>('POST', `/quick-apis/${id}/batch`, req),
  exportQa: async (id: string): Promise<{ filename: string; blob: Blob }> => {
    const r = await fetch(`/api/quick-apis/${id}/export`, { credentials: 'same-origin' });
    if (!r.ok) throw new Error(`Export failed (${r.status})`);
    const filename = dispositionFilename(r.headers.get('content-disposition'), `quick-api-${id}.kronn-qa.json`);
    return { filename, blob: await r.blob() };
  },
  importQa: (payload: ImportQuickApiRequest, onNotes?: (notes: ConnectionImportNote[]) => void) =>
    api<QuickApi>('POST', '/quick-apis/import', payload, undefined, json => onNotes?.(json.connection_notes ?? [])),
};

// ─── Quick Execs (0.10.0) ───────────────────────────────────────────────────

export const quickExecs = {
  list: () => api<QuickExec[]>('GET', '/quick-execs'),
  /** KT-1398 — the Quick Execs a run refuses until a human approves them. */
  pendingApprovals: () => api<QuickExecPendingApproval[]>('GET', '/quick-execs/pending-approvals'),
  /** KT-1490 — a human activates a Quick Exec that waits; the line read must still be the stored one. */
  activate: (id: string, line: ActivateQuickExecRequest) =>
    api<QuickExec>('POST', `/quick-execs/${id}/activate`, line),
  /** KT-2212 — « Tout activer »: every line the human read, one strong proof,
   * all activated or none (a line changed since refuses the whole list). */
  activateBatch: (lines: ActivateQuickExecBatchLine[]) =>
    api<QuickExec[]>('POST', '/quick-execs/activate-batch', { lines }),
  /** KT-1490 — a human declines the line read; recorded server-side, the Quick Exec stays inactive. */
  refuseActivation: (id: string, line: ActivateQuickExecRequest) =>
    api<boolean>('POST', `/quick-execs/${id}/refuse-activation`, line),
  create: (req: CreateQuickExecRequest) => api<QuickExec>('POST', '/quick-execs', req),
  update: (id: string, req: CreateQuickExecRequest) =>
    api<QuickExec>('PUT', `/quick-execs/${id}`, req),
  setPinned: (id: string, pinned: boolean) =>
    api<QuickExec>('PATCH', `/quick-execs/${id}`, { pinned }),
  delete: (id: string) => api<void>('DELETE', `/quick-execs/${id}`),
  run: (id: string, req: RunQuickExecRequest) =>
    api<RunQuickExecResponse>('POST', `/quick-execs/${id}/run`, req),
  export: async (id: string): Promise<{ filename: string; blob: Blob }> => {
    const response = await fetch(`/api/quick-execs/${id}/export`, { credentials: 'same-origin' });
    if (!response.ok) throw new Error(`Export failed (${response.status})`);
    return {
      filename: dispositionFilename(response.headers.get('content-disposition'), `quick-exec-${id}.kronn-quick-exec.json`),
      blob: await response.blob(),
    };
  },
  import: (payload: ImportQuickExecRequest) =>
    api<QuickExec>('POST', '/quick-execs/import', payload),
};

// ─── Skills ─────────────────────────────────────────────────────────────────

export const skills = {
  list: () => api<Skill[]>('GET', '/skills'),
  create: (req: CreateSkillRequest) => api<Skill>('POST', '/skills', req),
  update: (id: string, req: CreateSkillRequest) => api<Skill>('PUT', `/skills/${id}`, req),
  delete: (id: string) => api<boolean>('DELETE', `/skills/${id}`),
  history: (id: string) => api<SkillVersion[]>('GET', `/skills/${id}/history`),
  restoreVersion: (id: string, versionIndex: number) =>
    api<SkillVersion>('POST', `/skills/${id}/versions/${versionIndex}/restore`, {}),
  /** KT-2257 — the L0 scan of one catalog skill, or of one of its versions. */
  security: (id: string, version?: number) =>
    api<SkillSecurityStatus>('GET', `/skills/${encodeURIComponent(id)}/security${version !== undefined ? `?version=${version}` : ''}`),
  /** The scan of every skill, repository-held ones included. */
  securityAll: () => api<SkillSecurityStatus[]>('GET', '/skills/security'),
};

// ─── Profiles ────────────────────────────────────────────────────────────────

export const profiles = {
  list: () => api<AgentProfile[]>('GET', '/profiles'),
  get: (id: string) => api<AgentProfile>('GET', `/profiles/${id}`),
  create: (req: CreateProfileRequest) => api<AgentProfile>('POST', '/profiles', req),
  update: (id: string, req: CreateProfileRequest) => api<AgentProfile>('PUT', `/profiles/${id}`, req),
  delete: (id: string) => api<boolean>('DELETE', `/profiles/${id}`),
  updatePersonaName: (id: string, personaName: string) => api<AgentProfile>('PUT', `/profiles/${id}/persona-name`, { persona_name: personaName }),
};

// ─── Directives ─────────────────────────────────────────────────────────────

export const directives = {
  list: () => api<Directive[]>('GET', '/directives'),
  create: (req: CreateDirectiveRequest) => api<Directive>('POST', '/directives', req),
  update: (id: string, req: CreateDirectiveRequest) => api<Directive>('PUT', `/directives/${id}`, req),
  delete: (id: string) => api<boolean>('DELETE', `/directives/${id}`),
};

// ─── Stats ──────────────────────────────────────────────────────────────────

export const stats = {
  tokenUsage: () => api<TokenUsageSummary>('GET', '/stats/tokens'),
  agentUsage: () => api<AgentUsageSummary[]>('GET', '/stats/agent-usage'),
};

// ─── RTK (Rust Token Killer — host-side compression proxy) ────────────────

export interface RtkAgentActivation {
  agent_type: AgentType;
  success: boolean;
  stdout: string;
  stderr: string;
}

/** Response shape of `POST /api/rtk/activate` — kept here rather than in
 *  `types/generated.ts` because the backend struct isn't consumed by any
 *  generated type downstream, so maintaining it inline is cheaper. */
export interface RtkActivateResponse {
  success: boolean;
  stdout: string;
  stderr: string;
  per_agent: RtkAgentActivation[];
}

/** Response shape of `GET /api/rtk/savings`. `available: false` means RTK
 *  isn't readable and the frontend should hide the counter entirely. */
export interface RtkSavings {
  available: boolean;
  total_tokens_saved: number;
  ratio_percent: number;
  sample_count: number;
}

/** Response shape of `GET /api/rtk/version`. `update_available: true`
 *  drives the "update available" pill in the RTK Settings card. */
export type { RtkVersionInfo } from '../types/generated';

export const rtk = {
  /** Wire RTK hooks into each supported agent. The backend filters to
   *  agents RTK actually supports (Claude Code, Codex, Gemini CLI at the
   *  time of writing) and spawns one `rtk init -g ...` per agent. */
  activate: (agents: AgentType[]) =>
    api<RtkActivateResponse>('POST', '/rtk/activate', { agents }),
  /** Remove RTK hooks from the given agents. Mirrors `activate` shape. */
  deactivate: (agents: AgentType[]) =>
    api<RtkActivateResponse>('POST', '/rtk/deactivate', { agents }),
  /** Read the global savings counter RTK keeps in its own SQLite. */
  savings: () => api<RtkSavings>('GET', '/rtk/savings'),
  /** Read the installed-vs-latest RTK version and precomputed
   *  `update_available` flag — feeds the freshness pill. */
  version: () => api<RtkVersionInfo>('GET', '/rtk/version'),
};

// ─── Agent CLI usage / cost (via ccusage) ───────────────────────────────────

export const usage = {
  http: () => api<HttpUsageDay[]>('GET', '/usage/http'),
  /** 0.8.7 — global usage/cost report across the detected CLIs (Claude /
   *  Codex / Gemini …). `period` = daily | weekly | monthly. Real token +
   *  cache breakdown, not Kronn's rough estimate. */
  get: (period: 'daily' | 'weekly' | 'monthly' = 'daily') =>
    api<UsageReport>('GET', `/usage?period=${period}`),
};

// ─── Ollama (local LLM) ────────────────────────────────────────────────────

/** KT-1381 — local ComfyUI as a media source (Settings card). */
/** KT-2729 — the ComfyUI workflows a person brings. Approving one takes a person's code. */
export const mediaWorkflows = {
  list: () => api<GraphSummary[]>('GET', '/media/workflows'),
  get: (id: string) => api<GraphDetail>('GET', `/media/workflows/${encodeURIComponent(id)}`),
  save: (body: SaveGraph) => api<GraphDetail>('POST', '/media/workflows', body),
  approve: (id: string, digest: string) =>
    api<GraphDetail>('POST', `/media/workflows/${encodeURIComponent(id)}/approve`, { digest } satisfies ApproveGraph),
  remove: (id: string) => api<void>('DELETE', `/media/workflows/${encodeURIComponent(id)}`),
  inspect: (body: InspectGraph) => api<InspectedGraph>('POST', '/media/workflows/inspect', body),
  history: () => api<GraphPastRun[]>('GET', '/media/workflows/history'),
};

export const comfyui = {
  status: () => api<ComfyUiStatus>('GET', '/comfyui/status'),
  setSlots: (body: SetComfyUiSlotsRequest) => api<ComfyUiConfig>('PUT', '/comfyui/slots', body),
  /** Address, install folder and per-slot generation settings. */
  setSettings: (body: SetComfyUiSettingsRequest) => api<ComfyUiConfig>('PUT', '/comfyui/settings', body),
  /** Run a model Kronn cannot recognise with one of its workflows; `family: null` forgets it. */
  setModelFamily: (body: SetComfyUiModelFamilyRequest) => api<ComfyUiConfig>('PUT', '/comfyui/model-family', body),
  /** The local media source, shaped like a connection, or null without a slot. */
  source: () => api<ExternalApiConnection | null>('GET', '/comfyui/source'),
  /** KT-1385 — download a suggested model into ComfyUI's model folders, with
   *  the Ollama pull contract: `progress` events, then `success` or `error`.
   *  Aborting the signal stops it; the partial file resumes next time. */
  pull: (
    suggestion: string,
    handlers: {
      onProgress: (progress: ComfyUiPullProgress) => void;
      onSuccess: () => void;
      onError: (message: string) => void;
    },
    signal: AbortSignal,
  ) => {
    let terminal = false;
    return fetchAndParseSSE(`${_apiBase}/api/comfyui/pull`, {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ suggestion }),
      signal,
    }, {
      onEvent: (type, data) => {
        const event = (data && typeof data === 'object' ? data : {}) as Partial<ComfyUiPullProgress> & { message?: unknown };
        if (type === 'progress' && typeof event.status === 'string') {
          handlers.onProgress(event as ComfyUiPullProgress);
        } else if (type === 'success') {
          terminal = true;
          handlers.onSuccess();
        } else {
          terminal = true;
          handlers.onError(typeof event.message === 'string' ? event.message : 'The download stopped with an unreadable update.');
        }
      },
      onDone: () => {
        if (!terminal && !signal.aborted) {
          terminal = true;
          handlers.onError('The download connection closed before completion. Please try again.');
        }
      },
      onError: message => {
        terminal = true;
        handlers.onError(message);
      },
    }, undefined, 'download');
  },
};

export interface ComfyUiPullProgress {
  status: string;
  completed: number;
  total: number;
}

export const ollama = {
  health: () => api<OllamaHealthResponse>('GET', '/ollama/health'),
  models: () => api<OllamaModelsResponse>('GET', '/ollama/models'),
  /** What the official Ollama library says about the installed models (is
   *  there an update?) and the given suggested tags (how big?). Asks the
   *  internet through the backend: never wait on it to draw the card. The
   *  backend caches for hours; `fresh` makes it ask again (after an update,
   *  on Refresh). */
  registry: (suggested: string[], fresh = false) =>
    api<OllamaRegistryResponse>(
      'GET',
      `/ollama/registry?suggested=${encodeURIComponent(suggested.join(','))}${fresh ? '&fresh=true' : ''}`,
    ),
  pull: (
    model: string,
    handlers: {
      onProgress: (progress: OllamaPullProgress) => void;
      onSuccess: (progress: OllamaPullProgress) => void;
      onError: (message: string) => void;
    },
    signal: AbortSignal,
  ) => {
    let terminal = false;
    return fetchAndParseSSE(`${_apiBase}/api/ollama/pull`, {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ model }),
      signal,
    }, {
      onEvent: (type, data) => {
        if (!data || typeof data !== 'object') {
          terminal = true;
          handlers.onError('Ollama returned an invalid download update. Please try again.');
          return;
        }
        const event = data as Partial<OllamaPullProgress> & { message?: unknown; error?: unknown };
        if (type === 'progress' && typeof event.status === 'string') {
          handlers.onProgress(event as OllamaPullProgress);
        } else if (type === 'success' && typeof event.status === 'string') {
          terminal = true;
          handlers.onSuccess(event as OllamaPullProgress);
        } else if (type === 'error' && (typeof event.message === 'string' || typeof event.error === 'string')) {
          terminal = true;
          handlers.onError(typeof event.message === 'string' ? event.message : event.error as string);
        } else {
          terminal = true;
          handlers.onError('Ollama returned an invalid download update. Please try again.');
        }
      },
      onDone: () => {
        if (!terminal && !signal.aborted) {
          terminal = true;
          handlers.onError('The Ollama download connection closed before completion. Please try again.');
        }
      },
      onError: message => {
        terminal = true;
        handlers.onError(message);
      },
    }, undefined, 'download');
  },
  setContextOverride: (model: string, numCtx: number | null) =>
    api<SetOllamaContextOverrideResponse>('POST', '/ollama/context-override', {
      model,
      num_ctx: numCtx,
    }),
};

export interface OllamaPullProgress {
  status: string;
  digest: string | null;
  completed: number | null;
  total: number | null;
}

// ─── LiteLLM (OpenAI-compatible proxy) ─────────────────────────────────────

export const nvidia = {
  /// The catalogue is public (it answers without a key), so `has_key` in the
  /// response is what tells the card whether the setup is actually complete.
  models: () => api<NvidiaModelsResponse>('GET', '/nvidia/models'),
  /// A real minimal invocation — the only trustworthy availability signal for
  /// this provider, since the catalogue lists models the account cannot call.
  probe: (model: string) => api<NvidiaProbeResponse>('POST', '/nvidia/probe', { model }),
};

// ─── External API connections (unified LiteLLM/NVIDIA/Other zone) ──────────
// KT-339 — one CRUD surface for every OpenAI-compatible connection. Adding a
// third compatible service (e.g. Groq) is an `other` preset with a custom
// endpoint: no enum variant, no dedicated card, no new i18n key. Reuse the
// backend-generated enum so the JSON wire value cannot silently drift.
export type ExternalApiPreset = ExternalApiConnectionPreset;

export interface ExternalApiConnectionView {
  id: string;
  display_name: string;
  mention_alias: string;
  endpoint: string | null;
  credential_slug: string;
  origin_preset: ExternalApiPreset;
  economy_model: string | null;
  default_model: string | null;
  reasoning_model: string | null;
  /** Media generation slots. Modalities, not quality tiers.
   *
   * Optional so a frontend can read a backend that predates these columns —
   * during a rolling deploy the two sides are not necessarily in step, and a
   * missing field must render as "not configured" rather than crash. */
  image_model?: string | null;
  video_model?: string | null;
  /** Override for a provider serving media from another host; absent or null
   * derives it from `endpoint`. */
  media_endpoint?: string | null;
  /** The model Decision steps call (KT-1366); a capability, not a tier. */
  decision_model?: string | null;
  /** Kronn tools: on unless `false` (KT-1600). */
  tools_enabled?: boolean | null;
  created_at: string;
  updated_at: string;
  /** Whether a credential is currently stored; the value never crosses the wire. */
  has_credential: boolean;
}

export interface UpsertExternalApiConnection {
  display_name: string;
  mention_alias: string;
  endpoint: string | null;
  origin_preset: ExternalApiPreset;
  economy_model: string | null;
  default_model: string | null;
  reasoning_model: string | null;
  /** Media generation slots; null when the provider has none. */
  image_model?: string | null;
  video_model?: string | null;
  media_endpoint?: string | null;
  decision_model?: string | null;
  /** Kronn tools: `false` turns them off, anything else leaves them on (KT-1600). */
  tools_enabled?: boolean | null;
  /** Tri-state: omitted/null keeps the stored key, '' clears it, a value replaces it. */
  api_key?: string | null;
  /** Keep a tier model the proxy just refused; otherwise the save fails with `unreachable_model`. */
  confirm_unreachable_models?: boolean;
}

/** What one tier's model answered to a real one-token call (KT-941). */
export interface ExternalApiTierCheck {
  tier: 'economy' | 'default' | 'reasoning';
  model: string;
  ok: boolean;
  status: 'ok' | 'not_found' | 'access_denied' | 'http_error' | 'timeout' | 'transport_error';
  http_status?: number | null;
  /** Generic, never the upstream body or the key. */
  hint?: string | null;
}

/** What one listed model answered when its LiteLLM connection was tested. */
export type ExternalApiModelCheck = Omit<ExternalApiTierCheck, 'tier' | 'hint'>;

export interface ExternalApiConnectionTestResult {
  ok: boolean;
  /** `model_error`: the connection works but a tier's model does not answer
   * (see `tier_checks`); `ok` stays true so the pickers keep their catalogue. */
  status: 'success' | 'model_error' | 'invalid_url' | 'credential_required' | 'auth_error' | 'billing_error' | 'http_error' | 'timeout' | 'transport_error' | 'invalid_catalogue';
  models: string[];
  /** One entry per tier verified by the test, for a LiteLLM connection. */
  tier_checks?: ExternalApiTierCheck[];
  /** LiteLLM: what each listed chat model answered to one call (KT-957). */
  model_checks?: ExternalApiModelCheck[];
  /** LiteLLM: the proxy route that declared each model's mode, if any. */
  capability_source?: 'model_info' | 'model_group_info' | null;
  /** Capability-bearing union from provider-specific catalogue routes. Older
   * backends omit it; callers keep `models` as the chat-only fallback. */
  catalog?: Array<{
    id: string;
    display_name: string;
    capabilities: string[];
  }>;
  /** Whether image/video compatibility is provable from catalog evidence
   * (an explicit `architecture.output_modalities` field, or a dedicated
   * capability endpoint that answered) — never inferred from the provider's
   * name. Older backends omit these; callers must treat that as `false`,
   * the safe default (KT-531). */
  image_capability_known?: boolean;
  video_capability_known?: boolean;
  hint: string | null;
}

/** Media generation (KT-540). Modalities, not tiers: the model comes from the
 *  connection's image/video slot, never from the caller, so a UI cannot bill a
 *  model the operator did not configure. */
export type MediaModality = 'image' | 'video';

export interface GenerateMediaBody {
  idempotency_key: string;
  expected_model?: string;
  /** Another model than the slot's, among the usable ones. */
  model?: string;
  connection_id: string;
  modality: MediaModality;
  prompt: string;
  discussion_id?: string;
  message_id?: string;
  duration_secs?: number;
  resolution?: string;
  aspect_ratio?: string;
  generate_audio?: boolean;
  transparent_background?: boolean;
  seed?: number;
  negative_prompt?: string;
  seamless?: boolean;
}

export interface GeneratedMediaJob {
  job_id: string;
  status: string;
  /** Model the connection resolved, echoed so the caller sees what is billed. */
  model: string;
  /** Discussion the asset will land in — including one this call created. */
  discussion_id: string;
  /** The message this job is anchored to — freshly created for this launch
   *  unless an existing one was named. The inline placeholder, and later the
   *  asset, render at this exact transcript position. */
  message_id: string;
}

export interface MediaJobSettings {
  model?: string;
  aspect_ratio?: string | null;
  duration_secs?: number | null;
  resolution?: string | null;
  generate_audio?: boolean | null;
  transparent_background?: boolean;
  seed?: number;
  negative_prompt?: string;
  seamless?: boolean;
}

export interface MediaJobView {
  requested?: MediaJobSettings;
  /** The other sources a person is asked to choose from. */
  paid_offer?: MediaOffer;
  id: string;
  /** The files of a saved ComfyUI workflow, in its order. */
  outputs?: MediaJobOutput[];
  modality: MediaModality;
  status: string;
  model: string;
  discussion_id: string | null;
  /** Message the finished asset hangs from. */
  message_id: string | null;
  context_file_id: string | null;
  width: number | null;
  height: number | null;
  duration_ms: number | null;
  /** Absent while the job is still running — never shown as a zero cost. */
  cost_usd: number | null;
  is_byok: boolean | null;
  last_error: string | null;
  attempts: number;
}

export type { MediaFramePosition, MediaReferenceMode, MediaModelCapabilities };

export interface MediaModelCapabilitiesResponse {
  model: string;
  capabilities: MediaModelCapabilities | null;
}

export interface MediaEstimate {
  model: string;
  /** Absent when nothing comparable was billed yet — an unknown price is shown
   *  as unknown rather than as zero. */
  estimated_usd?: number | null;
  samples: number;
}

export interface MediaSpendEntry {
  id: string;
  modality: MediaModality;
  model: string;
  cost_usd: number;
  is_byok: boolean;
  completed_at: string | null;
  discussion_id: string | null;
}

export interface MediaSpend {
  entries: MediaSpendEntry[];
  image_total_usd: number;
  video_total_usd: number;
  total_usd: number;
}

export const media = {
  /** The models a generation may name on this source, the slot's first. */
  usableModels: (connectionId: string, modality: MediaModality) => {
    const params = new URLSearchParams({ connection_id: connectionId, modality });
    return api<UsableMediaModels>('GET', `/media/usable-models?${params.toString()}`);
  },
  setAllowedModels: (body: SetAllowedMediaModels) =>
    api<UsableMediaModels>('PUT', '/media/usable-models', body),
  setReferenceLimit: (body: SetMediaReferenceLimitRequest) =>
    api<MediaModelCapabilitiesResponse>('PUT', '/media/models', body),
  generate: (body: GenerateMediaBody) =>
    api<GeneratedMediaJob>('POST', '/media/generate', body),
  job: (id: string) => api<MediaJobView>('GET', `/media/jobs/${id}`),
  batch: (id: string) => api<MediaBatchView>('GET', `/media/jobs/${id}`),
  resumeBatch: ({ batch_id, modality, discussion_id }: MediaBatchView) =>
    api<MediaBatchView>('POST', '/media/generate', { resume_batch: batch_id, modality, discussion_id }),
  /** The other sources a person is asked to choose from, for one generation. */
  offer: (id: string) => api<MediaJobView>('GET', `/media/jobs/${id}`).then(job => job.paid_offer ?? null),
  /** A person's answer to that very question: the source to pay, or none. */
  answerOffer: (offerId: string, connectionId?: string) =>
    api<boolean>('POST', `/media/offers/${offerId}`, connectionId ? { connection_id: connectionId } : {}),
  /** How many local generations one human request may start. */
  localLimit: () => api<MediaLocalLimit>('GET', '/media/local-limit'),
  setLocalLimit: (limit: number) => api<MediaLocalLimit>('PUT', '/media/local-limit', { limit }),
  cancel: (id: string) => api<null>('POST', `/media/jobs/${id}/cancel`),
  costs: () => api<MediaSpend>('GET', '/media/costs'),
  estimate: (connectionId: string, modality: MediaModality, durationSecs?: number, model?: string) => {
    const params = new URLSearchParams({ connection_id: connectionId, modality, ...(model ? { model } : {}) });
    if (durationSecs !== undefined) params.set('duration_secs', String(durationSecs));
    return api<MediaEstimate>('GET', `/media/estimate?${params.toString()}`);
  },
  /** What the provider says the configured model accepts. `capabilities` is
   *  null when nothing is advertised (NVIDIA serves no media catalogue), and
   *  the caller must then keep its own defaults rather than emptying the form. */
  capabilities: (connectionId: string, modality: MediaModality, model?: string) => {
    const params = new URLSearchParams({ connection_id: connectionId, modality, ...(model ? { model } : {}) });
    return api<MediaModelCapabilitiesResponse>('GET', `/media/models?${params.toString()}`);
  },
};

export const externalApi = {
  list: () => api<ExternalApiConnectionView[]>('GET', '/external-api/connections').then(list => {
    rememberSubjectNames('connection', list?.map(connection => ({ id: connection.id, name: connection.display_name })));
    return list;
  }),
  create: (body: UpsertExternalApiConnection) =>
    api<ExternalApiConnectionView>('POST', '/external-api/connections', body),
  update: (id: string, body: UpsertExternalApiConnection) =>
    api<ExternalApiConnectionView>('PUT', `/external-api/connections/${id}`, body),
  reveal: (id: string) =>
    api<string>('POST', `/external-api/connections/${id}/reveal`),
  remove: (id: string) => api<null>('DELETE', `/external-api/connections/${id}`),
  test: (body: {
    endpoint: string | null; api_key: string | null; connection_id?: string; origin_preset?: ExternalApiPreset; models?: string[];
    /** The model of each tier: a LiteLLM test calls each one and answers per tier. */
    tier_models?: Array<{ tier: ExternalApiTierCheck['tier']; model: string }>;
    /** Id under which the model sweep reports its progress (LiteLLM). */
    progress_id?: string;
  }) =>
    api<ExternalApiConnectionTestResult>('POST', '/external-api/connections/test', body),
  /** How far the model sweep of the test started with `progress_id` has got. */
  testProgress: (progressId: string) =>
    api<{ done: number; total: number }>('GET', `/external-api/connections/test/progress/${encodeURIComponent(progressId)}`),
};

// 0.8.6 (#24) — Unified API call logs.
export interface ApiCallLogRow {
  id: string;
  source: string;
  project_id: string | null;
  run_id: string | null;
  disc_id: string | null;
  agent: string | null;
  plugin_slug: string;
  config_id: string | null;
  endpoint_path: string;
  method: string;
  http_status: number | null;
  status: string;
  duration_ms: number;
  request_excerpt: string | null;
  response_excerpt: string | null;
  error_message: string | null;
  called_at: string;
}

export interface ApiCallLogsFilter {
  source?: 'workflow' | 'agent_broker' | 'manual_test';
  project_id?: string;
  plugin_slug?: string;
  status?: 'OK' | 'ERROR' | 'RateLimited' | 'TimedOut';
  limit?: number;
}

/** One plan task as the campaign sees it: launchable now, or the reasons it is
 *  not. `reasons` is empty when `launchable` is true. */
export type CampaignTaskCandidate = GeneratedCampaignTaskCandidate;

/** What the principal currently owes — the coordinator made inspectable rather
 *  than hidden behind an "active" badge. */
export type PrincipalAttention = GeneratedPrincipalAttention;

export interface CampaignView {
  run: OrchestrationRun;
  candidates: CampaignTaskCandidate[];
  principal_attention: PrincipalAttention;
}

/** KT-2354 — where a plan task's worker would work, as the launch decides it. */
export interface RoomTaskProject {
  task_id: string;
  /** Its one project; null when it has none or several. */
  project_id: string | null;
  project_name: string | null;
  /** The room may run a worker there: its own project or a code grant on it. */
  runs_workers: boolean;
}

/** KT-2354 — a room's live campaigns, one per project, its own first. */
export interface RoomCampaigns {
  campaigns: CampaignView[];
  tasks: RoomTaskProject[];
  /** The name of each project a campaign works in. */
  project_names: Record<string, string>;
}

export interface CreateCampaignRequest {
  discussion_id: string;
  project_id?: string | null;
  target_workspace_id?: string | null;
  target_branch: string;
  require_launchable_target?: boolean;
  integration_strategy?: IntegrationStrategy;
  /** A count, or "unlimited"; omitted = the Settings > Workers default. */
  max_review_rounds?: number | 'unlimited';
  max_concurrent_executions?: number;
  max_cli_concurrent_executions?: number;
  token_budget?: number | null;
  timeout_secs?: number | null;
  activity_timeout_secs?: number | null;
  review_timeout_secs?: number | null;
  human_wait_timeout_secs?: number | null;
  cancellation_cleanup_policy?: 'preserve' | 'remove_if_clean';
  validations?: ValidationSpec[];
  allowed_agents?: AgentType[];
  default_worker?: CampaignWorkerSelection | null;
  auto_continue?: boolean;
  /** Explicit opt-in: move to another allowed provider on quota exhaustion, and back after the reset. */
  quota_fallback?: boolean;
  /** Who reviews each delivery. Omitted: a configured remote model, else you. */
  reviewer?: CampaignReviewer | null;
}

/** KT-2115 — a hung links poll fails after this: a worker-end notice it holds folded then opens. */
const DISCUSSION_LINKS_TIMEOUT_MS = 10_000;

/** An abort after `ms` on `setTimeout`: unlike `AbortSignal.timeout`, test fake timers drive it. */
function timeoutSignal(ms: number): AbortSignal {
  const controller = new AbortController();
  setTimeout(() => controller.abort(new DOMException('The operation timed out.', 'TimeoutError')), ms);
  return controller.signal;
}

export const orchestration = {
  workerCatalogue: (discussionId: string, projectId: string | null) =>
    api<TaskWorkerCatalogue>('POST', '/orchestration/tool/workers', { parent_discussion_id: discussionId, project_id: projectId }),
  campaign: (runId: string) => api<CampaignView>('GET', `/orchestration/campaigns/${runId}`),
  discussionCampaign: (discussionId: string) =>
    api<CampaignView | null>('GET', `/orchestration/discussions/${discussionId}/campaign`),
  discussionCampaigns: (discussionId: string) =>
    api<RoomCampaigns>('GET', `/orchestration/discussions/${discussionId}/campaigns`),
  createCampaign: (request: CreateCampaignRequest) =>
    api<CampaignView>('POST', '/orchestration/campaigns', request),
  launch: (
    runId: string,
    taskReference: string,
    options?: { idempotencyKey?: string; worker?: CampaignWorkerSelection },
  ) =>
    api<{ execution: TaskExecution; worker_selection_reason: string }>(
      'POST',
      `/orchestration/campaigns/${runId}/launch`,
      {
        task_reference: taskReference,
        idempotency_key: options?.idempotencyKey,
        worker_override: options?.worker,
      },
    ),
  control: (runId: string, state: string) =>
    api<CampaignView>('POST', `/orchestration/campaigns/${runId}/control`, { state }),
  discussionLinks: () =>
    api<ExecutionDiscussionLink[]>(
      'GET', '/orchestration/discussion-links', undefined, timeoutSignal(DISCUSSION_LINKS_TIMEOUT_MS),
    ),
  execution: (executionId: string) =>
    api<TaskExecutionDetail>('GET', `/orchestration/executions/${executionId}`),
  executionObservability: (executionId: string) =>
    api<TaskExecutionObservability>(
      'GET',
      `/orchestration/executions/${executionId}/observability`,
    ),
  cancelExecution: (executionId: string, reason: string) =>
    api<unknown>('POST', `/orchestration/executions/${executionId}/cancel`, {
      reason,
      cleanup_policy: 'preserve',
    }),
  reassignExecution: (
    executionId: string,
    worker: CampaignWorkerSelection,
    reason: string,
  ) => api<unknown>('POST', `/orchestration/executions/${executionId}/reassign`, {
    worker,
    reason,
  }),
  /** Raise an execution's review-round limit (KT-1345): rounds to add, or `unlimited`. */
  extendReviewRounds: (
    executionId: string,
    extend: number | 'unlimited',
    reason: string,
  ) => api<{
    task_execution_id: string;
    previous_limit: number | 'unlimited';
    max_review_rounds: number | 'unlimited';
    review_rounds: number;
    reoffered_to_worker: boolean;
  }>('POST', `/orchestration/executions/${executionId}/extend-review-rounds`, {
    extend_review_rounds: extend,
    reason,
  }),
  reviewExecution: (
    executionId: string,
    decision: {
      version: '1';
      task_ref: string;
      decision: 'approve' | 'request_changes';
      reviewed_head_sha?: string;
      dod_verifications?: Array<{ dod_id: string; met: boolean; evidence: string }>;
      comment?: string;
    },
  ) => api<{ verdict: string; execution: TaskExecution }>(
    'POST',
    `/orchestration/executions/${executionId}/review`,
    { decision },
  ),
};

export const apiCallLogs = {
  list: (filter?: ApiCallLogsFilter) => {
    const qs = filter ? '?' + new URLSearchParams(
      Object.entries(filter)
        .filter(([, v]) => v !== undefined && v !== null && v !== '')
        .map(([k, v]) => [k, String(v)]),
    ).toString() : '';
    return api<ApiCallLogRow[]>('GET', `/api-call-logs${qs}`);
  },
  get: (id: string) => api<ApiCallLogRow | null>('GET', `/api-call-logs/${id}`),
  purge: (days?: number) => api<number>('POST', '/api-call-logs/purge', { days }),
  /** Endpoints whose calls keep failing — the spec may have drifted, or never
   *  matched the API. `successes > 0` means it answers sometimes, so the fault
   *  is in how it is called rather than in the endpoint existing. */
  drift: (opts?: { days?: number; min_failures?: number }) => {
    const qs = opts
      ? '?' + new URLSearchParams(
          Object.entries(opts)
            .filter(([, v]) => v !== undefined)
            .map(([k, v]) => [k, String(v)]),
        ).toString()
      : '';
    return api<EndpointDrift[]>('GET', `/api-call-logs/drift${qs}`);
  },
};

export interface EndpointDrift {
  plugin_slug: string;
  endpoint_path: string;
  http_status: number;
  failures: number;
  successes: number;
  last_seen: string;
}

/** KT-190 — how much of the CLI token spend Kronn can actually account for.
 *
 *  A session with no telemetry row is UNKNOWN, not free: Kronn never spawned a
 *  joined CLI, so it has no counter of its own for anything that CLI posts.
 *  Measured on one real session, 4.1 billion tokens of traffic were stored as
 *  zero — which is why the UI must show coverage rather than a total that looks
 *  complete. */
export const telemetry = {
  coverage: () => api<TelemetryCoverage[]>('GET', '/telemetry/coverage'),
  /** KT-254 — one discussion's cost, as two figures the caller must keep apart.
   *  There is no `total` field and there should not be one: see
   *  `DiscussionTokenCost` on the backend for why. */
  discussionCost: (id: string) =>
    api<DiscussionTokenCost>('GET', `/discussions/${id}/token-cost`),
};

/** Share of an agent type's sessions carrying at least one real counter.
 *
 *  `null` when there are no sessions at all: 0% would read as a failure where
 *  there is simply nothing to measure yet. Rows attributed but holding no
 *  counters (a vendor with no collector) are excluded, so coverage cannot
 *  flatter itself. */
export function measuredRatio(row: TelemetryCoverage): number | null {
  if (row.sessions === 0) return null;
  const measured = row.attributed - row.attributed_without_counters;
  return measured / row.sessions;
}

/** Shape returned by `GET /api/debug/logs`. Not a `ts-rs`-generated type
 *  because this is a purely internal endpoint — the wrapper is enough. */
export interface DebugLogsResponse {
  /** Most-recent lines, oldest-first (ready for <pre>). */
  lines: string[];
  /** Total buffered across all levels — drives the "N events captured" hint. */
  buffered: number;
  /** Max capacity of the ringbuffer (backend-configured). */
  capacity: number;
  /** Current value of `config.server.debug_mode`. */
  debug_mode: boolean;
}

export const debugApi = {
  /** Fetch the last `lines` log entries from the backend ringbuffer. */
  getLogs: (lines: number = 200) =>
    api<DebugLogsResponse>('GET', `/debug/logs?lines=${Math.max(0, Math.floor(lines))}`),
  /** Empty the backend ringbuffer — useful for "clear, reproduce, capture". */
  clearLogs: () => api<void>('POST', '/debug/logs/clear'),
};

/** Shape of each entry returned by POST /api/themes/unlock. A single
 *  code may unlock several items in one shot (bundle codes, e.g.
 *  Batman unlocks a profile + a theme together), so the response
 *  `unlocks` is always an array. */
export interface UnlockedItem {
  kind: 'theme' | 'profile';
  name: string;
}

/** Secret-code unlock. Codes themselves never appear in this bundle —
 *  this call just shuttles a user-typed string to /api/themes/unlock and
 *  gets back `{ unlocks: [{ kind, name }, ...] }` on success. Throws
 *  (via api<>) if the backend rejects the code. */
export const themes = {
  unlock: (code: string) =>
    api<{ unlocks: UnlockedItem[] }>('POST', '/themes/unlock', { code }),
};

/** Document generation — proxies to the kronn-docs Python sidecar via
 *  the backend. Every call resolves to a relative `download_url` the
 *  frontend can link directly; don't build your own paths from `path`
 *  (which is the absolute disk location, useful only for logging). */
export interface GeneratePdfRequest {
  discussion_id: string;
  html: string;
  page_images?: string[];
  filename?: string;
  page_size?: string;
}
export interface GenerateDocxRequest {
  discussion_id: string;
  html: string;
  page_images?: string[];
  filename?: string;
}
export interface GenerateXlsxRequest {
  discussion_id: string;
  sheets: Array<{ name: string; rows: Array<Array<string | number | boolean | null>> }>;
  filename?: string;
}
export interface GenerateCsvRequest {
  discussion_id: string;
  rows: Array<Array<string | number | boolean | null>>;
  delimiter?: string;
  filename?: string;
}
export interface GeneratePptxRequest {
  discussion_id: string;
  slides: Array<{ title?: string; content?: string; bullets?: string[] }>;
  filename?: string;
}
export interface GeneratedDocInfo {
  path: string;
  download_url: string;
  size_bytes: number;
}
export const docs = {
  generatePdf: (req: GeneratePdfRequest) =>
    api<GeneratedDocInfo>('POST', '/docs/pdf', req),
  generateDocx: (req: GenerateDocxRequest) =>
    api<GeneratedDocInfo>('POST', '/docs/docx', req),
  generateXlsx: (req: GenerateXlsxRequest) =>
    api<GeneratedDocInfo>('POST', '/docs/xlsx', req),
  generateCsv: (req: GenerateCsvRequest) =>
    api<GeneratedDocInfo>('POST', '/docs/csv', req),
  generatePptx: (req: GeneratePptxRequest) =>
    api<GeneratedDocInfo>('POST', '/docs/pptx', req),
};

/** Auto-trigger opt-out — per-skill toggle. The `disabled` list is the
 *  skill IDs for which keyword-based auto-activation is OFF. A `toggle`
 *  returns the new `disabled` boolean for that specific skill. */
export const autoTriggersApi = {
  listDisabled: () => api<string[]>('GET', '/skills/auto-triggers/disabled'),
  toggle: (skillId: string) =>
    api<boolean>('POST', `/skills/${encodeURIComponent(skillId)}/auto-trigger/toggle`),
};

/** Shape of `/api/health` — the endpoint predates the `ApiResponse<T>`
 *  wrapper so it returns its payload directly. Used by the Debug > Report
 *  a bug flow to stamp version + host_os into the issue template. */
export interface HealthResponse {
  ok: boolean;
  version?: string;
  host_os?: string;
}

/** Direct fetch — bypasses the `api()` unwrapping because `/health` isn't
 *  wrapped in `ApiResponse<T>`. Kept private-ish (not on a big namespace)
 *  since only the bug-report button needs it today. */
export async function fetchHealth(): Promise<HealthResponse> {
  const res = await fetch(`${_apiBase}/api/health`, { headers: authHeaders() });
  if (!res.ok) throw new Error(`Health check failed: HTTP ${res.status}`);
  return res.json() as Promise<HealthResponse>;
}

// ─── User context (~/.kronn/user-context/) ──────────────────────────────────

export interface UserContextFile {
  name: string;
  size: number;
  content?: string;
}

/** 0.7.1 — cross-project user-scoped agent context. Markdown files in
 *  ~/.kronn/user-context/ are auto-injected into every agent's system
 *  prompt at spawn time, regardless of CLI. UI lets the operator manage
 *  them without ever opening a terminal. */
export const userContext = {
  list: () => api<UserContextFile[]>('GET', '/user-context'),
  get: (name: string) =>
    api<UserContextFile>('GET', `/user-context/${encodeURIComponent(name)}`),
  put: (name: string, content: string) =>
    api<UserContextFile>('PUT', `/user-context/${encodeURIComponent(name)}`, { content }),
  delete: (name: string) =>
    api<void>('DELETE', `/user-context/${encodeURIComponent(name)}`),
};

export const runsApi = {
  /** With a `signal`, a request of its own: never one already in flight. */
  get: (id: string, signal?: AbortSignal) => api<SharedRun>('GET', `/runs/${encodeURIComponent(id)}`, undefined, signal),
  outcome: (id: string) => api<RunOutcome>('GET', `/runs/${encodeURIComponent(id)}/outcome`),
  discussionOutcome: (discussionId: string) =>
    api<RunOutcome>('GET', `/discussions/${encodeURIComponent(discussionId)}/outcome`),
  list: (filters: { kind?: string; sourceId?: string; projectId?: string; discussionId?: string; limit?: number; offset?: number } = {}, signal?: AbortSignal) => {
    const query = new URLSearchParams();
    if (filters.kind) query.set('kind', filters.kind);
    if (filters.sourceId) query.set('source_id', filters.sourceId);
    if (filters.projectId) query.set('project_id', filters.projectId);
    if (filters.discussionId) query.set('discussion_id', filters.discussionId);
    if (filters.limit) query.set('limit', String(filters.limit));
    if (filters.offset) query.set('offset', String(filters.offset));
    return api<SharedRun[]>('GET', `/runs${query.size ? `?${query}` : ''}`, undefined, signal);
  },
};

// ─── Disk (KT-1318) ───────────────────────────────────────────────────────────
export type DiskKind = 'worktree' | 'lane_build_dir' | 'cache' | 'integration_seed';
export type DiskState = 'orphan' | 'reclaimable' | 'active' | 'kept' | 'foreign' | 'stalled';

export interface DiskOwner {
  task_ref: string | null;
  execution_id: string;
  status: string;
}

export interface DiskEntry {
  project_id: string;
  kind: DiskKind;
  path: string;
  name: string;
  /** Apparent bytes: blocks a cloned build dir shares with the seed are counted in full. A floor when `bytes_are_partial`. */
  bytes: number;
  /** Real bytes (no other file shares them): what deleting really frees. Null when the file system cannot say. */
  unique_bytes: number | null;
  bytes_are_partial: boolean;
  idle_seconds: number | null;
  owner: DiskOwner | null;
  state: DiskState;
  reason: string | null;
  /** A confirmed per-entry delete may take it. */
  purgeable: boolean;
}

export interface DiskKindTotal {
  kind: DiskKind;
  entries: number;
  bytes: number;
  /** Null as soon as one entry of the kind could not say. */
  unique_bytes: number | null;
  bytes_are_partial: boolean;
  orphan_bytes: number;
  orphan_unique_bytes: number;
}

export interface DiskPolicy {
  launch_min_free_gib: number;
  sweep_idle_hours: number;
  /** Days a Blocked/Interrupted execution's build dir must be idle before it is purgeable. */
  stalled_build_days: number;
  /** KT-1197 — a project with more worktrees, or larger ones (GiB), is warned about; 0 = off. */
  worktree_warn_count: number;
  worktree_warn_gib: number;
  warning_gib: number;
  critical_gib: number;
}

export interface DiskReport {
  available_bytes: number | null;
  under_pressure: boolean;
  policy: DiskPolicy;
  volumes: { project_id: string; project_name: string; path: string; available_bytes: number | null; total_bytes: number | null; registered_worktrees: number }[];
  totals: DiskKindTotal[];
  apparent_bytes: number;
  unique_bytes: number | null;
  orphan_bytes: number;
  orphan_unique_bytes: number;
  orphan_count: number;
  entries: DiskEntry[];
  /** KT-2142 — the base itself; null in a bridge token's view or when unreadable. */
  database?: DatabaseDiskReport | null;
  /** KT-2141 — database copies and the leftovers of interrupted ones. */
  backups?: BackupInventory | null;
}

export interface DiskPurgeItem {
  path: string;
  purged: boolean;
  bytes: number;
  unique_bytes: number | null;
  bytes_are_partial: boolean;
  reason: string | null;
}

export interface DiskPurgeResult {
  mode: 'orphans' | 'entries';
  items: DiskPurgeItem[];
  freed_bytes: number;
  /** What the volume really gained (unique bytes where known, else apparent). */
  freed_unique_bytes: number;
  kept: number;
  available_bytes_before: number | null;
  available_bytes_after: number | null;
}

/** What Kronn keeps on the disk, and the purge. Without `paths` the purge takes
 *  orphans only; named `paths` are deleted only with `confirm`. */
export const assets = {
  limits: () => api<AssetLimits>('GET', '/assets/limits'),
  setLimits: (limits: AssetLimits) => api<AssetLimits>('PUT', '/assets/limits', limits),
  /** `space`: a project id, `general`, or nothing for every space. */
  list: (asked: {
    space?: string; q?: string; type?: string; source?: string; tag?: string;
    since_days?: string; used?: string; sort?: string; page?: string; limit?: string;
  } = {}) => {
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(asked)) if (value) query.set(key, value);
    const search = query.toString();
    return api<AssetPage>('GET', `/assets${search ? `?${search}` : ''}`);
  },
  details: (id: string) => api<AssetDetails>('GET', `/assets/${encodeURIComponent(id)}/details`),
  usage: (projectId?: string | null) =>
    api<AssetUsage>('GET', `/assets/usage${projectId ? `?project_id=${encodeURIComponent(projectId)}` : ''}`),
  update: (id: string, change: AssetChange) => api<Asset>('PATCH', `/assets/${encodeURIComponent(id)}`, change),
  copy: (id: string, projectId: string | null) =>
    api<AssetAdded>('POST', `/assets/${encodeURIComponent(id)}/copy`, { project_id: projectId }),
  remove: (id: string) => api<void>('DELETE', `/assets/${encodeURIComponent(id)}`),
  tags: (space: string) => api<AssetTagCount[]>('GET', `/assets/tags${space ? `?space=${encodeURIComponent(space)}` : ''}`),
  /** What several files weigh and where else they are found, asked before deleting them. */
  selection: (ids: string[]) => api<AssetSelectionFacts>('POST', '/assets/selection', { ids }),
  removeAll: (ids: string[]) => api<AssetsDeleted>('POST', '/assets/delete', { ids }),
  /** The generations of discussions the library does not hold yet, and bringing them in. */
  older: (space: string | null) =>
    api<OlderGenerations>('GET', `/assets/older${space ? `?space=${encodeURIComponent(space)}` : ''}`),
  importOlder: (space: string | null) => api<OlderImport>('POST', '/assets/older', { space }),
  content: async (id: string): Promise<Blob> => {
    const res = await fetch(`${_apiBase}/api/assets/${encodeURIComponent(id)}/content`, { headers: { ...authHeaders() } });
    if (!res.ok) throw new Error(`Failed to load the file (${res.status})`);
    return res.blob();
  },
  upload: async (file: File, projectId: string | null): Promise<AssetAdded> => {
    const form = new FormData();
    // Before the file: the server decides where it goes without reading it first.
    if (projectId) form.append('project_id', projectId);
    form.append('file', file);
    const res = await fetch(`${_apiBase}/api/assets`, { method: 'POST', headers: { ...authHeaders() }, body: form });
    const json = await res.json().catch(() => /* not JSON: the status is reported below */ null);
    if (!json) throw new Error(`Upload failed (HTTP ${res.status})`);
    if (!json.success) throw new ApiRequestError(json.error ?? 'Upload failed', json.error_code, json);
    return json.data;
  },
};

export const diskApi = {
  worktrees: (projectId: string) =>
    api<DiskWorktrees>('GET', '/maintenance/disk/worktrees?project_id=' + encodeURIComponent(projectId)),
  report: (projectId?: string) =>
    api<DiskReport>('GET', `/maintenance/disk${projectId ? `?project_id=${encodeURIComponent(projectId)}` : ''}`),
  purgeOrphans: (projectId?: string) =>
    api<DiskPurgeResult>('POST', '/maintenance/disk/purge', projectId ? { project_id: projectId } : {}),
  purgeEntries: (paths: string[], projectId?: string) =>
    api<DiskPurgeResult>('POST', '/maintenance/disk/purge', {
      paths,
      confirm: true,
      ...(projectId ? { project_id: projectId } : {}),
    }),
  /** KT-2142 — retention then the reclaim, in the background; progress is in the report. */
  compactNow: () => api<CompactNowResult>('POST', '/maintenance/disk/compact', {}),
  compactProgress: () => api<RetentionProgress>('GET', '/maintenance/disk/compact'),
  /** KT-2141 — delete named database copies; each is looked up again server-side. */
  purgeBackups: (paths: string[]) =>
    api<BackupPurgeItem[]>('POST', '/maintenance/disk/backups/purge', { paths, confirm: true }),
};

/** Shared catalog consumed by discussion, QP/compare and workflow pickers. */
export const modelCatalogApi = {
  list: () => api<ModelCatalogSnapshot>('GET', '/model-catalogs'),
  refresh: (request: RefreshModelCatalogRequest) =>
    api<ModelCatalogView>('POST', '/model-catalogs/refresh', request),
  createManual: (request: UpsertManualModelRequest) =>
    api<CatalogModelEntry>('POST', '/model-catalogs/manual', request),
  updateManual: (request: UpsertManualModelRequest) =>
    api<CatalogModelEntry>('PUT', '/model-catalogs/manual', request),
  deleteManual: (request: DeleteManualModelRequest) =>
    api<void>('POST', '/model-catalogs/manual/delete', request),
};

// ─── Continual Learning (0.10.0) ───────────────────────────────────────────────
export const learnings = {
  /** Run the validation pipeline (spec §6). Returns accept/reject + per-evidence
   *  Gate-1 checks + warnings. The agent path is the MCP tool; this is the HTTP face. */
  propose: (req: LearningProposeRequest) => api<ProposeResult>('POST', '/learnings/propose', req),
  list: (status?: LearningStatus, projectId?: string) => {
    const p = new URLSearchParams();
    if (status) p.set('status', status);
    if (projectId) p.set('project_id', projectId);
    const qs = p.toString();
    return api<Learning[]>('GET', `/learnings${qs ? `?${qs}` : ''}`);
  },
  pending: () => api<{ count: number }>('GET', '/learnings/pending'),
  /** Human gate: route scope → promote to the dedicated learnings file → mark promoted. */
  validate: (id: string) => api<Learning>('POST', `/learnings/${encodeURIComponent(id)}/validate`),
  reject: (id: string) => api<void>('POST', `/learnings/${encodeURIComponent(id)}/reject`),
  forDiscussion: (discId: string) =>
    api<Learning[]>('GET', `/discussions/${encodeURIComponent(discId)}/learnings`),
};

/** KT-619 — publication credentials. Not discussion-scoped: a credential
 *  belongs to the install, not to a room. */
export const publicationCredentials = {
  list: (authority: string) => api<HumanCredential[]>(
    'POST',
    '/human-credentials/list',
    { authority },
  ),
  enrol: (authority: string, role: GrantRole, label: string) =>
    api<{ credential: HumanCredential; secret: string }>(
      'POST',
      '/human-credentials/enrol',
      { authority, role, label },
    ),
  revoke: (authority: string, credential_id: string, reason: string) =>
    api<boolean>('POST', '/human-credentials/revoke', {
      authority,
      credential_id,
      reason,
    }),
  rotate: (authority: string, credential_id: string) =>
    api<string>('POST', '/human-credentials/rotate', {
      authority,
      credential_id,
    }),
  // Rotates the bootstrap itself. Returns where the new secret was written —
  // never the secret: it goes to the operator's private file and over no wire.
  rotateAdmin: (authority: string) =>
    api<{ path: string }>('POST', '/human-credentials/admin/rotate', { authority }),
  /** A single-use proof for THIS body in THIS room, spent by the send that
   *  follows. Issued separately so a captured send cannot be replayed and a
   *  captured proof cannot be aimed at another discussion or another card. */
  proof: (grant: string, discussion_id: string, content: string) =>
    api<string>('POST', '/human-credentials/proof', { grant, discussion_id, content }),
};

// ─── Trust levels (KT-1492) ────────────────────────────────────────────────

const trustScopePath = (scope: 'room' | 'workflow', id: string) =>
  `/trust/${scope === 'room' ? 'rooms' : 'workflows'}/${encodeURIComponent(id)}`;

export const trust = {
  /** The instance level and the policy table the risk panel lists. */
  overview: () => api<TrustOverview>('GET', '/trust'),
  /** What the levels granted on their own, newest first. */
  audit: (limit = 100) => api<TrustAuditEntry[]>('GET', `/trust/audit?limit=${limit}`),
  instance: () => api<TrustScopeView>('GET', '/trust/instance'),
  /** Raising above Standard needs `acknowledged_risks`: the risk panel's confirmation. */
  setInstance: (request: SetTrustRequest) => api<TrustScopeView>('PUT', '/trust/instance', request),
  get: (scope: 'room' | 'workflow', id: string) => api<TrustScopeView>('GET', trustScopePath(scope, id)),
  set: (scope: 'room' | 'workflow', id: string, request: SetTrustRequest) =>
    api<TrustScopeView>('PUT', trustScopePath(scope, id), request),
  /** The room or workflow follows the wider setting again; `gates` when the
   *  server measured that this raises an agent. */
  clear: (scope: 'room' | 'workflow', id: string, gates?: ClearAgentTrustRequest) =>
    api<TrustScopeView>('DELETE', trustScopePath(scope, id), gates),
  /** The strong confirmation (authenticator) raising a level needs. */
  proof: () => api<TrustProofView>('GET', '/trust/proof'),
  /** Issue a seed. The first enrolment needs the Kronn admin secret (the human-admin-secret file);
   *  replacing a confirmed enrolment needs a proof of the current one too. */
  enrolProof: (proof?: string, adminSecret?: string) =>
    api<TrustEnrolment>('POST', '/trust/proof/enroll', { proof, admin_secret: adminSecret }),
  /** The first code of the authenticator: turns the enrolment on, returns the recovery codes once. */
  confirmProof: (code: string, adminSecret?: string) =>
    api<TrustRecoveryCodes>('POST', '/trust/proof/confirm', { code, admin_secret: adminSecret }),
  renewRecoveryCodes: (proof: string) =>
    api<TrustRecoveryCodes>('POST', '/trust/proof/recovery-codes', { proof }),
  /** Disable the enrolment with a proof of it; a pending one (no first code yet) is cancelled with the admin secret. */
  disableProof: (proof?: string, adminSecret?: string) =>
    api<TrustProofView>('POST', '/trust/proof/disable', { proof, admin_secret: adminSecret }),
  /** KT-2212 — the binaries a human refused from an agent, per project: the
   *  level approves no agent line of that project running one of them. */
  quickExecBlocks: (projectId?: string) =>
    api<QuickExecBinaryBlock[]>(
      'GET',
      `/trust/quick-exec-blocks${projectId ? `?project_id=${encodeURIComponent(projectId)}` : ''}`,
    ),
  /** KT-2212 — a human lifts one block: the dialog's confirmation, and the
   *  authenticator code when one is enrolled (as raising a level asks). */
  liftQuickExecBlock: (request: LiftQuickExecBinaryBlockRequest) =>
    api<boolean>('POST', '/trust/quick-exec-blocks/lift', request),
};

// ─── KT-2103 per-agent access ───────────────────────────────────────────────

/** The scope an agent's exception is set in. */
export type TrustAgentScope = { scope: 'instance' } | { scope: 'room' | 'workflow'; id: string };

const trustAgentPath = (target: TrustAgentScope, agent: AgentType) => {
  const base = target.scope === 'instance' ? '/trust/instance' : trustScopePath(target.scope, target.id);
  return `${base}/agents/${encodeURIComponent(agent)}`;
};

export const trustAgents = {
  /** An exception for one agent in this scope; same body and gates as the scope PUT. */
  set: (target: TrustAgentScope, agent: AgentType, request: SetTrustRequest) =>
    api<TrustScopeView>('PUT', trustAgentPath(target, agent), request),
  /** The agent follows the scope again; `gates` when that raises it. */
  clear: (target: TrustAgentScope, agent: AgentType, gates?: ClearAgentTrustRequest) =>
    api<TrustScopeView>('DELETE', trustAgentPath(target, agent), gates),
};
