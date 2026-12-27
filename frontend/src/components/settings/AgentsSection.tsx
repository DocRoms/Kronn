import React, { useState, useEffect, useLayoutEffect, useRef, useCallback, type CSSProperties, type ReactNode } from 'react';
import { useT } from '../../lib/I18nContext';
import { config as configApi, agents as agentsApi, usage as usageApi, nvidia as nvidiaApi, externalApi, comfyui as comfyuiApi } from '../../lib/api';
import { catalogModelOptions, modelRuntimeTargetId } from '../../lib/modelCatalogSelection';
import { settingsRefusal, userError } from '../../lib/userError';
import { ApiRequestError } from '../../lib/apiRequestError';
import { AgentInstallRefusal } from '../AgentInstallRefusal';
import { isStrongDeclined } from '../../lib/strongConfirm';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import { Tabs } from '../ui/Tabs';
import { OllamaCard } from './OllamaCard';
import { AgentFallbackControl } from './AgentFallbackControl';
import { CatalogHint } from './CatalogHint';
import { ConnectionFallbackRow } from './ConnectionFallbackRow';
import type { ExternalApiConnectionView } from '../../lib/api';
import { buildMediaOptions, COMFYUI_OWNER, type ComfyMediaSource } from '../../lib/mediaFallbackOptions';
import { useFallbackData } from '../../hooks/useFallbackData';
import { modesOf } from '../../lib/fallbackOptions';
import { ComfyUiCard } from './ComfyUiCard';
import { ExternalApiSection } from './ExternalApiSection';
import { ToolsSwitch } from './ToolsSwitch';
import { ModelCatalogSection } from './ModelCatalogSection';
import { CompressionSection } from './CompressionSection';
import { ContextHelp } from '../ContextHelp';
import { NotInCatalogField } from '../NotInCatalogField';
import { SearchableSelect } from '../SearchableSelect';
import { useApi } from '../../hooks/useApi';
import { useModelCatalogSnapshot } from '../../hooks/useModelCatalogSnapshot';
import type { AgentConfig, AgentDetection, AgentsConfig, AgentType, Cooldown, FallbackMode, ModelTier, ModelTierConfig, ModelTiersConfig, UsageReport } from '../../types/generated';

/** Where each agent's config lives, and how many runs it allows by default.
 *  `null` = unlimited: a remote endpoint someone else scales is not this
 *  machine's problem, so it is only capped when the operator asks. Ollama
 *  serves ONE inference slot — a second run does not compute sooner, it queues
 *  and throws away the KV cache the first one warmed. A CLI is a process. */
/** Only the keys of `AgentsConfig` that hold an `AgentConfig` — `model_tiers`
 *  lives in the same object but is a different shape. */
type AgentConfigKey = {
  [K in keyof AgentsConfig]-?: AgentsConfig[K] extends AgentConfig ? K : never
}[keyof AgentsConfig];

const AGENT_CONCURRENCY: Partial<Record<AgentType, { key: AgentConfigKey; fallback: number | null }>> = {
  ClaudeCode: { key: 'claude_code', fallback: 5 },
  Codex: { key: 'codex', fallback: 5 },
  GeminiCli: { key: 'gemini_cli', fallback: 5 },
  Kiro: { key: 'kiro', fallback: 5 },
  Vibe: { key: 'vibe', fallback: 5 },
  CopilotCli: { key: 'copilot_cli', fallback: 5 },
  Ollama: { key: 'ollama', fallback: 1 },
  LiteLlm: { key: 'lite_llm', fallback: null },
  Nvidia: { key: 'nvidia', fallback: null },
};
import type { ToastFn } from '../../hooks/useToast';
import { isNativeAgent, isNativeEnabled, supportsAccessLevel } from '../../lib/agentFullAccess';
import { useAccessLevel } from '../../hooks/useAccessLevel';
import { AgentAccessLine } from './AgentAccessLine';
import { NativeEnableSwitch } from './NativeEnableSwitch';
import { RTK_HOOK_IGNORED_AGENTS } from '../../lib/agentUserConfig';
import { isUpdateAvailable } from '../../lib/version';
import { fleetAgents as fleetOf } from '../../lib/agentFleet';
import {
  AGENT_LABELS,
  agentColor,
  agentMentionColors,
  agentSetupStage,
  isUsable,
  type AgentMentionColors,
} from '../../lib/constants';
import {
  Key, AlertTriangle, Save,
  Plus, Trash2, Download, Check,
  Loader2, RefreshCw, X, Eye, EyeOff, Play, StopCircle,
  ExternalLink, FolderSearch, ArrowUpCircle, Copy, Gauge, FileText, Palette, GitFork, Info, Layers,
  Pencil, Terminal, HardDrive, Shuffle, Circle,
} from 'lucide-react';
import { Button } from '../ui/Button';
import { CopyButton } from '../ui/CopyButton';
import { IconButton } from '../ui/IconButton';
import { CardHeader } from '../ui/CardHeader';
import { Menu, type MenuItem } from '../ui/Menu';
import { StatusBadge } from '../ui/StatusBadge';
import type { StatusTone } from '../ui/statusTones';
import { useConfirm } from '../ui/useConfirm';
import {
  ALL_USAGE_FILTER,
  CCUSAGE_GITHUB_URL,
  analyzeUsageReport,
  observedModelCostPerMillion,
  usageModels,
} from './usageFilters';
import '../../pages/SettingsPage.css';
import { usePlural } from './usePlural';

/** KT-1925 — the state an agent card's status badge says. */
type AgentCardState = 'ready' | 'disabled' | 'auth-required' | 'native-required' | 'missing';
const AGENT_STATE_TONE: Record<AgentCardState, StatusTone> = {
  'native-required': 'warning', ready: 'success', disabled: 'neutral', 'auth-required': 'warning', missing: 'neutral',
};
const AGENT_STATE_LABEL = {
  'native-required': 'config.nativeRequired',
  ready: 'config.enabled', disabled: 'config.disabled', 'auth-required': 'config.agentAuthRequired', missing: 'config.agentNotInstalled',
} as const satisfies Record<AgentCardState, string>;


function formatObservedCost(usdPerMillion: number): string {
  if (usdPerMillion === 0) return '$0.00';
  if (usdPerMillion < 0.01) return '< $0.01';
  if (usdPerMillion >= 100) return `$${usdPerMillion.toFixed(0)}`;
  if (usdPerMillion >= 10) return `$${usdPerMillion.toFixed(1)}`;
  return `$${usdPerMillion.toFixed(2)}`;
}

function formatCostMultiplier(multiplier: number): string {
  if (multiplier === 0) return '0';
  if (multiplier < 0.1) return multiplier.toFixed(2);
  if (multiplier < 10) return Number(multiplier.toFixed(1)).toString();
  return Math.round(multiplier).toString();
}

interface AgentsSectionProps {
  agents: AgentDetection[];
  agentAccess: AgentsConfig | null;
  configLanguage: string | null;
  refetchAgents: () => void;
  refetchAgentAccess: () => void;
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
  usagePanel?: ReactNode;
  /** Backend runs in the Docker container → an install would land in the
   *  container, not on the host. We disable the Install button and point to
   *  the host-side `kronn` CLI instead. Default false (native/Tauri). */
  inDocker?: boolean;
  /** An agent tier to point at, from a model error: one-shot, acknowledged
   *  via `onModelTierTargetConsumed` once taken. */
  modelTierTarget?: { agentType: string; tier: string } | null;
  onModelTierTargetConsumed?: () => void;
  /** KT-1923 — an agent whose row an address or a search hit lands on
   *  (`agent-config-<agent>`): its card opens. A new `token` opens it again. */
  revealAgent?: { agentType: string; token: number } | null;
  /** KT-1923 — lays out the parts that are sections of Settings of their own;
   *  without it they stay inside the agents section. `usagePanel` is not drawn then. */
  sections?: (parts: AgentsSectionParts) => ReactNode;
}

/** The parts of the agents section that Settings lists as sections of their own. */
export interface AgentsSectionParts {
  /** The agents themselves: defaults, fleet, connections. */
  agents: ReactNode;
  /** The local chat models (Ollama). */
  localModels: ReactNode;
  /** The local media source (ComfyUI). */
  media: ReactNode;
  /** The context compression (RTK). */
  compression: ReactNode;
  /** The model catalogues. */
  catalogue: ReactNode;
}

// KT-586 — hoisted so the card can show a read-only tier preview outside the
// fold and the fold can edit the same values: one source, two readers.
const AGENT_TIER_KEY: Partial<Record<AgentType, keyof ModelTiersConfig>> = {
              ClaudeCode: 'claude_code',
              Codex: 'codex',
              OpenCode: 'open_code',
              GeminiCli: 'gemini_cli',
              Kiro: 'kiro',
              Vibe: 'vibe',
              CopilotCli: 'copilot_cli',
              // KT-337 — NVIDIA joins the generic tier block. Its catalogue is
              // fetched, not hardcoded: ~100 ids across 25 vendors, several of
              // which this account cannot call, so a baked-in list would lie.
              Nvidia: 'nvidia',
};

const AGENT_MODELS_URL: Partial<Record<keyof ModelTiersConfig, string>> = {
  claude_code: 'https://docs.anthropic.com/en/docs/about-claude/models',
  codex: 'https://developers.openai.com/codex/models',
  gemini_cli: 'https://ai.google.dev/gemini-api/docs/models',
  nvidia: 'https://build.nvidia.com/models',
  copilot_cli: 'https://docs.github.com/en/copilot',
};

/** KT-838 — the provider's announced reset instant as a local "16:20", or
 *  null when it announced none (or something unreadable). Display only. */
function formatQuotaResetTime(resetAt: string | null | undefined, locale: string): string | null {
  if (!resetAt) return null;
  const at = new Date(resetAt);
  return Number.isNaN(at.getTime())
    ? null
    : at.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
}

function editableTiers(tiers: ModelTiersConfig) {
  return Object.fromEntries(Object.entries(tiers).map(([key, value]) => [key, {
    economy: value.economy ?? '', default: value.default ?? '', reasoning: value.reasoning ?? '',
    economy_effort: value.economy_effort ?? '', default_effort: value.default_effort ?? '', reasoning_effort: value.reasoning_effort ?? '',
  }]));
}

