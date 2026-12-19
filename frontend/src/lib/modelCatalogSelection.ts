import type { SearchableSelectOption } from '../components/SearchableSelect';
import type { ExternalApiTierCheck } from './api';
import type { AgentType, CatalogModelEntry, ModelCatalogSnapshot, ModelCatalogView, ModelTier, ModelTierConfig, ModelTiersConfig } from '../types/generated';
import { modelForAgentTier } from './constants';
import { entryReasonText, type ServerReason } from './serverReason';

export interface CatalogAgentTarget {
  agent: AgentType;
  connectionId?: string | null;
  modelTiers?: ModelTierConfig;
}

/** Resolve configuration and catalogue in one exact runtime namespace. */
export function resolveCatalogTier(
  snapshot: ModelCatalogSnapshot | null,
  target: CatalogAgentTarget,
  tier: ModelTier,
  familyTiers?: ModelTiersConfig | null,
  explicitModel?: string | null,
) {
  const runtimeId = modelRuntimeTargetId(target.agent, target.connectionId);
  const view = snapshot?.targets.find(candidate => candidate.runtime_target_id === runtimeId);
  const http = Boolean(target.connectionId) || ['Ollama', 'LiteLlm', 'Nvidia'].includes(target.agent);
  const configured = explicitModel?.trim() || target.modelTiers?.[tier]
    || (http ? target.modelTiers?.default : null)
    || (target.connectionId ? '' : modelForAgentTier(target.agent, tier, familyTiers, ''));
  const entry = catalogTierEntry(view, tier, configured, http);
  // The backend's launch verdict, computed by the preflight's own decision.
  // It applies only when it judged the same model this picker resolves.
  const verdict = target.connectionId ? undefined : view?.tier_verdicts?.find(candidate =>
    candidate.tier === tier && (candidate.requested_model ?? '') === (configured || entry?.model_id || ''));
  const replacementId = verdict?.launchable && verdict.effective_model
    && verdict.effective_model !== verdict.requested_model ? verdict.effective_model : null;
  const replacement = replacementId
    ? view?.models.find(model => model.model_id === replacementId) : undefined;
  const refusalSource: ServerReason | null = verdict && !verdict.launchable
    ? { detail: verdict.detail, code: verdict.detail_code, reason: verdict.reason } : null;
  const noticeSource: ServerReason | null = verdict?.launchable && verdict.notice
    ? { detail: verdict.notice, code: verdict.notice_code } : null;
  return {
    configured, entry, view,
    model: replacementId
      ? replacement?.display_alias ?? replacement?.display_name ?? replacementId
      : entry?.display_alias ?? entry?.display_name ?? entry?.model_id ?? configured,
    unavailable: verdict ? !verdict.launchable : entry?.availability === 'unavailable',
    /** Model that runs instead of the configured one, when the catalogue replaces it. */
    replacement: replacementId,
    /** Why the launch would be refused, as the preflight words it (English; the API's sentence). */
    refusal: verdict && !verdict.launchable ? verdict.detail ?? null : null,
    /** KT-2003 — the same refusal with its code, for `serverReasonText`. */
    refusalSource,
    /** Pre-launch warning that does not block, e.g. absent from the CLI's listing. */
    notice: verdict?.launchable ? verdict.notice ?? null : null,
    /** KT-2003 — the same notice with its code. */
    noticeSource,
    provenance: entry ? catalogModelProvenance(entry, view) : null,
  };
}

export type ResolvedCatalogTier = ReturnType<typeof resolveCatalogTier>;

/**
 * KT-1994 — the model id a mode runs: what the catalogue resolves for it (a
 * replacement first), else the backend's launch verdict for that tier
 * (`effective_model`, else `requested_model`). Empty when nothing declares one.
 */
export function modeModelId(resolution: ResolvedCatalogTier | null | undefined, tier: ModelTier | null): string {
  if (!resolution || tier === null) return '';
  const id = resolution.replacement || resolution.entry?.model_id || resolution.configured;
  if (id) return id;
  const verdict = resolution.view?.tier_verdicts?.find(candidate => candidate.tier === tier);
  return verdict?.effective_model || verdict?.requested_model || '';
}

