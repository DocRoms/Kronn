// KT-2755 — the billed models an agent may name besides the one in the slot.
import { useEffect, useRef, useState } from 'react';
import { X } from 'lucide-react';
import { media } from '../../lib/api';
import { settingsRefusal } from '../../lib/userError';
import type { MediaModality } from '../../types/generated';
import { SearchableSelect, type SearchableSelectOption } from '../SearchableSelect';

interface Props {
  connectionId: string;
  model: string;
  modality: MediaModality;
  /** What the source's catalogue lists for this modality. */
  options: SearchableSelectOption[];
  t: (key: string, ...args: (string | number)[]) => string;
}

export function MediaAllowedModels({ connectionId, model, modality, options, t }: Props) {
  const [open, setOpen] = useState(false);
  const [others, setOthers] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const inFlight = useRef(false);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    media.usableModels(connectionId, modality).then(result => {
      if (!cancelled) setOthers(result.models.filter(entry => entry !== result.configured));
    }).catch(cause => {
      if (!cancelled) setError(settingsRefusal(cause, t));
    });
    return () => { cancelled = true; };
  }, [open, connectionId, modality, t]);

  const save = async (models: string[]) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setSaving(true);
    setError(null);
    try {
      const result = await media.setAllowedModels({ connection_id: connectionId, modality, models });
      setOthers(result.models.filter(entry => entry !== result.configured));
    } catch (cause) {
      setError(settingsRefusal(cause, t));
    } finally {
      inFlight.current = false;
      setSaving(false);
    }
  };

  const title = t('media.allowed.title', modality === 'image' ? t('comfyui.slot.image') : t('comfyui.slot.video'));
  return (
    <details className="set-ollama-context-section" onToggle={event => setOpen(event.currentTarget.open)}>
      <summary className="set-ollama-context-summary text-xs text-muted">{title}</summary>
      {open && <div className="set-ollama-context-card">
        <p className="set-hint">{t('media.allowed.hint', model)}</p>
        {others && others.length === 0 && <p>{t('media.allowed.none')}</p>}
        {others && others.length > 0 && <ul className="set-media-allowed-list">
          {others.map(entry => <li key={entry}>
            <code title={entry}>{entry}</code>
            <button type="button" className="set-ignore-chip-x" disabled={saving} aria-label={t('media.allowed.remove', entry)}
              onClick={() => void save(others.filter(kept => kept !== entry))}><X size={12} aria-hidden="true" /></button>
          </li>)}
        </ul>}
        {others && <SearchableSelect value="" allowCustomValue disabled={saving} clearable={false}
          options={options.filter(option => option.value !== model && !others.includes(option.value))}
          onChange={added => { if (added) void save([...others, added]); }}
          label={t('media.allowed.add')} placeholder={t('media.allowed.add')} emptyLabel={t('config.searchModelEmpty')}
          className="searchable-select--compact" testId={`media-allowed-${connectionId}-${modality}`} />}
        {error && <p role="alert" className="set-ollama-context-error">{error}</p>}
      </div>}
    </details>
  );
}
