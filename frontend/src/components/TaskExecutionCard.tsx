import { useT } from '../lib/I18nContext';
import type {
  TaskExecutionDetail,
  TaskExecutionStatus,
  TaskExecutionUsage,
  WarmingRelocation,
  WarmingRelocationReason,
  WarmingRelocationStatus,
  WarmingStepKind,
} from '../types/generated';
import { allowedActions } from '../lib/orch-actions';
import { isUnlimitedRounds, roundsLimitLabel } from '../lib/reviewRounds';
import { parseBuildQueue, parseTaskWorkerQueue } from '../lib/taskWorkers';
import { formatRateLimitRestart, parseRateLimitWait } from '../lib/rateLimitWait';
import { formatWarmingStepDuration } from '../lib/warmingStepDuration';

/** Tokens the CLI never reported are unknown, not zero. Rendering a total over
 *  partly-unmeasured sessions would read as "this is what it cost". */
function cliTokens(usage: TaskExecutionUsage): { value: number | null; complete: boolean } {
  const complete = usage.cli_sessions_unmeasured === 0;
  return { value: usage.cli_billable_tokens, complete };
}

/** The i18n key naming each warming sub-step (KT-1637). */
const WARMING_STEP_LABELS: Record<WarmingStepKind, string> = {
  worktree_creation: 'orch.exec.warming.worktree_creation',
  dependency_fetch: 'orch.exec.warming.dependency_fetch',
  lane_seeds: 'orch.exec.warming.lane_seeds',
  lane_provision: 'orch.exec.warming.lane_provision',
  seed_clone: 'orch.exec.warming.seed_clone',
  output_relocation: 'orch.exec.warming.output_relocation',
  gate_wait: 'orch.exec.warming.gate_wait',
  first_build: 'orch.exec.warming.first_build',
  smoke_check: 'orch.exec.warming.smoke_check',
};

/** KT-2244 — the i18n key wording why a lane's outputs were not relocated. */
const RELOCATION_REASONS: Record<WarmingRelocationReason | 'unknown', string> = {
  build_running: 'orch.exec.warming.relocationReason.build_running',
  unreadable: 'orch.exec.warming.relocationReason.unreadable',
  outside_layout: 'orch.exec.warming.relocationReason.outside_layout',
  given_up: 'orch.exec.warming.relocationReason.given_up',
  cancelled: 'orch.exec.warming.relocationReason.cancelled',
  out_of_space: 'orch.exec.warming.relocationReason.out_of_space',
  over_budget: 'orch.exec.warming.relocationReason.over_budget',
  relocation_failed: 'orch.exec.warming.relocationReason.relocation_failed',
  unknown: 'orch.exec.warming.relocationReason.unknown',
};

const STATUS_LABELS: Record<TaskExecutionStatus, (t: ReturnType<typeof useT>['t']) => string> = {
  Pending: t => t('orch.exec.status.pending'),
  Provisioning: t => t('orch.exec.status.provisioning'),
  Blocked: t => t('planning.status.blocked'),
  Working: t => t('planning.status.in_progress'),
  AwaitingReview: t => t('orch.exec.status.awaitingReview'),
  Approved: t => t('orch.exec.status.approved'),
  ChangesRequested: t => t('orch.exec.status.changesRequested'),
  Integrating: t => t('orch.exec.status.integrating'),
  Validating: t => t('orch.exec.status.validating'),
  Applying: t => t('orch.exec.status.applying'),
  Escalated: t => t('orch.exec.status.escalated'),
  Interrupted: t => t('orch.exec.status.interrupted'),
  Done: t => t('planning.status.done'),
  Failed: t => t('planning.failed'),
  Cancelled: t => t('orch.exec.status.cancelled'),
};

interface Props {
  detail: TaskExecutionDetail | null;
  onOpen?: (subDiscussionId: string) => void;
  onStop?: () => void;
  onReassign?: () => void;
  onExtendRounds?: () => void;
  onApprove?: () => void;
  onRequestChanges?: () => void;
}

