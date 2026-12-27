// KT-1345 — Settings > Workers: the review-round limit every launch path starts from.
//
// A task execution gets a number of `request_changes` rounds before it escalates.
// Single-task launches made through MCP could not set it and were stuck on 3, so
// the default lives here, server-side: the campaign dialog is pre-filled with it,
// MCP launches and workflow-delegated subtasks use it, and each launch can still
// carry its own. « Unlimited » lifts the cap — stalls (no delivery, watchdog) still
// escalate and a campaign's token budget still stops it, but a worker looping on a
// review that never converges burns tokens, which the warning says.
//
// KT-1633 — the same card holds the « background priority » switch: workers, their
// validations and workflow Agent / Exec steps run at a lower CPU priority so the
// owner's applications stay responsive. On by default; saved with the same button.
// KT-1632 — the same section holds the cap on local task workers running at once
// (default 2): builds, not agent processes, load the machine, so a launch beyond
// the cap waits `Queued` and starts when a slot frees.
import { useEffect, useId, useState } from 'react';
import { AlertTriangle, Bot, Flame } from 'lucide-react';
import { config as configApi } from '../../lib/api';
import type { WorkersConfig } from '../../types/generated';
import { localizedRefusal, userError } from '../../lib/userError';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import { MAX_REVIEW_ROUNDS, MIN_REVIEW_ROUNDS } from '../../lib/reviewRounds';
import { DEFAULT_HEAVY_OUTPUT_KB, MAX_HEAVY_OUTPUT_KB, MIN_HEAVY_OUTPUT_KB } from '../../lib/heavyOutput';
import { DEFAULT_TASK_WORKERS, MAX_TASK_WORKERS, MIN_TASK_WORKERS } from '../../lib/taskWorkers';
import {
  DEFAULT_OS_JUNK_PATTERNS,
  formatOsJunkPatterns,
  osJunkListProblem,
  parseOsJunkPatterns,
} from '../../lib/osJunk';
import {
  commitFields,
  commitSettingsOf,
  isHalfIdentity,
  sameCommitSettings,
  SIGNOFF_SETTINGS,
} from '../../lib/commitSettings';
import type { SignoffSetting } from '../../types/generated';
import {
  commandOutlivesGeneration,
  DEFAULT_BASH_DEFAULT_TIMEOUT_MIN,
  DEFAULT_BASH_MAX_TIMEOUT_MIN,
  MAX_BASH_TIMEOUT_MIN,
  MIN_BASH_TIMEOUT_MIN,
} from '../../lib/workerShellTimeouts';
import {
  MAX_MANAGED_WORKTREE_ROOTS,
  parseManagedRoots,
  validManagedRoots,
} from '../../lib/managedWorktreeRoots';
import {
  DEFAULT_VALIDATION_CEILING_SECS, MAX_VALIDATION_CEILING_SECS, MIN_VALIDATION_CEILING_SECS, validCeiling,
} from '../../lib/validationCeiling';
import {
  DEFAULT_RATE_LIMIT_WAIT_MIN, MAX_RATE_LIMIT_WAIT_MIN, MIN_RATE_LIMIT_WAIT_MIN, validRateLimitWait,
} from '../../lib/rateLimitWait';
import {
  DEFAULT_CI_POLL_MIN, MAX_CI_POLL_MIN, MIN_CI_POLL_MIN, validCiPoll,
} from '../../lib/pullRequestCi';
import { LaneWarmFields } from '../LaneWarmFields';
import { Button } from '../ui/Button';
import {
  EMPTY_LANE_WARM_DRAFT, configOf, draftOf, draftProblem, sameDraft,
  type LaneWarmDraft,
} from '../../lib/laneWarm';
import '../../pages/SettingsPage.css';
import { usePlural } from './usePlural';

interface Props {
  t: (key: string, ...args: (string | number)[]) => string;
}

