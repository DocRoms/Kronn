// Unified "External API" settings zone (KT-339).
//
// LiteLLM and NVIDIA used to be two separate cards, but from Kronn's point of
// view they are the same thing: an OpenAI-compatible HTTP connection. This
// section replaces both with ONE list of named connections. Adding a third
// compatible service (Groq, Together, a self-hosted vLLM, …) is done entirely
// here: pick the "Other" preset, type an endpoint + key, and save. No enum
// variant, no dedicated card, no new i18n key — the form is generic.
//
// A preset only pre-fills the endpoint; the persisted connection carries its
// own endpoint, mention alias and per-tier models, so several connections
// (e.g. NVIDIA and Groq) coexist with fully independent settings.

import { Fragment, useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { externalApi } from '../../lib/api';
import { ApiRequestError } from '../../lib/apiRequestError';
import type {
  ExternalApiConnectionView,
  ExternalApiConnectionTestResult,
  ExternalApiPreset,
  UpsertExternalApiConnection,
} from '../../lib/api';
import type { CatalogModelEntry, FallbackMode } from '../../types/generated';
import { useModelCatalogSnapshot } from '../../hooks/useModelCatalogSnapshot';
import { modelCallVerdict, modelSweepCounts } from '../../lib/modelCatalogSelection';
import { serverReasonText } from '../../lib/serverReason';
import { isLocalizedRefusal, localizedRefusal, userError } from '../../lib/userError';
import type { ToastFn } from '../../hooks/useToast';
import { ContextHelp } from '../ContextHelp';
import { SearchableSelect } from '../SearchableSelect';
import { SecretField } from '../SecretField';
import { MediaAllowedModels } from './MediaAllowedModels';
import { MediaReferenceSettings } from './MediaReferenceSettings';
import {
  AlertTriangle,
  Check,
  Circle,
  Key,
  Link2,
  Loader2,
  Pencil,
  PlugZap,
  Plus,
  Save,
  Server,
  Trash2,
  Wrench,
  X,
} from 'lucide-react';
import { ToolsSwitch } from './ToolsSwitch';
import { Tabs } from '../ui/Tabs';
import { externalAgentColor } from '../../lib/externalAgentIdentity';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { CardHeader } from '../ui/CardHeader';
import { Menu } from '../ui/Menu';
import { StatusBadge } from '../ui/StatusBadge';
import { useConfirm } from '../ui/useConfirm';
import '../../pages/SettingsPage.css';
import { useT } from '../../lib/I18nContext';
import { isStrongDeclined } from '../../lib/strongConfirm';

function connectionError(error: unknown, t: ExternalApiSectionProps['t']): string {
  return isLocalizedRefusal(error) ? localizedRefusal(error, t) : userError(error);
}

interface ExternalApiSectionProps {
  revealConnection?: { id: string } | null;
  t: (key: string, ...args: (string | number)[]) => string;
  toast: ToastFn;
  modelCostSuffix?: (model: string) => string;
  onModelTiersChanged?: () => void;
  /** KT-1706 — the card's one « Models and fallbacks » block: given the row of each mode the connection
   *  serves (its model, as the card shows it) it returns the rows with their fallbacks. Without it the
   *  card keeps its plain tier list. */
  modelsBlock?: (connection: ExternalApiConnectionView, rows: { mode: FallbackMode; model: ReactNode }[]) => ReactNode;
}

/** A preset only seeds the endpoint field. `endpoint: ''` means "the user must
 *  type it" — exactly the case a brand-new compatible service falls into. */
const PRESET_ENDPOINTS: Record<ExternalApiPreset, string> = {
  lite_llm: 'http://localhost:4000',
  nvidia: 'https://integrate.api.nvidia.com',
  open_router: 'https://openrouter.ai/api/v1',
  other: '',
};

/** Mirror of the backend `ExternalApiConnectionPreset::requires_credential`:
 *  hosted NVIDIA and OpenRouter refuse an anonymous call, while a LiteLLM proxy
 *  or another self-hosted server may accept one (KT-2031). */
const presetRequiresKey = (preset: string): boolean =>
  preset === 'nvidia' || preset === 'open_router';

const TIERS = ['economy', 'default', 'reasoning'] as const;
type Tier = (typeof TIERS)[number];
const TIER_ICON: Record<Tier, string> = { economy: '⚡', default: '🎯', reasoning: '🧠' };
// Media slots are modalities, not quality tiers — hence their own list and
// their own icons, shared by the form that sets them and the card that reads
// them back so the two surfaces cannot drift apart.
// KT-1366 — the decision model is one more slot of the same kind: a
// capability, not a tier, picked the same way.
const MEDIA_MODALITIES = ['image', 'video', 'decision'] as const;
type MediaModality = (typeof MEDIA_MODALITIES)[number];
const MEDIA_ICON: Record<MediaModality, string> = { image: '🖼', video: '🎬', decision: '🧭' };
const MEDIA_FIELD = { image: 'image_model', video: 'video_model', decision: 'decision_model' } as const satisfies Record<MediaModality, string>;

interface FormState {
  display_name: string;
  mention_alias: string;
  endpoint: string;
  origin_preset: ExternalApiPreset;
  economy_model: string;
  default_model: string;
  reasoning_model: string;
  image_model: string;
  video_model: string;
  decision_model: string;
  /** Kronn tools, on by default (KT-1600). */
  tools_enabled: boolean;
  api_key: string;
  keyTouched: boolean;
}

function emptyForm(): FormState {
  return {
    display_name: '',
    mention_alias: '',
    endpoint: PRESET_ENDPOINTS.lite_llm,
    origin_preset: 'lite_llm',
    economy_model: '',
    default_model: '',
    reasoning_model: '',
    image_model: '',
    video_model: '',
    decision_model: '',
    tools_enabled: true,
    api_key: '',
    keyTouched: false,
  };
}

/** Legacy NVIDIA rows may predate the named-connection store and therefore
 *  carry no persisted endpoint. Presets are executable defaults, not merely
 *  form placeholders, so keep those migrated rows visible and editable. */
function endpointForConnection(c: ExternalApiConnectionView): string | null {
  const saved = c.endpoint?.trim();
  return saved || PRESET_ENDPOINTS[c.origin_preset] || null;
}

function formFromConnection(c: ExternalApiConnectionView): FormState {
  return {
    display_name: c.display_name,
    mention_alias: c.mention_alias,
    endpoint: endpointForConnection(c) ?? '',
    origin_preset: c.origin_preset,
    economy_model: c.economy_model ?? '',
    default_model: c.default_model ?? '',
    reasoning_model: c.reasoning_model ?? '',
    image_model: c.image_model ?? '',
    video_model: c.video_model ?? '',
    decision_model: c.decision_model ?? '',
    tools_enabled: c.tools_enabled !== false,
    api_key: '',
    keyTouched: false,
  };
}

function toPayload(form: FormState): UpsertExternalApiConnection {
  return {
    display_name: form.display_name.trim(),
    mention_alias: form.mention_alias.trim(),
    endpoint: form.endpoint.trim() || null,
    origin_preset: form.origin_preset,
    economy_model: form.economy_model.trim() || null,
    default_model: form.default_model.trim() || null,
    reasoning_model: form.reasoning_model.trim() || null,
    image_model: form.image_model.trim() || null,
    video_model: form.video_model.trim() || null,
    decision_model: form.decision_model.trim() || null,
    tools_enabled: form.tools_enabled,
    // Only send the key when the user actually typed one, so editing a
    // connection without retyping its key keeps the stored credential.
    api_key: form.keyTouched ? form.api_key : null,
  };
}

/** The model of each tier, for a LiteLLM test to call and answer per tier. */
function tierModelsForProbe(
  connection: Pick<FormState, 'economy_model' | 'default_model' | 'reasoning_model'>,
): Array<{ tier: Tier; model: string }> {
  return TIERS
    .map(tier => ({
      tier,
      model: (tier === 'economy'
        ? connection.economy_model
        : tier === 'default' ? connection.default_model : connection.reasoning_model).trim(),
    }))
    .filter(entry => entry.model);
}

function modelsForProbe(connection: Pick<FormState, 'origin_preset' | 'economy_model' | 'default_model' | 'reasoning_model'>): string[] {
  // Every preset, not just the two with a public catalogue: probing a model
  // the operator never configured is what made a working LiteLLM proxy report
  // HTTP 400 (its first listed model was not a chat deployment).
  return [...new Set([
    connection.economy_model.trim(),
    connection.default_model.trim(),
    connection.reasoning_model.trim(),
  ].filter(Boolean))];
}

/** The create/edit form. Same fields for every preset, which is what makes a
 *  new compatible service need no new code. */
function ConnectionForm({
  t,
  form,
  setForm,
  onSubmit,
  onCancel,
  submitting,
  testResult,
  testing,
  sweepProgress,
  onTest,
  onConnectionChange,
  modelCostSuffix,
  title,
  storedCredential = false,
  onRevealStored,
  savedModels,
}: {
  t: ExternalApiSectionProps['t'];
  form: FormState;
  setForm: (updater: (prev: FormState) => FormState) => void;
  onSubmit: () => void;
  onCancel: () => void;
  submitting: boolean;
  testResult: ExternalApiConnectionTestResult | null;
  testing: boolean;
  /** How far a LiteLLM test's call to every listed model has got. */
  sweepProgress?: { done: number; total: number } | null;
  onTest: () => void;
  onConnectionChange: (updater: (prev: FormState) => FormState) => void;
  modelCostSuffix?: (model: string) => string;
  title: string;
  storedCredential?: boolean;
  onRevealStored?: () => Promise<string | null>;
  /** The saved connection's catalogue, for what earlier calls proved. */
  savedModels?: CatalogModelEntry[];
}) {
  const { tp } = useT();
  const presets: { id: ExternalApiPreset; label: string }[] = [
    { id: 'lite_llm', label: 'LiteLLM' },
    { id: 'nvidia', label: 'NVIDIA' },
    { id: 'open_router', label: 'OpenRouter' },
    { id: 'other', label: t('config.extApi.presetOther') },
  ];
  // An endpoint is mandatory: the "Other" preset clears it, and a connection
  // with no endpoint is not executable. The backend enforces the same rule.
  const openRouterKeyValid =
    form.origin_preset !== 'open_router' ||
    !form.keyTouched ||
    form.api_key.trim().startsWith('sk-or-v1-');
  const canSubmit =
    form.display_name.trim().length > 0 &&
    form.mention_alias.trim().length > 0 &&
    form.endpoint.trim().length > 0 &&
    (!['nvidia', 'open_router'].includes(form.origin_preset) || storedCredential || form.api_key.trim().length > 0) &&
    (!storedCredential || !form.keyTouched || form.api_key.trim().length > 0) &&
    openRouterKeyValid &&
    !submitting;
  const modelsUnlocked = testResult?.ok === true && testResult.models.length > 0;
  const catalogModels = (capability: 'chat' | MediaModality) => {
    if (!testResult?.catalog) {
      return capability === 'chat'
        ? (testResult?.models ?? []).map(id => ({ id, display_name: id, capabilities: ['chat'] }))
        : [];
    }
    return testResult.catalog
      .filter(model => model.capabilities.includes(capability));
  };

  return (
    <div className="set-ext-api-form" data-testid="ext-api-form">
      <div className="set-ext-api-form-head">
        <span className="set-ext-api-form-icon" aria-hidden="true"><PlugZap size={16} /></span>
        <div>
          <strong>{title}</strong>
          <small>{t('config.externalApiHelp')}</small>
        </div>
      </div>

      <div className="set-ext-api-presets" role="radiogroup" aria-label={t('config.extApi.preset')}>
        {presets.map(p => (
          <button
            key={p.id}
            type="button"
            role="radio"
            aria-checked={form.origin_preset === p.id}
            data-active={form.origin_preset === p.id}
            className="set-agent-choice set-ext-api-preset"
            data-testid={`ext-api-preset-${p.id}`}
            onClick={() =>
              onConnectionChange(prev => ({
                ...prev,
                origin_preset: p.id,
                display_name: p.id === 'open_router' && !prev.display_name.trim() ? 'OpenRouter' : prev.display_name,
                mention_alias: p.id === 'open_router' && !prev.mention_alias.trim() ? 'openrouter' : prev.mention_alias,
                // Pre-fill the endpoint from the preset. "Other" clears it so a
                // brand-new service starts from a blank, user-typed endpoint.
                endpoint: PRESET_ENDPOINTS[p.id],
              }))
            }
          >
            <span className="set-ext-api-preset-mark" aria-hidden="true" />
            {p.label}
          </button>
        ))}
      </div>

      <div className="set-ext-api-fields">
        <label className="set-litellm-field">
          <span className="set-litellm-label">{t('config.extApi.displayName')}</span>
          <input
            className="set-litellm-input"
            type="text"
            value={form.display_name}
            data-testid="ext-api-display-name"
            onChange={e => setForm(prev => ({ ...prev, display_name: e.target.value }))}
            aria-label={t('config.extApi.displayName')}
          />
        </label>

        <label className="set-litellm-field">
          <span className="set-litellm-label">{t('config.extApi.mentionAlias')}</span>
          <input
            className="set-litellm-input"
            type="text"
            placeholder="@groq"
            value={form.mention_alias}
            data-testid="ext-api-mention-alias"
            onChange={e => setForm(prev => ({ ...prev, mention_alias: e.target.value }))}
            aria-label={t('config.extApi.mentionAlias')}
          />
          <small className="set-hint">{t('config.extApi.aliasHint')}</small>
        </label>

        <label className="set-litellm-field">
          <span className="set-litellm-label">{t('liteLlm.endpointLabel')}</span>
          <input
            className="set-litellm-input"
            type="url"
            inputMode="url"
            placeholder="https://api.example.com/v1"
            value={form.endpoint}
            data-testid="ext-api-endpoint"
            onChange={e => onConnectionChange(prev => ({ ...prev, endpoint: e.target.value }))}
            aria-label={t('liteLlm.endpointLabel')}
          />
        </label>

        <div className="set-litellm-field">
          <span className="set-litellm-label">{t('liteLlm.keyLabel')}</span>
          <div className="set-ext-api-secret">
            <SecretField
              inputClassName="set-litellm-input set-ext-api-secret-input"
              buttonClassName="set-ext-api-secret-eye"
              inputTestId="ext-api-key"
              ariaLabel={t('liteLlm.keyLabel')}
              placeholder={presetRequiresKey(form.origin_preset)
                ? t('config.extApi.keyRequired')
                : t('liteLlm.keyOptional')}
              value={form.api_key}
              onChange={value => onConnectionChange(prev => ({ ...prev, api_key: value, keyTouched: true }))}
              stored={storedCredential}
              replacing={form.keyTouched}
              onReplace={() => onConnectionChange(prev => ({ ...prev, api_key: '', keyTouched: true }))}
              onCancelReplace={() => onConnectionChange(prev => ({ ...prev, api_key: '', keyTouched: false }))}
              {...(onRevealStored === undefined ? {} : { onRevealStored })}
            />
          </div>
          {storedCredential && !form.keyTouched ? (
            <small className="set-ext-api-secret-hint" data-testid="ext-api-key-stored">
              <Check size={11} aria-hidden="true" /> {t('config.extApi.keyStoredHint')}
            </small>
          ) : null}
          {form.origin_preset === 'open_router' && form.keyTouched && !openRouterKeyValid ? (
            <small className="set-hint" data-testid="ext-api-openrouter-key-format">
              {t('config.extApi.openRouterKeyFormat')}
            </small>
          ) : null}
        </div>
      </div>

      <ToolsSwitch
        variant="field"
        subject={form.display_name.trim() || t('config.extApi.displayName')}
        checked={form.tools_enabled}
        onChange={next => setForm(prev => ({ ...prev, tools_enabled: next }))}
        testId="ext-api-tools"
      />

      <div className="set-ext-api-test-zone" data-models-unlocked={modelsUnlocked}>
        <div className="set-ext-api-test-actions">
          <Button size="sm" disabled={!form.endpoint.trim() || testing} onClick={onTest} data-testid="ext-api-test" icon={testing ? <Loader2 size={12} className="spin" /> : <Check size={12} />}>
            {t('config.extApi.testConnection')}
          </Button>
          {testing && form.origin_preset === 'lite_llm' ? (
            <p className="set-hint" data-testid="ext-api-testing-all-models" role="status">
              {sweepProgress?.total
                ? t('config.extApi.testingProgress', sweepProgress.done, sweepProgress.total)
                : t('config.extApi.testingAllModels')}
            </p>
          ) : null}
          {testResult ? (
            <p className="set-hint" data-testid="ext-api-test-result" data-status={testResult.status}>
              {testResult.status === 'billing_error'
                ? t('config.extApi.billingError')
                : testResult.hint ?? (testResult.models.length > 0 ? tp('config.extApi.modelsLoaded', testResult.models.length) : t('config.extApi.noModels'))}
            </p>
          ) : <p className="set-hint" data-testid="ext-api-test-required">{t('config.extApi.testRequired')}</p>}
          {testResult?.model_checks?.length ? (() => {
            const sweep = modelSweepCounts(testResult.model_checks);
            return (
              <p className="set-hint" data-testid="ext-api-model-sweep" data-refused={sweep.refused}>
                {t('config.extApi.modelSweep', tp('config.extApi.modelSweep.n0', sweep.called), tp('config.extApi.modelSweep.n1', sweep.answered), tp('config.extApi.modelSweep.n2', sweep.refused))}
              </p>
            );
          })() : null}
        </div>

        <div className="set-ext-api-tier-panel">
          <div className="set-ext-api-tier-panel-title">
            <span>{t('disc.modelTier')}</span>
            {!modelsUnlocked ? <small>{t('config.extApi.modelsLocked')}</small> : null}
          </div>
          <div className="set-ext-api-tiers">
            {TIERS.map(tier => {
              // Explicit per-tier read/write keeps the field keys concrete (no
              // computed-union key), so the form type stays exact.
              const value =
                tier === 'economy'
                  ? form.economy_model
                  : tier === 'default'
                    ? form.default_model
                    : form.reasoning_model;
              const setValue = (next: string) =>
                setForm(prev =>
                  tier === 'economy'
                    ? { ...prev, economy_model: next }
                    : tier === 'default'
                      ? { ...prev, default_model: next }
                      : { ...prev, reasoning_model: next },
                );
              const available = catalogModels('chat');
              // What a real call to THIS model answered (LiteLLM test). A
              // verdict on another model — the tier was changed since — is not
              // this model's.
              const tierCheck = testResult?.tier_checks?.find(
                entry => entry.tier === tier && entry.model === value,
              );
              const models = [...new Set([
                value,
                ...available.map(model => model.id),
              ].filter(Boolean))];
              return (
                <div className="set-ext-api-tier" key={tier} data-tier={tier}>
                  <span className="set-ext-api-tier-label">
                    <span aria-hidden="true">{TIER_ICON[tier]}</span> {t(`disc.tier.${tier}`)}
                  </span>
                  <SearchableSelect
                    className="searchable-select--compact"
                    value={value}
                    options={models.map(model => {
                      const verdict = modelCallVerdict(
                        model,
                        [...(testResult?.tier_checks ?? []), ...(testResult?.model_checks ?? [])],
                        savedModels,
                      );
                      const listed = available.some(entry => entry.id === model);
                      return {
                        value: model,
                        label: `${verdict?.state === 'answered' ? '✅ ' : verdict?.state === 'refused' ? '❌ ' : ''}${model}`,
                        keywords: `${model.replaceAll('/', ' ')} ${available.find(entry => entry.id === model)?.display_name ?? ''}`,
                        description: verdict?.state === 'refused'
                          ? [t('modelCatalog.unavailable'), serverReasonText(t, verdict)].filter(Boolean).join(' — ')
                          : listed
                            ? t('config.extApi.testedCatalog')
                            : t('modelCatalog.unavailable'),
                        // A model the proxy refused cannot be picked; a value
                        // already saved stays visible, marked.
                        disabled: !listed || verdict?.state === 'refused',
                      };
                    })}
                    onChange={setValue}
                    label={t(`disc.tier.${tier}`)}
                    placeholder={t('config.searchModel')}
                    emptyLabel={t('config.searchModelEmpty')}
                    clearLabel={t('config.defaultModel')}
                    disabled={!modelsUnlocked}
                    testId={`ext-api-tier-${tier}`}
                  />
                  {value ? (
                    <small
                      className={tierCheck && !tierCheck.ok ? 'set-hint set-ext-api-tier-check-failed' : 'set-hint'}
                      data-testid={`ext-api-tier-status-${tier}`}
                      data-tier-check={tierCheck?.status}
                    >
                      {tierCheck
                        ? t(`config.extApi.tierCheck.${tierCheck.status}`, tierCheck.http_status ?? '')
                        : testResult?.ok !== true
                          ? t('config.extApi.modelUnverified')
                          : available.some(model => model.id === value)
                            ? t('config.extApi.testedCatalog')
                            : t('config.extApi.modelAbsent')}
                    </small>
                  ) : null}
                  {value && modelCostSuffix ? (
                    <span className="text-2xs text-muted">{modelCostSuffix(value)}</span>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>

        <div className="set-ext-api-tier-panel" data-testid="ext-api-media-panel">
          <div className="set-ext-api-tier-panel-title">
            <span>{t('config.extApi.mediaTitle')}</span>
            <small>{t('config.extApi.mediaOptional')}</small>
          </div>
          <div className="set-ext-api-tiers">
            {MEDIA_MODALITIES.map(modality => {
              const value = form[MEDIA_FIELD[modality]];
              const setValue = (next: string) =>
                setForm(prev => ({ ...prev, [MEDIA_FIELD[modality]]: next }));
              const tested = testResult?.ok === true;
              // A backend that omits the field entirely (old bundle, bare test
              // fixture) is read as "known" — the pre-KT-531 behaviour, which
              // already filtered strictly on whatever `capabilities` it sent.
              // Only an explicit `false` (NVIDIA's real `/v1/models`, which
              // never carries modality metadata) opens the unknown state.
              // A decision model is known only from the catalogue's own tags.
              const capabilityKnown = (
                modality === 'image' ? testResult?.image_capability_known
                  : modality === 'video' ? testResult?.video_capability_known : true
              ) ?? true;
              const discovered = catalogModels(modality);
              // Unknown: the catalogue never says which models render media,
              // so nothing can be ruled out — fall back to every chat model
              // instead of a strict filter that would always be empty.
              const isUnknown = tested && !capabilityKnown;
              const isUnsupported = tested && capabilityKnown && discovered.length === 0;
              const pool = isUnknown ? catalogModels('chat') : discovered;
              const poolIds = pool.map(model => model.id);
              // Keep an already-saved value visible even when a provider no
              // longer returns it. This is the same explicit, non-destructive
              // behaviour as the text tiers; the user can see and replace it
              // after a successful connection test.
              const models = [...new Set([value, ...poolIds].filter(Boolean))];
              const showPicker = !isUnsupported || Boolean(value);
              const mediaState = !tested ? 'pending' : isUnsupported ? 'unsupported' : isUnknown ? 'unknown' : 'known';
              return (
                <div className="set-ext-api-tier" key={modality} data-tier={modality} data-media-state={mediaState}>
                  <span className="set-ext-api-tier-label">
                    <span aria-hidden="true">{MEDIA_ICON[modality]}</span>{' '}
                    {t(`config.extApi.media.${modality}`)}
                  </span>
                  {isUnknown ? (
                    <p
                      className="set-ext-api-media-warning"
                      role="status"
                      data-testid={`ext-api-media-${modality}-unknown`}
                    >
                      <AlertTriangle size={12} aria-hidden="true" /> {t('config.extApi.mediaUnknownWarning')}
                    </p>
                  ) : null}
                  {isUnsupported ? (
                    <p className="set-hint" data-testid={`ext-api-media-${modality}-unsupported`}>
                      {t(`config.extApi.mediaUnsupported.${modality}`)}
                    </p>
                  ) : null}
                  {showPicker ? (
                    <SearchableSelect
                      className="searchable-select--compact"
                      value={value}
                      options={models.map(model => {
                        const verdict = modelCallVerdict(
                          model,
                          [...(testResult?.tier_checks ?? []), ...(testResult?.model_checks ?? [])],
                          savedModels,
                        );
                        const absent = !isUnknown && model === value && !poolIds.includes(model);
                        const mark = verdict?.state === 'answered' ? '✅ ' : verdict?.state === 'refused' ? '❌ ' : '';
                        return {
                          value: model,
                          label: `${mark}${pool.find(item => item.id === model)?.display_name ?? model}`,
                          keywords: model.replaceAll('/', ' '),
                          disabled: absent || verdict?.state === 'refused',
                          description: verdict?.state === 'refused'
                            ? [t('modelCatalog.unavailable'), serverReasonText(t, verdict)].filter(Boolean).join(' — ')
                            : absent ? t('modelCatalog.unavailable') : model,
                        };
                      })}
                      onChange={setValue}
                      allowCustomValue={isUnknown}
                      customValueHint={t('config.extApi.mediaCustomOptionHint')}
                      label={t(`config.extApi.media.${modality}`)}
                      placeholder={t(`config.extApi.mediaPlaceholder.${modality}`)}
                      emptyLabel={t('config.searchModelEmpty')}
                      clearLabel={t('config.defaultModel')}
                      disabled={!tested || (pool.length === 0 && !value)}
                      testId={`ext-api-media-${modality}`}
                    />
                  ) : null}
                  {value && modelCostSuffix ? (
                    <span className="text-2xs text-muted">{modelCostSuffix(value)}</span>
                  ) : null}
                </div>
              );
            })}
          </div>
          <div className="set-hint-xs">{t('config.extApi.mediaHint')}</div>
        </div>
      </div>

      <div className="set-ext-api-form-actions">
        <Button
          variant="primary"
          size="sm"
          disabled={!canSubmit}
          data-testid="ext-api-save"
          onClick={onSubmit}
          icon={submitting ? <Loader2 className="spin" /> : <Save />}
        >
          {t('common.save')}
        </Button>
        <Button size="sm" icon={<X size={12} />} onClick={onCancel} data-testid="ext-api-cancel">
          {t('common.cancel')}
        </Button>
      </div>
    </div>
  );
}

export function ExternalApiSection({ t, toast, revealConnection, modelCostSuffix, onModelTiersChanged, modelsBlock }: ExternalApiSectionProps) {
  const { tp } = useT();
  const [connections, setConnections] = useState<ExternalApiConnectionView[] | null>(null);
  const { confirm, dialog: confirmDialog } = useConfirm();
  const cardCatalog = useModelCatalogSnapshot(true);
  const savingModelRef = useRef(false);
  const [savingModel, setSavingModel] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [lastTarget, setLastTarget] = useState<typeof revealConnection>(null);
  const sectionRef = useRef<HTMLDivElement>(null);
  if (revealConnection && revealConnection !== lastTarget) {
    setLastTarget(revealConnection);
    setSelected(revealConnection.id);
  }
  useEffect(() => {
    if (revealConnection) sectionRef.current?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
  }, [revealConnection]);
  const active = selected && (selected === 'add' || connections?.some(c => c.id === selected))
    ? selected : connections?.[0]?.id ?? 'add';
  const [adding, setAdding] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const editedTarget = editingId ? `http:${editingId}` : null;
  const editedCatalog = useModelCatalogSnapshot(Boolean(editedTarget), editedTarget ? [editedTarget] : []);
  const editedModels = editedCatalog.data?.targets
    .find(view => view.runtime_target_id === editedTarget)?.models;
  const [form, setForm] = useState<FormState>(emptyForm());
  const [submitting, setSubmitting] = useState(false);
  const [testResult, setTestResult] = useState<ExternalApiConnectionTestResult | null>(null);
  const [testing, setTesting] = useState(false);
  const [savedTests, setSavedTests] = useState<Record<string, ExternalApiConnectionTestResult | null>>({});
  const [testingSavedId, setTestingSavedId] = useState<string | null>(null);
  const [sweepProgress, setSweepProgress] = useState<{ done: number; total: number } | null>(null);
  /** For a LiteLLM test, poll how far its call to every model has got (KT-957). */
  const followSweep = (preset: ExternalApiPreset) => {
    if (preset !== 'lite_llm' || typeof crypto?.randomUUID !== 'function') {
      return { id: undefined, stop: () => {} };
    }
    const id = crypto.randomUUID();
    const timer = window.setInterval(() => {
      externalApi.testProgress(id).then(setSweepProgress).catch(() => { /* the next tick reads it again */ });
    }, 1000);
    return {
      id,
      stop: () => {
        window.clearInterval(timer);
        setSweepProgress(null);
      },
    };
  };
  // State updates do not protect two synchronous clicks: retain the in-flight
  // request outside React so draft and saved probes share one bounded request.
  // Invalidating a form must release this lock immediately: the old request
  // may never settle, and its eventual completion must not clear a newer run.
  const activeTestRef = useRef<{ id: number; scope: 'draft' | 'saved' } | null>(null);
  const testRequestIdRef = useRef(0);
  const draftTestGenerationRef = useRef(0);
  const savedTestGenerationRef = useRef(0);

  const invalidateSavedTests = () => {
    savedTestGenerationRef.current += 1;
    if (activeTestRef.current?.scope === 'saved') activeTestRef.current = null;
    setSavedTests({});
    setTestingSavedId(null);
  };

  const invalidateDraftTest = () => {
    draftTestGenerationRef.current += 1;
    if (activeTestRef.current?.scope === 'draft') activeTestRef.current = null;
    setTesting(false);
    setTestResult(null);
  };

  const changeConnection = (updater: (prev: FormState) => FormState) => {
    invalidateDraftTest();
    // Keep the previous tier choices visible while the endpoint/key/preset is
    // unverified. The selectors are locked until the changed connection passes
    // a new test, so stale choices cannot be mistaken for a fresh catalogue.
    setForm(updater);
  };

  const testConnection = async () => {
    if (activeTestRef.current) return;
    const request = { id: ++testRequestIdRef.current, scope: 'draft' as const };
    activeTestRef.current = request;
    const generation = ++draftTestGenerationRef.current;
    setTesting(true);
    const sweep = followSweep(form.origin_preset);
    try {
      // Before the endpoint/key pair is validated, preserved tier choices are
      // display-only and must not turn the initial connectivity check into
      // model executions against a potentially different provider.
      const models = testResult?.ok ? modelsForProbe(form) : [];
      const result = await externalApi.test({
        endpoint: form.endpoint.trim() || null,
        api_key: form.keyTouched ? form.api_key : null,
        origin_preset: form.origin_preset,
        ...(models.length > 0 ? { models } : {}),
        ...(models.length > 0 && form.origin_preset === 'lite_llm'
          ? { tier_models: tierModelsForProbe(form) } : {}),
        ...(editingId ? { connection_id: editingId } : {}),
        ...(sweep.id ? { progress_id: sweep.id } : {}),
      });
      if (draftTestGenerationRef.current === generation) {
        setTestResult(result);
        // OpenRouter's catalogue is large. The explicit preset is primarily
        // here for the requested GLM 5.3 path, so select it for standard and
        // reasoning when present while leaving the economy tier optional.
        if (form.origin_preset === 'open_router' && result.models.includes('z-ai/glm-5.3')) {
          setForm(prev => ({
            ...prev,
            default_model: prev.default_model || 'z-ai/glm-5.3',
            reasoning_model: prev.reasoning_model || 'z-ai/glm-5.3',
          }));
        }
      }
    } catch (e) {
      if (draftTestGenerationRef.current === generation) {
        setTestResult({ ok: false, status: 'transport_error', models: [], hint: connectionError(e, t) });
      }
    } finally {
      sweep.stop();
      if (activeTestRef.current?.id === request.id) {
        activeTestRef.current = null;
        if (draftTestGenerationRef.current === generation) setTesting(false);
      }
    }
  };

  const testSavedConnection = async (connection: ExternalApiConnectionView) => {
    if (activeTestRef.current) return;
    const request = { id: ++testRequestIdRef.current, scope: 'saved' as const };
    activeTestRef.current = request;
    const generation = ++savedTestGenerationRef.current;
    setTestingSavedId(connection.id);
    setSavedTests(prev => ({ ...prev, [connection.id]: null }));
    const sweep = followSweep(connection.origin_preset);
    try {
      const models = modelsForProbe({
        origin_preset: connection.origin_preset,
        economy_model: connection.economy_model ?? '',
        default_model: connection.default_model ?? '',
        reasoning_model: connection.reasoning_model ?? '',
      });
      const result = await externalApi.test({
        endpoint: endpointForConnection(connection),
        api_key: null,
        connection_id: connection.id,
        origin_preset: connection.origin_preset,
        ...(sweep.id ? { progress_id: sweep.id } : {}),
        ...(models.length > 0 ? { models } : {}),
        ...(models.length > 0 && connection.origin_preset === 'lite_llm'
          ? {
            tier_models: tierModelsForProbe({
              economy_model: connection.economy_model ?? '',
              default_model: connection.default_model ?? '',
              reasoning_model: connection.reasoning_model ?? '',
            }),
          } : {}),
      });
      if (savedTestGenerationRef.current === generation) {
        setSavedTests(prev => ({ ...prev, [connection.id]: result }));
      }
    } catch (e) {
      if (savedTestGenerationRef.current === generation) {
        setSavedTests(prev => ({
          ...prev,
          [connection.id]: { ok: false, status: 'transport_error', models: [], hint: connectionError(e, t) },
        }));
      }
    } finally {
      sweep.stop();
      if (activeTestRef.current?.id === request.id) {
        activeTestRef.current = null;
        if (savedTestGenerationRef.current === generation) setTestingSavedId(null);
      }
    }
  };

  const load = useCallback(async () => {
    invalidateSavedTests();
    try {
      setConnections(await externalApi.list());
    } catch (e) {
      toast(t('common.actionFailed', connectionError(e, t)), 'error');
      setConnections([]);
    }
  }, [t, toast]);

  useEffect(() => {
    void load();
  }, [load]);

  // The form and its test result belong to one draft. Browsing another tab
  // keeps both intact. Only starting a different draft can replace them.
  const canReplaceDraft = () => {
    const original = connections?.find(c => c.id === editingId);
    const initial = original ? formFromConnection(original) : emptyForm();
    if ((Object.keys(initial) as (keyof FormState)[]).every(key => initial[key] === form[key])) return true;
    return confirm({
      title: t('config.extApi.discardDraft'), confirmLabel: t('config.extApi.discard'),
    });
  };

  const selectTab = async (id: string) => {
    if (submitting) return;
    if (id === 'add' && !adding) {
      if (editingId && !(await canReplaceDraft())) return;
      invalidateDraftTest();
      setEditingId(null);
      setForm(emptyForm());
      setAdding(true);
    }
    setSelected(id);
  };

  const startEdit = async (c: ExternalApiConnectionView) => {
    if (submitting || ((adding || editingId) && !(await canReplaceDraft()))) return;
    invalidateDraftTest();
    invalidateSavedTests();
    setAdding(false);
    setSelected(c.id);
    setEditingId(c.id);
    setForm(formFromConnection(c));
  };

  const cancel = () => {
    invalidateDraftTest();
    if (active === 'add') setSelected(null);
    setAdding(false);
    setEditingId(null);
    setForm(emptyForm());
  };

  /** Save; when the proxy refuses a tier model, keep it only on confirmation (KT-957). */
  const saveConfirmingRefusals = async (
    send: (payload: UpsertExternalApiConnection) => Promise<ExternalApiConnectionView>,
  ): Promise<ExternalApiConnectionView | null> => {
    const payload = toPayload(form);
    try {
      return await send(payload);
    } catch (e) {
      if (!(e instanceof ApiRequestError && e.code === 'unreachable_model')) throw e;
      if (!(await confirm({
        title: t('common.save'), message: t('config.extApi.unreachableConfirm', e.message), confirmLabel: t('common.save'), tone: 'primary',
      }))) return null;
      return send({ ...payload, confirm_unreachable_models: true });
    }
  };

  const submitCreate = async () => {
    setSubmitting(true);
    try {
      const created = await saveConfirmingRefusals(payload => externalApi.create(payload));
      if (!created) return;
      onModelTiersChanged?.();
      toast(t('config.saved'), 'success');
      cancel();
      setSelected(created.id);
      await load();
    } catch (e) {
      toast(t('common.actionFailed', connectionError(e, t)), 'error');
    } finally {
      setSubmitting(false);
    }
  };

  const submitEdit = async (id: string) => {
    setSubmitting(true);
    try {
      if (!(await saveConfirmingRefusals(payload => externalApi.update(id, payload)))) return;
      onModelTiersChanged?.();
      toast(t('config.saved'), 'success');
      cancel();
      await load();
    } catch (e) {
      if (isStrongDeclined(e)) return;
      toast(t('common.actionFailed', connectionError(e, t)), 'error');
    } finally {
      setSubmitting(false);
    }
  };

  const remove = async (c: ExternalApiConnectionView) => {
    if (!(await confirm({ title: t('config.extApi.deleteConfirm', c.display_name), confirmLabel: t('common.delete') }))) return;
    try {
      invalidateSavedTests();
      await externalApi.remove(c.id);
      await load();
    } catch (e) {
      if (isStrongDeclined(e)) return;
      toast(t('common.actionFailed', connectionError(e, t)), 'error');
    }
  };

  const presetLabel = (preset: ExternalApiPreset): string =>
    preset === 'lite_llm'
      ? 'LiteLLM'
      : preset === 'nvidia'
        ? 'NVIDIA'
        : preset === 'open_router'
          ? 'OpenRouter'
          : t('config.extApi.presetOther');

  const saveRowModel = async (connection: ExternalApiConnectionView, field: keyof FormState, model: string) => {
    if (savingModelRef.current) return;
    savingModelRef.current = true;
    setSavingModel(connection.id);
    try {
      const payload = toPayload({ ...formFromConnection(connection), [field]: model });
      await externalApi.update(connection.id, payload);
      setConnections(previous => previous?.map(item => item.id === connection.id ? { ...item, [field]: model || null } : item) ?? null);
      onModelTiersChanged?.();
      window.dispatchEvent(new Event('kronn:connections-changed'));
    } catch (error) {
      if (!isStrongDeclined(error)) toast(t('common.actionFailed', connectionError(error, t)), 'error');
    } finally {
      savingModelRef.current = false;
      setSavingModel(null);
    }
  };

  const modelOptions = (connection: ExternalApiConnectionView, capability: string) => (
    cardCatalog.data?.targets.find(target => target.runtime_target_id === `http:${connection.id}`)?.models ?? []
  ).filter(model => model.capabilities.includes(capability))
    .map(model => ({ value: model.model_id, label: model.display_alias || model.display_name || model.model_id }));

  const rowPicker = (connection: ExternalApiConnectionView, mode: FallbackMode, value: string | null) => {
    const field = ({ eco: 'economy_model', standard: 'default_model', advanced: 'reasoning_model', decision: 'decision_model', image: 'image_model', video: 'video_model' } as const)[mode];
    const capability = ['eco', 'standard', 'advanced'].includes(mode) ? 'chat' : mode;
    const options = modelOptions(connection, capability);
    if (value && !options.some(option => option.value === value)) options.unshift({ value, label: value });
    return <SearchableSelect value={value ?? ''} options={options} allowCustomValue disabled={savingModel !== null}
      onChange={model => void saveRowModel(connection, field, model)} label={t(`fallback.mode.${mode}`)}
      placeholder={t('config.defaultModel')} emptyLabel={t('config.searchModelEmpty')} className="searchable-select--compact" testId={`connection-model-${connection.id}-${mode}`} />;
  };

  const renderTiers = (c: ExternalApiConnectionView): ReactNode => {
    const models: Record<Tier, string | null> = {
      economy: c.economy_model,
      default: c.default_model,
      reasoning: c.reasoning_model,
    };
    // KT-589 — the media slots read on the card too, but as modalities, not as
    // a fourth tier: image and video are not a level of reasoning. Only the
    // ones actually configured are drawn — an empty row says nothing, an
    // absent row says there is none.
    const mediaSlots = MEDIA_MODALITIES
      .map(modality => ({
        modality,
        model: c[MEDIA_FIELD[modality]]?.trim() || null,
      }))
      .filter((slot): slot is { modality: MediaModality; model: string } => slot.model !== null);
    if (modelsBlock) {
      const tierCheck = (tier: Tier) => {
        const check = savedTests[c.id]?.tier_checks?.find(
          entry => entry.tier === tier && entry.model === models[tier],
        );
        return check ? (
          <small
            className={check.ok ? 'set-hint' : 'set-hint set-ext-api-tier-check-failed'}
            data-testid={`ext-api-saved-tier-status-${tier}-${c.id}`}
            data-tier-check={check.status}
          >
            {t(`config.extApi.tierCheck.${check.status}`, check.http_status ?? '')}
          </small>
        ) : null;
      };
      const tierRow = (mode: FallbackMode, tier: Tier) => ({
        mode,
        model: (
          <>
            {rowPicker(c, mode, models[tier] ?? c.default_model)}
            {tierCheck(tier)}
          </>
        ),
      });
      const mediaRow = (mode: FallbackMode, model: string) => ({ mode, model: rowPicker(c, mode, model) });
      const decision = mediaSlots.find(slot => slot.modality === 'decision');
      const image = mediaSlots.find(slot => slot.modality === 'image');
      const video = mediaSlots.find(slot => slot.modality === 'video');
      const rows = [
        tierRow('eco', 'economy'),
        tierRow('standard', 'default'),
        tierRow('advanced', 'reasoning'),
        ...(decision ? [mediaRow('decision', decision.model)] : []),
        ...(image ? [mediaRow('image', image.model)] : []),
        ...(video ? [mediaRow('video', video.model)] : []),
      ];
      return (
        <>
          {modelsBlock(c, rows)}
          {mediaSlots.some(slot => slot.modality !== 'decision') && (
            <div className="set-ext-api-conn-media" data-testid={`ext-api-conn-media-${c.id}`}>
              {mediaSlots.filter(slot => slot.modality !== 'decision').map(({ modality, model }) => (
                <Fragment key={`${modality}:${model}`}>
                  <MediaReferenceSettings connectionId={c.id} model={model} modality={modality as 'image' | 'video'} t={t} />
                  <MediaAllowedModels connectionId={c.id} model={model} modality={modality as 'image' | 'video'} options={modelOptions(c, modality)} t={t} />
                </Fragment>
              ))}
            </div>
          )}
        </>
      );
    }
    return (
      <div className="set-ext-api-conn-tiers" role="group" aria-label={t('disc.modelTier')}>
        {TIERS.map(tier => (
          <div key={tier} className="set-ext-api-conn-tier" data-tier={tier}>
            <span className="set-ext-api-conn-tier-label">
              <span aria-hidden="true">{TIER_ICON[tier]}</span>
              {t(`disc.tier.${tier}`)}
            </span>
            <code title={models[tier] ?? t('config.defaultModel')}>
              {models[tier] ?? t('config.defaultModel')}
            </code>
            {(() => {
              const check = savedTests[c.id]?.tier_checks?.find(
                entry => entry.tier === tier && entry.model === models[tier],
              );
              return check ? (
                <small
                  className={check.ok ? 'set-hint' : 'set-hint set-ext-api-tier-check-failed'}
                  data-testid={`ext-api-saved-tier-status-${tier}-${c.id}`}
                  data-tier-check={check.status}
                >
                  {t(`config.extApi.tierCheck.${check.status}`, check.http_status ?? '')}
                </small>
              ) : null;
            })()}
          </div>
        ))}
        {mediaSlots.length > 0 && (
          <div
            className="set-ext-api-conn-media"
            role="group"
            aria-label={t('config.extApi.mediaTitle')}
            data-testid={`ext-api-conn-media-${c.id}`}
          >
            {mediaSlots.map(({ modality, model }) => (
              <div
                key={modality}
                className="set-ext-api-conn-tier"
                data-tier={modality}
                data-testid={`ext-api-conn-media-${modality}-${c.id}`}
              >
                <span className="set-ext-api-conn-tier-label">
                  <span aria-hidden="true">{MEDIA_ICON[modality]}</span>
                  {t(`config.extApi.media.${modality}`)}
                </span>
                <code title={model}>{model}</code>
                {modality !== 'decision' && <Fragment key={`${modality}:${model}`}>
                  <MediaReferenceSettings connectionId={c.id} model={model} modality={modality as 'image' | 'video'} t={t} />
                  <MediaAllowedModels connectionId={c.id} model={model} modality={modality as 'image' | 'video'} options={modelOptions(c, modality)} t={t} />
                </Fragment>}
              </div>
            ))}
          </div>
        )}
      </div>
    );
  };

  const renderConnection = (c: ExternalApiConnectionView) => {
    return editingId === c.id ? (
      <ConnectionForm
        key={c.id}
        t={t}
        form={form}
        setForm={updater => setForm(updater)}
        onSubmit={() => void submitEdit(c.id)}
        onCancel={cancel}
        submitting={submitting}
        testResult={testResult}
        testing={testing}
        sweepProgress={sweepProgress}
        onTest={() => void testConnection()}
        onConnectionChange={changeConnection}
        {...(modelCostSuffix === undefined ? {} : { modelCostSuffix })}
        title={c.display_name}
        storedCredential={c.has_credential}
        onRevealStored={() => externalApi.reveal(c.id).catch(error => {
          if (isLocalizedRefusal(error)) toast(localizedRefusal(error, t), 'error');
          throw error;
        })}
        {...(editedModels === undefined ? {} : { savedModels: editedModels })}
      />
    ) : (
      <div
        key={c.id}
        className="set-ext-api-conn"
        data-testid="ext-api-connection"
        data-connection-id={c.id}
        data-preset={c.origin_preset}
        role="group"
        aria-label={c.display_name}
      >
        {/* KT-1925 (owner) — title, status, ONE action (Test), the rest in « … ». */}
        <CardHeader
          className="set-ext-api-conn-head"
          level={4}
          leading={<span className="set-ext-api-conn-icon" aria-hidden="true"><Server size={16} /></span>}
          title={c.display_name}
          meta={<span className="set-ext-api-conn-preset">{presetLabel(c.origin_preset)}</span>}
          status={<>
            <span
              className="set-ext-api-conn-cred"
              data-has-credential={c.has_credential}
              data-key-required={!c.has_credential && presetRequiresKey(c.origin_preset)}
              data-testid={`ext-api-cred-${c.id}`}
            >
              <StatusBadge
                tone={c.has_credential ? 'success' : presetRequiresKey(c.origin_preset) ? 'warning' : 'neutral'}
                icon={c.has_credential ? <Check size={11} /> : <Key size={11} />}
              >
                {t(c.has_credential
                  ? 'config.extApi.keyConfigured'
                  : presetRequiresKey(c.origin_preset)
                    ? 'config.extApi.keyRequired'
                    : 'config.extApi.keyOptionalStatus')}
              </StatusBadge>
            </span>
            {c.tools_enabled === false ? (
              <span title={t('agents.toolsHint')} data-testid={`ext-api-tools-off-${c.id}`}>
                <StatusBadge tone="warning" icon={<Wrench size={10} />}>{t('agents.toolsOff')}</StatusBadge>
              </span>
            ) : null}
          </>}
          description={<span className="set-ext-api-conn-alias">@{c.mention_alias}</span>}
          actions={<>
            <IconButton
              size="sm"
              variant="neutral"
              disabled={!endpointForConnection(c) || testingSavedId === c.id}
              onClick={() => void testSavedConnection(c)}
              label={t('config.extApi.testConnection')}
              icon={testingSavedId === c.id ? <Loader2 size={11} className="spin" /> : <PlugZap size={11} />}
              data-testid={`ext-api-test-saved-${c.id}`}
            />
            <Menu
              label={t('settings.cardActions', c.display_name)}
              size="sm"
              triggerTestId={`ext-api-menu-${c.id}`}
              items={[{ id: 'edit', label: t('config.extApi.editConnection'), icon: <Pencil size={14} />, onSelect: () => startEdit(c), testId: `ext-api-edit-${c.id}` }]}
              destructiveItem={{ id: 'delete', label: t('common.delete'), icon: <Trash2 size={14} />, onSelect: () => void remove(c), testId: `ext-api-delete-${c.id}` }}
            />
          </>}
        />
        {renderTiers(c)}
        {endpointForConnection(c) && (
          <div className="set-ext-api-conn-endpoint-row">
            <Link2 size={13} aria-hidden="true" />
            <span>
              <small>{t('liteLlm.endpointLabel')}</small>
              <code className="set-ext-api-conn-endpoint" title={endpointForConnection(c) ?? undefined}>
                {endpointForConnection(c)}
              </code>
            </span>
          </div>
        )}
        {testingSavedId === c.id && c.origin_preset === 'lite_llm' ? (
          <p className="set-hint" data-testid={`ext-api-saved-progress-${c.id}`} role="status">
            {sweepProgress?.total
              ? t('config.extApi.testingProgress', sweepProgress.done, sweepProgress.total)
              : t('config.extApi.testingAllModels')}
          </p>
        ) : null}
        {savedTests[c.id] ? (
          <p className="set-hint" data-testid={`ext-api-saved-test-result-${c.id}`} data-status={savedTests[c.id]?.status}>
            {savedTests[c.id]?.status === 'billing_error' ? t('config.extApi.billingError') : savedTests[c.id]?.hint ?? (
              savedTests[c.id]?.models.length
                ? tp('config.extApi.modelsLoaded', savedTests[c.id]?.models.length ?? 0)
                : t('config.extApi.noModels')
            )}
          </p>
        ) : null}
        {savedTests[c.id]?.model_checks?.length ? (() => {
          const sweep = modelSweepCounts(savedTests[c.id]?.model_checks);
          return (
            <p className="set-hint" data-testid={`ext-api-saved-model-sweep-${c.id}`} data-refused={sweep.refused}>
              {t('config.extApi.modelSweep', tp('config.extApi.modelSweep.n0', sweep.called), tp('config.extApi.modelSweep.n1', sweep.answered), tp('config.extApi.modelSweep.n2', sweep.refused))}
            </p>
          );
        })() : null}
        {savedTests[c.id]?.ok && savedTests[c.id]?.models.length ? (
          <div className="set-ext-api-conn-models" data-testid={`ext-api-saved-models-${c.id}`}>
            {savedTests[c.id]?.models.map(model => <code key={model}>{model}</code>)}
          </div>
        ) : null}

      </div>
    );
  };

  return (
    <div ref={sectionRef} className="set-ext-api-section" data-testid="external-api-section">
      {confirmDialog}
      <div className="set-external-api-heading">
        <span className="set-external-api-heading-icon" aria-hidden="true"><PlugZap size={17} /></span>
        <span className="set-external-api-heading-copy">
          <strong>{t('config.externalApiTitle')}</strong>
          <small>{t('config.externalApiHelp')}</small>
        </span>
        <ContextHelp title={t('config.externalApiTitle')}>
          <p>{t('config.externalApiHelp')}</p>
        </ContextHelp>
      </div>

      {connections === null ? (
        <div className="set-ext-api-loading">
          <Loader2 size={14} className="spin" />
        </div>
      ) : (
        <div className="set-ext-api-list" data-testid="ext-api-connections">
          {connections.length === 0 && !adding ? (
            <div className="set-ext-api-empty" data-testid="ext-api-empty">
              <p>{t('config.extApi.noConnections')}</p>
              <Button icon={<Plus size={14} />} onClick={() => void selectTab('add')} data-testid="ext-api-add-connection">
                {t('config.extApi.addConnection')}
              </Button>
            </div>
          ) : (
            <Tabs
              label={t('config.externalApiTitle')}
              className="set-agent-tabs"
              value={active}
              onChange={id => void selectTab(id)}
              keepMounted
              tabs={[
                ...connections.map(c => ({
                  id: c.id,
                  label: c.display_name,
                  icon: <Circle size={10} stroke="none" fill={externalAgentColor(c.mention_alias) ?? 'var(--kr-info)'} />,
                  panel: renderConnection(c),
                })),
                {
                  id: 'add',
                  label: <span data-testid="ext-api-add-connection">{t('common.add')}</span>,
                  icon: <Plus size={14} />,
                  panel: adding && (
                    <ConnectionForm
                      t={t}
                      form={form}
                      setForm={updater => setForm(updater)}
                      onSubmit={() => void submitCreate()}
                      onCancel={cancel}
                      submitting={submitting}
                      testResult={testResult}
                      testing={testing}
                      sweepProgress={sweepProgress}
                      onTest={() => void testConnection()}
                      onConnectionChange={changeConnection}
                      {...(modelCostSuffix === undefined ? {} : { modelCostSuffix })}
                      title={t('config.extApi.addConnection')}
                    />
                  ),
                },
              ]}
            />
          )}
        </div>
      )}
    </div>
  );
}