/** Search the displayed target and its already-resolved identities; never refresh or select. */
export function matchesCatalogSearch(query: string, terms: Array<string | null | undefined>): boolean {
  const normalize = (value: string) => value.normalize('NFKD').replace(/\p{Diacritic}/gu, '').toLowerCase();
  return normalize(terms.filter(Boolean).join(' ')).includes(normalize(query.trim()));
}

export function catalogTargetSearchTerms(target: CatalogAgentTarget, tiers: ResolvedCatalogTier[]): Array<string | null | undefined> {
  return [target.agent, target.connectionId, modelRuntimeTargetId(target.agent, target.connectionId),
    ...tiers.flatMap(({ configured, entry }) => [configured, entry?.model_id, entry?.display_name, entry?.display_alias])];
}

// LiteLLM and NVIDIA without a chosen connection run on their canonical
// connection, whose catalogue is where their models and verdicts live.
const AGENT_RUNTIME_TARGETS: Record<AgentType, string> = {
  ClaudeCode: 'agent:claude-code', Codex: 'agent:codex', OpenCode: 'agent:opencode',
  Vibe: 'agent:vibe', GeminiCli: 'agent:gemini-cli', Kiro: 'agent:kiro',
  CopilotCli: 'agent:copilot-cli', Ollama: 'agent:ollama', LiteLlm: 'http:external-api-litellm',
  Nvidia: 'http:external-api-nvidia', Custom: 'agent:custom',
};

export function modelRuntimeTargetId(agent: AgentType, connectionId?: string | null): string {
  return connectionId ? `http:${connectionId}` : AGENT_RUNTIME_TARGETS[agent];
}

export function catalogTierEntry(
  target: ModelCatalogView | undefined,
  tier: ModelTier,
  configured: string,
  useDefaultTier = false,
): CatalogModelEntry | undefined {
  const models = target?.models.filter(model => model.runtime_target_id === target.runtime_target_id);
  // An unknown explicit identity is still explicit: never substitute another model.
  if (configured) return models?.find(model => model.model_id === configured);
  return models?.find(model => model.tier_assignment === tier)
    ?? (useDefaultTier ? models?.find(model => model.tier_assignment === 'default') : undefined);
}

export function catalogModelProvenance(model: CatalogModelEntry, target: ModelCatalogView | undefined) {
  return model.provenance === 'live' && (target?.stale || !target?.live_refresh_ok)
    ? 'cached' : model.provenance;
}

/** A model can chat unless its catalogue entry lists capabilities without
 *  `chat`; an empty list predates capability tags and stays usable. */
export function isChatCapable(capabilities: readonly string[] | null | undefined): boolean {
  return !capabilities?.length || capabilities.includes('chat');
}

export function isDecisionCapable(capabilities: readonly string[] | null | undefined): boolean {
  return Boolean(capabilities?.includes('decision'));
}

/** Whether any catalogue (local Ollama or an HTTP connection) holds a decision model. */
export function hasDecisionModel(snapshot: ModelCatalogSnapshot | null | undefined): boolean {
  return Boolean(snapshot?.targets.some(target => target.models.some(model => isDecisionCapable(model.capabilities))));
}

/** Options for a model picker. `chat` (the tiers) lists chat models;
 *  `decision` (the Decision slot) lists decision models only. */
/** A saved value absent from the catalog: the value and a marker short enough for the field. */
export const notInCatalogLabel = (value: string) => `⚠ ${value}`;

/** A model option; `notInCatalog` marks the saved value the catalog does not list. */
export type CatalogModelOption = SearchableSelectOption & { notInCatalog?: boolean };