export function TaskExecutionCard({
  detail,
  onOpen,
  onStop,
  onReassign,
  onExtendRounds,
  onApprove,
  onRequestChanges,
}: Props) {
  const { t, tp, locale } = useT();
  if (!detail) return null;

  const { lineage, target_branch, definition_of_done, attempts, validation_runs, usage, recovery } = detail;
  const exec = lineage.execution;
  const merge = exec.status === 'AwaitingReview' ? detail.review_merge : undefined;
  const subDiscussionId = lineage.sub_discussion_id;
  const actions = allowedActions(exec.status, exec.interrupted_from_status);
  const cli = cliTokens(usage);
  const failing = validation_runs.filter(run => run.exit_code !== 0);
  // KT-894 — the in-app total is not one unit across agents (Codex counts its
  // cache reads in it, Claude Code does not), so with a complete split the three
  // parts are shown instead; a partial split is flagged, never passed off as it.
  // KT-1637 — where the time before the worker's dispatch went. A detail that
  // predates the field carries none, so it is read defensively.
  const warmingSteps = detail.progress?.warming_steps ?? [];
  const warmingTotal = detail.progress?.warming_total_ms ?? null;
  const warmingMeasured = warmingSteps.reduce((sum, step) => sum + step.duration_ms, 0);
  // KT-2244 — what a warm-up's check of the lane's build outputs came to,
  // worded per status, with why in the reader's language (the backend's
  // English note stays a tooltip). Punctuation is the locale's own.
  const relocationDetail = (relocation: WarmingRelocation): string => {
    const reason = t(RELOCATION_REASONS[relocation.reason ?? 'unknown']);
    const byStatus: Record<WarmingRelocationStatus, () => string> = {
      relocated: () => t(
        'orch.exec.warming.relocation.join',
        tp('orch.exec.warming.relocatedFiles', relocation.files),
        tp('orch.exec.warming.droppedUnits', relocation.dropped_units),
      ),
      nothing_to_do: () => t('orch.exec.warming.nothingRelocated'),
      not_checked: () => t('orch.exec.warming.relocationNotChecked', reason),
      left_as_is: () => t('orch.exec.warming.relocationLeftAsIs', reason),
      removed: () => t('orch.exec.warming.relocationRemoved', reason),
      invalidated: () => t('orch.exec.warming.relocationInvalidated', reason),
    };
    return byStatus[relocation.status]();
  };
  const split = usage.in_app_breakdown;
  const splitCoversAll = split !== null && split.messages >= usage.in_app_messages;
  // KT-1632 — a launch held by the cap on local task workers says why and where
  // it stands, instead of looking like a worker that never starts.
  const waitReason = detail.progress?.phase === 'queued' ? detail.progress.reason : null;
  const queue = parseTaskWorkerQueue(waitReason);
  const buildWait = parseBuildQueue(waitReason);
  // KT-2117 — a worker waiting on its own agent for the reset its provider announced.
  const rateLimitWait = parseRateLimitWait(waitReason);
  // KT-1727 — where the build time went, to compare one lot with the next.
  const buildTiming = detail.build_timing;
  const latestBuild = buildTiming?.latest_validations;
  const buildParts = [
    buildTiming?.gate_wait_ms != null
      && t('orch.exec.buildTiming.gateWait', formatWarmingStepDuration(buildTiming.gate_wait_ms)),
    buildTiming?.first_test_result_ms != null
      && t('orch.exec.buildTiming.firstTest', formatWarmingStepDuration(buildTiming.first_test_result_ms)),
    latestBuild?.build_ms != null
      && t('orch.exec.buildTiming.validationBuild', formatWarmingStepDuration(latestBuild.build_ms)),
    latestBuild?.test_ms != null
      && t('orch.exec.buildTiming.validationTests', formatWarmingStepDuration(latestBuild.test_ms)),
    // What cargo printed, not why: a check or a new dependency counts too.
    latestBuild && tp('orch.exec.buildTiming.dependencies', latestBuild.dependencies_compiled),
  ].filter((part): part is string => typeof part === 'string');

  return (
    <section className="orch-exec" data-testid="orch-exec-card">
      <header className="orch-exec-head">
        <span className="orch-exec-status" data-testid="orch-exec-status">
          {Object.hasOwn(STATUS_LABELS, exec.status) ? STATUS_LABELS[exec.status](t) : t('orch.exec.status.unknown')}
        </span>
        <span className="orch-exec-task">{lineage.task_reference} — {lineage.task_title}</span>
      </header>

      <dl className="orch-exec-facts">
        <dt>{t('orch.exec.worker')}</dt>
        <dd data-testid="orch-exec-worker">{exec.worker_agent_type ?? '—'}</dd>

        <dt>{t('orch.exec.model')}</dt>
        <dd data-testid="orch-exec-model">{exec.worker_model ?? '—'}</dd>

        <dt>{t('orch.exec.branch')}</dt>
        <dd data-testid="orch-exec-branch">{exec.child_branch ?? '—'}</dd>

        <dt>{t('orch.exec.target')}</dt>
        <dd data-testid="orch-exec-target">
          {target_branch ?? '—'}{merge?.target_sha && `@${merge.target_sha.slice(0, 10)}`}
          {merge && (
            <span
              className={merge.state === 'clean' ? undefined : 'orch-exec-partial'}
              data-testid="orch-exec-merge"
            >
              {merge.state === 'clean' && <> · {t('orch.exec.mergeClean')}</>}
              {merge.state === 'citations' && t('orch.exec.mergeCitations')}
              {merge.state === 'unavailable' && t('orch.exec.mergeUnavailable')}
              {merge.state === 'conflicts' && (
                <>{t('orch.exec.mergeConflicts')} · {merge.conflicts.join(', ')}</>
              )}
            </span>
          )}
        </dd>

        <dt>{t('orch.exec.integrated')}</dt>
        <dd data-testid="orch-exec-integrated">{exec.integrated_sha ?? '—'}</dd>

        <dt>{t('orch.exec.candidate')}</dt>
        <dd data-testid="orch-exec-candidate">{exec.candidate_merge_sha ?? exec.candidate_target_sha ?? '—'}</dd>

        <dt>{t('orch.exec.worktree')}</dt>
        <dd data-testid="orch-exec-worktree">{lineage.workspace_canonical_path ?? '—'}</dd>

        <dt>{t('orch.exec.duration')}</dt>
        <dd data-testid="orch-exec-duration">{Math.round(usage.duration_ms / 1000)}s</dd>

        <dt>{t('orch.exec.tokens')}</dt>
        <dd data-testid="orch-exec-tokens">
          {cli.value === null ? '—' : cli.value.toLocaleString(locale)}
          {!cli.complete && (
            // Say it rather than average it away: a total drawn from sessions
            // that never reported is not the cost, it is a lower bound.
            <span className="orch-exec-partial" data-testid="orch-exec-tokens-partial">
              {tp('orch.exec.partial', usage.cli_sessions_unmeasured, usage.cli_sessions)}
            </span>
          )}
        </dd>

        {usage.in_app_messages > 0 && (
          <>
            <dt>{t('orch.exec.inAppTokens')}</dt>
            <dd data-testid="orch-exec-in-app-tokens">
              {split && splitCoversAll
                ? t(
                    'orch.exec.inAppSplit',
                    split.input_tokens.toLocaleString(locale),
                    split.cache_read_tokens.toLocaleString(locale),
                    split.output_tokens.toLocaleString(locale),
                  )
                : usage.in_app_tokens.toLocaleString(locale)}
              {split && !splitCoversAll && (
                <span className="orch-exec-partial" data-testid="orch-exec-in-app-split-partial">
                  {tp('orch.exec.inAppSplitPartial', usage.in_app_messages, split.messages)}
                </span>
              )}
            </dd>
          </>
        )}

        <dt>{t('orch.exec.cost')}</dt>
        <dd data-testid="orch-exec-cost">
          {usage.in_app_cost_usd === null ? '—' : `$${usage.in_app_cost_usd.toFixed(4)}`}
          {usage.in_app_cost_is_partial && (
            <span className="orch-exec-partial">{t('orch.exec.costPartial')}</span>
          )}
          {/* An unpriced reply says why, instead of a bare dash: a total with
              no counters, or a served model with no confirmed rate. */}
          {usage.in_app_cost_unknown_reasons.length > 0 && (
            <span className="orch-exec-partial" data-testid="orch-exec-cost-unknown">
              {t('orch.exec.costUnknownWhy', usage.in_app_cost_unknown_reasons.join('; '))}
            </span>
          )}
        </dd>

        <dt>{t('orch.exec.rounds')}</dt>
        <dd data-testid="orch-exec-rounds">
          {exec.review_rounds === undefined
            ? attempts.length
            : `${exec.review_rounds} / ${roundsLimitLabel(exec.max_review_rounds)}`}
          {isUnlimitedRounds(exec.max_review_rounds) && (
            <span className="orch-exec-partial"> {t('orch.exec.roundsUnlimited')}</span>
          )}
        </dd>
      </dl>

      {(warmingSteps.length > 0 || warmingTotal !== null) && (
        <div className="orch-exec-warming" data-testid="orch-exec-warming">
          <h4>{t('orch.exec.warming')}</h4>
          <ul>
            {warmingSteps.map(step => (
              <li key={step.step} data-testid={`orch-exec-warming-${step.step}`}>
                {t(WARMING_STEP_LABELS[step.step])}: {formatWarmingStepDuration(step.duration_ms)}
                {/* KT-2244 — what the check of the lane's build outputs came
                    to. A check that found nothing keeps its row: its time is
                    warm-up time, and the steps must still add up. The
                    locale's string carries the space before its bracket. */}
                {step.relocation && (
                  <span
                    data-testid={`orch-exec-warming-${step.step}-detail`}
                    data-status={step.relocation.status}
                    title={step.relocation.note ?? undefined}
                  >
                    {t('orch.exec.warming.relocation.detail', relocationDetail(step.relocation))}
                  </span>
                )}
              </li>
            ))}
          </ul>
          {warmingTotal !== null && (
            <p data-testid="orch-exec-warming-total">
              {t('orch.exec.warming.total', formatWarmingStepDuration(warmingTotal))}
              {warmingTotal > warmingMeasured && (
                <span className="orch-exec-partial" data-testid="orch-exec-warming-unmeasured">
                  {t('orch.exec.warming.unmeasured', formatWarmingStepDuration(warmingTotal - warmingMeasured))}
                </span>
              )}
              {/* The total is wall-clock, the steps are monotonic: when they
                  disagree, say so instead of hiding the gap. */}
              {warmingMeasured > warmingTotal && (
                <span className="orch-exec-partial" data-testid="orch-exec-warming-disagree">
                  {t('orch.exec.warming.disagree', formatWarmingStepDuration(warmingMeasured))}
                </span>
              )}
            </p>
          )}
        </div>
      )}

      {buildParts.length > 0 && (
        <p className="orch-exec-build-timing" data-testid="orch-exec-build-timing">
          {t('orch.exec.buildTiming', buildParts.join(' · '))}
        </p>
      )}

      {failing.length > 0 && (
        <ul className="orch-exec-failing" data-testid="orch-exec-failing">
          {failing.map(run => (
            <li key={run.id}>{run.command}</li>
          ))}
        </ul>
      )}

      {queue && (
        <p className="orch-exec-queued" data-testid="orch-exec-queued">
          {t('orch.exec.queued', queue.running, queue.cap)}
          {detail.progress.queue_position != null && (
            <> {t('orch.exec.queuedPosition', detail.progress.queue_position)}</>
          )}
        </p>
      )}

      {buildWait && (
        <p className="orch-exec-queued" data-testid="orch-exec-build-wait">
          {buildWait === 'admission'
            ? t('orch.exec.buildAdmission')
            : t('orch.exec.buildWait', buildWait.running, buildWait.cap, buildWait.position)}
        </p>
      )}

      {rateLimitWait && (
        <p className="orch-exec-queued" data-testid="orch-exec-rate-limit-wait">
          {t(
            'orch.exec.rateLimitWait',
            // The viewer's own time zone and locale, as the Agents pill shows it.
            rateLimitWait.at ? formatRateLimitRestart(rateLimitWait.at, locale) : rateLimitWait.restart,
          )}
        </p>
      )}

      {recovery?.pending && (
        <p className="orch-exec-recovery" data-testid="orch-exec-recovery">
          {recovery.recovery_reason}
        </p>
      )}

      <ul className="orch-exec-dod" data-testid="orch-exec-dod">
        {definition_of_done.map(item => (
          <li key={item.id} data-met={item.completed}>
            {item.completed ? '✓' : '○'} {item.sentence}
          </li>
        ))}
      </ul>

      <div className="orch-exec-actions">
        {subDiscussionId && onOpen && (
          <button type="button" data-testid="orch-exec-open" onClick={() => onOpen(subDiscussionId)}>
            {t('orch.exec.open')}
          </button>
        )}
        {actions.approve && onApprove && (
          <button type="button" data-testid="orch-exec-approve" onClick={onApprove}>
            {t('orch.exec.approve')}
          </button>
        )}
        {actions.requestChanges && onRequestChanges && (
          <button type="button" data-testid="orch-exec-request-changes" onClick={onRequestChanges}>
            {t('orch.exec.requestChanges')}
          </button>
        )}
        {actions.stop && onStop && (
          <button type="button" data-testid="orch-exec-stop" onClick={onStop}>
            {t('orch.exec.stop')}
          </button>
        )}
        {actions.extendRounds && onExtendRounds && !isUnlimitedRounds(exec.max_review_rounds) && (
          <button type="button" data-testid="orch-exec-extend" onClick={onExtendRounds}>
            {t('orch.exec.extendRounds')}
          </button>
        )}
        {actions.reassign && onReassign && (
          <button type="button" data-testid="orch-exec-reassign" onClick={onReassign}>
            {t('orch.exec.reassign')}
          </button>
        )}
      </div>
    </section>
  );
}