export function WorkersSection({ t }: Props) {
  const tp = usePlural(t);
  const [saved, setSaved] = useState<WorkersConfig | null>(null);
  const bashDefaultId = useId();
  const bashMaxId = useId();
  const [rounds, setRounds] = useState('5');
  const [unlimited, setUnlimited] = useState(false);
  const [background, setBackground] = useState(true);
  const [readsUserConfig, setReadsUserConfig] = useState(true);
  const [taskWorkers, setTaskWorkers] = useState(String(DEFAULT_TASK_WORKERS));
  const [buildSlots, setBuildSlots] = useState('');
  const [ceiling, setCeiling] = useState(String(DEFAULT_VALIDATION_CEILING_SECS));
  const [heavyKb, setHeavyKb] = useState(String(DEFAULT_HEAVY_OUTPUT_KB));
  const [bashDefault, setBashDefault] = useState(String(DEFAULT_BASH_DEFAULT_TIMEOUT_MIN));
  const [bashMax, setBashMax] = useState(String(DEFAULT_BASH_MAX_TIMEOUT_MIN));
  // KT-2117 — minutes a worker waits on its own agent for an announced rate-limit reset.
  const [rateWait, setRateWait] = useState(String(DEFAULT_RATE_LIMIT_WAIT_MIN));
  // KT-2569 — minutes between two reads of a linked pull request's CI.
  const [ciPoll, setCiPoll] = useState(String(DEFAULT_CI_POLL_MIN));
  // KT-1750 — comma-separated, an empty field meaning none.
  const [junk, setJunk] = useState(formatOsJunkPatterns(DEFAULT_OS_JUNK_PATTERNS));
  // KT-1750 — the commit identity and sign-off every project inherits.
  const [commitName, setCommitName] = useState('');
  const [commitEmail, setCommitEmail] = useState('');
  const [commitSignoff, setCommitSignoff] = useState<SignoffSetting>('auto');
  // KT-1748 — one absolute folder per line; the built-in roots are always included.
  const [managedRoots, setManagedRoots] = useState('');
  // KT-1742 — how every project's lane is warmed (a project may override it).
  const [laneWarm, setLaneWarm] = useState<LaneWarmDraft>(EMPTY_LANE_WARM_DRAFT);
  // The generation limit (Settings > Server) cuts the whole turn whatever a command is
  // allowed, so it is shown next to the per-command cap. Read-only here.
  const [generationMin, setGenerationMin] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    Promise.resolve()
      .then(() => configApi.getServerConfig())
      .then(cfg => { if (live) setGenerationMin(cfg?.agent_global_timeout_min ?? null); })
      .catch(() => { /* the limit is a hint: the form works without it */ });
    return () => { live = false; };
  }, []);

  useEffect(() => {
    let live = true;
    Promise.resolve()
      .then(() => configApi.getWorkers())
      .then(value => {
        if (!live) return;
        setSaved(value);
        setRounds(String(value.default_max_review_rounds));
        setUnlimited(value.review_rounds_unlimited);
        // A server that predates the switch leaves it on, as the server's own default does.
        setBackground(value.background_priority !== false);
        setReadsUserConfig(value.agents_read_user_config !== false);
        setTaskWorkers(String(value.max_concurrent_task_workers));
        setBuildSlots(String(value.max_concurrent_builds ?? ''));
        setCeiling(String(value.validation_max_timeout_secs ?? DEFAULT_VALIDATION_CEILING_SECS));
        setHeavyKb(String(value.heavy_output_kb ?? DEFAULT_HEAVY_OUTPUT_KB));
        setBashDefault(String(value.bash_default_timeout_min ?? DEFAULT_BASH_DEFAULT_TIMEOUT_MIN));
        setBashMax(String(value.bash_max_timeout_min ?? DEFAULT_BASH_MAX_TIMEOUT_MIN));
        setRateWait(String(value.rate_limit_wait_max_min ?? DEFAULT_RATE_LIMIT_WAIT_MIN));
        setCiPoll(String(value.pull_request_ci_poll_min ?? DEFAULT_CI_POLL_MIN));
        setJunk(formatOsJunkPatterns(value.os_junk_patterns ?? DEFAULT_OS_JUNK_PATTERNS));
        const fields = commitFields(value.commit);
        setCommitName(fields.name);
        setCommitEmail(fields.email);
        setCommitSignoff(fields.signoff);
        setManagedRoots((value.managed_worktree_roots ?? []).join('\n'));
        setLaneWarm(draftOf(value.lane_warm));
      })
      .catch(cause => { if (live) setError(userError(cause)); });
    return () => { live = false; };
  }, []);

  const count = Number(rounds);
  const validCount = Number.isInteger(count) && count >= MIN_REVIEW_ROUNDS && count <= MAX_REVIEW_ROUNDS;
  const workerCap = Number(taskWorkers);
  const buildCap = buildSlots === '' ? undefined : Number(buildSlots);
  const validBuildCap = buildCap === undefined || (Number.isInteger(buildCap) && buildCap > 0 && buildCap <= 0xffff_ffff);
  const validWorkerCap = Number.isInteger(workerCap)
    && workerCap >= MIN_TASK_WORKERS && workerCap <= MAX_TASK_WORKERS;
  // Unlimited keeps the integer for when the box is unticked again, so an
  // unparseable field only blocks the save while it would actually be used.
  const heavy = Number(heavyKb);
  const validHeavy = Number.isInteger(heavy) && heavy >= MIN_HEAVY_OUTPUT_KB && heavy <= MAX_HEAVY_OUTPUT_KB;
  const bashDefaultMin = Number(bashDefault);
  const bashMaxMin = Number(bashMax);
  const validBashMax = Number.isInteger(bashMaxMin)
    && bashMaxMin >= MIN_BASH_TIMEOUT_MIN && bashMaxMin <= MAX_BASH_TIMEOUT_MIN;
  const validBashDefault = Number.isInteger(bashDefaultMin)
    && bashDefaultMin >= MIN_BASH_TIMEOUT_MIN && validBashMax && bashDefaultMin <= bashMaxMin;
  const validBash = validBashMax && validBashDefault;
  const rateWaitMin = Number(rateWait);
  const validRateWait = rateWait.trim() !== '' && validRateLimitWait(rateWaitMin);
  const validCiMinutes = validCiPoll(ciPoll);
  const junkList = parseOsJunkPatterns(junk);
  const junkProblem = osJunkListProblem(junkList);
  const validJunk = junkProblem === null;
  const commitFieldsNow = { name: commitName, email: commitEmail, signoff: commitSignoff };
  const halfCommit = isHalfIdentity(commitName, commitEmail);
  const validLaneWarm = draftProblem(laneWarm) === null;
  const rootList = parseManagedRoots(managedRoots);
  const validRoots = validManagedRoots(rootList);
  const savedRoots = saved?.managed_worktree_roots ?? [];
  const rootsUnchanged = rootList.length === savedRoots.length
    && rootList.every((root, index) => root === savedRoots[index]);
  const validGlobalCeiling = validCeiling(ceiling);
  const valid = (unlimited || validCount) && validWorkerCap && validBuildCap && validGlobalCeiling && validHeavy && validBash && validRateWait && validCiMinutes && validJunk
    && !halfCommit && validRoots && validLaneWarm;
  const roundsUnchanged = saved !== null
    && unlimited === saved.review_rounds_unlimited
    && background === (saved.background_priority !== false)
    && readsUserConfig === (saved.agents_read_user_config !== false)
    && (unlimited || count === saved.default_max_review_rounds);
  const unchanged = roundsUnchanged
    && rootsUnchanged
    && saved !== null && workerCap === saved.max_concurrent_task_workers
    && buildCap === saved.max_concurrent_builds
    && Number(ceiling) === (saved.validation_max_timeout_secs ?? DEFAULT_VALIDATION_CEILING_SECS)
    && heavy === (saved.heavy_output_kb ?? DEFAULT_HEAVY_OUTPUT_KB)
    && bashDefaultMin === (saved.bash_default_timeout_min ?? DEFAULT_BASH_DEFAULT_TIMEOUT_MIN)
    && bashMaxMin === (saved.bash_max_timeout_min ?? DEFAULT_BASH_MAX_TIMEOUT_MIN)
    && rateWaitMin === (saved.rate_limit_wait_max_min ?? DEFAULT_RATE_LIMIT_WAIT_MIN)
    && Number(ciPoll) === (saved.pull_request_ci_poll_min ?? DEFAULT_CI_POLL_MIN)
    && formatOsJunkPatterns(junkList)
      === formatOsJunkPatterns(saved.os_junk_patterns ?? DEFAULT_OS_JUNK_PATTERNS)
    && sameCommitSettings(commitFieldsNow, saved.commit)
    && sameDraft(laneWarm, draftOf(saved.lane_warm));

  const save = useAsyncGuard(async () => {
    if (!saved || !valid) return;
    setError(null);
    try {
      const commit = commitSettingsOf(commitFieldsNow);
      const next = await configApi.saveWorkers({
        default_max_review_rounds: validCount ? count : saved.default_max_review_rounds,
        review_rounds_unlimited: unlimited,
        background_priority: background,
        agents_read_user_config: readsUserConfig,
        max_concurrent_task_workers: workerCap,
        ...(buildCap === undefined ? {} : { max_concurrent_builds: buildCap }),
        validation_max_timeout_secs: Number(ceiling),
        heavy_output_kb: heavy,
        bash_default_timeout_min: bashDefaultMin,
        bash_max_timeout_min: bashMaxMin,
        rate_limit_wait_max_min: rateWaitMin,
        pull_request_ci_poll_min: Number(ciPoll),
        os_junk_patterns: junkList,
        // Nothing set is no key at all, as the backend stores it.
        ...(commit === undefined ? {} : { commit }),
        managed_worktree_roots: rootList,
        // Validation executables are a project's own setting (KT-1751): the global
        // entry never carries them, so a stale one is dropped, not refused.
        lane_warm: configOf({ ...laneWarm, executablesText: '', validationCeiling: '' }, saved.lane_warm),
      });
      setSaved(next);
      setRounds(String(next.default_max_review_rounds));
      setUnlimited(next.review_rounds_unlimited);
      setBackground(next.background_priority !== false);
      setReadsUserConfig(next.agents_read_user_config !== false);
      setTaskWorkers(String(next.max_concurrent_task_workers));
      setBuildSlots(String(next.max_concurrent_builds ?? ''));
      setCeiling(String(next.validation_max_timeout_secs ?? DEFAULT_VALIDATION_CEILING_SECS));
      setHeavyKb(String(next.heavy_output_kb ?? DEFAULT_HEAVY_OUTPUT_KB));
      setBashDefault(String(next.bash_default_timeout_min ?? DEFAULT_BASH_DEFAULT_TIMEOUT_MIN));
      setBashMax(String(next.bash_max_timeout_min ?? DEFAULT_BASH_MAX_TIMEOUT_MIN));
      setRateWait(String(next.rate_limit_wait_max_min ?? DEFAULT_RATE_LIMIT_WAIT_MIN));
      setCiPoll(String(next.pull_request_ci_poll_min ?? DEFAULT_CI_POLL_MIN));
      setJunk(formatOsJunkPatterns(next.os_junk_patterns ?? DEFAULT_OS_JUNK_PATTERNS));
      const fields = commitFields(next.commit);
      setCommitName(fields.name);
      setCommitEmail(fields.email);
      setCommitSignoff(fields.signoff);
      setManagedRoots((next.managed_worktree_roots ?? []).join('\n'));
      setLaneWarm(draftOf(next.lane_warm));
    } catch (cause) {
      setError(localizedRefusal(cause, t));
    }
  });

  const current = saved === null
    ? '…'
    : saved.review_rounds_unlimited
      ? t('config.workers.currentUnlimited')
      : tp('config.workers.currentRounds', saved.default_max_review_rounds);

  return (
    <div id="settings-workers" className="set-card" data-testid="workers-section">
      <div className="set-section">
        <div className="flex-row gap-4 set-section-header-lg">
          <Bot size={14} className="text-accent" />
          <span className="font-semibold text-lg">{t('config.workers.title')}</span>
        </div>
        <p className="set-hint">{t('config.workers.hint')}</p>

        <div className="flex-row gap-4 mb-3">
          <span className="label">{t('config.workers.reviewRounds')}</span>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }} data-testid="workers-current">
            {current}
          </span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-applies">{t('config.workers.appliesTo')}</p>

        <div className="flex-row gap-3">
          <input
            type="number"
            className="set-input set-input-sm"
            min={MIN_REVIEW_ROUNDS}
            max={MAX_REVIEW_ROUNDS}
            aria-label={t('config.workers.reviewRounds')}
            value={rounds}
            disabled={saved === null || unlimited}
            onChange={event => setRounds(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-rounds-input"
          />
          <label className="flex-row gap-3">
            <input
              type="checkbox"
              checked={unlimited}
              disabled={saved === null}
              onChange={event => setUnlimited(event.target.checked)}
              data-testid="workers-unlimited"
            />
            <span className="text-sm">{t('config.workers.unlimited')}</span>
          </label>
          {/* KT-1925 — the section's one solid action: it saves every worker setting. */}
          <Button
            variant="primary"
            size="sm"
            disabled={saved === null || !valid || unchanged}
            onClick={() => void save()}
            data-testid="workers-save"
          >
            {t('common.save')}
          </Button>
        </div>
        {!unlimited && !validCount && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-invalid">
            {t('config.workers.invalid', MIN_REVIEW_ROUNDS, MAX_REVIEW_ROUNDS)}
          </p>
        )}
        {unlimited && (
          <div className="set-expose-warn" role="alert" data-testid="workers-unlimited-warning">
            <AlertTriangle size={13} />
            <span>{t('config.workers.unlimitedWarning')}</span>
          </div>
        )}
        <div className="flex-row gap-4 mt-4">
          <label className="flex-row gap-3">
            <input
              type="checkbox"
              checked={background}
              disabled={saved === null}
              onChange={event => setBackground(event.target.checked)}
              data-testid="workers-background-priority"
            />
            <span className="text-sm">{t('config.workers.backgroundPriority')}</span>
          </label>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-background-hint">
          {t('config.workers.backgroundPriorityHint')}
        </p>

        <div className="flex-row gap-4 mt-4">
          <label className="flex-row gap-3">
            <input
              type="checkbox"
              checked={readsUserConfig}
              disabled={saved === null}
              onChange={event => setReadsUserConfig(event.target.checked)}
              data-testid="workers-user-config"
            />
            <span className="text-sm">{t('config.workers.userConfig')}</span>
          </label>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-user-config-hint">
          {t('config.workers.userConfigHint')}
        </p>

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.maxConcurrent')}</span>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }} data-testid="workers-cap-current">
            {saved === null ? '…' : t('config.workers.maxConcurrentCurrent', saved.max_concurrent_task_workers)}
          </span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-cap-hint">{t('config.workers.maxConcurrentHint')}</p>
        <div className="flex-row gap-3">
          <input
            type="number"
            className="set-input set-input-sm"
            min={MIN_TASK_WORKERS}
            max={MAX_TASK_WORKERS}
            aria-label={t('config.workers.maxConcurrent')}
            value={taskWorkers}
            disabled={saved === null}
            onChange={event => setTaskWorkers(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-cap-input"
          />
        </div>
        {!validWorkerCap && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-cap-invalid">
            {t('config.workers.maxConcurrentInvalid', MIN_TASK_WORKERS, MAX_TASK_WORKERS)}
          </p>
        )}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <label className="label" htmlFor="workers-build-cap">{t('config.workers.buildSlots')}</label>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }}>
            {saved === null ? '…' : saved.max_concurrent_builds ?? t('config.workers.buildAutomatic')}
          </span>
        </div>
        <p id="workers-build-hint" className="text-sm text-faint mb-4">{t('config.workers.buildSlotsHint')}</p>
        <input
          id="workers-build-cap"
          data-testid="workers-build-cap-input"
          aria-describedby="workers-build-hint"
          aria-invalid={!validBuildCap}
          className="set-input set-input-sm"
          type="number"
          min={1}
          value={buildSlots}
          placeholder={t('config.workers.buildAutomatic')}
          disabled={saved === null}
          onChange={event => setBuildSlots(event.target.value)}
          onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
        />
        {!validBuildCap && <p role="alert" className="default-docs-dir-error">{t('config.workers.buildSlotsInvalid')}</p>}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.validationCeiling')}</span>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }} data-testid="workers-ceiling-current">
            {saved === null ? '…' : t('config.workers.validationCeilingCurrent', saved.validation_max_timeout_secs ?? DEFAULT_VALIDATION_CEILING_SECS)}
          </span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-ceiling-hint">
          {t('config.workers.validationCeilingHint', MAX_VALIDATION_CEILING_SECS)}
        </p>
        <div className="flex-row gap-3">
          <input
            type="number"
            className="set-input set-input-sm"
            min={MIN_VALIDATION_CEILING_SECS}
            max={MAX_VALIDATION_CEILING_SECS}
            aria-label={t('config.workers.validationCeiling')}
            value={ceiling}
            disabled={saved === null}
            onChange={event => setCeiling(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-ceiling-input"
          />
        </div>
        {!validGlobalCeiling && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-ceiling-invalid">
            {t('config.workers.validationCeilingInvalid', MIN_VALIDATION_CEILING_SECS, MAX_VALIDATION_CEILING_SECS)}
          </p>
        )}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.heavyOutput')}</span>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }} data-testid="workers-heavy-current">
            {saved === null ? '…' : t('config.workers.heavyOutputCurrent', saved.heavy_output_kb ?? DEFAULT_HEAVY_OUTPUT_KB)}
          </span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-heavy-hint">{t('config.workers.heavyOutputHint')}</p>
        <div className="flex-row gap-3">
          <input
            type="number"
            className="set-input set-input-sm"
            min={MIN_HEAVY_OUTPUT_KB}
            max={MAX_HEAVY_OUTPUT_KB}
            aria-label={t('config.workers.heavyOutput')}
            value={heavyKb}
            disabled={saved === null}
            onChange={event => setHeavyKb(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-heavy-input"
          />
        </div>
        {!validHeavy && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-heavy-invalid">
            {t('config.workers.heavyOutputInvalid', MIN_HEAVY_OUTPUT_KB, MAX_HEAVY_OUTPUT_KB)}
          </p>
        )}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.shellTimeouts')}</span>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }} data-testid="workers-shell-current">
            {saved === null
              ? '…'
              : t(
                'config.workers.shellTimeoutsSummary',
                saved.bash_default_timeout_min ?? DEFAULT_BASH_DEFAULT_TIMEOUT_MIN,
                saved.bash_max_timeout_min ?? DEFAULT_BASH_MAX_TIMEOUT_MIN,
                generationMin ?? '…',
              )}
          </span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-shell-hint">{t('config.workers.shellTimeoutsHint')}</p>
        {/* KT-1737 — each limit gets the card's label-above-input layout; the generation limit is read-only. */}
        <div className="flex-col gap-2 mb-3">
          <label className="text-sm" htmlFor={bashDefaultId}>{t('config.workers.bashDefault')}</label>
          <input
            id={bashDefaultId}
            type="number"
            className="set-input set-input-sm"
            min={MIN_BASH_TIMEOUT_MIN}
            max={MAX_BASH_TIMEOUT_MIN}
            value={bashDefault}
            disabled={saved === null}
            onChange={event => setBashDefault(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-bash-default-input"
          />
        </div>
        <div className="flex-col gap-2 mb-3">
          <label className="text-sm" htmlFor={bashMaxId}>{t('config.workers.bashMax')}</label>
          <input
            id={bashMaxId}
            type="number"
            className="set-input set-input-sm"
            min={MIN_BASH_TIMEOUT_MIN}
            max={MAX_BASH_TIMEOUT_MIN}
            value={bashMax}
            disabled={saved === null}
            onChange={event => setBashMax(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-bash-max-input"
          />
        </div>
        <div className="flex-row gap-3" data-testid="workers-generation-limit">
          <span className="text-sm">{t('config.workers.generationLimit')}</span>
          <span className="text-base font-semibold" style={{ marginLeft: 'auto' }}>{generationMin ?? '…'}</span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-generation-hint">{t('config.workers.generationLimitHint')}</p>
        {!validBash && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-shell-invalid">
            {t('config.workers.shellTimeoutsInvalid', MIN_BASH_TIMEOUT_MIN, MAX_BASH_TIMEOUT_MIN)}
          </p>
        )}
        {validBash && commandOutlivesGeneration(bashMaxMin, generationMin) && (
          <div className="set-expose-warn" role="alert" data-testid="workers-shell-outlive-warning">
            <AlertTriangle size={13} />
            <span>{t('config.workers.shellTimeoutsOutlive')}</span>
          </div>
        )}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.rateLimitWait')}</span>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }} data-testid="workers-rate-wait-current">
            {saved === null ? '…' : t('config.workers.rateLimitWaitCurrent', saved.rate_limit_wait_max_min ?? DEFAULT_RATE_LIMIT_WAIT_MIN)}
          </span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-rate-wait-hint">{t('config.workers.rateLimitWaitHint')}</p>
        <div className="flex-row gap-3">
          <input
            type="number"
            className="set-input set-input-sm"
            min={MIN_RATE_LIMIT_WAIT_MIN}
            max={MAX_RATE_LIMIT_WAIT_MIN}
            aria-label={t('config.workers.rateLimitWait')}
            value={rateWait}
            disabled={saved === null}
            onChange={event => setRateWait(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-rate-wait-input"
          />
        </div>
        {!validRateWait && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-rate-wait-invalid">
            {t('config.workers.rateLimitWaitInvalid', MIN_RATE_LIMIT_WAIT_MIN, MAX_RATE_LIMIT_WAIT_MIN)}
          </p>
        )}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.ciPoll')}</span>
          <span className="text-base font-semibold text-accent" style={{ marginLeft: 'auto' }} data-testid="workers-ci-poll-current">
            {saved === null ? '…' : t('config.workers.ciPollCurrent', saved.pull_request_ci_poll_min ?? DEFAULT_CI_POLL_MIN)}
          </span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-ci-poll-hint">{t('config.workers.ciPollHint')}</p>
        <div className="flex-row gap-3">
          <input
            type="number"
            className="set-input set-input-sm"
            min={MIN_CI_POLL_MIN}
            max={MAX_CI_POLL_MIN}
            aria-label={t('config.workers.ciPoll')}
            value={ciPoll}
            disabled={saved === null}
            onChange={event => setCiPoll(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-ci-poll-input"
          />
        </div>
        {!validCiMinutes && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-ci-poll-invalid">
            {t('config.workers.ciPollInvalid', MIN_CI_POLL_MIN, MAX_CI_POLL_MIN)}
          </p>
        )}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.osJunk')}</span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-junk-hint">{t('config.workers.osJunkHint')}</p>
        <div className="flex-row gap-3">
          <input
            type="text"
            className="set-input"
            aria-label={t('config.workers.osJunk')}
            placeholder={formatOsJunkPatterns(DEFAULT_OS_JUNK_PATTERNS)}
            value={junk}
            disabled={saved === null}
            onChange={event => setJunk(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-junk-input"
          />
          {/* Refills the field only; nothing is saved until Save: neutral, no confirmation. */}
          <Button
            size="sm"
            disabled={saved === null || junk === formatOsJunkPatterns(DEFAULT_OS_JUNK_PATTERNS)}
            onClick={() => setJunk(formatOsJunkPatterns(DEFAULT_OS_JUNK_PATTERNS))}
            data-testid="workers-junk-reset"
          >
            {t('config.workers.osJunkReset')}
          </Button>
        </div>
        {!validJunk && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-junk-invalid">
            {t('config.workers.osJunkInvalid', junkProblem ?? '')}
          </p>
        )}

        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.commit')}</span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-commit-hint">{t('config.workers.commitHint')}</p>
        <div className="flex-row gap-3">
          <input
            type="text"
            className="set-input"
            aria-label={t('config.workers.commitName')}
            placeholder={t('config.workers.commitName')}
            value={commitName}
            disabled={saved === null}
            onChange={event => setCommitName(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-commit-name"
          />
          <input
            type="email"
            className="set-input"
            aria-label={t('config.workers.commitEmail')}
            placeholder={t('config.workers.commitEmail')}
            value={commitEmail}
            disabled={saved === null}
            onChange={event => setCommitEmail(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && valid && !unchanged) void save(); }}
            data-testid="workers-commit-email"
          />
        </div>
        {halfCommit && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-commit-incomplete">
            {t('config.workers.commitIncomplete')}
          </p>
        )}
        <div className="flex-row gap-4 mt-4">
          <span className="text-sm">{t('config.workers.commitSignoff')}</span>
          {SIGNOFF_SETTINGS.map(value => (
            <label key={value} className="flex-row gap-3">
              <input
                type="radio"
                name="workers-commit-signoff"
                checked={commitSignoff === value}
                disabled={saved === null}
                onChange={() => setCommitSignoff(value)}
                data-testid={`workers-commit-signoff-${value}`}
              />
              <span className="text-sm">{t(`config.workers.commitSignoff.${value}`)}</span>
            </label>
          ))}
        </div>
        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }}>
          <span className="label">{t('config.workers.managedRoots')}</span>
        </div>
        <p className="text-sm text-faint mb-4" data-testid="workers-roots-hint">{t('config.workers.managedRootsHint')}</p>
        <textarea
          className="set-input"
          rows={3}
          spellCheck={false}
          aria-label={t('config.workers.managedRoots')}
          placeholder={t('config.workers.managedRootsPlaceholder')}
          value={managedRoots}
          disabled={saved === null}
          onChange={event => setManagedRoots(event.target.value)}
          data-testid="workers-roots-input"
        />
        {!validRoots && (
          <p role="alert" className="default-docs-dir-error" data-testid="workers-roots-invalid">
            {t('config.workers.managedRootsInvalid', MAX_MANAGED_WORKTREE_ROOTS)}
          </p>
        )}
        <div className="flex-row gap-4 mb-3" style={{ marginTop: 16 }} data-testid="workers-lane-warm">
          <Flame size={14} className="text-accent" />
          <span className="label">{t('laneWarm.title')}</span>
        </div>
        <p className="text-sm text-faint mb-4">{t('laneWarm.help')}</p>
        <LaneWarmFields
          draft={laneWarm}
          onChange={setLaneWarm}
          scope="global"
          disabled={saved === null}
          idPrefix="workers-lane-warm"
          t={t}
        />
        {error && <p role="alert" className="default-docs-dir-error" data-testid="workers-error">{error}</p>}
      </div>
    </div>
  );
}
