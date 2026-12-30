/**
 * The audit tab (KT-977, KT-1497): one card says where the project stands and
 * offers the next action, then three lines hold the briefing, the audit's
 * steps and the validation. Presentational: every action is a handler the
 * ProjectCard already owns.
 */
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import {
  AlertTriangle, Check, ChevronDown, ChevronRight, FileText, Loader2, Play, RotateCcw, ShieldCheck, StopCircle, X,
} from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { refusalWithFallback } from '../lib/userError';
import { projects as projectsApi } from '../lib/api';
import { AGENT_LABELS, MODEL_TIER_ICONS } from '../lib/constants';
import { stepRanges } from '../lib/stepRanges';
import { formatStepList } from '../lib/audit-resume';
import { costReasonKey, formatUsd, summarizeAuditCost, tokenBreakdownTitle } from '../lib/audit-cost';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { auditTierModel, useAuditAgentChoices } from '../hooks/useAuditAgentChoices';
import { AuditAgentPicker } from './AuditAgentPicker';
import { BriefingForm } from './BriefingForm';
import { AuditStepActivity } from './AuditStepActivity';
import { activityCategoryLabel } from '../lib/activity-category';
import { Button } from './ui/Button';
import { Dialog } from './ui/Dialog';
import { Notice } from './ui/Notice';
import type { DocStateCounts, DocStateGap } from './docState';
import type {
  AgentDetection, AgentType, AuditEntry, AuditRecentActivity, AuditTimelineValidation, AuditTokenBreakdown, BrokenDocCitation, RepoAuditRun, ValidationBlock,
  LinkedRepo, ModelTier, ModelTiersConfig,
} from '../types/generated';
import './AuditTimeline.css';

type StepStatus = 'done' | 'unchanged' | 'accepted' | 'failed' | 'warned' | 'running' | 'pending' | 'todo';

/** KT-1211 — what the timeline needs to say of the latest run. */
interface LatestRunFacts {
  id: string;
  status: string;
  endedAt: string | null;
  /** The step in flight when the user cancelled (0 = before step 1). */
  cancelledAtStep: number | null;
  /** What moved in the sources during a resume. */
  resumeDrift: string | null;
  /** KT-1353 — what the documentary gate let through or repaired (JSON). */
  documentaryNotes: string | null;
}

/** KT-1353 — `audit_runs.documentary_notes`: unreadable or empty reads as none. */
interface DocumentaryNotes {
  preexisting: { path: string; message: string }[];
  autofixes: { step: number; path: string; kind: string; from: string; to: string }[];
  /** KT-1370 — markers demoted to flagged backticked paths after a step's last attempt. */
  unverified: { step: number; doc: string; marker: string }[];
  /** KT-1388 — stack conflicts and unproven closures the documents still hold (advice, never a failure). */
  advisories: { code: string; path: string; message: string }[];
  /** KT-1387 — commands a document cites that the repository does not define. */
  unverified_commands: { step: number; path: string; message: string }[];
}

function parseDocumentaryNotes(raw: string | null): DocumentaryNotes | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<DocumentaryNotes>;
    const notes = {
      preexisting: Array.isArray(parsed.preexisting) ? parsed.preexisting : [],
      autofixes: Array.isArray(parsed.autofixes) ? parsed.autofixes : [],
      unverified: Array.isArray(parsed.unverified) ? parsed.unverified : [],
      advisories: Array.isArray(parsed.advisories) ? parsed.advisories : [],
      unverified_commands: Array.isArray(parsed.unverified_commands) ? parsed.unverified_commands : [],
    };
    return notes.preexisting.length || notes.autofixes.length || notes.unverified.length
      || notes.advisories.length || notes.unverified_commands.length ? notes : null;
  } catch {
    return null;
  }
}

interface StepRow {
  step_index: number;
  file_label: string;
  started_at: string;
  ended_at?: string | null;
  duration_ms?: number | null;
  cli_success: boolean;
  step_warning?: string | null;
  /** The target was already up to date: checked, nothing to fix (KT-1130). */
  unchanged?: boolean;
  /** A human accepted the failed step as it stands (KT-1131). */
  accepted_at?: string | null;
  accepted_by?: string | null;
  accepted_reason?: string | null;
  /** KT-1211 — what became of the target of a step that did not succeed. */
  target_state?: string | null;
  step_tokens?: number | null;
  input_tokens?: number | null;
  output_tokens?: number | null;
  cache_read_tokens?: number | null;
  /** What the step's agent reported it cost; absent = unknown, never 0. */
  cost_usd_micros?: number | null;
  /** Kronn's estimate when the agent reported none; why there is neither. */
  estimated_cost_usd_micros?: number | null;
  cost_unknown_reason?: string | null;
  breakdown?: AuditTokenBreakdown | null;
  carried_from_run_id?: string | null;
}

export interface AuditTimelineProps {
  projectId: string;
  auditStatus: string;
  agents: AgentDetection[];
  selectedAgent: AgentType | null;
  selectedTier: ModelTier;
  /** The shown choice is the one of the run being retried or resumed (KT-1320). */
  selectionFromRun?: boolean;
  /** The run's own named connection was deleted: the launch uses the agent's default one. */
  selectionConnectionGone?: boolean;
  modelTiers: ModelTiersConfig | null | undefined;
  /** Named external API connection of the selected HTTP agent, if any. */
  selectedConnectionId: string | null;
  /** The exact model chosen instead of the tier's. */
  selectedModel?: string | null;
  onSelect: (agent: AgentType, tier: ModelTier, connectionId: string | null, model: string | null) => void;
  briefingDone: boolean;
  onBriefingSaved: () => void;
  /** KT-999 — linked repos edited from the briefing form. */
  linkedRepos?: LinkedRepo[];
  onLinkedReposChange?: () => void;
  auditActive: boolean;
  liveStep: number;
  liveTotal: number;
  liveFile: string;
  liveElapsed: string | null;
  liveTool: string | null;
  /** Wall-clock start of the live audit, to tell its steps from older runs'. */
  liveStartedAt: number | null;
  liveToolCalls: number | null;
  /** The running step's latest actions, for its details panel. */
  liveActivity?: AuditRecentActivity | null;
  liveStepTokens: number | null;
  /** The running step's headline parts, for its tooltip. */
  liveStepBreakdown?: AuditTokenBreakdown | null;
  liveTotalTokens: number | null;
  /** Who runs the live audit, as the server reports it: shown and frozen in
   *  the agent panel, whichever client launched the audit. */
  liveAuditor?: { agent: AgentType; tier: ModelTier; connectionId: string | null; model?: string | null } | null;
  /** An older conversational briefing still open: resume it instead. */
  onResumeBriefingDiscussion: (() => void) | null;
  onCancel: () => void;
  /** The backend has not acknowledged the cancel yet: the audit may still run. */
  cancelPending?: boolean;
  resumable: { id: string; steps_to_redo?: number[]; last_completed_step: number; from_repository?: boolean } | null;
  /** Whether a run can be resumed is not known: launching waits for it (KT-1169). */
  resumableUnknown?: boolean;
  onReloadResumable?: () => void;
  /** The last launch stopped on this error; `retry` replays it (KT-1169). */
  launchError?: {
    message: string;
    retry: () => void;
    /** KT-1324 — the refusal is a process table Kronn could not read (no agent
     * was seen): this relaunches on the human's word that none is running. */
    confirmUnverified?: () => void;
  } | null;
  onDismissLaunchError?: () => void;
  onLaunch: () => void;
  /** Retry one failed step of the resumable run, alone (KT-1131). */
  onRetryStep?: (step: number) => void;
  /** Accept one failed step of the resumable run as it stands (KT-1131). */
  onAcceptStep?: (step: number, reason: string | null, overrideUnsound?: boolean) => Promise<void>;
  /** KT-1211 — redo steps the resumed run inherited, because the sources moved. */
  onRedoSteps?: (steps: number[]) => void;
  /** A fresh full audit, even though a run can be resumed. */
  onRelaunchFull?: () => void;
  /** Settle what no worker runs any more and release an orphaned lease (KT-1134). */
  onCleanupLease?: () => Promise<void>;
  validationInProgress: boolean;
  /** Records the validation once the linked discussion has finished. */
  onMarkValid: () => Promise<void>;
  /** Opens a discussion, archived ones included. */
  onOpenValidation: (discussionId: string) => void;
  /** Step 4's tech-debt control: the same review entry as the project overview, plus the raw-file link. */
  techDebtEntry: ReactNode;
  /** The same verifier opened from the compact project header and stale docs. */
  onVerifyDocs?: () => void;
  /** Opens the differences of the docs changed since their validation. */
  onReviewDocs?: () => void;
  /** « Valider cette version » recorded the docs as they read: refetch what shows the validation. */
  onVersionValidated?: () => void;
  docStateCounts?: DocStateCounts | null;
  docStateGap?: DocStateGap;
  /** Moves when docs were confirmed elsewhere: read their state again. */
  docStateReload?: number;
  refreshTrigger: number;
  toast: (msg: string, kind: 'success' | 'error' | 'info' | 'warning') => void;
}

/** Prefix of the backend's refusal that asks for an explicit override (KT-1211). */
export const OVERRIDE_REQUIRED_PREFIX = 'override_required:';