export function catalogModelOptions(
  target: ModelCatalogView | undefined,
  configured: string,
  t: (key: string, ...args: (string | number)[]) => string,
  observedCost: (model: string) => string,
  kind: 'chat' | 'decision' = 'chat',
): CatalogModelOption[] {
  const listed = (target?.models ?? [])
    .filter(model => model.runtime_target_id === target?.runtime_target_id);
  const fits = (capabilities: readonly string[]) =>
    kind === 'chat' ? isChatCapable(capabilities) : isDecisionCapable(capabilities);
  const options: CatalogModelOption[] = listed
    .filter(model => fits(model.capabilities))
    .map(model => {
      const unavailable = model.availability === 'unavailable';
      const provenance = catalogModelProvenance(model, target);
      const cliDefault = target?.runtime_target_id === 'agent:claude-code' && model.model_id === 'default';
      const replacement = target?.alerts?.find(alert => alert.model_id === model.model_id)?.replacement;
      // A model the provider lists but refuses to serve (KT-941) says why in
      // the label itself: "listed" and "usable" are not the same thing.
      const refusal = unavailable
        && (model.unavailable_reason === 'not_found' || model.unavailable_reason === 'access_denied')
        ? ` (${t(`modelCatalog.reason.${model.unavailable_reason}`)})` : '';
      // Listed is not served: only a real answer earns the check mark.
      const mark = unavailable ? '❌ ' : model.last_answered_at ? '✅ ' : '';
      return {
        value: model.model_id,
        label: `${mark}${model.display_alias ?? model.display_name}${cliDefault ? ` — ${t('modelCatalog.cliDefault')}` : ''}${unavailable ? ` — ${t('modelCatalog.unavailable')}${refusal}` : ''}`,
        keywords: `${model.model_id} ${model.display_name} ${model.resolved_model ?? ''} ${model.description ?? ''} ${replacement ?? ''} ${model.reasoning_modes.join(' ')}`,
        description: [
          model.model_id,
          model.description,
          t(`modelCatalog.provenance.${provenance}`),
          target?.runtime_target_id === 'agent:claude-code' && ['live', 'cached'].includes(provenance)
            ? t('modelCatalog.accessUnverified') : '',
          t('modelCatalog.lastChecked', model.last_checked_at),
          !unavailable && model.last_answered_at ? t('modelCatalog.answered', model.last_answered_at) : '',
          model.reasoning_modes.length ? `${t('modelCatalog.reasoningModes')}: ${model.reasoning_modes.join(', ')}` : '',
          unavailable ? entryReasonText(t, model) || model.unavailable_reason : '',
          replacement ? t('modelCatalog.replacement', replacement) : '',
          observedCost(model.model_id) || t(`modelCatalog.costHint.${model.cost_hint ?? 'unknown'}`),
          model.privacy_note,
        ].filter(Boolean).join(' · '),
        disabled: unavailable,
      };
    });
  const nonChat = kind === 'chat' && configured
    ? listed.find(model => model.model_id === configured && !isChatCapable(model.capabilities)) : undefined;
  if (nonChat) {
    // Keep a saved choice visible so the user sees why it cannot run.
    options.push({
      value: nonChat.model_id,
      label: `❌ ${nonChat.display_alias ?? nonChat.display_name} — ${t('modelCatalog.notChatModel')}`,
      keywords: nonChat.model_id,
      description: nonChat.capabilities.join(', '),
      disabled: true,
    });
  } else if (configured && !options.some(option => option.value === configured)) {
    options.push({
      value: configured,
      label: notInCatalogLabel(configured),
      keywords: configured,
      description: t('modelCatalog.keepConfigured'),
      disabled: true,
      notInCatalog: true,
    });
  }
  return options;
}

/** What a real call proved about a model: this form's test first, then what
 *  the saved connection's catalogue remembers (KT-957). `null` = never called. */
export function modelCallVerdict(
  model: string,
  checks: Array<Pick<ExternalApiTierCheck, 'model' | 'ok' | 'status' | 'hint'>> | undefined,
  saved: CatalogModelEntry[] | undefined,
): { state: 'answered' | 'refused'; detail?: string | null } & ServerReason | null {
  const check = checks?.find(entry => entry.model === model
    && (entry.status === 'ok' || entry.status === 'not_found' || entry.status === 'access_denied'));
  if (check) return check.ok ? { state: 'answered' } : { state: 'refused', detail: check.hint };
  const entry = saved?.find(candidate => candidate.model_id === model);
  if (entry?.availability === 'unavailable'
    && (entry.unavailable_reason === 'not_found' || entry.unavailable_reason === 'access_denied')) {
    return { state: 'refused', detail: entry.unavailable_detail, code: entry.unavailable_code, reason: entry.unavailable_reason };
  }
  return entry?.last_answered_at ? { state: 'answered' } : null;
}

/** How a LiteLLM connection test's call to every listed model came out. */
export function modelSweepCounts(checks: Array<Pick<ExternalApiTierCheck, 'ok' | 'status'>> | undefined) {
  const called = checks?.length ?? 0;
  const refused = checks?.filter(check => check.status === 'not_found' || check.status === 'access_denied').length ?? 0;
  const answered = checks?.filter(check => check.ok).length ?? 0;
  return { called, answered, refused };
}
