import { useEffect, useId } from 'react';
import { useModelCatalogSnapshot } from '../hooks/useModelCatalogSnapshot';
import { modelForAgentTier } from '../lib/constants';
import { useT } from '../lib/I18nContext';
import { catalogModelOptions, catalogTierEntry, modelRuntimeTargetId } from '../lib/modelCatalogSelection';
import type { AgentType, ModelTier, ModelTierConfig, ModelTiersConfig } from '../types/generated';
import { SearchableSelect, type SearchableSelectOption } from './SearchableSelect';
import { Button } from './ui/Button';

interface Props {
  agent: AgentType;
  connectionId?: string | null;
  value: string;
  onChange: (model: string) => void;
  tier?: ModelTier;
  modelTiers?: ModelTiersConfig | null;
  targetModelTiers?: ModelTierConfig;
  reasoningEffort?: string;
  onReasoningChange?: (mode: string) => void;
  disabled?: boolean;
  /** KT-2508 — the model an empty field runs, when the caller resolves it. */
  defaultModel?: string;
  /** KT-2508 — whether the empty field's default is a model the runtime lacks. */
  onDefaultMissing?: (missing: boolean) => void;
}

/** A saved value absent from the catalog: the value and a marker short enough for the field. */
const notInCatalogLabel = (value: string) => `⚠ ${value}`;

/** CLI refreshes do not select a model or probe an HTTP connection. */
export function ModelCatalogPicker({
  agent, connectionId, value, onChange, tier = 'default', modelTiers, targetModelTiers,
  reasoningEffort = '', onReasoningChange, disabled = false, defaultModel, onDefaultMissing,
}: Props) {
  const { t } = useT();
  const runtime = modelRuntimeTargetId(agent, connectionId);
  const catalog = useModelCatalogSnapshot(true, [runtime]);
  const view = catalog.data?.targets.find(target => target.runtime_target_id === runtime);
  const target = view && (catalog.error || catalog.loading)
    ? { ...view, stale: true, live_refresh_ok: false } : view;
  const http = Boolean(connectionId) || ['Ollama', 'LiteLlm', 'Nvidia'].includes(agent);
  const configured = targetModelTiers?.[tier] || (http ? targetModelTiers?.default : null)
    || (connectionId ? '' : modelForAgentTier(agent, tier, modelTiers, ''));
  const fallback = catalogTierEntry(target, tier, defaultModel || configured, http);
  const effective = value ? catalogTierEntry(target, tier, value, http) : fallback;
  // KT-2508 — a default the runtime lacks is shown to replace, never offered.
  const missing = fallback?.availability === 'unavailable';
  useEffect(() => { onDefaultMissing?.(missing); }, [missing, onDefaultMissing]);
  // KT-2325 — a saved value the catalog lacks: the field shows it with a short
  // marker that fits, the explanation stays visible under the field.
  const modelOptions = catalogModelOptions(target, value, t, () => '')
    .map(option => option.notInCatalog ? { ...option, label: notInCatalogLabel(option.value) } : option);
  const modelMissing = modelOptions.some(option => option.notInCatalog);
  const modes: SearchableSelectOption[] = [...new Set(effective?.reasoning_modes ?? [])].map(mode => ({
    value: mode, label: mode, disabled: effective?.availability === 'unavailable',
  }));
  const effortMissing = Boolean(reasoningEffort) && !modes.some(mode => mode.value === reasoningEffort);
  if (effortMissing) {
    modes.push({ value: reasoningEffort, label: notInCatalogLabel(reasoningEffort),
      description: t('modelCatalog.notInCatalog'), disabled: true });
  }
  const hintId = useId();
  const hint = (id: string) => <p id={id} className="text-xs text-ghost">
    <span aria-hidden="true">⚠ </span>{t('modelCatalog.notInCatalogHint')}
  </p>;

  return (
    <div>
      <div className="flex-row gap-3 model-catalog-picker-fields">
        <div className="flex-1">
          <label className="wf-label">{t('wiz.model')}</label>
          <SearchableSelect
            value={value} options={modelOptions} onChange={onChange} disabled={disabled}
            label={t('wiz.model')} placeholder={missing && fallback
              ? `${fallback.model_id} — ${t('modelCatalog.unavailable')}`
              : fallback?.model_id || defaultModel || configured || t('config.defaultModel')}
            emptyLabel={t('modelCatalog.empty')} clearLabel={t('config.defaultModel')}
            allowCustomValue customValueHint={t('modelCatalog.notInCatalog')}
            describedBy={modelMissing ? `${hintId}-model` : undefined}
          />
          {modelMissing && hint(`${hintId}-model`)}
        </div>
        {onReasoningChange && <div className="flex-1">
          <label className="wf-label">{t('wiz.reasoningEffort')}</label>
          <SearchableSelect
            value={reasoningEffort} options={modes} onChange={onReasoningChange} disabled={disabled}
            label={t('wiz.reasoningEffort')} placeholder={effective?.default_reasoning_mode || t('config.defaultModel')}
            emptyLabel={t('modelCatalog.empty')} clearLabel={t('config.defaultModel')}
            describedBy={effortMissing ? `${hintId}-effort` : undefined}
          />
          {effortMissing && hint(`${hintId}-effort`)}
        </div>}
      </div>
      {catalog.error && <p role="alert" className="text-xs text-ghost">
        {t('modelCatalog.loadError')}{' '}
        <Button size="sm" disabled={catalog.loading} onClick={catalog.refetch}>{t('modelCatalog.reload')}</Button>
      </p>}
    </div>
  );
}
