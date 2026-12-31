import { settingsRefusal } from '../../lib/userError';
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { useT } from '../../lib/I18nContext';
import { AlertTriangle, Download, ExternalLink, Loader2, RefreshCw, Save, X } from 'lucide-react';
import { comfyui, type ComfyUiPullProgress, media } from '../../lib/api';
import type { ComfyFamily, ComfyGenSettings, ComfyUiModel, ComfyUiStatus, ComfyUiSuggestion } from '../../types/generated';
import type { MediaModality } from '../../lib/api';
import { NotInCatalogField } from '../NotInCatalogField';
import { SearchableSelect } from '../SearchableSelect';
import { comfyUiSlotOptions } from '../../lib/comfyUi';
import { notInCatalogLabel } from '../../lib/modelCatalogSelection';
import { withOptionalField } from '../../lib/withOptionalField';
import { MediaReferenceSettings } from './MediaReferenceSettings';
import { MediaWorkflows } from './MediaWorkflows';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { CardHeader } from '../ui/CardHeader';
import { StatusBadge } from '../ui/StatusBadge';
import './FallbackRow.css';
import './AgentFallbackControl.css';

interface ComfyUiCardProps {
  t: (key: string, ...args: (string | number)[]) => string;
  /** KT-1706 — the card's one « Models and fallbacks » block, drawn under the header: given the model
   *  picker of the image and video modes it returns the rows with their fallbacks. Without it the
   *  pickers are listed alone. */
  modelsBlock?: (pickers: Record<MediaModality, ReactNode>) => ReactNode;
}

const SLOTS: { modality: MediaModality; icon: string; field: 'image_model' | 'video_model' }[] = [
  { modality: 'image', icon: '🖼', field: 'image_model' },
  { modality: 'video', icon: '🎬', field: 'video_model' },
];

const FAMILIES_BY_FOLDER: Record<string, ComfyFamily[]> = {
  checkpoints: ['flux_schnell', 'sdxl'],
  diffusion_models: ['flux2_klein4b', 'wan21_t2v', 'wan21_vace'],
};

interface SlotDraft { denoise: string; steps: string; cfg: string; sampler: string; scheduler: string }
interface SettingsDraft { endpoint: string; installDir: string; image: SlotDraft; video: SlotDraft }

function slotDraft(settings: ComfyGenSettings): SlotDraft {
  return {
    denoise: settings.denoise != null ? String(settings.denoise) : '',
    steps: settings.steps != null ? String(settings.steps) : '',
    cfg: settings.cfg != null ? String(settings.cfg) : '',
    sampler: settings.sampler ?? '',
    scheduler: settings.scheduler ?? '',
  };
}

function settingsDraft(status: ComfyUiStatus): SettingsDraft {
  return {
    endpoint: status.configured_endpoint ?? '',
    installDir: status.configured_install_dir ?? '',
    image: slotDraft(status.image_settings),
    video: slotDraft(status.video_settings),
  };
}

/** Empty fields fall back to the family defaults on the server. */
function slotSettings(draft: SlotDraft): ComfyGenSettings {
  const settings: ComfyGenSettings = {
    steps: draft.steps.trim() ? Number(draft.steps) : null,
    cfg: draft.cfg.trim() ? Number(draft.cfg) : null,
    sampler: draft.sampler || null,
    scheduler: draft.scheduler || null,
  };
  return withOptionalField(settings, 'denoise', draft.denoise.trim() ? Number(draft.denoise) : undefined);
}

/** The family the slot's model runs with, for the placeholders. */
function slotFamily(status: ComfyUiStatus, modality: MediaModality): ComfyFamily | null {
  const selected = modality === 'video' ? status.video_model : status.image_model;
  return status.models.find(model => model.modality === modality && model.file === selected)?.family ?? null;
}

function choiceOptions(choices: string[], current: string) {
  const options = choices.map(choice => ({ value: choice, label: choice, keywords: choice }));
  if (current && !choices.includes(current)) options.push({ value: current, label: current, keywords: current });
  return options;
}