export function AgentsSection({
  agents,
  agentAccess,
  refetchAgents,
  refetchAgentAccess,
  toast,
  t,
  usagePanel,
  inDocker = false,
  modelTierTarget = null,
  onModelTierTargetConsumed,
  revealAgent = null,
  sections,
}: AgentsSectionProps) {
  const { locale } = useT();
  const tp = usePlural(t);
  // The tier to point at, kept until it is found: the arrival intent is
  // acknowledged at once (a reload or a Back must not replay it), while the
  // picker only renders once the agents and the catalogue have loaded.
  const [cliTab, setCliTab] = useState(revealAgent?.agentType ?? modelTierTarget?.agentType);
  const [connectionTarget, setConnectionTarget] = useState<{ id: string } | null>(null);
  const [pendingTierTarget, setPendingTierTarget] = useState(modelTierTarget);
  const [takenTierTarget, setTakenTierTarget] = useState(modelTierTarget);
  if (modelTierTarget !== takenTierTarget) {
    setTakenTierTarget(modelTierTarget);
    if (modelTierTarget) {
      setPendingTierTarget(modelTierTarget);
      if (modelTierTarget.agentType !== 'Ollama') setCliTab(modelTierTarget.agentType);
    }
  }
  useEffect(() => {
    if (modelTierTarget) onModelTierTargetConsumed?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [modelTierTarget]);
  // Settings > Workers: whether agents read the machine's personal configuration.
  // Off, an agent whose hook the switch keeps out (`RTK_HOOK_IGNORED_AGENTS`, mirrors
  // `agent_user_config::skips_rtk_hook`) does not run its RTK hook either.
  const [readsUserConfig, setReadsUserConfig] = useState(true);
  useEffect(() => {
    let live = true;
    Promise.resolve()
      .then(() => configApi.getWorkers())
      .then(value => { if (live) setReadsUserConfig(value?.agents_read_user_config !== false); })
      .catch(() => { /* the badge then shows the hook as configured */ });
    return () => { live = false; };
  }, []);
  const [checkingVersions, setCheckingVersions] = useState(false);
  const recheckVersions = useAsyncGuard(async () => {
    setCheckingVersions(true);
    try {
      await agentsApi.versionCheck();
      refetchAgents();
    } catch {
      toast(t('config.releaseCheckRequestFailed'), 'error');
    } finally {
      setCheckingVersions(false);
    }
  });
  const [installing, setInstalling] = useState<string | null>(null);
  // KT-2332 — a missing prerequisite is told on the agent's card, in the interface's language.
  const [installRefusal, setInstallRefusal] = useState<{ agent: AgentType; error: ApiRequestError } | null>(null);
  const [newKeyInputs, setNewKeyInputs] = useState<Record<string, { name: string; value: string }>>({});
  const [addingKeyFor, setAddingKeyFor] = useState<string | null>(null);
  const [tokenVisible, setTokenVisible] = useState<Set<string>>(new Set());
  // KT-586 — a CLI agent's card carries its access flag, its API keys and its
  // model tiers. Shown at once for seven agents that was 1 500px of settings to
  // scroll past; folded, the fleet reads as a fleet and the configuring happens
  // on the one card you came for.
  // KT-1925 — uninstalling an agent or deleting a key asks through a ConfirmDialog.
  const { confirm, dialog: confirmDialog } = useConfirm();
  const [expandedAgents, setExpandedAgents] = useState<Set<string>>(() => {
    // A System CTA deep-links to one agent's tier picker, which lives in the
    // fold. Opening it at mount means the focus effect below finds its target
    // on the first try instead of retrying against a card that never renders.
    return new Set([modelTierTarget?.agentType, revealAgent?.agentType].filter((agent): agent is string => Boolean(agent)));
  });
  const [takenReveal, setTakenReveal] = useState(revealAgent);
  if (revealAgent !== takenReveal) {
    setTakenReveal(revealAgent);
    if (revealAgent && !expandedAgents.has(revealAgent.agentType)) {
      setExpandedAgents(new Set(expandedAgents).add(revealAgent.agentType));
    }
    if (revealAgent && revealAgent.agentType !== 'Ollama') setCliTab(revealAgent.agentType);
  }
  const [tierEditing, setTierEditing] = useState<Record<string, {
    economy: string; default: string; reasoning: string;
    economy_effort: string; default_effort: string; reasoning_effort: string;
  }>>({});
  const [savingTiers, setSavingTiers] = useState(false);
  const catalog = useModelCatalogSnapshot(true, [...expandedAgents].map(agent => modelRuntimeTargetId(agent as AgentType)));
  const catalogRef = useRef(catalog.catalog);
  useLayoutEffect(() => { catalogRef.current = catalog.catalog; }, [catalog.catalog]);
  // KT-1693 — the fallback of every mode row, the cooldowns still running, and
  // everything a fallback can be.
  const fallbackData = useFallbackData(agents);
  const clearCooldown = useAsyncGuard(async (row: Cooldown) => {
    const scope = row.model || t('usage.filter.allModels');
    if (!(await confirm({
      title: t('agents.clearCooldownConfirm', AGENT_LABELS[row.agent], scope),
      confirmLabel: t('agents.clearCooldown'),
      tone: 'primary',
    }))) return;
    try {
      const cleared = await configApi.clearAgentCooldown(row);
      fallbackData.refetch();
      if (!cleared) toast(t('agents.cooldownChanged'), 'info');
    } catch (error) {
      toast(t('common.actionFailed', settingsRefusal(error, t, userError(error))), 'error');
    }
  });
  // KT-1706 — the media sources an image or video fallback can be: ComfyUI and the named connections.
  const [mediaConnections, setMediaConnections] = useState<ExternalApiConnectionView[]>([]);
  const [comfyMedia, setComfyMedia] = useState<ComfyMediaSource | null>(null);
  const loadMediaSources = useCallback(async () => {
    const [connections, comfy] = await Promise.allSettled([
      Promise.resolve().then(() => externalApi.list()),
      Promise.resolve().then(() => comfyuiApi.status()),
    ]);
    setMediaConnections(connections.status === 'fulfilled' ? connections.value ?? [] : []);
    setComfyMedia(comfy.status === 'fulfilled' && comfy.value
      ? { models: comfy.value.models, image_model: comfy.value.image_model ?? null, video_model: comfy.value.video_model ?? null }
      : null);
  }, []);
  useEffect(() => {
    void loadMediaSources();
    window.addEventListener('kronn:comfyui-changed', loadMediaSources);
    window.addEventListener('kronn:connections-changed', loadMediaSources);
    return () => {
      window.removeEventListener('kronn:comfyui-changed', loadMediaSources);
      window.removeEventListener('kronn:connections-changed', loadMediaSources);
    };
  }, [loadMediaSources]);
  const saveTierPreference = useAsyncGuard(async (
    agentKey: keyof ModelTiersConfig,
    field: ModelTier,
    change: { kind: 'model' | 'effort'; value: string },
  ) => {
    setSavingTiers(true);
    try {
      // Other cards edit this same document; never replace it from our mount-time snapshot.
      const current = await configApi.getModelTiers();
      const agent = Object.entries(AGENT_TIER_KEY).find(([, key]) => key === agentKey)?.[0] as AgentType | undefined;
      const effortField = `${field}_effort` as keyof ModelTierConfig;
      const snapshot = catalogRef.current;
      const target = agent
        ? snapshot?.targets.find(view => view.runtime_target_id === modelRuntimeTargetId(agent))
        : undefined;
      const selectedModel = (change.kind === 'model' ? change.value : current[agentKey][field] ?? '').trim()
        || target?.models.find(model => model.tier_assignment === field)?.model_id;
      const selected = agent && selectedModel
        ? target?.models.find(model => model.model_id === selectedModel)
        : undefined;
      if (change.kind === 'effort' && change.value &&
          (!selected || selected.availability !== 'available' || !selected.reasoning_modes.includes(change.value))) {
        toast(t('config.reasoningEffortUnavailable'), 'error');
        return;
      }
      const nextAgent = { ...current[agentKey] };
      if (change.kind === 'model') nextAgent[field] = change.value || null;
      else nextAgent[effortField] = change.value || null;
      // A model and its effort are one document transaction. Switching models
      // atomically removes an effort that the current available entry cannot
      // accept, including the no-entry fallback when the tier is cleared.
      const savedEffort = nextAgent[effortField];
      if (change.kind === 'model' && typeof savedEffort === 'string' && savedEffort &&
          (!selected || selected.availability !== 'available' || !selected.reasoning_modes.includes(savedEffort))) {
        nextAgent[effortField] = null;
      }
      const next: ModelTiersConfig = { ...current, [agentKey]: nextAgent };
      await configApi.setModelTiers(next);
      void fallbackData.reload();
      setTierEditing(editableTiers(next));
      toast(t('config.saved'), 'success');
    } catch (error) {
      toast(settingsRefusal(error, t, t('config.saveError')), 'error');
    } finally {
      setSavingTiers(false);
    }
  });
  // KT-337 — NVIDIA's catalogue is fetched, never hardcoded: ~100 ids across 25
  // vendors, and several are listed but not callable by this account. Loaded on
  // demand (one click) rather than on mount, so opening Settings costs nothing.
  const [nvidiaCatalogue, setNvidiaCatalogue] = useState<string[] | null>(null);
  const [nvidiaLoading, setNvidiaLoading] = useState(false);
  // Verdict per model id, from a real probe. The catalogue cannot answer this.
  const [nvidiaProbes, setNvidiaProbes] = useState<Record<string, { verdict: string; detail: string }>>({});
  // Draft text for the NVIDIA tier inputs, keyed `<agent>:<field>`. The field was
  // uncontrolled (`defaultValue`), so it stopped reflecting a saved value after the
  // first mount and a pick in the datalist only committed once focus left — which
  // read as "I can no longer change the model". Controlled + committed on an exact
  // catalogue match, on Enter, or on blur.
  const [nvidiaDraft, setNvidiaDraft] = useState<Record<string, string>>({});
  // Connection state for the header line, so NVIDIA reads like LiteLLM and Ollama
  // ("online — N models") instead of showing an install state that means nothing
  // for a remote endpoint. `hasKey` is separate on purpose: the catalogue answers
  // WITHOUT a key, so "online" alone would describe an unusable setup as healthy.
  const [nvidiaStatus, setNvidiaStatus] = useState<{ online: boolean; count: number; hasKey: boolean } | null>(null);
  // `disabled={nvidiaLoading}` is closure-stale between two synchronous clicks, so
  // it cannot be the only gate on an async handler (docs/AGENTS.md). Both NVIDIA
  // buttons go through the ref-backed guard; the loading flag stays for the label.
  const loadNvidiaCatalogue = useAsyncGuard(async () => {
    setNvidiaLoading(true);
    try {
      const res = await nvidiaApi.models();
      if (res) {
        setNvidiaCatalogue(res.models.map(m => m.id));
        setNvidiaStatus({ online: true, count: res.models.length, hasKey: res.has_key });
        if (!res.has_key) toast(t('config.nvidiaNoKey'), 'info');
      }
    } catch (e) {
      toast(String(e), 'error');
    } finally {
      setNvidiaLoading(false);
    }
  });
  const probeNvidiaModel = useAsyncGuard(async (model: string) => {
    try {
      const res = await nvidiaApi.probe(model);
      if (res) {
        setNvidiaProbes(prev => ({ ...prev, [model]: { verdict: String(res.verdict), detail: res.detail } }));
        toast(res.detail, res.verdict === 'Usable' ? 'success' : 'info');
      }
    } catch (e) {
      toast(String(e), 'error');
    }
  });
  const [mentionColorOverrides, setMentionColorOverrides] = useState<AgentMentionColors>({});

  const toggleAgentExpanded = (agentType: string) => {
    setExpandedAgents(current => {
      const next = new Set(current);
      if (!next.delete(agentType)) next.add(agentType);
      return next;
    });
  };
  const [usageReport, setUsageReport] = useState<UsageReport | null>(null);
  const [costDisplayMode, setCostDisplayMode] = useState<'absolute' | 'relative'>('absolute');
  const [costReferenceModel, setCostReferenceModel] = useState('');
  // When set to an agent name, the per-agent update modal is shown. The
  // modal is small + global to the section (rather than per-row state) so
  // we never re-render rows on its open/close — keeps the agent grid
  // scroll position stable.
  const [updateModalFor, setUpdateModalFor] = useState<AgentDetection | null>(null);

  const { data: tokenConfig, refetch: refetchTokens } = useApi(() => configApi.getTokens(), []);
  const { data: effectiveAccess } = useApi(() => configApi.getAgentAccessEffective(), [agentAccess]);
  // KT-2103 — each agent's access level in force, with its origin.
  const { view: accessView } = useAccessLevel({ scope: 'instance' });
  const { data: providerQuotaStates, refetch: refetchProviderQuotaStates } = useApi(() => agentsApi.quotaStates(), []);
  const [rearmingProvider, setRearmingProvider] = useState<AgentType | null>(null);

  // The model tier is a creation-time default for new discussions / QPs /
  // workflow Agent steps. The summary strategy seeds new discussions too,
  // but its Off value also acts as the backend's global auto-summary kill
  // switch for existing discussions. Loaded once on mount, written back on
  // every change via setServerConfig PATCH.
  const [defaultTier, setDefaultTier] = useState<'economy' | 'default' | 'reasoning' | null>(null);
  const [defaultSummaryStrategy, setDefaultSummaryStrategy] = useState<'OnDemand' | 'Off' | null>(null);
  const [agentHandoffsEnabled, setAgentHandoffsEnabled] = useState<boolean | null>(null);
  const [agentHandoffPaidLimit, setAgentHandoffPaidLimit] = useState(1);
  const [agentHandoffPaidUnlimited, setAgentHandoffPaidUnlimited] = useState(false);
  const [agentHandoffBlockedAgents, setAgentHandoffBlockedAgents] = useState<AgentType[]>([]);
  useEffect(() => {
    configApi.getServerConfig().then(cfg => {
      if (cfg) {
        setDefaultTier(cfg.default_model_tier ?? 'default');
        setDefaultSummaryStrategy(cfg.default_summary_strategy ?? 'Off');
        setAgentHandoffsEnabled(cfg.agent_handoffs_enabled ?? false);
        setAgentHandoffPaidLimit(cfg.agent_handoff_paid_limit ?? 1);
        setAgentHandoffPaidUnlimited(cfg.agent_handoff_paid_unlimited ?? false);
        setAgentHandoffBlockedAgents(cfg.agent_handoff_blocked_agents ?? []);
      }
    }).catch(() => {
      setDefaultTier('default');
      setDefaultSummaryStrategy('Off');
      setAgentHandoffsEnabled(false);
    });
  }, []);

  useEffect(() => {
    let active = true;
    usageApi.get('monthly')
      .then(report => {
        if (active && report.rows.length > 0) setUsageReport(report);
      })
      .catch(() => {
        // Model prices are optional context; the dedicated ccUsage card owns
        // the actionable unavailable/error state.
      });
    return () => { active = false; };
  }, []);

  const observedCostModels = usageReport
    ? usageModels(usageReport, ALL_USAGE_FILTER).flatMap(model => {
        const cost = observedModelCostPerMillion(usageReport, model);
        return cost === null ? [] : [{ model, cost }];
      })
    : [];
  const relativeReferenceModels = observedCostModels.filter(model => model.cost > 0);
  const defaultReferenceModel = usageReport
    ? analyzeUsageReport(usageReport)?.mostUsed[0]?.modelName ?? ''
    : '';
  const effectiveReferenceModel = costReferenceModel
    || (relativeReferenceModels.some(model => model.model === defaultReferenceModel)
      ? defaultReferenceModel
      : relativeReferenceModels[0]?.model ?? '');
  const referenceCost = usageReport && effectiveReferenceModel
    ? observedModelCostPerMillion(usageReport, effectiveReferenceModel)
    : null;

  const modelCostSuffix = (model: string): string => {
    if (!usageReport) return '';
    const observedCost = observedModelCostPerMillion(usageReport, model);
    if (observedCost === null) return '';
    if (costDisplayMode === 'relative') {
      return referenceCost !== null && referenceCost > 0
        ? ` · ≈ ×${formatCostMultiplier(observedCost / referenceCost)}`
        : '';
    }
    return ` · ≈ ${t('config.modelCostObserved', formatObservedCost(observedCost))}`;
  };

  const mentionColors: AgentMentionColors = {
    ...agentMentionColors(agentAccess),
    ...mentionColorOverrides,
  };

  const saveMentionColor = async (agent: AgentType, color: string) => {
    const previous = mentionColorOverrides[agent];
    setMentionColorOverrides(current => ({ ...current, [agent]: color }));
    try {
      await configApi.setAgentMentionColor({ agent, color });
      refetchAgentAccess();
      window.dispatchEvent(new Event('kronn:agent-mention-colors-changed'));
      toast(t('config.saved'), 'success');
    } catch (error) {
      setMentionColorOverrides(current => {
        const next = { ...current };
        if (previous) next[agent] = previous;
        else delete next[agent];
        return next;
      });
      toast(settingsRefusal(error, t, t('config.saveError')), 'error');
    }
  };

  const rearmProviderQuota = useAsyncGuard(async (provider: AgentType) => {
    if (!(await confirm({ title: t('config.quotaRearmConfirm', AGENT_LABELS[provider]), confirmLabel: t('config.quotaRearm'), tone: 'primary' }))) return;
    setRearmingProvider(provider);
    try {
      await agentsApi.rearmQuota(provider, crypto.randomUUID());
      await refetchProviderQuotaStates();
      toast(t('config.quotaRearmed', AGENT_LABELS[provider]), 'success');
    } catch (error) {
      toast(t('common.actionFailed', settingsRefusal(error, t, userError(error))), 'error');
    } finally {
      setRearmingProvider(null);
    }
  });

  const saveDefaultTier = async (tier: 'economy' | 'default' | 'reasoning') => {
    // Optimistic update so the dropdown feels snappy ; revert on error.
    const previous = defaultTier;
    setDefaultTier(tier);
    try {
      await configApi.setServerConfig({ default_model_tier: tier });
      toast(t('config.saved'), 'success');
    } catch (error) {
      setDefaultTier(previous);
      if (!isStrongDeclined(error)) toast(settingsRefusal(error, t, t('config.saveError')), 'error');
    }
  };

  const saveDefaultSummary = async (strategy: 'OnDemand' | 'Off') => {
    const previous = defaultSummaryStrategy;
    setDefaultSummaryStrategy(strategy);
    try {
      await configApi.setServerConfig({ default_summary_strategy: strategy });
      toast(t('config.saved'), 'success');
    } catch (error) {
      setDefaultSummaryStrategy(previous);
      if (!isStrongDeclined(error)) toast(settingsRefusal(error, t, t('config.saveError')), 'error');
    }
  };

  const saveAgentHandoffsEnabled = async (enabled: boolean) => {
    const previous = agentHandoffsEnabled;
    setAgentHandoffsEnabled(enabled);
    try {
      await configApi.setServerConfig({ agent_handoffs_enabled: enabled });
      toast(t('config.saved'), 'success');
    } catch (error) {
      setAgentHandoffsEnabled(previous);
      if (!isStrongDeclined(error)) toast(settingsRefusal(error, t, t('config.saveError')), 'error');
    }
  };

  const saveAgentHandoffPaidLimit = async (value: number | 'unlimited') => {
    const previousLimit = agentHandoffPaidLimit;
    const previousUnlimited = agentHandoffPaidUnlimited;
    const unlimited = value === 'unlimited';
    if (!unlimited) setAgentHandoffPaidLimit(value);
    setAgentHandoffPaidUnlimited(unlimited);
    try {
      await configApi.setServerConfig({
        agent_handoff_paid_unlimited: unlimited,
        ...(!unlimited ? { agent_handoff_paid_limit: value } : {}),
      });
      toast(t('config.saved'), 'success');
    } catch (error) {
      setAgentHandoffPaidLimit(previousLimit);
      setAgentHandoffPaidUnlimited(previousUnlimited);
      if (!isStrongDeclined(error)) toast(settingsRefusal(error, t, t('config.saveError')), 'error');
    }
  };

  const saveAgentHandoffTarget = async (agent: AgentType, allowed: boolean) => {
    const previous = agentHandoffBlockedAgents;
    const next = allowed
      ? previous.filter(blocked => blocked !== agent)
      : previous.includes(agent) ? previous : [...previous, agent];
    setAgentHandoffBlockedAgents(next);
    try {
      await configApi.setServerConfig({ agent_handoff_blocked_agents: next });
      toast(t('config.saved'), 'success');
    } catch (error) {
      setAgentHandoffBlockedAgents(previous);
      if (!isStrongDeclined(error)) toast(settingsRefusal(error, t, t('config.saveError')), 'error');
    }
  };

  // Load model tiers once. Pre-fix the loop only seeded 5 of the 7 agents
  // (copilot_cli + ollama were missing), so when the user opened the
  // tier dropdowns for those two agents the inputs showed empty even
  // when the backend already had saved values — and a subsequent save
  // wiped the side that wasn't being edited (saveTiers reads from the
  // editing map and writes both economy + reasoning back to the API).
  useEffect(() => {
    let cancelled = false;
    nvidiaApi.models()
      .then(res => {
        if (cancelled || !res) return;
        const ids = res.models.map(m => m.id);
        setNvidiaCatalogue(ids);
        setNvidiaStatus({ online: true, count: ids.length, hasKey: res.has_key });
      })
      .catch(() => { if (!cancelled) setNvidiaStatus({ online: false, count: 0, hasKey: false }); });
    return () => { cancelled = true; };
  }, []);

  useEffect(() => {
    let cancelled = false;
    configApi.getModelTiers().then(tiers => {
      if (tiers && !cancelled) setTierEditing(editableTiers(tiers));
    }).catch(() => { /* the model pickers stay hidden until they are read */ });
    return () => { cancelled = true; };
  }, []);

  // A system model-error message navigates here with the agent and tier to
  // fix. The dedicated LiteLLM/Ollama cards load asynchronously, so retry
  // briefly, then focus + animate the exact agent/tier picker rather than
  // dropping the user at the top of a long settings section.
  useEffect(() => {
    if (Object.keys(tierEditing).length === 0 || catalog.loading) return;
    const target = pendingTierTarget;
    if (!target?.agentType || !['economy', 'default', 'reasoning'].includes(target.tier ?? '')) return;

    let attempts = 0;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const focusTarget = () => {
      const select = Array.from(document.querySelectorAll<HTMLElement>('[data-model-tier-agent]'))
        .find(element => element.dataset['modelTierAgent'] === target?.agentType
          && element.dataset['modelTier'] === target?.tier);
      if (!select && attempts++ < 30) {
        timer = setTimeout(focusTarget, 200);
        return;
      }
      // Found or given up on: either way this arrival is over.
      setPendingTierTarget(null);
      if (!select) return;
      select.scrollIntoView?.({ behavior: 'smooth', block: 'center' });
      select.focus({ preventScroll: true });
      select.classList.add('set-model-tier-focus');
      timer = setTimeout(() => select.classList.remove('set-model-tier-focus'), 2200);
    };
    // First attempt on the next tick: it may close the arrival (state), which
    // an effect body must not do synchronously.
    timer = setTimeout(focusTarget, 0);
    return () => { if (timer) clearTimeout(timer); };
  }, [tierEditing, catalog.loading, pendingTierTarget]);

  // Synchronous re-entry guard — `setInstalling(...)` is async-rendered,
  // so two fast clicks on the same install button (or two different ones)
  // would both pass the closure-stale `disabled={installing !== null}`
  // check and fire two parallel `agentsApi.install()` calls. The ref blocks
  // the second invocation before the network round-trip starts.
  const installingRef = useRef(false);
  const handleInstallAgent = async (agent: AgentDetection) => {
    if (installingRef.current) return;
    installingRef.current = true;
    setInstalling(agent.name);
    setInstallRefusal(null);
    try {
      await agentsApi.install(agent.agent_type);
      refetchAgents();
    } catch (e) {
      if (isStrongDeclined(e)) return;
      if (e instanceof ApiRequestError && (e.code === 'agent_prerequisite_missing' || e.code === 'agent_install_failed')) {
        setInstallRefusal({ agent: agent.agent_type, error: e });
        return;
      }
      // Surface the failure so the user knows the install didn't go
      // through (network glitch, permission issues, …). Mirrors the
      // uninstall path's toast pattern just below.
      toast(t('config.installFailed', agent.name, userError(e)), 'error');
    } finally {
      installingRef.current = false;
      setInstalling(null);
    }
  };

  /** Compact, header-mounted like the mention colour: every card already has a
   *  slot for it, including Ollama's and LiteLLM's dedicated ones. */
  const renderConcurrencyControl = (agentType: AgentType) => {
    const slot = AGENT_CONCURRENCY[agentType];
    if (!slot) return null;
    const current = agentAccess?.[slot.key]?.concurrency ?? null;
    return (
      <label
        className="set-agent-concurrency-control"
        title={t('agents.concurrencyHint')}
      >
        <Layers size={12} aria-hidden="true" />
        <span>{t('agents.concurrency')}</span>
        <input
          type="number"
          min={1}
          max={20}
          // Empty = the family default, which for a remote provider IS
          // unlimited. Never 0: "never run" is what disabling the agent is for.
          placeholder={slot.fallback === null ? '\u221e' : String(slot.fallback)}
          value={current ?? ''}
          aria-label={t('agents.concurrency')}
          data-testid={`agent-concurrency-${agentType}`}
          onChange={async (event) => {
            const raw = event.target.value.trim();
            const parsed = Number(raw);
            if (raw !== '' && !Number.isFinite(parsed)) return;
            const next = raw === '' ? null : Math.min(20, Math.max(1, parsed));
            try {
              await configApi.setAgentConcurrency({ agent: agentType, concurrency: next });
            } catch (err) {
              console.warn('Settings action failed:', err);
              toast(t('common.actionFailed', settingsRefusal(err, t, userError(err))), 'error');
            }
            refetchAgentAccess();
          }}
        />
      </label>
    );
  };

  /** KT-1693 — what continues a turn this agent cannot serve (rate limit, quota,
   *  outage, not signed in), one row per mode the agent has. Every installed
   *  agent has them, OpenCode included. */
  const renderFallbackControl = (agentType: AgentType, slots: {
    pickers?: Partial<Record<FallbackMode, ReactNode>>;
    extras?: Partial<Record<FallbackMode, ReactNode>>;
    tools?: ReactNode;
    hint?: ReactNode;
  } = {}) => {
    if (agentType === 'Custom') return null;
    const { overview, options, tiers, catalog, refetch } = fallbackData;
    const modes = modesOf(agentType, tiers, catalog);
    // Ollama always shows its decision row: it has a picker even while no decision model is set.
    if (agentType === 'Ollama' && !modes.some(row => row.mode === 'decision')) {
      const at = modes.findIndex(row => row.mode === 'image' || row.mode === 'video');
      modes.splice(at < 0 ? modes.length : at, 0, { mode: 'decision', model: null });
    }
    return (
      <AgentFallbackControl
        agentType={agentType}
        modes={modes}
        {...slots}
        options={options}
        chains={overview?.chains ?? []}
        {...(overview ? { cooldowns: overview.cooldowns.filter(cooldown => cooldown.agent === agentType) } : {})}
        onClearCooldown={clearCooldown}
        onOpenAgent={(source) => {
          setExpandedAgents((current) => new Set(current).add(source));
          document.querySelector(`[data-agent-type="${source}"]`)?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
        }}
        onChange={async (mode, next) => {
          await configApi.setAgentFallback({ agent: agentType, mode, fallback: next });
          refetchAgentAccess();
          refetch();
        }}
      />
    );
  };

  /** Inherited media fallbacks link to the tab that owns them. */
  const openConnection = (connection: string) => {
    if (connection === COMFYUI_OWNER) {
      document.querySelector('[data-agent-type="ComfyUI"]')?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
      return;
    }
    setConnectionTarget({ id: connection });
  };

  /** KT-1706 — one image or video row of ComfyUI or of a connection, with its fallback. */
  const renderMediaRow = (owner: string, mode: FallbackMode, model: ReactNode) => {
    const view = fallbackData.overview?.media?.find(row => row.owner === owner && row.mode === mode);
    return (
      <ConnectionFallbackRow
        key={`${owner}-${mode}`}
        testId={`connection-fallback-${owner}-${mode}`}
        mode={mode}
        owner={owner}
        model={model}
        {...(view === undefined ? {} : { view })}
        options={buildMediaOptions(mediaConnections, comfyMedia, 'ComfyUI')}
        onOpenConnection={openConnection}
        onChange={async next => {
          await configApi.setConnectionFallback({ owner, mode, fallback: next });
          fallbackData.refetch();
        }}
      />
    );
  };

  /** The « Models and fallbacks » block of ComfyUI: its image and video rows. */
  const renderComfyBlock = (pickers: Record<'image' | 'video', ReactNode>) => (
    <div className="set-agent-fallback" data-testid="agent-fallback-comfyui">
      <div className="set-agent-fallback-row" title={t('agents.fallbackHint')}>
        <Shuffle size={12} aria-hidden="true" />
        <span>{t('agents.modelsAndFallbacks')}</span>
      </div>
      {renderMediaRow(COMFYUI_OWNER, 'image', pickers.image)}
      {renderMediaRow(COMFYUI_OWNER, 'video', pickers.video)}
    </div>
  );

  const renderConnectionBlock = (connection: ExternalApiConnectionView, rows: { mode: FallbackMode; model: ReactNode }[]) => (
    <div className="set-agent-fallback" data-testid={`connection-models-${connection.id}`}>
      <div className="set-agent-fallback-row" title={t('agents.fallbackHint')}>
        <Shuffle size={12} aria-hidden="true" />
        <span>{t('agents.modelsAndFallbacks')}</span>
      </div>
      {rows.map(row => renderMediaRow(connection.id, row.mode, row.model))}
    </div>
  );

  /** "Can act in Kronn" on the Ollama card (KT-1600): on unless the operator
   *  turned it off. "On" clears the setting rather than storing `true`, so the
   *  default stays the default. LiteLLM and NVIDIA have theirs on the
   *  connection card (KT-1687). */
  const renderToolsControl = (agentType: AgentType) => {
    const slot = AGENT_CONCURRENCY[agentType];
    if (!slot) return null;
    const enabled = agentAccess?.[slot.key]?.tools_enabled !== false;
    return (
      <ToolsSwitch
        variant="field"
        subject={AGENT_LABELS[agentType]}
        checked={enabled}
        testId={`agent-tools-${agentType}`}
        onChange={async next => {
          try {
            await configApi.setAgentTools({ agent: agentType, enabled: next ? null : false });
          } catch (err) {
            console.warn('Settings action failed:', err);
            toast(t('common.actionFailed', settingsRefusal(err, t, userError(err))), 'error');
          }
          refetchAgentAccess();
        }}
      />
    );
  };

  // KT-586 — the card used to carry the agent's name twice: once as the title,
  // once inside the colour chip beside it. The title IS the colour control now,
  // so the name is said once and picking its mention colour is where you'd
  // expect it — on the name that colour applies to.
  const renderAgentNameControl = (agentType: AgentType, name: string) => {
    const color = agentColor(agentType, mentionColors);
    return (
      <label
        className="set-agent-title set-agent-title-color"
        style={{ '--mention-color': color } as CSSProperties}
        title={t('config.mentionColorFor', AGENT_LABELS[agentType])}
      >
        <span className="set-agent-title-text">{name}</span>
        <Palette size={11} aria-hidden="true" />
        <input
          type="color"
          value={color}
          onChange={event => saveMentionColor(agentType, event.target.value)}
          aria-label={t('config.mentionColorFor', AGENT_LABELS[agentType])}
          data-testid={`mention-color-${agentType}`}
        />
      </label>
    );
  };

  // KT-339 — LiteLLM and NVIDIA are no longer two standalone fleet cards: they
  // are connections in the unified External API zone rendered below. Filter
  // them out of the CLI/agent fleet list so they stop appearing separately.
  const fleetAgents = fleetOf(agents);
  // KT-586 — three ways of reaching a model, three zones. Ollama used to be a
  // special case inside the CLI loop; it is not a CLI, it is the local one.
  const allCliAgents = fleetAgents.filter(agent => agent.agent_type !== 'Ollama');
  // KT-2337 — installed CLIs get their own tab, ready ones first.
  const cliAgents = [
    ...allCliAgents.filter(isUsable),
    ...allCliAgents.filter(agent => agent.enabled && agentSetupStage(agent) === 'finish'),
    ...allCliAgents.filter(agent => !agent.enabled && agentSetupStage(agent) !== 'install'),
  ];
  const missingCliAgents = allCliAgents.filter(agent => agentSetupStage(agent) === 'install');
  const localAgents = fleetAgents.filter(agent => agent.agent_type === 'Ollama');
  // Remember a direct link while discovery runs. The install list is itself
  // a tab, so selecting it also survives the first successful install.
  const selectedCli = cliTab !== undefined && cliAgents.some(agent => agent.agent_type === cliTab) ? cliTab
    : missingCliAgents.length && (cliTab === 'install' || missingCliAgents.some(agent => agent.agent_type === cliTab))
      ? 'install' : cliAgents[0]?.agent_type ?? 'install';
  if (!cliTab && allCliAgents.length) setCliTab(selectedCli);

  // KT-2337 — one count everywhere: the agents a person can run now.
  const readyAgentCount = agents.filter(isUsable).length;

  // KT-586 — rendered from two independent columns rather than one grid, so
  // a tall card does not leave a hole beside it and expanding one never moves
  // the other column. Extracted for that reason alone: the markup is unchanged.
  /** KT-1706 — the model picker of each text mode of a CLI agent: the one place a
   *  mode's model is chosen (the card has no separate tier block). An unset mode
   *  shows the model the catalogue resolves for it, never « default model ». */
  const renderTierPickers = (agent: AgentDetection): Partial<Record<FallbackMode, ReactNode>> | undefined => {
    const agentKey = AGENT_TIER_KEY[agent.agent_type];
    if (!agentKey || !(agent.installed || agent.runtime_available)) return undefined;
    const editing = tierEditing[agentKey];
    if (!editing) return undefined;
    const target = catalog.catalog?.targets.find(view => view.runtime_target_id === modelRuntimeTargetId(agent.agent_type));
    const saveTiers = (field: ModelTier, value: string) => saveTierPreference(agentKey, field, { kind: 'model', value });

    // KT-337 — a fetched-catalogue provider needs a free-text field, not a
    // dropdown: the catalogue is long, partly uncallable, and a pasted id
    // must be accepted. The datalist offers the catalogue as suggestions
    // once loaded; the badge shows what a real probe said, because being
    // listed is NOT being usable for this provider.
    const renderCatalogueInput = (field: ModelTier) => {
      const current = editing[field] ?? '';
      const probe = current ? nvidiaProbes[current] : undefined;
      const badge = probe
        ? (probe.verdict === 'Usable' ? '✅' : probe.verdict === 'NoAnswer' ? '⏳' : '⛔')
        : '';
      const draftKey = `${agentKey}:${field}`;
      const shown = nvidiaDraft[draftKey] ?? current;
      const commit = (raw: string) => {
        const value = raw.trim();
        setNvidiaDraft(d => { const next = { ...d }; delete next[draftKey]; return next; });
        if (value !== current) saveTiers(field, value);
      };
      return (
        <div className="flex-row gap-2" key={field}>
          <input
            className="set-tier-input"
            list="nvidia-model-catalogue"
            data-model-tier-agent={agent.agent_type}
            data-model-tier={field}
            placeholder={t('config.defaultModel')}
            value={shown}
            onChange={e => {
              const next = e.target.value;
              setNvidiaDraft(d => ({ ...d, [draftKey]: next }));
              // A datalist pick lands as a complete catalogue id in one
              // change event: commit it right away instead of waiting for
              // blur. Free text keeps committing on Enter/blur so a save
              // does not fire on every keystroke.
              if ((nvidiaCatalogue ?? []).includes(next)) commit(next);
            }}
            onKeyDown={e => { if (e.key === 'Enter') commit((e.target as HTMLInputElement).value); }}
            onBlur={e => commit(e.target.value)}
            aria-label={t('disc.modelTier') + ' ' + field}
          />
          {current && (
            <Button
              variant="ghost"
              size="sm"
              title={probe ? probe.detail : t('config.nvidiaVerifyModel')}
              onClick={() => probeNvidiaModel(current)}
            >{badge || '🔍'}</Button>
          )}
        </div>
      );
    };

    const renderSelect = (field: ModelTier) => {
      if (agent.agent_type === 'Nvidia') return renderCatalogueInput(field);
      const resolved = target?.models.find(model => model.tier_assignment === field);
      const options = catalogModelOptions(target && catalog.error ? { ...target, stale: true } : target, editing[field], t, modelCostSuffix);
      const resolvedDetail = resolved?.availability === 'unavailable'
        ? ` — ${t('modelCatalog.unavailable')}` : resolved ? modelCostSuffix(resolved.model_id) : '';
      const autoLabel = resolved ? t('agents.modelAuto', resolved.model_id) : t('config.defaultModel');
      return (
        <NotInCatalogField missing={options.some(option => option.notInCatalog)} t={t}>
          {describedBy => <SearchableSelect
            className="searchable-select--compact set-agent-model-select"
            value={editing[field]}
            options={options}
            disabled={savingTiers || catalog.loading}
            onChange={value => void saveTiers(field, value)}
            label={`${t('disc.modelTier')} ${field}`}
            placeholder={editing[field] ? t('config.searchModel') : autoLabel}
            emptyLabel={t('modelCatalog.empty')}
            clearLabel={`${autoLabel}${resolvedDetail}`}
            dataModelTierAgent={agent.agent_type}
            dataModelTier={field}
            describedBy={describedBy}
          />}
        </NotInCatalogField>
      );
    };

    return {
      eco: renderSelect('economy'),
      standard: renderSelect('default'),
      advanced: renderSelect('reasoning'),
    };
  };

  /** What the catalogue says about the pickers of a card: one muted line inside its block, under the title. */
  const renderCatalogHint = (agentType: AgentType) => {
    const target = catalog.catalog?.targets.find(view => view.runtime_target_id === modelRuntimeTargetId(agentType));
    const reason = target?.last_error_reason;
    return (
      <CatalogHint
        t={t}
        loading={catalog.loading}
        failed={Boolean(catalog.error)}
        empty={!catalog.loading && !catalog.error && !target?.models.length}
        stale={Boolean(target?.stale)}
        {...(reason === undefined ? {} : { reason })}
        onReload={catalog.refetch}
      />
    );
  };

  /** KT-1706 — the one « Models and fallbacks » block of a card, under its header:
   *  one row per mode, « Mode · [model ▾] [effort ▾] → fallback ». */
  const renderModelsBlock = (agent: AgentDetection) => {
    const pickers = renderTierPickers(agent);
    const extras = pickers && renderTierEfforts(agent);
    return (
      <div className="set-agent-models-block" data-testid={`agent-models-${agent.agent_type}`}>
        {renderFallbackControl(agent.agent_type, pickers && {
          pickers,
          ...(extras === undefined ? {} : { extras }),
          tools: renderModelTools(agent),
          hint: renderCatalogHint(agent.agent_type),
        })}
      </div>
    );
  };

  /** KT-1807 — the reasoning effort of each text mode (Claude Code, Codex), drawn beside
   *  the mode's model picker: a mode's model and effort are set in the same place. */
  const renderTierEfforts = (agent: AgentDetection): Partial<Record<FallbackMode, ReactNode>> | undefined => {
    if (agent.agent_type !== 'ClaudeCode' && agent.agent_type !== 'Codex') return undefined;
    const agentKey = AGENT_TIER_KEY[agent.agent_type];
    if (!agentKey) return undefined;
    const editing = tierEditing[agentKey];
    if (!editing) return undefined;
    const target = catalog.catalog?.targets.find(view => view.runtime_target_id === modelRuntimeTargetId(agent.agent_type));

    const renderEffortSelect = (field: ModelTier) => {
      const effortField = `${field}_effort` as 'economy_effort' | 'default_effort' | 'reasoning_effort';
      const configuredModel = editing[field]
        || target?.models.find(model => model.tier_assignment === field)?.model_id;
      const entry = target?.models.find(model => model.model_id === configuredModel);
      // Match the runner's projection: unavailable and unknown
      // entries have no launchable effort modes.
      const modes = entry?.availability === 'available' ? entry.reasoning_modes : [];
      const saved = editing[effortField];
      const supported = modes.includes(saved);
      return (
        <select
          title={t('config.reasoningEffort')}
          aria-label={`${t('config.reasoningEffort')} ${field}`}
          data-model-tier-effort-agent={agent.agent_type}
          data-model-tier-effort={field}
          value={saved}
          // Even without modes, an invalid saved effort must remain clearable.
          disabled={savingTiers || catalog.loading}
          onChange={event => void saveTierPreference(agentKey, field, { kind: 'effort', value: event.target.value })}
        >
          <option value="">{t('config.defaultModel')}</option>
          {saved && !supported && <option value={saved} disabled>{saved} — {t('config.reasoningEffortUnavailable')}</option>}
          {modes.map(mode => <option value={mode} key={mode}>{mode}</option>)}
        </select>
      );
    };

    return {
      eco: renderEffortSelect('economy'),
      standard: renderEffortSelect('default'),
      advanced: renderEffortSelect('reasoning'),
    };
  };

  /** Beside the block's title: the provider's model list, the help on observed costs,
   *  and NVIDIA's catalogue loader with the datalist its model fields read. */
  const renderModelTools = (agent: AgentDetection) => {
    const agentKey = AGENT_TIER_KEY[agent.agent_type];
    const modelsUrl = agentKey ? AGENT_MODELS_URL[agentKey] : undefined;
    const nvidia = agent.agent_type === 'Nvidia';
    if (!usageReport && !modelsUrl && !nvidia) return undefined;
    return (
      <>
        {usageReport && (
          <ContextHelp title={t('config.modelCostObservedTitle')}>
            <p>{t('config.modelCostObservedHelp')}</p>
          </ContextHelp>
        )}
        {nvidia && (
          <>
            {/* One shared datalist feeds the three tier inputs. */}
            <datalist id="nvidia-model-catalogue">
              {(nvidiaCatalogue ?? []).map(id => <option key={id} value={id} />)}
            </datalist>
            <Button
              variant="ghost"
              size="sm"
              disabled={nvidiaLoading}
              title={t('config.nvidiaLoadCatalogue')}
              onClick={() => loadNvidiaCatalogue()}
            >
              {nvidiaCatalogue ? `${nvidiaCatalogue.length} ⟳` : (nvidiaLoading ? '…' : '⟳')}
            </Button>
          </>
        )}
        {modelsUrl && (
          <a href={modelsUrl} target="_blank" rel="noopener noreferrer" title={t('config.viewModels')}>
            <ExternalLink size={8} aria-hidden="true" /> {t('config.viewModels')}
          </a>
        )}
      </>
    );
  };

  const renderAgentPanel = (agent: AgentDetection) => {
          // KT-339 — LiteLLM, NVIDIA and any other OpenAI-compatible service are
          // now named connections in the unified External API zone below, so the
          // fleet loop never renders them as their own cards.
          const hasAccessLevel = supportsAccessLevel(agent.agent_type);
          const tokenField: Record<string, { key: string; hint: string; url: string }> = {
            ClaudeCode: { key: 'anthropic', hint: 'ANTHROPIC_API_KEY', url: 'https://console.anthropic.com/settings/keys' },
            Codex: { key: 'openai', hint: 'OPENAI_API_KEY', url: 'https://platform.openai.com/api-keys' },
            GeminiCli: { key: 'google', hint: 'GEMINI_API_KEY', url: 'https://aistudio.google.com/apikey' },
            Vibe: { key: 'mistral', hint: 'MISTRAL_API_KEY', url: 'https://console.mistral.ai/api-keys' },
            CopilotCli: { key: 'github', hint: 'GH_TOKEN', url: 'https://github.com/settings/tokens' },
            // KT-337 — NVIDIA has no CLI to log into: the key IS the whole setup,
            // so the generic token field is all it needs to become usable.
            Nvidia: { key: 'nvidia', hint: 'NVIDIA_API_KEY', url: 'https://build.nvidia.com/settings/api-keys' },
          };
          const tf = tokenField[agent.agent_type];
          const authReady = agent.auth_ready !== false;
          const quotaState = providerQuotaStates?.find(state => state.provider === agent.agent_type && state.blocked);
          const quotaBlocked = quotaState !== undefined;
          const quotaResetTime = formatQuotaResetTime(quotaState?.reset_at, locale);

          const configureButton = !tf || !(agent.installed || agent.runtime_available) ? null : (
            <IconButton
              size="sm"
              variant="neutral"
              data-testid={`agent-configure-${agent.agent_type}`}
              onClick={() => toggleAgentExpanded(agent.agent_type)}
              aria-expanded={expandedAgents.has(agent.agent_type)}
              aria-controls={`agent-config-${agent.agent_type}`}
              label={t('config.agentConfigure')}
              icon={<Pencil size={11} />}
            />
          );

          // KT-2337 — keep paused and signed-out CLIs compact until they can run.
          const ready = isUsable(agent);
          const agentState: AgentCardState = !agent.enabled
            ? 'disabled'
            : agent.native_enabled === false
              ? 'native-required'
              : !authReady ? 'auth-required' : ready ? 'ready' : 'missing';
          const updateAvailable = Boolean(agent.installed && agent.version && agent.latest_version
            && isUpdateAvailable(agent.version, agent.latest_version));
          const agentMenuItems: MenuItem[] = [
            // Not installed yet but runnable through npx: Install is the header's
            // action, configuring it is still reachable here.
            ...(!agent.installed && configureButton && tf ? [{
              id: 'configure', label: t('config.agentConfigure'), icon: <Pencil size={14} />,
              testId: `agent-configure-${agent.agent_type}`,
              onSelect: () => toggleAgentExpanded(agent.agent_type),
            }] : []),
            ...(agent.installed ? [{
              id: 'toggle',
              label: agent.enabled ? t('config.toggleDisable') : t('config.toggleEnable'),
              icon: agent.enabled ? <StopCircle size={14} /> : <Play size={14} />,
              disabled: installing !== null,
              testId: `agent-toggle-${agent.agent_type}`,
              onSelect: () => void (async () => {
                try {
                  await agentsApi.toggle(agent.agent_type);
                } catch (e) { toast(settingsRefusal(e, t, String(e) || t('config.saveError')), 'error'); }
                refetchAgents();
              })(),
            }] : []),
            ...(updateAvailable ? [{
              id: 'update',
              label: t('config.agentUpdateModalTitle', agent.name),
              icon: <ArrowUpCircle size={14} />,
              hint: t('config.agentUpdateAvailableTitle', agent.version ?? '', agent.latest_version ?? ''),
              testId: `agent-update-${agent.agent_type}`,
              onSelect: () => setUpdateModalFor(agent),
            }] : []),
          ];

          return (
          <React.Fragment key={agent.name}>
          <div
            className="set-agent-row"
            data-agent-type={agent.agent_type}
            style={{ '--agent-color': agentColor(agent.agent_type, mentionColors) } as CSSProperties}
          >
            {/* KT-1925 (owner) — title, status badge, ONE action that moves the
                card forward (Install while the agent is not installed, otherwise
                Configure); every other action in the « … » menu, Uninstall last,
                red and confirmed. The concurrency field and the runtime notes are
                not header actions: they sit under it. */}
            <CardHeader
              className="set-agent-card-header"
              level={4}
              title={renderAgentNameControl(agent.agent_type, agent.name)}
              meta={<>
                <span className="set-origin-badge">{agent.origin}</span>
                {agent.version && <code className="set-code text-xs">v{agent.version}</code>}
                {agent.installed && agent.host_managed && (
                  <span className="text-2xs text-faint" title={t('config.hostManaged')}>{agent.host_label ?? t('config.hostLabel')}</span>
                )}
              </>}
              status={<>
                <span className="set-agent-status" data-state={agentState} data-testid={`agent-status-${agent.agent_type}`}>
                  <StatusBadge tone={AGENT_STATE_TONE[agentState]}>{t(AGENT_STATE_LABEL[agentState])}</StatusBadge>
                </span>
                {updateAvailable && (
                  <span className="set-agent-update" title={t('config.agentUpdateAvailableTitle', agent.version ?? '', agent.latest_version ?? '')}>
                    <StatusBadge tone="info" icon={<ArrowUpCircle size={10} />}>{agent.latest_version}</StatusBadge>
                  </span>
                )}
              </>}
              description={
                <div className="set-agent-title-row">
                  {agent.version_check_error && (
                    <span className="set-origin-badge set-agent-release-error" title={agent.version_check_error}>{t('config.releaseCheckFailed', agent.version_check_error)}</span>
                  )}
                  {agent.version_source_url && (
                    <a className="set-origin-badge" href={agent.version_source_url} target="_blank" rel="noreferrer" title={agent.version_checked_at ?? agent.version_source_url}>{t('config.releaseSource')}</a>
                  )}
                  {(() => {
                    const accountUrl = ({
                      ClaudeCode:  'https://console.anthropic.com/settings/usage',
                      Codex:       'https://platform.openai.com/usage',
                      GeminiCli:   'https://aistudio.google.com/app/usage',
                      // Vibe runs on Mistral — the workspace admin
                      // console is where you see consumption + plan
                      // limits (the user-reported correct link, the
                      // earlier `console.mistral.ai/usage` 404s).
                      Vibe:        'https://admin.mistral.ai/organization/workspaces',
                      Kiro:        'https://kiro.dev/account',
                      CopilotCli:  'https://github.com/settings/copilot',
                      Ollama:      '',
                    } as Record<string, string>)[agent.agent_type];
                    if (!accountUrl) return null;
                    return (
                      <a
                        href={accountUrl}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="set-agent-account-link"
                        title={t('config.viewAccount', agent.name)}
                        aria-label={t('config.viewAccount', agent.name)}
                      >
                        ↗ {t('config.account')}
                      </a>
                    );
                  })()}
                  {(agent.installed || agent.runtime_available) && (() => {
                    // Agents RTK doesn't support or can't hook. Mirrors
                    // `rtk_flag_for` in backend/src/api/rtk.rs and
                    // `RTK_APPLICABLE` in CompressionSection.tsx.
                    //   - Vibe: API-only (no shell to hook), "planned" in RTK docs.
                    //   - Kiro: not in RTK's supported agents list.
                    //   - CopilotCli: RTK's `--copilot` flag targets VS Code
                    //     Copilot Chat, not the `@github/copilot` CLI.
                    // Ollama has its own card and never hits this branch.
                    const notApplicable = agent.agent_type === 'Vibe'
                      || agent.agent_type === 'Kiro'
                      || agent.agent_type === 'CopilotCli';
                    if (notApplicable) {
                      return (
                        <span
                          className="set-agent-rtk-badge"
                          data-state="not-applicable"
                          title={t('config.rtk.badgeNotApplicable')}
                        >
                          {t('config.rtk.badgeNotApplicable')}
                        </span>
                      );
                    }
                    // The hook lives in the agent's personal configuration: when the
                    // owner keeps it out of the agents' launches, it does not run.
                    const ignored = !readsUserConfig
                      && RTK_HOOK_IGNORED_AGENTS.has(agent.agent_type);
                    const state = !agent.rtk_available ? 'not-installed'
                      : agent.rtk_hook_configured ? (ignored ? 'ignored' : 'active')
                      : 'missing';
                    const label = state === 'active' ? t('config.rtk.badgeActive')
                      : state === 'ignored' ? t('config.rtk.badgeIgnored')
                      : state === 'missing' ? t('config.rtk.badgeMissing')
                      : t('config.rtk.badgeNotInstalled');
                    return (
                      <a
                        href="https://github.com/rtk-ai/rtk"
                        target="_blank"
                        rel="noreferrer"
                        className="set-agent-rtk-badge"
                        data-state={state}
                        title={state === 'ignored' ? t('config.rtk.badgeIgnoredHint') : t('config.rtk.aboutLink')}
                      >
                        {label}
                      </a>
                    );
                  })()}
                </div>
              }
              actions={<>
                {agent.installed ? configureButton : (
                  <Button
                    size="sm"
                    className="set-agent-install-btn"
                    onClick={() => handleInstallAgent(agent)}
                    disabled={installing !== null || inDocker}
                    title={inDocker ? t('config.dockerInstallTooltip', agent.install_command ?? '') : undefined}
                    icon={installing === agent.name ? <Loader2 size={10} className="set-spin" /> : <Download size={10} />}
                  >
                    {installing === agent.name ? '...' : t('setup.install')}
                  </Button>
                )}
                {(agentMenuItems.length > 0 || agent.installed) && (
                  <Menu
                    label={t('settings.cardActions', agent.name)}
                    size="sm"
                    triggerTestId={`agent-menu-${agent.agent_type}`}
                    items={agentMenuItems}
                    destructiveItem={agent.installed ? {
                      id: 'uninstall',
                      label: t('config.uninstall'),
                      icon: <Trash2 size={14} />,
                      disabled: installing !== null,
                      testId: `agent-uninstall-${agent.agent_type}`,
                      onSelect: () => void (async () => {
                      if (!(await confirm({ title: t('config.uninstallConfirm', agent.name), confirmLabel: t('config.uninstall') }))) return;
                      setInstalling(agent.name);
                      try {
                        await agentsApi.uninstall(agent.agent_type);
                        const updated = await agentsApi.detect();
                        const still = updated?.find((a: AgentDetection) => a.agent_type === agent.agent_type);
                        if (still?.installed && still?.enabled) {
                          toast(t('config.uninstallFailed'), 'error');
                        }
                      } catch (error) {
                        if (!isStrongDeclined(error)) toast(t('config.uninstallFailed'), 'error');
                      } finally {
                        refetchAgents();
                        setInstalling(null);
                      }
                      })(),
                    } : undefined}
                  />
                )}
              </>}
            />
            {ready && renderConcurrencyControl(agent.agent_type) && (
              <div className="set-agent-header-fields">{renderConcurrencyControl(agent.agent_type)}</div>
            )}
                  <div className="set-agent-runtime-state">
                    {agent.agent_type === 'Nvidia' && (
                      <div className="text-xs mt-2">
                        {nvidiaStatus === null
                          ? <span className="text-ghost">…</span>
                          : !nvidiaStatus.online
                            ? <span style={{ color: 'var(--kr-danger)' }}>{t('config.nvidiaOffline')}</span>
                            : !nvidiaStatus.hasKey
                              ? <span style={{ color: 'var(--kr-warning-amber)' }}>{t('config.nvidiaKeyMissing')}</span>
                              : <span style={{ color: 'var(--kr-success)' }}>
                                  {t('liteLlm.online')} — {nvidiaStatus.count} {t('config.nvidiaCatalogueModels')}
                                </span>}
                      </div>
                    )}
                    {!agent.installed && !agent.runtime_available && (
                      <div className="text-xs text-faint mt-2">
                        <code className="set-code">{agent.install_command}</code>
                      </div>
                    )}
                    {installRefusal?.agent === agent.agent_type && (
                      <div className="set-agent-runtime-warning" role="alert" data-testid={`agent-install-refusal-${agent.agent_type}`}>
                        <AgentInstallRefusal error={installRefusal.error} t={t} />
                      </div>
                    )}
                    {(agent.path || agent.fallback_command?.length) && (
                      <div className="text-xs mt-2">
                        {t('config.agentCommand')} <code className="set-code">{agent.fallback_command
                          ? agent.fallback_command.map(arg => /\s/.test(arg) ? JSON.stringify(arg) : arg).join(' ')
                          : agent.path}</code>
                        {!agent.version && <span> — {t('config.agentVersionUnknown')}</span>}
                      </div>
                    )}
                    {agent.fallback_command && !agent.runtime_available && (
                      <div className="set-agent-runtime-warning" role="note">
                        {t('config.agentFallbackUnavailable')}
                      </div>
                    )}
                    {!agent.installed && agent.runtime_available && !agent.fallback_command && (
                      <div className="set-agent-runtime-warning" role="note">
                        {t('config.agentRuntimeAvailable')}
                      </div>
                    )}
                    {agent.runtime_warning && (
                      <div className="set-agent-runtime-warning" role="note">
                        ⚠️ {t(`agentRuntimeWarning.${agent.runtime_warning}`)}
                      </div>
                    )}
                    {agent.shadowed_installs?.map(install => (
                      <div key={install.path} className="set-agent-runtime-warning" role="note">
                        ⚠️ {t('agentRuntimeWarning.shadowedInstall', agent.path ?? '', agent.version ?? '', install.path, install.version)}
                      </div>
                    ))}
                    {quotaBlocked && (
                      <div className="set-agent-runtime-warning" role="alert">
                        <span>
                          {t('config.quotaBlocked')}
                          {quotaResetTime && (
                            <>
                              {' '}
                              <strong data-testid={`agent-quota-reset-${agent.agent_type}`}>
                                {t('config.quotaRearmableAt', quotaResetTime)}
                              </strong>
                            </>
                          )}
                        </span>
                        <Button
                          size="sm"
                          onClick={() => void rearmProviderQuota(agent.agent_type)}
                          disabled={rearmingProvider === agent.agent_type}
                        >
                          {rearmingProvider === agent.agent_type ? t('common.loading') : t('config.quotaRearm')}
                        </Button>
                      </div>
                    )}
                    {agent.native_enabled !== undefined && agent.installed && (
                      <div className="text-xs text-muted mt-2" data-testid={`agent-setup-${agent.agent_type}`}>
                        {t('config.agentInstalled')}
                        {agentState !== 'native-required' && <> · {t(agent.native_enabled ? 'config.nativeAllowed' : 'config.nativeRequired')}</>}
                        {agent.auth_ready === undefined && <> · {t('config.authUnknown')}</>}
                        {agent.auth_ready === true && agent.agent_type === 'GeminiCli' && <> · {t('config.authReady')}</>}
                      </div>
                    )}
                    {!authReady && (
                      <div className="set-agent-auth-required" role="note">
                        <AlertTriangle size={13} aria-hidden="true" />
                        <span>
                          <strong>{t('config.agentAuthRequired')}</strong>
                          {' — '}
                          {t('config.agentAuthRequiredHint')}
                        </span>
                        {agent.auth_setup_command && (
                          <Button
                            variant="ghost"
                            size="sm"
                            className="set-agent-auth-command"
                            icon={<Copy size={11} />}
                            onClick={() => {
                              void Promise.resolve()
                                .then(() => navigator.clipboard.writeText(agent.auth_setup_command ?? ''))
                                .then(() => toast(t('common.copied'), 'success'), () => toast(t('disc.idCopyFailed'), 'error'));
                            }}
                          >
                            <code>{agent.auth_setup_command}</code>
                          </Button>
                        )}
                      </div>
                    )}
                  </div>
            {ready && renderModelsBlock(agent)}
            {hasAccessLevel && (ready || (agent.installed && agent.native_enabled !== undefined)) && (
              <div className="set-agent-access-row">
                {isNativeAgent(agent.agent_type) && (
                  <NativeEnableSwitch
                    agent={agent.agent_type}
                    agentName={agent.name}
                    enabled={agent.native_enabled ?? isNativeEnabled(agentAccess, agent.agent_type)}
                    onChanged={() => { refetchAgentAccess(); refetchAgents(); }}
                    onError={message => toast(message, 'error')}
                  />
                )}
                {ready && <AgentAccessLine
                  agent={agent.agent_type}
                  agentName={agent.name}
                  view={accessView}
                  forcedInContainer={(effectiveAccess ?? []).some(
                    row => row.agent === agent.agent_type && row.full_access && row.reason === 'forced_in_container',
                  )}
                />}
              </div>
            )}
            {tf && expandedAgents.has(agent.agent_type) && (
            <div className="set-agent-card-body" id={`agent-config-${agent.agent_type}`}>
            {tf && (agent.installed || agent.runtime_available) && (() => {
              const providerKeys = tokenConfig?.keys?.filter(k => k.provider === tf.key) ?? [];
              const isDisabled = tokenConfig?.disabled_overrides?.includes(tf.key);
              const isAdding = addingKeyFor === tf.key;
              const newInput = newKeyInputs[tf.key] ?? { name: '', value: '' };
              return (
              <div className="set-agent-panel set-agent-panel-auth">
                <div className="set-agent-section-title">
                  <span>{t('config.apiKeys')}</span>
                  <a
                    href={tf.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    title={t('config.getKey')}
                  >
                    <ExternalLink size={10} />
                  </a>
                </div>
                {/* Provider-level override toggle */}
                {providerKeys.length > 0 && (
                  <div className="flex-row gap-3 mb-2">
                    <Key size={10} className="text-ghost flex-shrink-0" />
                    <IconButton
                      size="sm"
                      label={isDisabled ? t('config.enableOverride') : t('config.disableOverride')}
                      onClick={async () => {
                        try { await configApi.toggleTokenOverride(tf.key); } catch (err) { console.warn('Settings action failed:', err); toast(t('common.actionFailed', settingsRefusal(err, t, userError(err))), 'error'); }
                        refetchTokens();
                      }}
                      icon={isDisabled ? <Play size={10} /> : <StopCircle size={10} />}
                    />
                    <span className="text-xs" style={{ color: isDisabled ? 'var(--kr-text-ghost)' : 'rgba(var(--kr-success-rgb), 0.6)' }}>
                      {isDisabled ? t('config.overrideDisabled') : t('config.overrideActive')}
                    </span>
                  </div>
                )}

                {/* Existing keys list */}
                {providerKeys.map(k => {
                  const isVis = tokenVisible.has(k.id);
                  return (
                  <div key={k.id} className="set-key-row" style={{ opacity: isDisabled ? 0.4 : 1 }}>
                    {k.active ? (
                      <Check size={9} style={{ color: 'rgba(var(--kr-success-rgb), 0.7)' }} className="flex-shrink-0" />
                    ) : (
                      <IconButton size="sm" label={t('config.activateKey')}
                        onClick={async () => { try { await configApi.activateApiKey(k.id); } catch (err) { console.warn('Settings action failed:', err); toast(t('common.actionFailed', settingsRefusal(err, t, userError(err))), 'error'); } refetchTokens(); }}
                        icon={<Circle size={9} />} />
                    )}
                    <span className="text-xs text-tertiary truncate" style={{ minWidth: 60 }}>
                      {k.name}
                    </span>
                    <span
                      className={`set-token-badge ${isVis ? 'mono' : ''}`}
                      data-disabled={isDisabled}
                    >
                      {isVis ? k.masked_value : k.masked_value.replace(/[^.]/g, '\u2022')}
                    </span>
                    <IconButton size="sm" label={isVis ? t('config.apiKey.hide') : t('config.apiKey.show')}
                      onClick={() => setTokenVisible(prev => {
                        const next = new Set(prev);
                        if (next.has(k.id)) next.delete(k.id); else next.add(k.id);
                        return next;
                      })}
                      icon={isVis ? <EyeOff size={9} /> : <Eye size={9} />} />
                    <IconButton size="sm" variant="danger" label={t('config.deleteKey')}
                      onClick={async () => {
                        if (await confirm({ title: t('config.deleteKeyConfirm').replace('{0}', k.name), confirmLabel: t('config.deleteKey') })) {
                          try { await configApi.deleteApiKey(k.id); } catch (err) { if (!isStrongDeclined(err)) { console.warn('Settings action failed:', err); toast(t('common.actionFailed', settingsRefusal(err, t, userError(err))), 'error'); } }
                          refetchTokens();
                        }
                      }}
                      icon={<Trash2 size={9} />} />
                  </div>
                  );
                })}

                {/* No keys yet */}
                {providerKeys.length === 0 && !isAdding && (
                  <div className="flex-row gap-4" style={{ paddingLeft: 16 }}>
                    <Key size={10} className="text-ghost flex-shrink-0" />
                    <span className="text-xs text-faint">{t('config.localAuth')}</span>
                  </div>
                )}

                {/* Add key button / form */}
                {isAdding ? (
                  <div className="flex-row gap-3" style={{ padding: '4px 0 2px 16px' }}>
                    <input
                      aria-label={t('config.keyName')}
                      type="text"
                      className="set-input set-input-xs"
                      style={{ width: 100 }}
                      placeholder={t('config.keyName')}
                      value={newInput.name}
                      onChange={e => setNewKeyInputs(prev => ({ ...prev, [tf.key]: { ...newInput, name: e.target.value } }))}
                    />
                    <input
                      aria-label={t('config.apiKey.label')}
                      type="password"
                      className="set-input set-input-xs flex-1"
                      style={{ maxWidth: 180 }}
                      placeholder={tf.hint}
                      value={newInput.value}
                      onChange={e => setNewKeyInputs(prev => ({ ...prev, [tf.key]: { ...newInput, value: e.target.value } }))}
                    />
                    {newInput.value && (
                      <IconButton size="sm" variant="neutral" label={t('config.apiKey.save')} icon={<Save size={10} />}
                        onClick={async () => {
                          try {
                            await configApi.saveApiKey({
                              id: null,
                              name: newInput.name || t('config.defaultKeyName'),
                              provider: tf.key,
                              value: newInput.value,
                            });
                            setNewKeyInputs(prev => ({ ...prev, [tf.key]: { name: '', value: '' } }));
                            setAddingKeyFor(null);
                            refetchTokens();
                            if (await confirm({ title: t('config.syncTokensConfirm'), confirmLabel: t('config.syncTokensAction'), cancelLabel: t('config.syncTokensSkip'), tone: 'primary' })) {
                              const synced = await configApi.syncAgentTokens();
                              if (synced.length > 0) {
                                toast(t('config.syncTokensDone').replace('{0}', synced.join(', ')), 'success');
                              } else {
                                toast(t('config.syncTokensNone'), 'info');
                              }
                            }
                          } catch (e) { if (!isStrongDeclined(e)) toast(settingsRefusal(e, t, String(e) || t('config.saveError')), 'error'); }
                        }} />
                    )}
                    <IconButton size="sm" variant="neutral" onClick={() => setAddingKeyFor(null)} label={t('common.cancel')} icon={<X size={10} />} />
                  </div>
                ) : (
                  <Button
                    variant="ghost"
                    size="sm"
                    className="set-agent-add-key"
                    icon={<Plus size={9} />}
                    onClick={() => {
                      setAddingKeyFor(tf.key);
                      setNewKeyInputs(prev => ({
                        ...prev,
                        [tf.key]: { name: providerKeys.length === 0 ? t('config.defaultKeyName') : '', value: '' },
                      }));
                    }}
                  >
                    {t('config.addKey')}
                  </Button>
                )}
              </div>
              );
            })()}
            </div>
            )}
          </div>
          </React.Fragment>
          );
  };

  // KT-1923 — the local models, the media sources, the compression and the
  // catalogue are sections of Settings of their own; with `sections` the page
  // places them, without it they stay inside this one, as before.
  const split = sections !== undefined;
  const compressionPart = (
    <CompressionSection
      agents={agents}
      onActivated={refetchAgents}
      toast={toast}
      {...(readsUserConfig ? {} : { ignoredAgents: RTK_HOOK_IGNORED_AGENTS })}
      t={t}
    />
  );
  const localRows = localAgents.map(agent => (
              <div
                key={agent.agent_type}
                className="set-agent-row set-agent-row-ollama"
                data-agent-type={agent.agent_type}
                style={{ '--agent-color': agentColor('Ollama', mentionColors) } as CSSProperties}
              >
                <OllamaCard
                  t={t}
                  modelCostSuffix={modelCostSuffix}
                  color={agentColor('Ollama', mentionColors)}
                  reveal={pendingTierTarget?.agentType === 'Ollama' ? pendingTierTarget : revealAgent?.agentType === 'Ollama' ? revealAgent : null}
                  title={renderAgentNameControl('Ollama', 'Ollama')}
                  headerAccessory={renderConcurrencyControl('Ollama')}
                  modelsBlock={(pickers, hint) => renderFallbackControl('Ollama', { pickers, hint })}
                  toolsControl={renderToolsControl('Ollama')}
                />
              </div>
  ));
  // KT-1381 — local images and videos, next to the local chat models.
  const comfyRow = (
            <div className="set-agent-row set-agent-row-ollama" data-agent-type="ComfyUI">
              <ComfyUiCard t={t} modelsBlock={renderComfyBlock} />
            </div>
  );
  // After the modes: a catalogue is what the modes draw from, not a
  // fourth way of reaching a model.
  const cataloguePart = <ModelCatalogSection sharedCatalog={catalog} />;

  const agentsPart = (
    <div className="set-agents-section">
        {confirmDialog}
        {(() => {
          const isWSL = agents.some(a => a.host_label === 'WSL');
          const hasDockerAgent = agents.some(a => a.installed && !a.host_managed);
          return isWSL && hasDockerAgent ? (
            <div className="set-wsl-warning">
              <AlertTriangle size={12} className="text-warning flex-shrink-0" style={{ marginTop: 2 }} />
              <span className="text-sm text-tertiary" style={{ lineHeight: 1.4 }}>{t('config.wslWarning')}</span>
            </div>
          ) : null;
        })()}

        <section className="set-agent-defaults" data-testid="agent-defaults">
          <div className="set-agent-defaults-head">
            <div>
              <div className="font-semibold text-base">{t('config.agentDefaultsTitle')}</div>
              <p className="set-hint">{t('config.agentDefaultsHint')}</p>
            </div>
          </div>
          <div className="set-agent-defaults-grid">
            <div className="set-agent-default-card" data-testid="default-tier-section">
              <div className="set-agent-default-title">
                <Gauge size={15} aria-hidden="true" />
                <span>{t('config.defaultTierLabel')}</span>
              </div>
              <p>{t('config.defaultTierHint')}</p>
              <div className="set-agent-choice-list" role="radiogroup" aria-label={t('config.defaultTierLabel')}>
                {(['economy', 'default', 'reasoning'] as const).map(tier => {
                  const labels = {
                    economy: t('disc.tier.economy'),
                    default: t('disc.tier.default'),
                    reasoning: t('disc.tier.reasoning'),
                  };
                  const icons = {
                    economy: '⚡',
                    default: '🎯',
                    reasoning: '🧠',
                  };
                  const active = defaultTier === tier;
                  return (
                    <button
                      key={tier}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className="set-agent-choice"
                      data-active={active}
                      data-testid={`default-tier-btn-${tier}`}
                      onClick={() => saveDefaultTier(tier)}
                      disabled={defaultTier === null}
                    >
                      <span className="set-agent-choice-mark" aria-hidden="true" />
                      <span>
                        <strong>
                          <span className="set-agent-choice-icon" aria-hidden="true">{icons[tier]}</span>
                          {labels[tier]}
                        </strong>
                        <small>{t(`config.defaultTier.${tier}Hint`)}</small>
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="set-agent-default-card" data-testid="default-summary-section">
              <div className="set-agent-default-title">
                <FileText size={15} aria-hidden="true" />
                <span>{t('config.defaultSummaryLabel')}</span>
                <ContextHelp title={t('config.defaultSummaryInfoTitle')} align="end">
                  <p>{t('config.defaultSummaryInfoHistory')}</p>
                  <p>{t('config.defaultSummaryInfoMcp')}</p>
                </ContextHelp>
              </div>
              <p>{t('config.defaultSummaryHint')}</p>
              <div className="set-agent-choice-list" role="radiogroup" aria-label={t('config.defaultSummaryLabel')}>
                {(['Off', 'OnDemand'] as const).map(strategy => {
                  const labels = {
                    Off: t('config.summaryOff'),
                    OnDemand: t('config.summaryOnDemand'),
                  };
                  const active = defaultSummaryStrategy === strategy;
                  return (
                    <button
                      key={strategy}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className="set-agent-choice"
                      data-active={active}
                      data-testid={`default-summary-btn-${strategy.toLowerCase()}`}
                      onClick={() => saveDefaultSummary(strategy)}
                      disabled={defaultSummaryStrategy === null}
                    >
                      <span className="set-agent-choice-mark" aria-hidden="true" />
                      <span>
                        <strong>
                          {labels[strategy]}
                        </strong>
                        <small>{t(`config.defaultSummary.${strategy.toLowerCase()}Hint`)}</small>
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>

            <div
              id="settings-agent-handoffs"
              className="set-agent-default-card set-agent-handoff-card"
              data-testid="agent-handoff-section"
            >
              <div className="set-agent-default-title">
                <GitFork size={15} aria-hidden="true" />
                <span>{t('config.agentHandoffTitle')}</span>
                <button
                  type="button"
                  className="set-agent-handoff-toggle"
                  data-enabled={agentHandoffsEnabled === true}
                  aria-pressed={agentHandoffsEnabled === true}
                  disabled={agentHandoffsEnabled === null}
                  onClick={() => void saveAgentHandoffsEnabled(!agentHandoffsEnabled)}
                >
                  <span>{agentHandoffsEnabled ? t('config.agentHandoffOn') : t('config.agentHandoffOff')}</span>
                  <span className="set-toggle-track" data-on={agentHandoffsEnabled === true}>
                    <span className="set-toggle-thumb" data-on={agentHandoffsEnabled === true} />
                  </span>
                </button>
              </div>
              {agentHandoffsEnabled === true && (
                <div className="set-agent-handoff-expanded" data-testid="agent-handoff-details">
                  <p>{t('config.agentHandoffHint')}</p>
                  <label className="set-agent-handoff-limit">
                    <span>{t('config.agentHandoffPaidLimit')}</span>
                    <select
                      value={agentHandoffPaidUnlimited ? 'unlimited' : String(agentHandoffPaidLimit)}
                      onChange={event => void saveAgentHandoffPaidLimit(
                        event.target.value === 'unlimited' ? 'unlimited' : Number(event.target.value),
                      )}
                    >
                      {[0, 1, 2, 3, 4, 5].map(limit => (
                        <option key={limit} value={limit}>
                          {limit === 0
                            ? t('config.agentHandoffPaidLimitZero')
                            : tp('config.agentHandoffPaidLimit', limit)}
                        </option>
                      ))}
                      <option value="unlimited">{t('config.agentHandoffPaidLimitUnlimited')}</option>
                    </select>
                    <small>{t('config.agentHandoffPaidLimitHint')}</small>
                  </label>
                  {agentHandoffPaidUnlimited && (
                    <div className="set-agent-handoff-warning" role="alert">
                      <AlertTriangle size={16} aria-hidden="true" />
                      <span>
                        <strong>{t('config.agentHandoffUnlimitedWarningTitle')}</strong>
                        <small>{t('config.agentHandoffUnlimitedWarning')}</small>
                      </span>
                    </div>
                  )}
                  <div className="set-agent-handoff-targets">
                    <div className="set-agent-handoff-targets-copy">
                      <strong>{t('config.agentHandoffTargetsTitle')}</strong>
                      <small>{t('config.agentHandoffTargetsHint')}</small>
                    </div>
                    <div className="set-agent-handoff-target-grid">
                      {/* KT-2337 — only an agent that can run is offered; a blocked
                          choice stays saved for when it is installed. */}
                      {agents.filter(isUsable).length === 0 && (
                        <p className="set-hint" data-testid="agent-handoff-targets-none">{t('config.agentHandoffTargetsNone')}</p>
                      )}
                      {agents.filter(isUsable).map(agent => {
                        const allowed = !agentHandoffBlockedAgents.includes(agent.agent_type);
                        const local = agent.agent_type === 'Ollama';
                        return (
                          <button
                            key={agent.agent_type}
                            type="button"
                            className="set-agent-handoff-target"
                            data-allowed={allowed}
                            aria-pressed={allowed}
                            onClick={() => void saveAgentHandoffTarget(agent.agent_type, !allowed)}
                          >
                            <span className="set-agent-handoff-target-check" aria-hidden="true">
                              {allowed ? <Check size={11} /> : <X size={11} />}
                            </span>
                            <span>
                              <strong>{AGENT_LABELS[agent.agent_type] ?? agent.name}</strong>
                              <small>{t(local ? 'config.agentHandoffTargetLocal' : 'config.agentHandoffTargetPaid')}</small>
                            </span>
                            <span className="set-agent-handoff-target-state">
                              {t(allowed
                                ? 'config.agentHandoffTargetAllowed'
                                : 'config.agentHandoffTargetBlocked')}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                  <div className="set-agent-handoff-cli-note" role="note">
                    <Info size={15} aria-hidden="true" />
                    <span>
                      <strong>{t('config.agentHandoffCliTitle')}</strong>
                      <small>{t('config.agentHandoffCliHint')}</small>
                    </span>
                  </div>
                </div>
              )}
            </div>
          </div>
        </section>

        {!split && (
          <div className="set-agent-economy-grid">
            {compressionPart}
            {usagePanel}
          </div>
        )}

        <div className="set-agent-list-head">
          <div>
            <div className="set-agent-list-title">
              <span className="font-semibold text-base">{t('config.agentFleetTitle')}</span>
              <span className="set-agent-active-count" data-testid="agent-ready-count">{tp('config.agentReadyCount', readyAgentCount)}</span>
            </div>
            <p className="set-hint">{t('config.agentFleetHint')}</p>
            {/* KT-2335 — said once for the fleet, for the agents that run through their fallback. */}
            {fleetAgents.some(agent => !agent.installed && agent.runtime_available && agent.fallback_command) && (
              <p className="set-agent-runtime-warning" role="note">{t('agentRuntimeWarning.npxFallback')}</p>
            )}
          </div>
          <div className="set-agent-list-actions">
            <Button
              size="sm"
              icon={<FolderSearch size={10} />}
              onClick={async () => {
                try {
                  const res = await configApi.discoverKeys();
                  if (res.imported_count > 0) {
                    toast(t('config.discoverKeysFound').replace('{0}', String(res.discovered.length)).replace('{1}', String(res.imported_count)), 'success');
                    refetchTokens();
                  } else if (res.discovered.length > 0) {
                    toast(t('config.discoverKeysFound').replace('{0}', String(res.discovered.length)).replace('{1}', '0'), 'info');
                  } else {
                    toast(t('config.discoverKeysNone'), 'info');
                  }
                } catch (error) { toast(settingsRefusal(error, t, t('config.discoverKeysNone')), 'error'); }
              }}
            >
              {t('config.discoverKeys')}
            </Button>
            <IconButton size="sm" variant="neutral" onClick={() => void recheckVersions()} disabled={checkingVersions} label={t('config.recheckVersions')} icon={<RefreshCw size={12} />} />
          </div>
        </div>

        {observedCostModels.length > 0 && (
          <div className="set-agent-cost-display" data-testid="model-cost-display">
            <div className="set-agent-cost-display-copy">
              <strong>
                {t('config.modelCostDisplayTitle')}{' '}
                <a
                  href={CCUSAGE_GITHUB_URL}
                  target="_blank"
                  rel="noreferrer"
                  className="set-compression-link"
                >
                  ccusage <ExternalLink size={10} />
                </a>
              </strong>
              <span>{t('config.modelCostDisplayHint')}</span>
            </div>
            <div className="set-agent-cost-display-controls">
              <div
                className="set-agent-cost-mode"
                role="radiogroup"
                aria-label={t('config.modelCostDisplayTitle')}
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={costDisplayMode === 'absolute'}
                  data-active={costDisplayMode === 'absolute'}
                  data-testid="model-cost-mode-absolute"
                  onClick={() => setCostDisplayMode('absolute')}
                >
                  {t('config.modelCostModeAbsolute')}
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={costDisplayMode === 'relative'}
                  data-active={costDisplayMode === 'relative'}
                  data-testid="model-cost-mode-relative"
                  disabled={relativeReferenceModels.length === 0}
                  onClick={() => setCostDisplayMode('relative')}
                >
                  {t('config.modelCostModeRelative')}
                </button>
              </div>
              {costDisplayMode === 'relative' && effectiveReferenceModel && (
                <label className="set-agent-cost-reference">
                  <span>{t('config.modelCostReference')}</span>
                  <select
                    value={effectiveReferenceModel}
                    onChange={event => setCostReferenceModel(event.target.value)}
                    data-testid="model-cost-reference"
                  >
                    {relativeReferenceModels.map(model => (
                      <option key={model.model} value={model.model}>
                        {model.model} · ≈ {formatObservedCost(model.cost)}/M
                      </option>
                    ))}
                  </select>
                </label>
              )}
            </div>
          </div>
        )}

        {inDocker && (
          <div className="set-agent-runtime-warning" role="note">
            ⚠️ {t('config.dockerInstallNote')}
          </div>
        )}

        <section className="set-agent-mode" data-mode="cli" data-testid="agent-mode-cli">
          <div className="set-agent-mode-head">
            <span className="set-external-api-heading-icon" aria-hidden="true"><Terminal size={17} /></span>
            <span className="set-external-api-heading-copy">
              <strong>{t('config.modeCliTitle')}</strong>
              <small>{t('config.modeCliHint')}</small>
            </span>
          </div>
          {cliAgents.length === 0 && (
            <p className="set-agent-none-ready" role="note" data-testid="agent-cli-none-ready">{t('config.agentsNoneReady')}</p>
          )}
          {allCliAgents.length > 0 && (
            <Tabs
              className="set-agent-tabs"
              label={t('config.modeCliTitle')}
              value={selectedCli}
              onChange={setCliTab}
              keepMounted
              tabs={[
                ...cliAgents.map(agent => ({
                  id: agent.agent_type,
                  label: agent.name,
                  icon: <Circle size={10} stroke="none" fill={agentColor(agent.agent_type, mentionColors)} />,
                  panel: renderAgentPanel(agent),
                })),
                ...(missingCliAgents.length ? [{
                  id: 'install',
                  label: t('config.agentsToInstallTitle'),
                  icon: <Download size={14} />,
                  badge: missingCliAgents.length,
                  panel: (
                    <div className="set-agent-install-list" data-testid="agent-install-list">
                      <p className="set-agent-install-hint">{t('config.agentsToInstallHint')}</p>
                      <ul>
                        {missingCliAgents.map(agent => (
                          <li
                            key={agent.agent_type}
                            id={`agent-config-${agent.agent_type}`}
                            className="set-agent-install-row"
                            data-agent-type={agent.agent_type}
                            data-testid={`agent-install-row-${agent.agent_type}`}
                          >
                            <span className="set-agent-install-name">
                              <strong>{agent.name}</strong>
                              <span className="set-origin-badge">{agent.origin}</span>
                            </span>
                            <small className="set-agent-install-pitch">{t(`config.agentPitch.${agent.agent_type}`)}</small>
                            {agent.install_command ? (
                              <span className="set-agent-install-command">
                                <code className="set-code" title={agent.install_command}>{agent.install_command}</code>
                                <IconButton
                                  size="sm"
                                  variant="neutral"
                                  label={t('config.agentInstallCopy', agent.name)}
                                  icon={<Copy size={11} />}
                                  onClick={() => {
                                    navigator.clipboard.writeText(agent.install_command ?? '').then(
                                      () => toast(t('common.copied'), 'success'),
                                      () => toast(agent.install_command ?? '', 'info'),
                                    );
                                  }}
                                />
                              </span>
                            ) : <span aria-hidden="true" />}
                            <Button
                              size="sm"
                              className="set-agent-install-btn"
                              onClick={() => handleInstallAgent(agent)}
                              disabled={installing !== null || inDocker}
                              title={inDocker ? t('config.dockerInstallTooltip', agent.install_command ?? '') : undefined}
                              icon={installing === agent.name ? <Loader2 size={10} className="set-spin" /> : <Download size={10} />}
                              data-testid={`agent-install-${agent.agent_type}`}
                            >
                              {installing === agent.name ? '...' : t('setup.install')}
                            </Button>
                            {installRefusal?.agent === agent.agent_type && (
                              <div className="set-agent-runtime-warning set-agent-install-refusal" role="alert" data-testid={`agent-install-refusal-${agent.agent_type}`}>
                                <AgentInstallRefusal error={installRefusal.error} t={t} />
                              </div>
                            )}
                          </li>
                        ))}
                      </ul>
                    </div>
                  ),
                }] : []),
              ]}
            />
          )}
        </section>

        {!split && (
        <section className="set-agent-mode" data-mode="local" data-testid="agent-mode-local">
          <div className="set-agent-mode-head">
            <span className="set-external-api-heading-icon" aria-hidden="true"><HardDrive size={17} /></span>
            <span className="set-external-api-heading-copy">
              <strong>{t('config.modeLocalTitle')}</strong>
              <small>{t('config.modeLocalHint')}</small>
            </span>
          </div>
          <div className="set-agent-mode-content">
            {localRows}
            {comfyRow}
          </div>
        </section>
        )}

        {/* KT-339 — unified External API zone: LiteLLM, NVIDIA and any other
            OpenAI-compatible service live here as named connections. KT-586 —
            third of the three modes, so the three sit together. */}
        {/* KT-1687 — no Kronn-tools control out here: the LiteLLM and NVIDIA agent
            slots follow the switch of their default connection, in its card. */}
        <ExternalApiSection
          t={t}
          toast={toast}
          modelCostSuffix={modelCostSuffix}
          onModelTiersChanged={() => { refetchAgentAccess(); refetchAgents(); }}
          revealConnection={connectionTarget}
          modelsBlock={renderConnectionBlock}
        />

        {!split && cataloguePart}

        {/* Best practices links */}
        <div className="set-best-practices">
          <div className="flex-row gap-3 text-sm font-semibold mb-4" style={{ color: 'var(--kr-accent-text)' }}>
            <ExternalLink size={10} /> {t('config.bestPractices')}
          </div>
          <div className="flex-wrap text-xs" style={{ gap: '6px 16px' }}>
            <a href="https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents" target="_blank" rel="noopener noreferrer">{t('config.bestPractices.anthropic')}</a>
            <a href="https://help.openai.com/en/articles/6654000-best-practices-for-prompt-engineering-with-the-openai-api" target="_blank" rel="noopener noreferrer">{t('config.bestPractices.openai')}</a>
            <a href="https://help.mistral.ai/en/articles/347476-how-to-write-good-instructions-for-my-agent" target="_blank" rel="noopener noreferrer">{t('config.bestPractices.mistral')}</a>
            <a href="https://ai.google.dev/gemini-api/docs/prompting-strategies" target="_blank" rel="noopener noreferrer">{t('config.bestPractices.google')}</a>
            <a href="https://kiro.dev/docs/cli/custom-agents/configuration-reference/" target="_blank" rel="noopener noreferrer">{t('config.bestPractices.kiro')}</a>
          </div>
        </div>

      {/* Per-agent update modal — opened from the freshness pill on a
       *  given agent row. Surfaces the same install_command the backend
       *  uses for fresh installs (npm/curl/uv tool install scripts are
       *  idempotent — re-running upgrades in place). */}
      {updateModalFor && (
        <div className="dash-modal-overlay" onClick={() => setUpdateModalFor(null)}>
          <div
            className="dash-modal set-compression-modal"
            onClick={e => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-labelledby="agent-update-title"
            onKeyDown={e => { if (e.key === 'Escape') setUpdateModalFor(null); }}
          >
            <div className="dash-modal-header">
              <h3 id="agent-update-title" className="dash-modal-title">
                {t('config.agentUpdateModalTitle', updateModalFor.name)}
              </h3>
              <IconButton onClick={() => setUpdateModalFor(null)} label={t('common.close')} icon={<X size={16} />} />
            </div>
            <div className="set-compression-modal-body">
              <p>
                {t('config.agentUpdateModalBody',
                  updateModalFor.version ?? '?',
                  updateModalFor.latest_version ?? '?')}
              </p>
              <div className="set-compression-install-label">{t('config.rtk.installCommand')}</div>
              <pre className="set-compression-install-cmd">{updateModalFor.install_command ?? ''}</pre>
              <CopyButton form="text" variant="ghost" size="sm" label={t('common.copy')} text={updateModalFor.install_command ?? ''} />
            </div>
          </div>
        </div>
      )}
    </div>
  );

  if (!split) return agentsPart;
  return sections({
    agents: agentsPart,
    localModels: <div className="set-agent-mode-content" data-testid="agent-mode-local">{localRows}</div>,
    media: <div className="set-agent-mode-content" data-testid="agent-mode-media">{comfyRow}</div>,
    compression: compressionPart,
    catalogue: cataloguePart,
  });
}
