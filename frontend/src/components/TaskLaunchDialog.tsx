import { useEffect, useMemo, useRef, useState } from 'react';
import { Loader2, X } from 'lucide-react';
import { Button } from './ui/Button';
import {
  config as configApi,
  orchestration,
  profiles,
  projects as projectsApi,
  type CampaignView,
} from '../lib/api';
import { useT } from '../lib/I18nContext';
import { refusalMessage, userError } from '../lib/userError';
import { orchestrationResolution } from './taskLaunchResolution';
import { useTaskWorkers } from '../hooks/useTaskWorkers';
import { TaskWorkerRoute } from './TaskWorkerRoute';
import { AgentSwitchPicker } from './AgentSwitchPicker';
import { ModelCatalogPicker } from './ModelCatalogPicker';
import { AlertTriangle } from 'lucide-react';
import { isFullSuiteValidation } from '../lib/fullSuiteValidation';
import { profileText } from '../lib/builtinInstructions';
import { AGENT_LABELS } from '../lib/constants';
import {
  DEFAULT_REVIEW_ROUNDS,
  MAX_REVIEW_ROUNDS,
  MIN_REVIEW_ROUNDS,
  clampRounds,
  isUnlimitedRounds,
} from '../lib/reviewRounds';
import type {
  AgentProfile,
  AgentType,
  Discussion,
  DiscussionWorkspace,
} from '../types/generated';
// Its styles live with the plan panel; the task detail opens it too (KT-1901).
import './DiscussionPlanPanel.css';

interface Props {
  open: boolean;
  discussionId: string;
  projectId: string | null;
  /** KT-2354 — named in the header when the task works outside the room's project. */
  projectName?: string | null;
  taskReference: string;
  defaultAgent: AgentType;
  /** KT-2508 — the room launching the task: an Ollama worker on its endpoint runs its model. */
  room?: Pick<Discussion, 'agent' | 'model' | 'connection_id'> | null;
  /** The branch a new campaign targets; null reads the project's default branch. */
  defaultBranch?: string | null;
  workspaces: DiscussionWorkspace[];
  campaign: CampaignView | null;
  onClose: () => void;
  onLaunched: (executionId: string, campaign: CampaignView) => void;
}

export function TaskLaunchDialog({
  ...props
}: Props) {
  const [createdId, setCreatedId] = useState<string | null>(null);
  if (!props.open) return null;
  // A poll that discovers our own campaign must preserve the open form.
  const id = props.campaign?.run.id;
  const formIdentity = `${props.discussionId}:${props.projectId}:${props.taskReference}:${id && id !== createdId ? id : 'new'}`;
  return <TaskLaunchDialogContent key={formIdentity} {...props} onCreated={setCreatedId} />;
}