/** Tells the media surfaces to re-read the local source. */
function announceChange() {
  window.dispatchEvent(new Event('kronn:comfyui-changed'));
}

function formatGigabytes(bytes: number, locale: string): string {
  return `${(bytes / 1_000_000_000).toLocaleString(locale, { maximumFractionDigits: 1 })} GB`;
}

/** KT-1381 — ComfyUI as a local media source, laid out like the Ollama card. */
export function ComfyUiCard({ t, modelsBlock }: ComfyUiCardProps) {
  const { locale } = useT();
  const [status, setStatus] = useState<ComfyUiStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState<MediaModality | null>(null);
  const savingRef = useRef(false);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setStatus(await comfyui.status());
    } catch (e) {
      setError(settingsRefusal(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    let active = true;
    comfyui.status()
      .then(next => { if (active) setStatus(next); })
      .catch(e => { if (active) setError(settingsRefusal(e)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, []);

  // Comfy Desktop takes a while to start its server: while it does not answer,
  // re-read quietly, and again when the window regains focus.
  const offline = !loading && status !== null && status.state !== 'online';
  useEffect(() => {
    if (!offline) return;
    let active = true;
    const recheck = () => {
      comfyui.status()
        .then(next => { if (active) setStatus(next); })
        .catch(() => { /* the card keeps its last status */ });
    };
    const timer = window.setInterval(recheck, 5000);
    window.addEventListener('focus', recheck);
    return () => {
      active = false;
      window.clearInterval(timer);
      window.removeEventListener('focus', recheck);
    };
  }, [offline]);

  const pick = useCallback(async (modality: MediaModality, value: string | null) => {
    if (!status || savingRef.current) return;
    savingRef.current = true;
    setSaving(modality);
    setError(null);
    try {
      const saved = await comfyui.setSlots({
        image_model: modality === 'image' ? value : status.image_model,
        video_model: modality === 'video' ? value : status.video_model,
      });
      setStatus(current => current && { ...current, image_model: saved.image_model ?? null, video_model: saved.video_model ?? null });
      announceChange();
      // The video row says what the newly chosen model still lacks.
      if (modality === 'video') void refresh();
    } catch (e) {
      setError(settingsRefusal(e));
    } finally {
      savingRef.current = false;
      setSaving(null);
    }
  }, [status, refresh]);

  // KT-1385 — one download at a time: they are 3 to 17 GB each.
  const [pull, setPull] = useState<{ id: string; progress: ComfyUiPullProgress | null; error: string | null; active: boolean } | null>(null);
  const pullAbort = useRef<AbortController | null>(null);
  useEffect(() => () => pullAbort.current?.abort(), []);
  const startPull = useCallback((suggestion: ComfyUiSuggestion) => {
    if (pullAbort.current) return;
    const controller = new AbortController();
    pullAbort.current = controller;
    setPull({ id: suggestion.id, progress: null, error: null, active: true });
    const settle = (error: string | null) => {
      pullAbort.current = null;
      setPull(current => current && { ...current, error, active: false });
      if (!error) void refresh();
    };
    void comfyui.pull(suggestion.id, {
      onProgress: progress => setPull(current => current && { ...current, progress }),
      onSuccess: () => settle(null),
      onError: message => settle(message),
    }, controller.signal);
  }, [refresh]);
  const cancelPull = useCallback(() => {
    pullAbort.current?.abort();
    pullAbort.current = null;
    setPull(null);
  }, []);

  // Machine-dependent settings: edited as a draft, saved together.
  const [draft, setDraft] = useState<SettingsDraft | null>(null);
  const [savingSettings, setSavingSettings] = useState(false);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  // KT-2757 — how much one request may ask of this machine: Kronn's own setting, so
  // it is there whether ComfyUI answers or not.
  const [savedLimit, setSavedLimit] = useState<number | null>(null);
  const [limit, setLimit] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    media.localLimit()
      .then(next => { if (active) setSavedLimit(next.limit); })
      .catch(() => { /* the field stays out of reach until it is read */ });
    return () => { active = false; };
  }, []);
  const shown = draft ?? (status ? settingsDraft(status) : null);
  const editSlot = (modality: MediaModality, field: keyof SlotDraft, value: string) => {
    if (!shown) return;
    setDraft({ ...shown, [modality]: { ...shown[modality], [field]: value } });
  };
  const saveSettings = useCallback(async () => {
    if (!shown) return;
    setSavingSettings(true);
    setSettingsError(null);
    try {
      await comfyui.setSettings({
        endpoint: shown.endpoint.trim() || null,
        install_dir: shown.installDir.trim() || null,
        image_settings: slotSettings(shown.image),
        video_settings: slotSettings(shown.video),
      });
      if (limit !== null && Number(limit) !== savedLimit) {
        setSavedLimit((await media.setLocalLimit(Number(limit))).limit);
      }
      setLimit(null);
      setDraft(null);
      announceChange();
      await refresh();
    } catch (e) {
      setSettingsError(settingsRefusal(e));
    } finally {
      setSavingSettings(false);
    }
  }, [shown, refresh, limit, savedLimit]);

  const [savingFamily, setSavingFamily] = useState<string | null>(null);
  const pickFamily = useCallback(async (model: ComfyUiModel, family: ComfyFamily | null) => {
    const key = `${model.folder}/${model.file}`;
    setSavingFamily(key);
    setError(null);
    try {
      await comfyui.setModelFamily({ folder: model.folder, file: model.file, family });
      announceChange();
      await refresh();
    } catch (e) {
      setError(settingsRefusal(e));
    } finally {
      setSavingFamily(null);
    }
  }, [refresh]);

  const online = status?.state === 'online';
  const renderSlotPicker = (current: ComfyUiStatus, modality: MediaModality) => {
    const field = modality === 'image' ? 'image_model' : 'video_model';
    const value = current[field] ?? '';
    const options = comfyUiSlotOptions(current.models, modality, t);
    const missing = Boolean(value) && !options.some(option => option.value === value);
    if (missing) {
      options.push({ value, label: notInCatalogLabel(value), keywords: value,
        description: t('modelCatalog.notInCatalog'), disabled: true });
    }
    return (
      <NotInCatalogField missing={missing} t={t}>
        {describedBy => <SearchableSelect
          className="searchable-select--compact"
          value={value}
          options={options}
          disabled={saving !== null || !online}
          onChange={next => void pick(modality, next || null)}
          label={t(`comfyui.slot.${modality}`)}
          placeholder={online ? t('comfyui.none') : t('comfyui.offlineModels')}
          emptyLabel={online ? t('comfyui.noModel') : t('comfyui.offlineModels')}
          clearLabel={t('comfyui.none')}
          testId={`comfyui-slot-${modality}`}
          describedBy={describedBy}
        />}
      </NotInCatalogField>
    );
  };
  const statusLabel = loading ? null
    : online ? t('comfyui.online', status?.version ?? '')
    : status?.state === 'offline' ? t('comfyui.offline') : t('comfyui.notFound');

  // KT-1706 — the model of each mode is picked in the « Models and fallbacks » block, one picker per row.
  const pickers: Record<MediaModality, ReactNode> | null = status && {
    image: renderSlotPicker(status, 'image'),
    video: renderSlotPicker(status, 'video'),
  };

  return (
    <div className="set-ollama-card" data-testid="comfyui-card">
      {/* KT-1925 (owner) — title, status badge, ONE action: Refresh. */}
      <CardHeader
        className="set-ollama-header"
        level={4}
        title={t('comfyui.title')}
        status={
          <span data-state={status?.state} data-testid="comfyui-status">
            <StatusBadge
              tone={online ? 'success' : status?.state === 'offline' ? 'warning' : 'neutral'}
              icon={loading ? <Loader2 size={10} className="spin" /> : undefined}
            >
              {loading ? t('common.loading') : statusLabel}
            </StatusBadge>
          </span>
        }
        actions={<IconButton size="sm" variant="neutral" onClick={() => void refresh()} disabled={loading || saving !== null} label={t('ollama.refresh')} icon={<RefreshCw size={11} className={loading ? 'spin' : ''} />} />}
      />

      {pickers && (modelsBlock ? modelsBlock(pickers) : (
        <div className="set-agent-fallback" data-testid="comfyui-models">
          {(['image', 'video'] as const).map(modality => (
            <div className="fbr" data-with-model="true" data-mode={modality} key={modality}>
              <span className="fbr-mode">{t(`fallback.mode.${modality}`)}</span>
              <div className="fbr-track"><span className="fbr-model">{pickers[modality]}</span></div>
            </div>
          ))}
        </div>
      ))}

      {error && <p className="set-ollama-context-error" role="alert">{error}</p>}

      {!loading && status && (
        <div className="set-ollama-body">
          {status.state === 'not_found' && (
            <div className="set-ollama-wizard">
              <div className="set-ollama-wizard-title">
                <Download size={14} /> {t('comfyui.installTitle')}
              </div>
              <p className="set-ollama-wizard-desc">{t('comfyui.installDesc')}</p>
              {status.install_command && (
                <div className="set-ollama-commands">
                  <div className="set-ollama-cmd-group">
                    <span className="set-ollama-cmd-label">macOS</span>
                    <code className="set-ollama-cmd">{status.install_command}</code>
                  </div>
                </div>
              )}
              <p className="set-ollama-wizard-desc">{t('comfyui.firstLaunch')}</p>
              <a href={status.download_url} target="_blank" rel="noopener noreferrer" className="set-ollama-link">
                <ExternalLink size={10} /> comfy.org/download
              </a>
            </div>
          )}

          {status.state === 'offline' && (
            <div className="set-ollama-wizard">
              <div className="set-ollama-wizard-title">
                <AlertTriangle size={14} /> {t('comfyui.launchTitle')}
              </div>
              <p className="set-ollama-wizard-desc">{t('comfyui.launchDesc', status.endpoint)}</p>
            </div>
          )}

          {/* The slots stay visible offline, like the Ollama tiers: a saved
              choice is never hidden because the server is down. */}
          <div className="set-ollama-models">
            {status.video_model && status.video_blocker && (
              <p className="set-ollama-context-error" role="alert">{status.video_blocker}</p>
            )}
            {SLOTS.map(({ modality, field }) => status[field] && <MediaReferenceSettings
              key={`${modality}:${status[field]}`} connectionId="local:comfyui" model={status[field] ?? ''} modality={modality} t={t} />)}
            <div className="set-ollama-tier-guidance">💡 {t('comfyui.guidance')}</div>
            {status.models.some(model => !model.family || model.chosen) && (
              <div className="set-ollama-context-list" data-testid="comfyui-families">
                <div className="text-xs text-muted">{t('comfyui.familiesTitle')}</div>
                {status.models.filter(model => !model.family || model.chosen).map(model => {
                  const key = `${model.folder}/${model.file}`;
                  return (
                    <div key={key} className="set-ollama-tier-row">
                      <code className="set-ollama-tier-label" title={key}>{model.file}</code>
                      <SearchableSelect
                        className="searchable-select--compact"
                        value={model.family ?? ''}
                        options={(FAMILIES_BY_FOLDER[model.folder] ?? []).map(family => ({
                          value: family, label: t(`comfyui.family.${family}`), keywords: family,
                        }))}
                        disabled={savingFamily !== null}
                        onChange={next => void pickFamily(model, (next || null) as ComfyFamily | null)}
                        label={t('comfyui.familyFor', model.file)}
                        placeholder={t('comfyui.familyPick')}
                        emptyLabel={t('comfyui.familyPick')}
                        clearLabel={t('comfyui.familyPick')}
                        testId={`comfyui-family-${model.file}`}
                      />
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {online && status.suggestions.length > 0 && (
            <div className="set-ollama-installed" data-testid="comfyui-suggestions">
              <div className="set-ollama-installed-title">
                <Download size={12} /> {t('comfyui.downloadTitle')}
              </div>
              <div className="set-ollama-suggestions">
                {status.suggestions.map(suggestion => {
                  const running = pull?.id === suggestion.id && pull.active;
                  return (
                    <div key={suggestion.id} className="set-ollama-suggestion" data-testid={`comfyui-suggestion-${suggestion.id}`}>
                      <div className="set-ollama-suggestion-head">
                        <span aria-hidden="true">{suggestion.modality === 'image' ? '🖼' : '🎬'}</span>
                        <code className="set-ollama-cmd">{t(`comfyui.suggestion.${suggestion.id}`)}</code>
                        <span className="set-ollama-suggestion-desc">{formatGigabytes(suggestion.bytes, locale)}</span>
                        {suggestion.installed ? (
                          <span className="set-ollama-fresh">{t('comfyui.installed')}</span>
                        ) : running ? (
                          <Button size="sm" icon={<X size={11} />} onClick={cancelPull}>
                            {t('ollama.pullCancel')}
                          </Button>
                        ) : suggestion.downloadable ? (
                          <Button
                            size="sm"
                            icon={<Download size={12} />}
                            disabled={pull?.active === true}
                            onClick={() => startPull(suggestion)}
                            data-testid={`comfyui-pull-${suggestion.id}`}
                          >
                            {t('comfyui.download')}
                          </Button>
                        ) : (
                          <span className="set-ollama-suggestion-desc">{t('comfyui.notDownloadable')}</span>
                        )}
                      </div>
                      <span className="set-ollama-suggestion-desc">{t(`comfyui.family.${suggestion.family}`)}</span>
                      {pull?.id === suggestion.id && pull.progress && (
                        <div role="status">
                          <progress value={pull.progress.completed} max={pull.progress.total} />
                          <span className="set-ollama-suggestion-desc">
                            {formatGigabytes(pull.progress.completed, locale)} / {formatGigabytes(pull.progress.total, locale)}
                          </span>
                        </div>
                      )}
                      {pull?.id === suggestion.id && pull.error && (
                        <div className="set-ollama-context-error" role="alert">{pull.error}</div>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          <MediaWorkflows t={t} />

          {shown && (
            <details className="set-ollama-context-section" data-testid="comfyui-settings">
              <summary className="set-ollama-context-summary text-xs text-muted">{t('comfyui.settingsTitle')}</summary>
              <div className="set-ollama-context-list">
                <div className="set-ollama-context-card">
                  <div className="set-ollama-context-editor">
                    <label htmlFor="comfyui-endpoint">{t('comfyui.settings.endpoint')}</label>
                    <input
                      id="comfyui-endpoint"
                      type="url"
                      value={shown.endpoint}
                      placeholder={status.endpoint}
                      disabled={savingSettings}
                      onChange={event => setDraft({ ...shown, endpoint: event.target.value })}
                    />
                  </div>
                  <div className="set-ollama-context-editor">
                    <label htmlFor="comfyui-install-dir">{t('comfyui.settings.installDir')}</label>
                    <input
                      id="comfyui-install-dir"
                      type="text"
                      value={shown.installDir}
                      placeholder={status.install_dir}
                      disabled={savingSettings}
                      onChange={event => setDraft({ ...shown, installDir: event.target.value })}
                    />
                  </div>
                  <p className="set-ollama-context-hint">{t('comfyui.settings.installDirHint')}</p>
                  <div className="set-ollama-context-editor">
                    <label htmlFor="comfyui-local-limit">{t('comfyui.settings.localLimit')}</label>
                    <input
                      id="comfyui-local-limit"
                      type="number"
                      min={1}
                      max={200}
                      value={limit ?? savedLimit ?? ''}
                      disabled={savingSettings || savedLimit === null}
                      onChange={event => setLimit(event.target.value)}
                    />
                  </div>
                  <p className="set-ollama-context-hint">{t('comfyui.settings.localLimitHint')}</p>
                </div>
                {SLOTS.map(({ modality, icon }) => {
                  const family = slotFamily(status, modality);
                  const defaults = status.family_defaults.find(entry => entry.family === family)?.settings;
                  const slot = shown[modality];
                  const fallback = (value: string | number | undefined) => defaults ? t('comfyui.settings.default', String(value)) : t('comfyui.settings.auto');
                  return (
                    <div key={modality} className="set-ollama-context-card" data-testid={`comfyui-settings-${modality}`}>
                      <div className="set-ollama-context-head">
                        <span><span aria-hidden="true" style={{ marginRight: 4 }}>{icon}</span>{t(`comfyui.slot.${modality}`)}</span>
                        {family && <span className="text-2xs text-muted">{t(`comfyui.family.${family}`)}</span>}
                      </div>
                      <div className="set-ollama-context-editor">
                        <label htmlFor={`comfyui-steps-${modality}`}>{t('comfyui.settings.steps')}</label>
                        <input
                          id={`comfyui-steps-${modality}`}
                          type="number"
                          min={1}
                          max={200}
                          value={slot.steps}
                          placeholder={fallback(defaults?.steps)}
                          disabled={savingSettings}
                          onChange={event => editSlot(modality, 'steps', event.target.value)}
                        />
                        <label htmlFor={`comfyui-cfg-${modality}`}>{t('comfyui.settings.cfg')}</label>
                        <input
                          id={`comfyui-cfg-${modality}`}
                          type="number"
                          min={0}
                          max={30}
                          step={0.5}
                          value={slot.cfg}
                          placeholder={fallback(defaults?.cfg)}
                          disabled={savingSettings}
                          onChange={event => editSlot(modality, 'cfg', event.target.value)}
                        />
                      </div>
                      {modality === 'image' && family === 'sdxl' && <div className="set-ollama-context-editor">
                        <label htmlFor="comfyui-denoise">{t('comfyui.settings.denoise')}</label>
                        <input id="comfyui-denoise" type="number" min={0} max={0.99} step={0.05}
                          value={slot.denoise} placeholder="0.55" disabled={savingSettings}
                          onChange={event => editSlot(modality, 'denoise', event.target.value)} />
                        <p className="set-hint">{t('comfyui.settings.denoiseHint')}</p>
                      </div>}
                      <div className="set-ollama-tier-row">
                        <span className="set-ollama-tier-label">{t('comfyui.settings.sampler')}</span>
                        <SearchableSelect
                          className="searchable-select--compact"
                          value={slot.sampler}
                          options={choiceOptions(status.samplers, slot.sampler)}
                          disabled={savingSettings}
                          onChange={next => editSlot(modality, 'sampler', next)}
                          label={t('comfyui.settings.sampler')}
                          placeholder={fallback(defaults?.sampler)}
                          emptyLabel={t('comfyui.offlineModels')}
                          clearLabel={fallback(defaults?.sampler)}
                          testId={`comfyui-sampler-${modality}`}
                        />
                      </div>
                      <div className="set-ollama-tier-row">
                        <span className="set-ollama-tier-label">{t('comfyui.settings.scheduler')}</span>
                        <SearchableSelect
                          className="searchable-select--compact"
                          value={slot.scheduler}
                          options={choiceOptions(family === 'flux2_klein4b' ? ['flux2', ...status.schedulers] : status.schedulers, slot.scheduler)}
                          disabled={savingSettings}
                          onChange={next => editSlot(modality, 'scheduler', next)}
                          label={t('comfyui.settings.scheduler')}
                          placeholder={fallback(defaults?.scheduler)}
                          emptyLabel={t('comfyui.offlineModels')}
                          clearLabel={fallback(defaults?.scheduler)}
                          testId={`comfyui-scheduler-${modality}`}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
              <p className="set-ollama-context-hint">{t('comfyui.settings.hint')}</p>
              {settingsError && <div className="set-ollama-context-error" role="alert">{settingsError}</div>}
              {/* KT-1925 — the section's one solid action: it applies the generation settings. */}
              <Button
                variant="primary"
                size="sm"
                disabled={savingSettings || (draft === null && limit === null)}
                onClick={() => void saveSettings()}
                data-testid="comfyui-settings-save"
                icon={savingSettings ? <Loader2 size={11} className="spin" /> : <Save size={11} />}
              >
                {t('comfyui.settings.save')}
              </Button>
            </details>
          )}
        </div>
      )}
    </div>
  );
}