const DOC_COUNT_KEYS = ['broken', 'reanchor', 'stale', 'reconfirm'] as const;

/** A step that needs nothing more: written, checked unchanged, accepted, or warned. */
function isDoneStatus(status: StepStatus): boolean {
  return status === 'done' || status === 'unchanged' || status === 'accepted' || status === 'warned';
}

function stepStatus(
  row: StepRow | undefined, index: number, redo: Set<number>, active: boolean, cancelled = false,
): StepStatus {
  if (!row) return redo.has(index) ? 'todo' : 'pending';
  // Accepted by a human: done, whatever its failure was.
  if (row.accepted_at) return 'accepted';
  // The user cancelled the run in this step: it is not "interrupted", it is
  // simply to run again (KT-1211) — the run's banner says what happened.
  if (!row.ended_at && cancelled && !active) return 'pending';
  // Without a live audit, a step that never ended was interrupted.
  if (!row.ended_at) return active ? 'running' : 'failed';
  // Neither written nor failed: a neutral outcome, whatever the run made of it.
  if (row.unchanged) return 'unchanged';
  if (!row.cli_success) return 'failed';
  return row.step_warning ? 'warned' : 'done';
}

/** When the step last ran: steps of one audit can come from different runs. */
function formatStepDate(iso: string, locale: string, full: boolean): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '';
  return date.toLocaleString(locale, full
    ? { dateStyle: 'full', timeStyle: 'short' }
    : { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' });
}

/** `48.2 k`, `1.31 M`: a step's tokens at a glance. */
function formatTokens(n: number, locale: string): string {
  const fmt = (v: number, digits: number) => v.toLocaleString(locale, { maximumFractionDigits: digits });
  if (n >= 1_000_000) return `${fmt(n / 1_000_000, 2)} M`;
  if (n >= 1_000) return `${fmt(n / 1_000, 1)} k`;
  return fmt(n, 0);
}

/** A pricing reason in the UI's language; an unknown one keeps the server's text. */
function localizedCostReason(reason: string, t: (key: string, ...args: (string | number)[]) => string): string {
  const key = costReasonKey(reason);
  return key ? t(key) : reason;
}

function formatDuration(ms?: number | null): string {
  if (ms == null) return '';
  const s = Math.round(ms / 1000);
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, '0')}`;
}

export function AuditTimeline(props: AuditTimelineProps) {
  const { t, locale, tp } = useT();
  const {
    projectId, auditStatus, auditActive, resumable, refreshTrigger, liveStep,
  } = props;
  // null: the reader has not chosen, the audit's state decides.
  const [briefingOpen, setBriefingOpen] = useState<boolean | null>(null);
  const [stepsOpen, setStepsOpen] = useState<boolean | null>(null);
  const [runId, setRunId] = useState<string | null>(null);
  const [tdTotal, setTdTotal] = useState(0);
  const [steps, setSteps] = useState<StepRow[]>([]);
  // No step is shown before its recorded result is known: a done step must
  // never flash as "to do" while the runs load.
  const [stepsLoaded, setStepsLoaded] = useState(false);
  const [openGroups, setOpenGroups] = useState<Record<string, boolean>>({});
  const [plan, setPlan] = useState<Map<number, string>>(new Map());
  // Audits the branch's `.kronn.json` records: another instance, an attestation.
  const [recorded, setRecorded] = useState<AuditEntry[]>([]);
  const [linkedValidation, setLinkedValidation] = useState<AuditTimelineValidation | null>(null);
  // KT-1122 — why the server would refuse a validation now (null = it accepts),
  // and who opened / validated it, as `.kronn.json` records them.
  const [validationBlock, setValidationBlock] = useState<ValidationBlock | null>(null);
  // KT-2473 — the docs an `unresolved_unknowns` block names.
  const [unresolvedUnknowns, setUnresolvedUnknowns] = useState<string[]>([]);
  const [validatedBy, setValidatedBy] = useState<string | null>(null);
  const [recordedStartedBy, setRecordedStartedBy] = useState<string | null>(null);
  const [recordedValidatedAt, setRecordedValidatedAt] = useState<string | null>(null);
  // KT-1489 — docs edited outside Kronn since the validation, and the outcome
  // of « Valider cette version » when citations still block it.
  const [outsideKronn, setOutsideKronn] = useState<string[]>([]);
  /** One of them was validated before: its differences can be read. */
  const [outsideComparable, setOutsideComparable] = useState(false);
  const [versionBusy, setVersionBusy] = useState(false);
  const [versionBroken, setVersionBroken] = useState<BrokenDocCitation[]>([]);
  // KT-1199 — the audit run the repository describes (a colleague's, after a
  // fetch or a rebase) and whether the server would validate from it.
  const [repoRun, setRepoRun] = useState<RepoAuditRun | null>(null);
  const [repoCanValidate, setRepoCanValidate] = useState(false);
  const [marking, setMarking] = useState(false);
  const [leaseOrphaned, setLeaseOrphaned] = useState(false);
  const [releasing, setReleasing] = useState(false);
  const [reloadTick, setReloadTick] = useState(0);
  // The failed step whose acceptance form is open, and its reason.
  const [accepting, setAccepting] = useState<number | null>(null);
  const [acceptReason, setAcceptReason] = useState('');
  const [acceptBusy, setAcceptBusy] = useState(false);
  const [confirmRelaunch, setConfirmRelaunch] = useState(false);
  const [acceptError, setAcceptError] = useState<string | null>(null);
  // The recorded steps could not be read: never shown as "not started".
  const [loadFailed, setLoadFailed] = useState(false);
  const [latestRunStatus, setLatestRunStatus] = useState<string | null>(null);
  // KT-1211 — the latest run's cancel and source-drift facts.
  const [latestRun, setLatestRun] = useState<LatestRunFacts | null>(null);
  // KT-1211 — the refusal that asks for an explicit override, with its diff.
  const [overrideDiff, setOverrideDiff] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    projectsApi.auditSteps(projectId)
      .then(list => { if (alive) setPlan(new Map((list ?? []).map(s => [s.index, s.target_file]))); })
      .catch(() => { /* the timeline still shows recorded steps */ });
    return () => { alive = false; };
  }, [projectId]);

  // A resume or a partial run records only the steps it ran: the other steps
  // live in earlier runs. Merge the recent Full and Partial runs step by step,
  // newest first (both record the plan's own step numbers).
  useEffect(() => {
    let alive = true;
    const load = async () => {
      // One request: the runs and their steps come together.
      const data = await projectsApi.auditTimeline(projectId);
      const runs = data.runs.filter(run => run.kind === 'Full' || run.kind === 'Partial').map(run => run.id);
      const ids = [...new Set([...(resumable ? [resumable.id] : []), ...runs])];
      const byRun = new Map<string, StepRow[]>();
      for (const row of data.steps) byRun.set(row.audit_run_id, [...(byRun.get(row.audit_run_id) ?? []), row]);
      const merged = new Map<number, StepRow>();
      for (const id of ids) {
        for (const row of byRun.get(id) ?? []) {
          if (!merged.has(row.step_index)) merged.set(row.step_index, row);
        }
      }
      const latestFull = data.runs.find(run => run.kind === 'Full');
      const latestRun = data.runs[0];
      return {
        id: ids[0] ?? null, rows: [...merged.values()], td: latestFull?.td_total ?? 0,
        recorded: data.recorded_audits, validation: data.latest_validation ?? null,
        block: data.validation_block ?? null,
        unresolved: data.unresolved_unknowns ?? [],
        validatedBy: data.recorded_validated_by ?? null,
        startedBy: data.recorded_validation_started_by ?? null,
        validatedAt: data.recorded_validated_at ?? null,
        orphaned: data.lease_orphaned === true,
        latestStatus: latestRun?.status ?? null,
        latestFacts: latestRun ? {
          id: latestRun.id, status: latestRun.status, endedAt: latestRun.ended_at ?? null,
          cancelledAtStep: latestRun.cancelled_at_step ?? null,
          resumeDrift: latestRun.resume_drift ?? null,
          documentaryNotes: latestRun.documentary_notes ?? null,
        } : null,
        repo: data.repo ?? null,
        repoCanValidate: data.repo_can_validate === true,
      };
    };
    load()
      .then(({ id, rows, td, recorded: entries, validation, block, unresolved, validatedBy: by, startedBy, validatedAt, orphaned, latestStatus, latestFacts, repo, repoCanValidate: canValidate }) => {
        if (alive) {
          setLatestRun(latestFacts);
          setRunId(id); setSteps(rows); setTdTotal(td); setRecorded(entries);
          setLinkedValidation(validation); setLeaseOrphaned(orphaned); setStepsLoaded(true); setLatestRunStatus(latestStatus);
          setValidationBlock(block); setUnresolvedUnknowns(unresolved); setValidatedBy(by); setRecordedStartedBy(startedBy); setRecordedValidatedAt(validatedAt);
          setRepoRun(repo); setRepoCanValidate(canValidate);
          setLoadFailed(false);
        }
      })
      .catch(() => { if (alive) { setSteps([]); setRecorded([]); setLinkedValidation(null); setValidationBlock(null); setUnresolvedUnknowns([]); setLatestRunStatus(null); setLatestRun(null); setRepoRun(null); setRepoCanValidate(false); setStepsLoaded(true); setLoadFailed(true); } });
    return () => { alive = false; };
  }, [projectId, resumable, refreshTrigger, auditActive, liveStep, reloadTick]);

  useEffect(() => {
    // The banner only shows on a validated project: nothing to reset otherwise.
    if (auditStatus !== 'Validated') return undefined;
    let alive = true;
    projectsApi.docProvenance(projectId)
      .then(report => {
        if (!alive) return;
        const outside = report.outside_kronn ?? [];
        setOutsideKronn(outside);
        setOutsideComparable(report.docs.some(d => d.state === 'to_reconfirm' && outside.includes(d.doc)));
        // A fresh load: the docs may have been fixed since the refusal.
        setVersionBroken([]);
      })
      .catch(() => { if (alive) setOutsideKronn([]); });
    return () => { alive = false; };
  }, [projectId, auditStatus, refreshTrigger, reloadTick, props.docStateReload]);

  const validateVersion = async () => {
    if (versionBusy) return;
    setVersionBusy(true);
    try {
      const outcome = await projectsApi.validateCurrentDocs(projectId);
      setVersionBroken(outcome.broken);
      if (outcome.validated) {
        setOutsideKronn([]);
        props.toast(t('auditTimeline.validated.outside.done'), 'success');
        props.onVersionValidated?.();
        setReloadTick(n => n + 1);
      }
    } catch (e) {
      props.toast(refusalWithFallback(e, t), 'error');
    } finally {
      setVersionBusy(false);
    }
  };

  const redo = useMemo(() => new Set(resumable?.steps_to_redo ?? []), [resumable]);
  // Steps that never ran have no row: the run's length also comes from the
  // steps a resume will redo and from the live total.
  const total = !stepsLoaded ? 0 : Math.max(
    steps.length, ...steps.map(s => s.step_index), ...redo, auditActive ? props.liveTotal : 0,
    plan.size,
  );

  // The live progress counts the steps of THIS run: a partial audit of step 3
  // is at "1 of 1". The step it runs is found by its file in the plan.
  const liveIndex = useMemo(() => {
    if (!auditActive) return 0;
    for (const [index, file] of plan) if (file === props.liveFile) return index;
    return liveStep;
  }, [auditActive, plan, props.liveFile, liveStep]);
  const partialRun = auditActive && plan.size > 0 && props.liveTotal > 0 && props.liveTotal < plan.size;

  // KT-1211 — the latest run was cancelled by the user. Settled `Cancelled` (no
  // step completed) the only next action is a fresh launch; settled
  // `Interrupted` it is resumable and still tells it was cancelled.
  const docNotes = useMemo(() => parseDocumentaryNotes(latestRun?.documentaryNotes ?? null), [latestRun]);
  const advisoryLabel = (code: string) => {
    if (code === 'stack_conflict') return t('auditTimeline.docnotes.advisory.stack_conflict');
    if (code === 'unproven_resolution') return t('auditTimeline.docnotes.advisory.unproven_resolution');
    if (code === 'template_page_kept') return t('auditTimeline.docnotes.advisory.template_page_kept');
    return code;
  };
  const cancelledRun = !auditActive && latestRun !== null && latestRun.cancelledAtStep !== null
    && (latestRun.status === 'Cancelled' || latestRun.status === 'Interrupted');

  const rows = useMemo(() => {
    // A fresh full audit (not a resume) redoes every step: until it reaches
    // one, that step's older result is not this audit's. A partial run redoes
    // only its own steps, so every other result still stands.
    const fresh = auditActive && !resumable && !partialRun && props.liveStartedAt !== null;
    const current = fresh
      ? steps.filter(s => Date.parse(s.started_at) >= (props.liveStartedAt ?? 0) - 5000)
      : steps;
    const byIndex = new Map(current.map(s => [s.step_index, s]));
    return Array.from({ length: total }, (_, i) => {
      const index = i + 1;
      const row = byIndex.get(index);
      let status = stepStatus(row, index, redo, auditActive, cancelledRun);
      if (auditActive && index === liveIndex) status = 'running';
      const file = row?.file_label ?? plan.get(index) ?? (auditActive && index === liveIndex ? props.liveFile : '');
      return { index, row, status, file, slug: knownStepSlug(file) };
    });
  }, [steps, total, redo, auditActive, liveIndex, props.liveFile, plan, resumable, props.liveStartedAt, partialRun, cancelledRun]);

  // Grouped by what each step produces, not by position: the consolidation's
  // place in the chain differs between versions.
  const groups = useMemo(() => {
    const kinds = rows.map(r => stepGroup(r.file));
    // A step whose file is unknown cannot be placed honestly: keep one group.
    if (kinds.some(k => k === null)) return [{ key: 'all', title: t('auditTimeline.group.all'), rows }];
    // Groups follow the order the pipeline runs them in.
    return (['core', 'specialists', 'consolidation'] as const)
      .map(key => ({ key, title: t(`auditTimeline.group.${key}`), rows: rows.filter((_, i) => (kinds[i] ?? 'core') === key) }))
      .filter(g => g.rows.length > 0)
      .sort((a, b) => a.rows[0].index - b.rows[0].index);
  }, [rows, t]);

  const cost = useMemo(() => summarizeAuditCost(rows.flatMap(r => (r.row ? [r.row] : []))), [rows]);
  const failed = rows.filter(r => r.status === 'failed' || r.status === 'todo').map(r => r.index);
  const done = rows.filter(r => isDoneStatus(r.status)).length;
  // KT-1211 (M6) — the done steps this run inherited from an earlier run: the
  // ones a source drift makes worth redoing.
  const inheritedDone = rows
    .filter(r => isDoneStatus(r.status) && !!r.row?.carried_from_run_id)
    .map(r => r.index);
  const consolidationIndex = rows.find(r => stepGroup(r.file) === 'consolidation')?.index;
  const consolidationRedone = consolidationIndex !== undefined && redo.has(consolidationIndex)
    && [...redo].some(i => i !== consolidationIndex);

  const { targets: agentTargets, connections } = useAuditAgentChoices(props.agents);

  // While an audit runs, the panel shows the agent that runs it and cannot
  // change: launching again would start a second audit on the same docs.
  // Without the server's word on who audits, highlight nothing rather than
  // present the panel's own choice as the running agent.
  const locked = auditActive;
  const live = locked ? props.liveAuditor ?? null : null;
  const selected = locked ? live?.agent ?? null : props.selectedAgent;
  const selectedTier: ModelTier | null = locked ? live?.tier ?? null : props.selectedTier;
  const selectedConnectionId = locked ? live?.connectionId ?? null : props.selectedConnectionId;
  const selectedConnection = connections.find(c => c.id === selectedConnectionId) ?? null;
  const selectedModel = (locked ? live?.model : props.selectedModel) ?? null;

  const completedLocalRun = stepsLoaded && !loadFailed && latestRunStatus === 'Completed';
  const validated = auditStatus === 'Validated' && completedLocalRun;
  const audited = auditStatus === 'Audited' || auditStatus === 'Validated';
  const auditNodeStatus: StepStatus = auditActive ? 'running'
    : failed.length > 0 ? 'failed' : audited ? 'done' : 'pending';
  const launchLabel = resumable
    ? (resumable.steps_to_redo && resumable.steps_to_redo.length > 0
      ? tp('audit.resumeRedoSteps', resumable.steps_to_redo.length, formatStepList(resumable.steps_to_redo))
      // Every failed step was accepted: the resume only finalizes the run.
      : resumable.steps_to_redo ? t('auditTimeline.audit.finalize')
        : t('audit.resumeFromStep', resumable.last_completed_step + 1))
    : audited ? t('audit.revalidate.button')
      : cancelledRun && latestRun?.status === 'Cancelled' ? t('auditTimeline.cancelled.relaunch') : t('audit.startFullAudit');
  // Per-step actions exist only on the run a resume continues.
  // A run still in the repository has no local row to retry or accept a step
  // on: the resume adopts it first.
  const stepActions = !auditActive && !!resumable && !resumable.from_repository && !leaseOrphaned;
  // No launch while the state it must start from is unknown or locked.
  // KT-1192 — no audit starts without a briefing; the backend refuses it too.
  const launchBlocked = leaseOrphaned || !!props.resumableUnknown || !props.briefingDone;
  // The latest run is interrupted: validating waits for its failed steps.
  const runPending = !!resumable && !auditActive;
  // A run kept in the repository and newer than the local one is the one to
  // validate: the discussion linked to the older local run no longer counts.
  const repoLeads = !!repoRun?.newer_than_local && !auditActive;
  const currentValidation = repoLeads ? null : linkedValidation;
  const validationRunning = completedLocalRun && currentValidation !== null && !currentValidation.finished && !auditActive;
  const verifyEntry = audited && !resumable && props.onVerifyDocs !== undefined;

  // Two clicks in the same instant send one request.
  const markValid = useAsyncGuard(async () => {
    setMarking(true);
    try { await props.onMarkValid(); } finally { setMarking(false); }
  });

  const submitAccept = async (step: number, overrideUnsound = false) => {
    if (!props.onAcceptStep || acceptBusy) return;
    setAcceptBusy(true);
    setAcceptError(null);
    try {
      if (overrideUnsound) await props.onAcceptStep(step, acceptReason.trim() || null, true);
      else await props.onAcceptStep(step, acceptReason.trim() || null);
      setAccepting(null);
      setAcceptReason('');
      setOverrideDiff(null);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      // KT-1211 — a step known to leave an unsound document: the refusal
      // carries what the step changed, and an explicit override is offered.
      if (message.includes(OVERRIDE_REQUIRED_PREFIX)) {
        setOverrideDiff(message.slice(message.indexOf(OVERRIDE_REQUIRED_PREFIX) + OVERRIDE_REQUIRED_PREFIX.length).trim());
      } else {
        setAcceptError(refusalWithFallback(error, t, message));
      }
    } finally {
      setAcceptBusy(false);
    }
  };

  const releaseLease = async () => {
    if (!props.onCleanupLease || releasing) return;
    setReleasing(true);
    try {
      await props.onCleanupLease();
      setReloadTick(n => n + 1);
    } finally {
      setReleasing(false);
    }
  };

  const auditedAgentLine = selected && selectedTier && (
    [
      selectedConnection?.display_name ?? AGENT_LABELS[selected] ?? selected,
      ...(selectedModel ? [selectedModel] : [
        `${MODEL_TIER_ICONS[selectedTier]} ${t(`disc.tier.${selectedTier}`)}`,
        auditTierModel(selectedTier, selected, selectedConnection, props.modelTiers),
      ]),
    ].filter(Boolean).join(' · ')
  );
  const stepTotal = partialRun ? total : props.liveTotal;
  const liveSlug = knownStepSlug(props.liveFile);
  const liveTitle = liveSlug ? t(`auditTimeline.stepTitle.${liveSlug}`) : props.liveFile;
  const docNoteCount = docNotes
    ? docNotes.preexisting.length + docNotes.autofixes.length + docNotes.unverified.length
      + docNotes.advisories.length + docNotes.unverified_commands.length
    : 0;
  const costLine = cost.kind !== 'none' && (
    <span data-testid="audit-timeline-cost-total"
      title={(cost.kind === 'exact' || cost.kind === 'floor') && cost.estimated
        ? `${t('auditTimeline.cost.totalTitle')} ${t('auditTimeline.cost.estimatedTitle')}`
        : t('auditTimeline.cost.totalTitle')}>
      {cost.kind === 'exact'
        ? t(cost.estimated ? 'auditTimeline.cost.totalEstimated' : 'auditTimeline.cost.total', formatUsd(cost.usdMicros, locale))
        : cost.kind === 'floor'
          ? tp(cost.estimated ? 'auditTimeline.cost.totalEstimatedFloor' : 'auditTimeline.cost.totalFloor', cost.unknownSteps, formatUsd(cost.usdMicros, locale))
          : t('auditTimeline.cost.totalUnknown')}
    </span>
  );

  // Before the first audit the briefing comes first: its form is the page's
  // main action, then the launch is.
  const firstRun = !audited && !resumable && !auditActive;
  const briefingFirst = firstRun && !props.briefingDone;
  const briefingShown = !auditActive && !props.onResumeBriefingDiscussion && (briefingOpen ?? briefingFirst);
  const showSteps = stepsOpen ?? (auditActive || failed.length > 0);
  const canRelaunchFull = !auditActive && (runPending || audited) && !!props.onRelaunchFull;
  const agentUsable = agentTargets.length > 0;

  // The audit is done and only waits for a person: that comes before a check.
  const nextValidation = ((): 'open' | 'confirm' | null => {
    if (auditActive || runPending) return null;
    if (repoLeads) return repoCanValidate && !repoRun?.validated_at ? 'confirm' : null;
    if (auditStatus !== 'Audited' || !completedLocalRun || !currentValidation) return null;
    if (!currentValidation.finished) return 'open';
    return validationBlock ? null : 'confirm';
  })();
  // What the validation line shows: the state of the run that counts.
  const lineValidated = repoLeads ? !!repoRun?.validated_at : validated;
  const validationDue = repoLeads ? nextValidation !== null : completedLocalRun && !runPending && !auditActive;
  const debtCount = repoLeads && repoRun ? repoRun.td_total - repoRun.td_settled : tdTotal;
  const counts = props.docStateCounts ?? null;
  const gap = props.docStateGap ?? 'computing';
  const pointCount = counts ? counts.broken + counts.reanchor + counts.stale + counts.reconfirm : 0;
  const headline = ((): { title: string; text: string } => {
    if (auditActive) {
      return {
        title: liveIndex > 0 ? t('auditTimeline.head.running', liveIndex, stepTotal) : t('auditTimeline.head.starting'),
        text: liveTitle ? t('auditTimeline.head.runningText', liveTitle) : t('auditTimeline.head.leave'),
      };
    }
    if (resumable) return { title: t('auditTimeline.head.interrupted'), text: tp('auditTimeline.audit.summary', total, done) };
    if (nextValidation) {
      return {
        title: t(`auditTimeline.head.validation.${nextValidation}`),
        text: debtCount > 0 ? tp('auditTimeline.validation.tdCount', debtCount)
          : t(repoLeads ? 'auditTimeline.repo.validateText' : `auditTimeline.head.validation.${nextValidation}Text`),
      };
    }
    if (audited) {
      if (!counts) return { title: t(`auditTimeline.head.doc.${gap}`), text: t(`docState.gap.${gap}.hint`) };
      if (pointCount === 0) return { title: t('auditTimeline.head.doc.clean'), text: t('auditTimeline.head.doc.cleanText') };
      return {
        title: tp('auditTimeline.head.doc.attention', pointCount),
        text: DOC_COUNT_KEYS.filter(key => counts[key] > 0).map(key => tp(`auditTimeline.head.count.${key}`, counts[key])).join(' · '),
      };
    }
    if (props.onResumeBriefingDiscussion && !props.briefingDone) return { title: t('auditTimeline.head.first'), text: t('auditTimeline.briefing.inDiscussion') };
    if (!props.briefingDone) return { title: t('auditTimeline.head.first'), text: t('auditTimeline.head.firstText') };
    return { title: t('auditTimeline.head.ready'), text: t('auditTimeline.head.firstText') };
  })();

  return (
    <div className="audit-tl" data-testid="audit-timeline">
      <section className="audit-tl-card" aria-labelledby="audit-tl-head-title" data-testid="audit-timeline-head">
        <div className="audit-tl-head-row">
          <h2 id="audit-tl-head-title">{headline.title}</h2>
          {auditActive && (
            <Button size="sm" icon={<StopCircle />} onClick={props.onCancel} data-testid="audit-timeline-cancel">
              {props.cancelPending ? t('auditTimeline.cancelRetry') : t('audit.cancelAudit')}
            </Button>
          )}
        </div>
        <p className="audit-tl-text" data-testid="audit-timeline-head-text">{headline.text}</p>
        {(auditActive || runPending) && total > 0 && (
          <div className="audit-tl-progress" role="progressbar" aria-valuemin={0} aria-valuemax={total} aria-valuenow={done} aria-label={t('auditTimeline.audit.title')}>
            <div style={{ width: `${Math.round((done / total) * 100)}%` }} />
          </div>
        )}
        {/* Mounted before the run starts so screen readers pick up the first step; only the step text changes. */}
        <p className="audit-tl-sr-only" role="status" aria-live="polite" aria-atomic="true" data-testid="audit-timeline-step-announce">
          {auditActive ? t('audit.step', liveIndex, stepTotal, props.liveFile) : ''}
        </p>
        {auditActive && (
          <div className="audit-tl-meta" data-testid="audit-timeline-live">
            {props.liveElapsed && <span>{props.liveElapsed}</span>}
            {costLine}
            {props.liveTool && (
              <span>
                {t('audit.currentTool', activityCategoryLabel(t, props.liveTool))}
                {props.liveToolCalls != null && props.liveToolCalls > 0 && ` (${props.liveToolCalls})`}
              </span>
            )}
            {props.liveTotalTokens != null && props.liveTotalTokens > 0 && (
              <span title={t('auditTimeline.tokens.freshTitle')}>{t('audit.totalTokens', formatTokens(props.liveTotalTokens, locale))}</span>
            )}
          </div>
        )}
        {auditActive && props.cancelPending && (
          <Notice tone="warning" testId="audit-timeline-cancel-pending">{t('auditTimeline.cancelPending')}</Notice>
        )}
        {cancelledRun && latestRun && (
          <Notice
            tone="info"
            testId="audit-timeline-cancelled"
            title={latestRun.cancelledAtStep && latestRun.cancelledAtStep > 0
              ? t('auditTimeline.cancelled.during', formatStepDate(latestRun.endedAt ?? '', locale, true), latestRun.cancelledAtStep)
              : t('auditTimeline.cancelled.before', formatStepDate(latestRun.endedAt ?? '', locale, true))}
          >
            {/* An audited project keeps its documentation: the headline says what comes next. */}
            {(resumable || !audited) && (
              <span data-testid="audit-timeline-cancelled-next">
                {resumable
                  ? t('auditTimeline.cancelled.resumable', resumable.last_completed_step + 1)
                  : props.briefingDone
                    ? t('auditTimeline.cancelled.nextRelaunch')
                    : t('auditTimeline.cancelled.nextBriefing')}
              </span>
            )}
          </Notice>
        )}
        {leaseOrphaned && !auditActive && (
          <Notice
            tone="danger"
            testId="audit-timeline-lease-orphaned"
            action={props.onCleanupLease && {
              label: t('auditTimeline.lease.release'), onClick: () => void releaseLease(), testId: 'audit-timeline-lease-release',
              icon: releasing ? <Loader2 className="spin" /> : <RotateCcw />, buttonProps: { disabled: releasing },
            }}
          >
            {t('auditTimeline.lease.stuck')}
          </Notice>
        )}
        {props.launchError && !auditActive && (
          <Notice
            tone="danger"
            testId="audit-timeline-launch-error"
            title={t('auditTimeline.error.title')}
            onDismiss={props.onDismissLaunchError}
            action={[
              { label: t('auditTimeline.error.resume'), onClick: props.launchError.retry, icon: <RotateCcw />, testId: 'audit-timeline-launch-error-retry' },
              ...(props.launchError.confirmUnverified ? [{
                label: t('auditTimeline.error.unverified.confirm'), onClick: props.launchError.confirmUnverified, testId: 'audit-timeline-launch-error-confirm-unverified',
              }] : []),
            ]}
          >
            <span className="audit-tl-error-message">{props.launchError.message}</span>
            {props.launchError.confirmUnverified && (
              <p data-testid="audit-timeline-launch-error-unverified">{t('auditTimeline.error.unverified.explain')}</p>
            )}
          </Notice>
        )}
        {props.resumableUnknown && !auditActive && (
          <Notice
            tone="danger"
            testId="audit-timeline-resumable-unknown"
            action={props.onReloadResumable && {
              label: t('auditTimeline.error.retry'), onClick: props.onReloadResumable, icon: <RotateCcw />, testId: 'audit-timeline-resumable-reload',
            }}
          >
            {t('auditTimeline.error.resumableUnknown')}
          </Notice>
        )}
        {loadFailed && (
          <Notice
            tone="danger"
            testId="audit-timeline-load-error"
            action={{ label: t('auditTimeline.error.retry'), onClick: () => setReloadTick(n => n + 1), icon: <RotateCcw />, testId: 'audit-timeline-load-retry' }}
          >
            {t('auditTimeline.error.timeline')}
          </Notice>
        )}

        {!auditActive && (
          <div className="audit-tl-actions">
            {/* KT-1899 — the Audit tab's one solid action: the briefing, then launch, resume or verify. */}
            {nextValidation === 'open' && currentValidation && (
              <Button variant={briefingShown ? 'neutral' : 'primary'} icon={<FileText />} onClick={() => props.onOpenValidation(currentValidation.discussion_id)}>
                {t('audit.resumeValidation')}
              </Button>
            )}
            {nextValidation === 'confirm' && (
              <Button
                variant={briefingShown ? 'neutral' : 'primary'}
                icon={marking ? <Loader2 className="spin" /> : <ShieldCheck />}
                disabled={marking}
                onClick={() => void markValid()}
                data-testid="audit-timeline-mark-valid"
              >
                {t(repoLeads ? 'auditTimeline.repo.validate' : 'audit.validate')}
              </Button>
            )}
            {briefingFirst ? (
              props.onResumeBriefingDiscussion ? (
                <Button variant={nextValidation ? 'neutral' : 'primary'} icon={<FileText />} onClick={props.onResumeBriefingDiscussion}>{t('audit.resumeBriefing')}</Button>
              ) : !briefingShown && (
                <Button variant={nextValidation ? 'neutral' : 'primary'} icon={<FileText />} onClick={() => setBriefingOpen(true)} data-testid="audit-timeline-briefing-open">
                  {t('auditTimeline.briefing.fill')}
                </Button>
              )
            ) : (
              <Button
                variant={briefingShown || nextValidation ? 'neutral' : 'primary'}
                icon={verifyEntry ? <ShieldCheck /> : <Play />}
                onClick={verifyEntry ? (props.onVerifyDocs ?? props.onLaunch) : props.onLaunch}
                disabled={verifyEntry ? !!props.resumableUnknown : launchBlocked || !selected || !agentUsable}
                data-testid="audit-timeline-launch"
              >
                {launchLabel}
              </Button>
            )}
            {canRelaunchFull && (
              <Button
                onClick={() => setConfirmRelaunch(true)}
                disabled={launchBlocked || !selected || !agentUsable}
                data-testid="audit-timeline-relaunch-full"
              >
                {t('auditTimeline.relaunchFull')}
              </Button>
            )}
            {verifyEntry && !nextValidation && !props.resumableUnknown && (
              <span className="audit-tl-hint" data-testid="audit-timeline-reverify-hint">{t('auditTimeline.reverifyHint')}</span>
            )}
          </div>
        )}

        {auditActive ? auditedAgentLine && (
          <p className="audit-tl-meta" data-testid="audit-timeline-auditor">{t('auditTimeline.agent.line', auditedAgentLine)}</p>
        ) : (
          <>
            <AuditAgentPicker
              targets={agentTargets}
              selected={selected}
              selectedTier={selectedTier ?? props.selectedTier}
              connectionId={selectedConnectionId}
              connectionLabel={selectedConnection?.display_name}
              model={selectedModel}
              modelTiers={props.modelTiers}
              onSelect={props.onSelect}
            />
            {props.selectionFromRun && selected && selectedTier && (
              <p className="audit-tl-hint" data-testid="audit-timeline-selection-from-run">
                {t('auditTimeline.agent.fromRun', selectedModel ?? `${MODEL_TIER_ICONS[selectedTier]} ${t(`disc.tier.${selectedTier}`)}`)}
              </p>
            )}
            {props.selectionFromRun && props.selectionConnectionGone && selected && (
              <Notice tone="warning" testId="audit-timeline-connection-gone">
                {t('auditTimeline.agent.connectionGone', AGENT_LABELS[selected] ?? selected)}
              </Notice>
            )}
          </>
        )}
      </section>

      <ol className="audit-tl-card audit-tl-lines" aria-label={t('auditTimeline.ariaPhases')}>
        <Line
          status={props.briefingDone ? 'done' : 'pending'}
          rank={1}
          title={t('auditTimeline.briefing.title')}
          text={briefingShown ? t('briefing.formIntro') : props.briefingDone
            ? t('auditTimeline.briefing.used')
            : props.onResumeBriefingDiscussion ? t('auditTimeline.briefing.inDiscussion') : t('auditTimeline.briefing.required')}
          textTestId={props.briefingDone || briefingShown ? undefined : 'audit-timeline-briefing-required'}
          action={briefingShown || briefingFirst ? undefined : props.onResumeBriefingDiscussion ? !props.briefingDone && !auditActive && (
            <Button size="sm" onClick={props.onResumeBriefingDiscussion} data-testid="audit-timeline-briefing-resume">{t('audit.resumeBriefing')}</Button>
          ) : (
            <Button
              size="sm"
              variant={props.briefingDone ? 'ghost' : 'neutral'}
              onClick={() => setBriefingOpen(true)}
              disabled={auditActive}
              title={auditActive ? t('auditTimeline.briefing.lockedDuringAudit') : undefined}
              data-testid={props.briefingDone ? 'audit-timeline-briefing-edit' : 'audit-timeline-briefing-open'}
            >
              {t(props.briefingDone ? 'auditTimeline.briefing.edit' : 'auditTimeline.briefing.fill')}
            </Button>
          )}
        >
          {briefingShown && (
            <BriefingForm
              projectId={projectId}
              agent={selected ?? 'ClaudeCode'}
              tier={props.selectedTier}
              review={false}
              {...(briefingFirst ? { submitLabel: t('briefing.saveAndContinue') } : {})}
              onClose={() => setBriefingOpen(false)}
              onSaved={() => { setBriefingOpen(false); props.onBriefingSaved(); }}
              toast={props.toast}
              {...(props.linkedRepos === undefined ? {} : { linkedRepos: props.linkedRepos })}
              {...(props.onLinkedReposChange === undefined ? {} : { onLinkedReposChange: props.onLinkedReposChange })}
            />
          )}
        </Line>

        <Line
          status={auditNodeStatus}
          rank={2}
          title={t('auditTimeline.audit.title')}
          text={(
            <>
              {/* Unread, the runs say nothing: the error above carries the retry. */}
              {(!loadFailed || auditActive) && (
                <span>
                  {(audited || steps.length > 0 || auditActive) && total > 0
                    ? tp('auditTimeline.audit.summary', total, done)
                    : audited ? null : t('auditTimeline.audit.notStarted')}
                </span>
              )}
              {!auditActive && !loadFailed && costLine}
            </>
          )}
          tag={auditActive ? t('auditTimeline.status.running')
            : failed.length > 0 ? tp(resumable ? 'auditTimeline.audit.toResume' : 'auditTimeline.audit.failedCount', failed.length)
              : audited || loadFailed ? undefined : t('auditTimeline.status.next')}
          action={total > 0 && (
            <Button
              size="sm"
              variant="ghost"
              aria-expanded={showSteps}
              onClick={() => { setStepsOpen(!showSteps); setOpenGroups({}); }}
              data-testid="audit-timeline-steps-toggle"
            >
              {t(showSteps ? 'auditTimeline.audit.hideSteps' : 'auditTimeline.audit.showSteps')}
            </Button>
          )}
        >
          {latestRun?.resumeDrift && !auditActive && (
            <div className="audit-tl-warn" role="status" data-testid="audit-timeline-resume-drift">
              <AlertTriangle size={13} aria-hidden="true" />
              <div>
                <p>{latestRun.resumeDrift}</p>
                {props.onRedoSteps && resumable && stepActions && inheritedDone.length > 0 && (
                  <Button
                    size="sm"
                    onClick={() => props.onRedoSteps?.(inheritedDone)}
                    disabled={launchBlocked || !selected}
                    data-testid="audit-timeline-redo-drifted" icon={<RotateCcw size={11} />}
                  >
                    {tp('auditTimeline.drift.redo', inheritedDone.length)}
                  </Button>
                )}
              </div>
            </div>
          )}
          {docNotes && !auditActive && (
            <details className="audit-tl-fold" data-testid="audit-timeline-documentary-notes">
              <summary>{tp('auditTimeline.docnotes.title', docNoteCount)}</summary>
              <div className="audit-tl-fold-body">
                {docNotes.preexisting.length > 0 && (
                  <details data-testid="audit-timeline-documentary-preexisting">
                    <summary>{tp('auditTimeline.docnotes.preexisting', docNotes.preexisting.length)}</summary>
                    <ul>
                      {docNotes.preexisting.map((item, i) => (
                        <li key={`${item.path}-${i}`}><code>{item.path}</code> — {item.message}</li>
                      ))}
                    </ul>
                  </details>
                )}
                {docNotes.autofixes.length > 0 && (
                  <details data-testid="audit-timeline-documentary-autofixes">
                    <summary>{tp('auditTimeline.docnotes.autofixes', docNotes.autofixes.length)}</summary>
                    <ul>
                      {docNotes.autofixes.map((fix, i) => (
                        <li key={`${fix.path}-${i}`}>
                          <code>{fix.path}</code> — {fix.kind}: <code>{fix.from}</code> → <code>{fix.to}</code>
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
                {docNotes.unverified.length > 0 && (
                  <details data-testid="audit-timeline-documentary-unverified">
                    <summary>{tp('auditTimeline.docnotes.unverified', docNotes.unverified.length)}</summary>
                    <ul>
                      {docNotes.unverified.map((item, i) => (
                        <li key={`${item.doc}-${i}`}>
                          <code>{item.doc}</code> — {t('auditTimeline.docnotes.step', item.step)}: <code>{item.marker}</code>
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
                {docNotes.advisories.length > 0 && (
                  <details data-testid="audit-timeline-documentary-advisories">
                    <summary>{tp('auditTimeline.docnotes.advisories', docNotes.advisories.length)}</summary>
                    <ul>
                      {docNotes.advisories.map((item, i) => (
                        <li key={`${item.path}-${i}`}>
                          {advisoryLabel(item.code)}: <code>{item.path}</code> — {item.message}
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
                {docNotes.unverified_commands.length > 0 && (
                  <details data-testid="audit-timeline-documentary-commands">
                    <summary>{tp('auditTimeline.docnotes.commands', docNotes.unverified_commands.length)}</summary>
                    <ul>
                      {docNotes.unverified_commands.map((item, i) => (
                        <li key={`${item.path}-${i}`}>
                          <code>{item.path}</code> — {t('auditTimeline.docnotes.step', item.step)}: {item.message}
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
              </div>
            </details>
          )}
          {consolidationRedone && (
            <p className="audit-tl-hint">{t('auditTimeline.audit.consolidationNote')}</p>
          )}
          {showSteps && groups.map(group => {
            const groupFailed = group.rows.some(r => r.status === 'failed' || r.status === 'todo');
            const open = openGroups[group.key] ?? (stepsOpen === true || groupFailed || group.rows.some(r => r.status === 'running'));
            const groupDone = group.rows.filter(r => isDoneStatus(r.status)).length;
            return (
              <div key={group.key} className="audit-tl-group">
                <div className="audit-tl-group-row">
                  <button
                    type="button"
                    className="audit-tl-group-head"
                    aria-expanded={open}
                    onClick={() => setOpenGroups(g => ({ ...g, [group.key]: !open }))}
                  >
                    {open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                    <span>{group.title}</span>
                    <span className={`audit-tl-tag ${groupFailed ? 'is-failed' : 'is-done'}`}>
                      {groupFailed ? t(resumable ? 'auditTimeline.group.failed' : 'auditTimeline.status.failed') : `${groupDone}/${group.rows.length}`}
                    </span>
                  </button>
                </div>
                {open && (
                  <ul className="audit-tl-steps">
                    {group.rows.map(r => (
                      <li key={r.index} className={`audit-tl-step is-${r.status}`} data-testid={`audit-timeline-step-${r.index}`}>
                        <span className={`audit-tl-dot is-${r.status}`} aria-hidden="true" />
                        <span className="audit-tl-step-main">
                          <span className="audit-tl-step-head">
                            <span className="audit-tl-step-title">
                              {r.slug ? t(`auditTimeline.stepTitle.${r.slug}`) : r.file || t('auditTimeline.audit.notRun')}
                            </span>
                            {r.slug && <code className="audit-tl-step-file">{r.file}</code>}
                          </span>
                          {r.slug && <span className="audit-tl-step-desc">{t(`auditTimeline.stepDesc.${r.slug}`)}</span>}
                          {r.status === 'running' && (
                            <AuditStepActivity projectId={projectId} recent={props.liveActivity ?? null} />
                          )}
                          {(r.row || r.status === 'running') && (
                            <span className="audit-tl-step-meta">
                              {r.row && (
                                <time
                                  className="audit-tl-muted audit-tl-step-date"
                                  dateTime={r.row.ended_at ?? r.row.started_at}
                                  title={formatStepDate(r.row.ended_at ?? r.row.started_at, locale, true)}
                                >
                                  {formatStepDate(r.row.ended_at ?? r.row.started_at, locale, false)}
                                </time>
                              )}
                              {r.row?.duration_ms != null && (
                                <span className="audit-tl-mono audit-tl-muted">{formatDuration(r.row.duration_ms)}</span>
                              )}
                              {(() => {
                                // The running step reads its live count; a finished one its record.
                                const tokens = r.status === 'running' ? props.liveStepTokens : r.row?.step_tokens;
                                // A finished step whose agent reported nothing is unknown, not free.
                                if (tokens == null && r.row?.ended_at && r.status !== 'running') {
                                  return (
                                    <span
                                      className="audit-tl-mono audit-tl-muted"
                                      data-testid={`audit-timeline-step-tokens-${r.index}`}
                                      title={t('auditTimeline.tokens.unknownTitle')}
                                    >
                                      {t('auditTimeline.tokens.unknown')}
                                    </span>
                                  );
                                }
                                if (tokens == null || (r.status === 'running' && tokens <= 0)) return null;
                                const breakdown = r.status === 'running' ? props.liveStepBreakdown : r.row?.breakdown;
                                return (
                                  <span
                                    className="audit-tl-mono audit-tl-muted"
                                    data-testid={`audit-timeline-step-tokens-${r.index}`}
                                    title={[
                                      tokenBreakdownTitle(breakdown, t, locale),
                                      r.status !== 'running' && r.row?.carried_from_run_id ? t('auditTimeline.tokens.carried', r.row.carried_from_run_id.slice(0, 8)) : '',
                                    ].filter(Boolean).join(' · ') || undefined}
                                  >
                                    {t('auditTimeline.tokens.short', formatTokens(tokens, locale))}
                                  </span>
                                );
                              })()}
                              {r.row?.ended_at && r.status !== 'running' && (
                                // A finished step whose agent reported no cost is unknown, never free.
                                typeof r.row.cost_usd_micros === 'number' ? (
                                  <span className="audit-tl-mono audit-tl-muted" data-testid={`audit-timeline-step-cost-${r.index}`}>
                                    {t('auditTimeline.cost.short', formatUsd(r.row.cost_usd_micros, locale))}
                                  </span>
                                ) : typeof r.row.estimated_cost_usd_micros === 'number' ? (
                                  <span
                                    className="audit-tl-mono audit-tl-muted"
                                    data-testid={`audit-timeline-step-cost-${r.index}`}
                                    title={t('auditTimeline.cost.estimatedTitle')}
                                  >
                                    {t('auditTimeline.cost.estimated', formatUsd(r.row.estimated_cost_usd_micros, locale))}
                                  </span>
                                ) : (
                                  <span
                                    className="audit-tl-mono audit-tl-muted"
                                    data-testid={`audit-timeline-step-cost-${r.index}`}
                                    title={[t('auditTimeline.cost.unknownTitle'),
                                      r.row.cost_unknown_reason ? t('auditTimeline.cost.unknownReason', localizedCostReason(r.row.cost_unknown_reason, t)) : '',
                                    ].filter(Boolean).join(' ')}
                                  >
                                    {t('auditTimeline.cost.unknown')}
                                  </span>
                                )
                              )}
                            </span>
                          )}
                          {r.status === 'accepted' && r.row ? (
                            <span className="audit-tl-reason is-accepted" data-testid={`audit-timeline-step-accepted-${r.index}`} title={r.row.step_warning ?? undefined}>
                              {r.row.accepted_reason
                                ? t('auditTimeline.reason.acceptedWhy', r.row.accepted_by ?? '', formatStepDate(r.row.accepted_at ?? '', locale, false), r.row.accepted_reason)
                                : t('auditTimeline.reason.accepted', r.row.accepted_by ?? '', formatStepDate(r.row.accepted_at ?? '', locale, false))}
                            </span>
                          ) : r.status === 'unchanged' ? (
                            <span className="audit-tl-reason is-unchanged">{t('auditTimeline.reason.verified')}</span>
                          ) : r.row?.step_warning ? (
                            <span className={`audit-tl-reason is-${r.status}`} title={r.row.step_warning}>
                              {stepReason(r.row.step_warning, t)}
                            </span>
                          ) : r.row && !r.row.ended_at && !auditActive && (
                            cancelledRun
                              ? <span className="audit-tl-reason" data-testid={`audit-timeline-step-cancelled-${r.index}`}>{t('auditTimeline.reason.cancelledHere')}</span>
                              : <span className="audit-tl-reason is-failed">{t('auditTimeline.reason.interrupted')}</span>
                          )}
                          {r.row?.target_state && (
                            <span className="audit-tl-reason is-failed" data-testid={`audit-timeline-step-target-${r.index}`}>
                              {t(r.row.target_state === 'restored' ? 'auditTimeline.target.restored' : 'auditTimeline.target.partial')}
                            </span>
                          )}
                          {stepActions && (r.status === 'failed' || r.status === 'todo') && (
                            <span className="audit-tl-step-actions" data-testid={`audit-timeline-step-actions-${r.index}`}>
                              {props.onRetryStep && (
                                <Button size="sm" onClick={() => props.onRetryStep?.(r.index)} disabled={launchBlocked || !selected} data-testid={`audit-timeline-step-retry-${r.index}`} icon={<RotateCcw size={11} />}>
                                  {t('auditTimeline.step.retry')}
                                </Button>
                              )}
                              {props.onAcceptStep && accepting !== r.index && (
                                <Button size="sm" onClick={() => { setAccepting(r.index); setAcceptReason(''); setAcceptError(null); setOverrideDiff(null); }} data-testid={`audit-timeline-step-accept-${r.index}`} icon={<Check size={11} />}>
                                  {t('auditTimeline.step.accept')}
                                </Button>
                              )}
                            </span>
                          )}
                          {stepActions && accepting === r.index && (
                            <span className="audit-tl-accept-form" data-testid={`audit-timeline-accept-form-${r.index}`}>
                              <span className="audit-tl-muted">{t('auditTimeline.step.acceptHint')}</span>
                              <textarea
                                className="audit-tl-accept-reason"
                                aria-label={t('auditTimeline.step.acceptReason')}
                                placeholder={t('auditTimeline.step.acceptReason')}
                                value={acceptReason}
                                maxLength={500}
                                rows={2}
                                onChange={e => setAcceptReason(e.target.value)}
                              />
                              {acceptError && (
                                <span className="audit-tl-reason is-failed" role="alert" data-testid={`audit-timeline-accept-error-${r.index}`}>
                                  {t('auditTimeline.step.acceptFailed', acceptError)}
                                </span>
                              )}
                              {overrideDiff && (
                                <span className="audit-tl-warn" role="alert" data-testid={`audit-timeline-accept-override-${r.index}`}>
                                  <AlertTriangle size={13} aria-hidden="true" />
                                  <span>
                                    <strong>{t('auditTimeline.step.overrideTitle')}</strong>
                                    <pre className="audit-tl-accept-diff">{overrideDiff}</pre>
                                    {t('refusal.auditOverride')}
                                  </span>
                                </span>
                              )}
                              <span className="audit-tl-row">
                                <Button
                                  size="sm"
                                  disabled={acceptBusy}
                                  onClick={() => void submitAccept(r.index, overrideDiff !== null)}
                                  data-testid={`audit-timeline-accept-confirm-${r.index}`} icon={acceptBusy ? <Loader2 size={11} className="spin" /> : <Check size={11} />}
                                >
                                  {overrideDiff ? t('auditTimeline.step.overrideConfirm') : t('auditTimeline.step.acceptConfirm')}
                                </Button>
                                <Button size="sm" onClick={() => { setAccepting(null); setAcceptError(null); setOverrideDiff(null); }}>
                                  {t('auditTimeline.step.acceptCancel')}
                                </Button>
                              </span>
                            </span>
                          )}
                        </span>
                        <span className={`audit-tl-tag is-${r.status}`}>{t(`auditTimeline.status.${r.status}`)}</span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            );
          })}
          {runId === null && !auditActive && recorded.length > 0 && (
            <div className="audit-tl-recorded" data-testid="audit-timeline-recorded">
              <p className="audit-tl-muted">{t('auditTimeline.recorded.intro')}</p>
              <ul>
                {[...recorded].reverse().map((entry, i) => (
                  <li key={`${entry.date}-${i}`} data-testid="audit-timeline-recorded-entry">
                    <time className="audit-tl-mono" dateTime={entry.date}>{entry.date}</time>
                    <span>{t(`auditTimeline.recorded.provenance.${entry.provenance}`)}</span>
                    <span className="audit-tl-muted">
                      {entry.kronn_version === 'legacy'
                        ? t('auditTimeline.recorded.legacyVersion')
                        : t('auditTimeline.recorded.version', entry.kronn_version)}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </Line>

        <Line
          status={lineValidated ? 'done' : validationRunning ? 'running' : validationDue ? 'pending' : 'blocked'}
          rank={3}
          title={t('auditTimeline.validation.title')}
          text={t(lineValidated ? 'auditTimeline.validated.desc'
            : validationRunning ? 'auditTimeline.validation.runningDesc' : 'auditTimeline.validation.desc')}
          tag={lineValidated ? undefined : validationRunning ? t('auditTimeline.status.running')
            : validationDue ? t('auditTimeline.status.todo') : t('auditTimeline.status.next')}
        >
          {audited && !validated && !repoLeads && tdTotal > 0 && !nextValidation && (
            <p className="audit-tl-muted" data-testid="audit-timeline-td-count">{tp('auditTimeline.validation.tdCount', tdTotal)}</p>
          )}
          {repoRun?.newer_than_local && !auditActive && (
            <div className="audit-tl-validation-actions" data-testid="audit-timeline-repo-run">
              <p className="audit-tl-muted" data-testid="audit-timeline-repo-run-summary">
                {t(
                  'auditTimeline.repo.summary',
                  repoRun.started_by,
                  new Date(repoRun.started_at).toLocaleDateString(locale),
                  stepRanges(repoRun.done_steps) || t('auditTimeline.repo.none'),
                  stepRanges(repoRun.resume_steps) || t('auditTimeline.repo.none'),
                  stepRanges(repoRun.recheck_steps) || t('auditTimeline.repo.none'),
                )}
              </p>
              <p className="audit-tl-muted" data-testid="audit-timeline-repo-run-td">
                {t('auditTimeline.repo.td', tp('auditTimeline.repo.td.n0', repoRun.td_total), tp('auditTimeline.repo.td.n1', repoRun.td_settled))}
              </p>
              {!repoRun.committed && (
                <p className="audit-tl-muted" data-testid="audit-timeline-repo-run-uncommitted">{t('auditTimeline.repo.uncommitted')}</p>
              )}
              {repoRun.resumable && resumable?.id === repoRun.run_id && (
                <p className="audit-tl-muted" data-testid="audit-timeline-repo-run-resumable">{t('auditTimeline.repo.resumable')}</p>
              )}
              {!repoCanValidate && validationBlock && repoRun.status === 'Completed' && !repoRun.validated_at && (
                <p className="audit-tl-muted" data-testid="audit-timeline-repo-run-block">
                  {t(`auditTimeline.validation.block.${validationBlock}`, unresolvedUnknowns.join(', '))}
                </p>
              )}
            </div>
          )}
          {!validated && runPending ? (
            <p className="audit-tl-muted" data-testid="audit-timeline-validation-blocked">{t('auditTimeline.validation.afterRun')}</p>
          ) : auditStatus === 'Audited' && completedLocalRun && currentValidation?.finished ? (
            // The finished discussion is auto-archived: validate from here, never start a new one.
            <div className="audit-tl-validation-actions" data-testid="audit-timeline-validation-finished">
              <p className="audit-tl-muted">{t('auditTimeline.validation.finished')}</p>
              {currentValidation.started_by && (
                <p className="audit-tl-muted" data-testid="audit-timeline-validation-started-by">
                  {t('auditTimeline.validation.startedBy', currentValidation.started_by)}
                </p>
              )}
              {validationBlock && (
                // The server would refuse: the reason, not a button that fails.
                <p className="audit-tl-muted" data-testid="audit-timeline-validation-block">
                  {t(`auditTimeline.validation.block.${validationBlock}`, unresolvedUnknowns.join(', '))}
                </p>
              )}
              <Button
                size="sm"
                onClick={() => props.onOpenValidation(currentValidation.discussion_id)} icon={<FileText size={12} />}
              >
                {t('auditTimeline.validation.viewDiscussion')}
              </Button>
            </div>
          ) : auditStatus === 'Audited' && stepsLoaded && !loadFailed && !completedLocalRun && !runPending && !repoLeads ? (
            <p className="audit-tl-muted" data-testid="audit-timeline-validation-unavailable">
              {/* A peer or clone that never ran the audit is read-only: say it. */}
              {validationBlock === 'no_local_run'
                ? t('auditTimeline.validation.block.no_local_run')
                : t('auditTimeline.validation.noCompletedRun')}
            </p>
          ) : auditStatus === 'Audited' && completedLocalRun && currentValidation === null && !repoLeads ? (
            <p className="audit-tl-muted" data-testid="audit-timeline-validation-unlinked">
              {/* The server names a linked discussion that is gone or belongs elsewhere. */}
              {validationBlock === 'discussion_missing' || validationBlock === 'foreign_discussion'
                ? t(`auditTimeline.validation.block.${validationBlock}`)
                : t('auditTimeline.validation.unlinked')}
            </p>
          ) : null}
          {validated && lineValidated && (validatedBy || recordedStartedBy) && (
            <p className="audit-tl-muted" data-testid="audit-timeline-validated-by">
              {[
                recordedStartedBy ? t('auditTimeline.validation.startedBy', recordedStartedBy) : null,
                validatedBy
                  ? t('auditTimeline.validation.validatedBy', validatedBy, recordedValidatedAt ?? '')
                  : null,
              ].filter(Boolean).join(' · ')}
            </p>
          )}
          {validated && lineValidated && !auditActive && outsideKronn.length > 0 && (
            <div className="audit-tl-note" role="status" data-testid="audit-timeline-outside-kronn">
              {versionBroken.length > 0 ? (
                <p>⚠ {tp('auditTimeline.validated.outside.broken', versionBroken.length)}</p>
              ) : (
                <>
                  <p>⚠ {recordedValidatedAt
                    ? t('auditTimeline.validated.outside.banner', recordedValidatedAt)
                    : t('auditTimeline.validated.outside.bannerNoDate')}</p>
                  <p className="audit-tl-muted">{t('auditTimeline.validated.outside.hint')}</p>
                </>
              )}
              <div className="audit-tl-validation-actions">
                {versionBroken.length > 0 && props.onVerifyDocs ? (
                  <>
                    <Button
                      size="sm"
                      data-testid="audit-timeline-fix-broken"
                      onClick={props.onVerifyDocs}
                    >
                      {t('docState.action.fixBroken')}
                    </Button>
                    {/* A fix made by hand in the repository: run the free check again. */}
                    <button
                      type="button"
                      className="td-link-btn"
                      data-testid="audit-timeline-recheck-version"
                      disabled={versionBusy}
                      onClick={() => void validateVersion()}
                    >
                      {versionBusy ? <Loader2 size={12} className="spin" /> : <RotateCcw size={12} />} {t('auditTimeline.validated.outside.recheck')}
                    </button>
                  </>
                ) : (
                  <Button
                    size="sm"
                    data-testid="audit-timeline-validate-version"
                    disabled={versionBusy}
                    onClick={() => void validateVersion()} icon={versionBusy ? <Loader2 size={12} className="spin" /> : <ShieldCheck size={12} />}
                  >
                    {t('auditTimeline.validated.outside.validate')}
                  </Button>
                )}
                {outsideComparable && props.onReviewDocs && (
                  <Button
                    size="sm"
                    variant="ghost"
                    data-testid="audit-timeline-review-docs"
                    onClick={props.onReviewDocs} icon={<FileText size={12} />}
                  >
                    {t('auditTimeline.validated.outside.review')}
                  </Button>
                )}
              </div>
              {versionBroken.length > 0 ? (
                <details data-testid="audit-timeline-outside-broken">
                  <summary>{tp('auditTimeline.validated.outside.brokenList', versionBroken.length)}</summary>
                  <ul>
                    {versionBroken.map(b => (
                      <li key={`${b.doc}:${b.citation.cite}`}>
                        <code>{b.doc}</code> — <code>{b.citation.cite}</code> ({t(`audit.revalidate.state.${b.citation.state}`)})
                      </li>
                    ))}
                  </ul>
                </details>
              ) : (
                <details data-testid="audit-timeline-outside-docs">
                  <summary>{tp('auditTimeline.validated.outside.docs', outsideKronn.length)}</summary>
                  <ul>
                    {outsideKronn.map(doc => <li key={doc}><code>{doc}</code></li>)}
                  </ul>
                </details>
              )}
            </div>
          )}
          {lineValidated && props.techDebtEntry}
        </Line>
      </ol>

      <Dialog
        open={confirmRelaunch}
        onClose={() => setConfirmRelaunch(false)}
        title={t('auditTimeline.confirmRelaunch.title')}
        size="sm"
        data-testid="audit-timeline-relaunch-confirm"
        footer={(
          <>
            <Button variant="ghost" onClick={() => setConfirmRelaunch(false)}>{t('auditTimeline.step.acceptCancel')}</Button>
            {runPending && (
              <Button
                onClick={() => { setConfirmRelaunch(false); setStepsOpen(true); setOpenGroups({}); }}
                data-testid="audit-timeline-relaunch-confirm-review"
              >
                {t('auditTimeline.confirmRelaunch.review')}
              </Button>
            )}
            <Button
              variant={runPending ? 'neutral' : 'primary'}
              onClick={() => { setConfirmRelaunch(false); props.onRelaunchFull?.(); }}
              data-testid="audit-timeline-relaunch-confirm-full"
            >
              {t(runPending ? 'auditTimeline.confirmRelaunch.full' : 'auditTimeline.relaunchFull')}
            </Button>
            {runPending && (
              <Button
                variant="primary"
                icon={<RotateCcw />}
                onClick={() => { setConfirmRelaunch(false); props.onLaunch(); }}
                data-testid="audit-timeline-relaunch-confirm-resume"
              >
                {launchLabel}
              </Button>
            )}
          </>
        )}
      >
        <p className="audit-tl-text">
          {runPending ? tp('auditTimeline.confirmRelaunch.body', failed.length) : tp('auditTimeline.confirmRelaunch.audited', total)}
        </p>
      </Dialog>
    </div>
  );
}

const STEP_DESCRIPTIONS = new Set([
  'AGENTS', 'glossary', 'repo-map', 'coding-rules', 'testing-quality', 'overview', 'debug-operations',
  'inconsistencies-tech-debt', 'decisions', 'inconsistencies-security', 'inconsistencies-docker',
  'inconsistencies-performance', 'inconsistencies-accessibility', 'inconsistencies-database',
  'inconsistencies-api', 'inconsistencies-code-quality',
]);

function stepSlug(file: string): string {
  return file.split('/').pop()?.replace(/\.md$/, '') ?? '';
}

/** The slug of a step Kronn can name in words, else null. */
function knownStepSlug(file: string): string | null {
  const slug = stepSlug(file);
  return STEP_DESCRIPTIONS.has(slug) ? slug : null;
}

function stepGroup(file: string): 'core' | 'specialists' | 'consolidation' | null {
  const slug = stepSlug(file);
  if (!slug) return null;
  if (slug === 'decisions') return 'consolidation';
  if (slug.startsWith('inconsistencies-') && slug !== 'inconsistencies-tech-debt') return 'specialists';
  return 'core';
}

/** The backend warning is technical English; show its gist, keep it as title. */
function stepReason(warning: string, t: (key: string, ...args: (string | number)[]) => string): string {
  if (/placeholders remain/i.test(warning)) return t('auditTimeline.reason.unfilled');
  if (/tool rounds|round ceiling|budget reached/i.test(warning)) return t('auditTimeline.reason.rounds');
  if (/rate.?limit|quota|429/i.test(warning)) return t('auditTimeline.reason.quota');
  if (/stopped during step/i.test(warning)) return t('auditTimeline.reason.stopped');
  if (/interrupt|cancel/i.test(warning)) return t('auditTimeline.reason.interrupted');
  if (/looks truncated/i.test(warning)) return t('auditTimeline.reason.truncated');
  if (/rewrote nothing|unchanged from before/i.test(warning)) return t('auditTimeline.reason.unchanged');
  if (/no output|missing or empty/i.test(warning)) return t('auditTimeline.reason.noOutput');
  if (/broken citation|citation path|dimension coverage/i.test(warning)) return t('auditTimeline.reason.checks');
  return warning.length > 140 ? `${warning.slice(0, 140)}…` : warning;
}

/** One line of the audit: its state, what it is, the action it offers, and
 *  what it opens below. */
function Line(props: {
  status: StepStatus | 'blocked';
  rank: number;
  title: string;
  text: ReactNode;
  textTestId?: string | undefined;
  tag?: string | undefined;
  action?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <li className="audit-tl-line">
      <div className="audit-tl-line-head">
        <span className={`audit-tl-mark is-${props.status}`} aria-hidden="true">
          {props.status === 'done' ? <Check /> : props.status === 'failed' ? <X /> : props.status === 'running' ? <Loader2 className="spin" /> : props.rank}
        </span>
        <div className="audit-tl-line-main">
          <h3>{props.title}</h3>
          <p className="audit-tl-meta" data-testid={props.textTestId}>{props.text}</p>
        </div>
        {props.tag && <span className={`audit-tl-tag is-${props.status}`}>{props.tag}</span>}
        {props.action}
      </div>
      {props.children && <div className="audit-tl-line-body">{props.children}</div>}
    </li>
  );
}