function TaskLaunchDialogContent({
  discussionId,
  projectId,
  projectName,
  taskReference,
  defaultAgent,
  room,
  defaultBranch,
  workspaces,
  campaign: existingCampaign,
  onCreated,
  onClose,
  onLaunched,
}: Props & { onCreated: (id: string) => void }) {
  const { t } = useT();
  const inFlight = useRef(false);
  const dialogRef = useRef<HTMLElement>(null);
  const [availableProfiles, setAvailableProfiles] = useState<AgentProfile[]>([]);
  const [created, setCreated] = useState<CampaignView | null>(null);
  const campaign = existingCampaign ?? created;
  const [cliLimit, setCliLimit] = useState<number | null>(null);
  const selected = campaign?.run.default_worker;
  const initialAgent = selected?.target.agent_type ?? defaultAgent;
  const [agent, setAgent] = useState<AgentType>(initialAgent);
  const [session, setSession] = useState(selected?.target.cli_session_id ?? null);
  const [allowedAgents, setAllowedAgents] = useState<AgentType[]>(
    campaign?.run.allowed_agents.length ? campaign.run.allowed_agents : [initialAgent],
  );
  const [model, setModel] = useState(selected?.model ?? '');
  // KT-2508 — an empty field runs the room's model for an Ollama worker on the
  // room's endpoint (KT-2427), else the tier's, which the runtime must have.
  const roomModel = agent === 'Ollama' && room?.agent === 'Ollama' && !room.connection_id
    ? room.model?.trim() ?? '' : '';
  const chosenModel = model.trim() || roomModel;
  const [defaultMissing, setDefaultMissing] = useState(false);
  const found = useTaskWorkers(discussionId, projectId, campaign?.run.allowed_agents, agent, session, chosenModel, 'launch');
  const needsModel = found.needsModel || (session === null && !model.trim() && defaultMissing);
  const workers = needsModel ? { ...found, needsModel, target: undefined } : found;
  const [profileId, setProfileId] = useState(selected?.profile_id ?? '');
  // KT-2354 — a new campaign in another project targets that project's own
  // default branch, read from it; never the room's, never a guess.
  const branchFromProject = !campaign && defaultBranch === null && Boolean(projectId);
  const [branch, setBranch] = useState(
    campaign?.run.target_branch ?? defaultBranch ?? (branchFromProject ? '' : 'main'),
  );
  const branchTouched = useRef(false);
  const [branchUnknown, setBranchUnknown] = useState(false);
  const [branchLoading, setBranchLoading] = useState(branchFromProject);
  const [workspaceId, setWorkspaceId] = useState(campaign?.run.target_workspace_id ?? '');
  // KT-1345 — a new run starts from Settings > Workers (loaded below); an existing
  // campaign keeps its own. Either way the human can still change it for this run.
  const existingRounds = campaign?.run.max_review_rounds;
  const [maxReviewRounds, setMaxReviewRounds] = useState(
    existingRounds !== undefined && !isUnlimitedRounds(existingRounds) ? existingRounds : DEFAULT_REVIEW_ROUNDS,
  );
  const [unlimitedRounds, setUnlimitedRounds] = useState(isUnlimitedRounds(existingRounds));
  const roundsTouched = useRef(false);
  // Whether the form holds the limit this run will really use: an existing
  // campaign's, the loaded Settings > Workers default, or the human's own.
  // Until then nothing is shown or sent, so the server applies the setting
  // instead of a built-in figure the human never saw.
  const [roundsKnown, setRoundsKnown] = useState(campaign !== null);
  const [roundsUnavailable, setRoundsUnavailable] = useState(false);
  const [validations, setValidations] = useState(
    campaign?.run.validations.map(item => item.command).join('\n') ?? '',
  );
  const [autoContinue, setAutoContinue] = useState(campaign?.run.auto_continue ?? false);
  // Switching provider when the quota is spent is its own choice: an allowed
  // agent is only one the worker may be given, never one it falls back to.
  const [quotaFallback, setQuotaFallback] = useState(campaign?.run.quota_fallback ?? false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    profiles.list()
      .then(nextProfiles => {
        if (!active) return;
        setAvailableProfiles(nextProfiles);
      })
      .catch(cause => {
        if (active) setError(userError(cause));
      });
    return () => { active = false; };
  }, []);

  useEffect(() => {
    if (!branchFromProject || !projectId) return undefined;
    let active = true;
    projectsApi.gitBranches(projectId)
      .then(result => {
        if (!active || branchTouched.current) return;
        const found = result.default_branch?.trim() ?? '';
        setBranch(found);
        setBranchUnknown(!found);
      })
      .catch(() => {
        if (active && !branchTouched.current) setBranchUnknown(true);
      })
      .finally(() => {
        if (active) setBranchLoading(false);
      });
    return () => { active = false; };
  }, [branchFromProject, projectId]);

  // KT-2452 — the worker brief names the cargo gate only for a project with a
  // Cargo root (`detect_toolchains`, whose Cargo roots are these); null while read.
  const [cargoProject, setCargoProject] = useState<boolean | null>(projectId ? null : false);
  useEffect(() => {
    if (!projectId) return undefined;
    let active = true;
    projectsApi.laneWarmRustRoots(projectId)
      .then(roots => { if (active) setCargoProject(roots.length > 0); })
      // Unknown: the wording that names no stack.
      .catch(() => { if (active) setCargoProject(false); });
    return () => { active = false; };
  }, [projectId]);

  useEffect(() => {
    if (campaign) return undefined;
    let active = true;
    Promise.resolve()
      .then(() => configApi.getWorkers())
      .then(workers => {
        if (!active || roundsTouched.current || !workers) return;
        setMaxReviewRounds(clampRounds(workers.default_max_review_rounds));
        setUnlimitedRounds(workers.review_rounds_unlimited);
        setRoundsKnown(true);
      })
      .catch(() => {
        // Never substitute a figure: the field stays empty and the launch
        // leaves the limit out, so the server applies its own setting.
        if (active && !roundsTouched.current) setRoundsUnavailable(true);
      });
    return () => { active = false; };
  }, [campaign]);

  // KT-2452 — callers pass `onClose` inline: the focus is set once on open, or
  // every parent render would move it back to the first button.
  const onCloseRef = useRef(onClose);
  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    const previousFocus = document.activeElement as HTMLElement | null;
    dialogRef.current?.querySelector<HTMLElement>('select, input, button, textarea')?.focus();
    const close = (event: KeyboardEvent) => {
      const targetIsAgentPicker = document.querySelector('.kr-agent-switch-popover')?.contains(event.target as Node);
      if (event.key === 'Escape' && !event.defaultPrevented && !targetIsAgentPicker && !inFlight.current) onCloseRef.current();
      if (event.key !== 'Tab' || !dialogRef.current) return;
      const focusable = Array.from(dialogRef.current.querySelectorAll<HTMLElement>(
        'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled)',
      ));
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    window.addEventListener('keydown', close);
    return () => {
      window.removeEventListener('keydown', close);
      previousFocus?.focus();
    };
  }, []);

  // Profiles are provider-agnostic persona overlays. The backend deliberately
  // exposes no compatibility matrix, so hiding one here would invent policy.
  const profilesForAgent = useMemo(() => availableProfiles, [availableProfiles]);

  const policyLocked = campaign !== null;
  const allowedFallbacks = allowedAgents.filter(value => workers.fallbacks.includes(value));
  const hasFallbackAlternative = allowedFallbacks.some(value => value !== agent);
  const selectAgent = async (next: AgentType) => {
    if (next === agent) return;
    setAgent(next);
    setSession(null);
    // A model override belongs to one runtime target.  Only an explicit target
    // choice clears it; opening or loading either picker must leave it intact.
    setModel('');
  };

  const submit = async () => {
    if (inFlight.current || !workers.target) return;
    inFlight.current = true;
    setBusy(true);
    setError('');
    setCliLimit(null);
    let activeCampaign = campaign;
    try {
      const worker = {
        target: workers.target,
        model: session === null ? chosenModel || null : null,
        profile_id: session === null ? profileId || null : null,
      };
      activeCampaign ??= await orchestration.createCampaign({
        discussion_id: discussionId,
        project_id: projectId,
        target_workspace_id: workspaceId || null,
        target_branch: branch.trim() || 'main',
        integration_strategy: 'two_phase_ff_only',
        require_launchable_target: true,
        ...(roundsKnown
          ? { max_review_rounds: unlimitedRounds ? 'unlimited' as const : clampRounds(maxReviewRounds) }
          : {}),
        max_concurrent_executions: 1,
        max_cli_concurrent_executions: 1,
        validations: validations
          .split('\n')
          .map(command => command.trim())
          .filter(Boolean)
          .map(command => ({ command, quick_exec_id: null, timeout_secs: null })),
        allowed_agents: Array.from(new Set([...allowedFallbacks, agent])),
        default_worker: worker,
        cancellation_cleanup_policy: 'preserve',
        auto_continue: autoContinue,
        quota_fallback: quotaFallback && hasFallbackAlternative,
      });
      if (!campaign) onCreated(activeCampaign.run.id);
      const result = await orchestration.launch(activeCampaign.run.id, taskReference, {
        idempotencyKey: `ui:${activeCampaign.run.id}:${taskReference}`,
        worker,
      });
      onLaunched(result.execution.id, activeCampaign);
    } catch (cause) {
      // A refused launch can leave a saved campaign. Reuse its policy and
      // branch on retry, even if the plan has not refreshed yet.
      if (activeCampaign && !campaign) setCreated(activeCampaign);
      const message = refusalMessage(cause);
      if (activeCampaign && message.includes('not launchable under the campaign policy')) {
        const view = await orchestration.campaign(activeCampaign.run.id).catch(() => /* the refusal itself is shown just below */ null);
        const task = view?.candidates.find(item => item.task.reference === taskReference);
        if (view && task?.reasons.some(reason => reason.code === 'cli_concurrency_limit')) {
          setCliLimit(view.run.max_cli_concurrent_executions);
          return;
        }
      }
      setError(message);
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  return (
    <div className="orch-launch-backdrop" role="presentation" onMouseDown={event => {
      if (event.target === event.currentTarget && !busy) onClose();
    }}>
      <section
        ref={dialogRef}
        className="orch-launch-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="orch-launch-title"
      >
        <header>
          <div>
            <h3 id="orch-launch-title">{t('orch.config.title')}</h3>
            <span>{projectName ? `${taskReference} · ${projectName}` : taskReference}</span>
          </div>
          <button type="button" className="btn btn-ghost btn-sm" onClick={onClose} disabled={busy} aria-label={t('common.close')}>
            <X size={15} />
          </button>
        </header>

        {policyLocked && <p className="orch-policy-note">{t('orch.config.existingPolicy')}</p>}

        <div className="orch-launch-grid">
          <div className="orch-launch-catalogue-field">
            <AgentSwitchPicker
              currentAgent={agent}
              availableAgents={workers.agents}
              onChange={selectAgent}
              disabled={busy}
              title={t('orch.config.agent')}
              ariaLabel={t('orch.config.agent')}
            />
          </div>
          <TaskWorkerRoute workers={workers} session={session} disabled={busy}
            onChange={id => { setSession(id); setModel(''); }} />
          {session === null && (workers.loading || workers.native) && <>
            <div className="orch-launch-catalogue-field">
              <ModelCatalogPicker
                agent={agent}
                value={model}
                onChange={setModel}
                disabled={busy}
                defaultModel={roomModel}
                onDefaultMissing={setDefaultMissing}
              />
            </div>
            <label>
              <span>{t('orch.config.profile')}</span>
              <select value={profileId} onChange={event => setProfileId(event.target.value)}>
                <option value="">{t('orch.config.noProfile')}</option>
                {profilesForAgent.map(profile => <option value={profile.id} key={profile.id}>{profileText(profile, t).name}</option>)}
              </select>
            </label>
          </>}
          <label>
            <span>{t('orch.config.workspace')}</span>
            <select value={workspaceId} disabled={policyLocked} onChange={event => setWorkspaceId(event.target.value)}>
              <option value="">{t('orch.config.projectWorkspace')}</option>
              {workspaces.map(workspace => (
                <option value={workspace.id} key={workspace.id}>{workspace.branch} · {workspace.ownership}</option>
              ))}
            </select>
          </label>
          <label>
            <span>{t('orch.config.targetBranch')}</span>
            <input
              value={branch}
              disabled={policyLocked}
              placeholder={branchLoading ? t('common.loading') : undefined}
              data-testid="launch-target-branch"
              onChange={event => {
                branchTouched.current = true;
                setBranch(event.target.value);
              }}
            />
          </label>
          {branchUnknown && !branch.trim() && (
            <p className="orch-policy-note" role="status" data-testid="launch-branch-unknown">
              {t('orch.config.branchUnknown', projectName ?? '')}
            </p>
          )}
          <label>
            <span>{t('orch.config.gitStrategy')}</span>
            <select value="two_phase_ff_only" disabled>
              <option value="two_phase_ff_only">{t('orch.config.twoPhase')}</option>
            </select>
          </label>
          <label>
            <span>{t('orch.config.reviewRounds')}</span>
            <input
              type="number"
              min={MIN_REVIEW_ROUNDS}
              max={MAX_REVIEW_ROUNDS}
              value={roundsKnown ? maxReviewRounds : ''}
              placeholder={roundsKnown ? undefined : t('orch.config.reviewRoundsPending')}
              disabled={policyLocked || unlimitedRounds}
              data-testid="launch-review-rounds"
              onChange={event => {
                roundsTouched.current = true;
                setRoundsKnown(true);
                setMaxReviewRounds(Number(event.target.value) || MIN_REVIEW_ROUNDS);
              }}
            />
          </label>
          <label className="orch-approval-confirm">
            <input
              type="checkbox"
              checked={unlimitedRounds}
              disabled={policyLocked}
              data-testid="launch-review-unlimited"
              onChange={event => {
                roundsTouched.current = true;
                setRoundsKnown(true);
                setUnlimitedRounds(event.target.checked);
              }}
            />
            <span>{t('config.workers.unlimited')}</span>
          </label>
          {roundsUnavailable && !roundsKnown && (
            <p className="orch-policy-note" role="status" data-testid="launch-review-unavailable">
              {t('orch.config.reviewRoundsUnavailable')}
            </p>
          )}
          {unlimitedRounds && (
            <div className="set-expose-warn" role="alert" data-testid="launch-review-warning">
              <AlertTriangle size={13} />
              <span>{t('config.workers.unlimitedWarning')}</span>
            </div>
          )}
          <label className="orch-launch-validations">
            <span>{t('orch.config.validations')}</span>
            <textarea
              value={validations}
              disabled={policyLocked}
              onChange={event => setValidations(event.target.value)}
              placeholder={cargoProject ? t('orch.config.validationsHint') : undefined}
            />
          </label>
          {cargoProject !== null && (
            <p className="set-hint orch-launch-validations-hint" data-testid="launch-validations-default">
              {t(cargoProject ? 'orch.config.validationsDefaultCargo' : 'orch.config.validationsDefaultGeneric')}
            </p>
          )}
          {validations.split('\n').some(isFullSuiteValidation) && (
            <div className="set-expose-warn orch-launch-validations-hint" role="status" data-testid="launch-full-suite-warning">
              <AlertTriangle size={13} />
              <span>{t('orch.config.validationsFullSuite')}</span>
            </div>
          )}
        </div>

        {!policyLocked && workers.fallbacks.some(value => value !== agent) && (
          <fieldset className="orch-launch-fallbacks">
            <legend>{t('orch.config.fallbacks')}</legend>
            {workers.fallbacks.map(value => (
              <label key={value}>
                <input
                  type="checkbox"
                  checked={allowedAgents.includes(value)}
                  onChange={event => setAllowedAgents(previous => event.target.checked
                    ? Array.from(new Set([...previous, value]))
                    : previous.filter(other => other !== value))}
                />
                {AGENT_LABELS[value] ?? value}
              </label>
            ))}
          </fieldset>
        )}

        <label className="orch-launch-auto">
          <input type="checkbox" checked={autoContinue} disabled={policyLocked} onChange={event => setAutoContinue(event.target.checked)} />
          {t('orch.config.autoContinue')}
        </label>

        <label className="orch-launch-auto" title={t('orch.config.quotaFallbackHint')}>
          <input
            type="checkbox"
            checked={quotaFallback && (policyLocked || hasFallbackAlternative)}
            disabled={policyLocked || !hasFallbackAlternative}
            onChange={event => setQuotaFallback(event.target.checked)}
          />
          {t('orch.config.quotaFallback')}
        </label>

        {cliLimit !== null && (
          <div className="orch-launch-error" role="alert">{t('orch.config.cliLimit', cliLimit)}</div>
        )}
        {error && (
          <div className="orch-launch-error" role="alert">
            <strong>{orchestrationResolution(error) === 'integration_branch' ? t('orch.config.branchRefused') : error}</strong>
            <span>{t(`orch.resolution.${orchestrationResolution(error)}`)}</span>
          </div>
        )}

        <footer>
          <button type="button" className="btn btn-ghost" onClick={onClose} disabled={busy}>{t('common.cancel')}</button>
          <Button variant="primary" icon={busy ? <Loader2 size={13} className="spin" /> : undefined} onClick={() => void submit()} disabled={busy || !branch.trim() || !workers.target}>
            {busy ? t('orch.launching') : t('orch.launch')}
          </Button>
        </footer>
      </section>
    </div>
  );
}
