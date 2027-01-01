// KT-2074 — the limits of the library and of the files of an Artifact, in MB. They apply at once, remove nothing,
// and only a person can change them.
import { useEffect, useState } from 'react';
import { assets as assetsApi } from '../../lib/api';
import type { AssetLimits } from '../../types/generated';
import type { ToastFn } from '../../hooks/useToast';
import { refusalWithFallback } from '../../lib/userError';
import { Button } from '../ui/Button';

interface Props {
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
}

const FIELDS: { key: keyof AssetLimits; label: string; min: number; max?: number }[] = [
  { key: 'file_mb', label: 'settings.library.file', min: 1 },
  { key: 'scope_mb', label: 'settings.library.space', min: 1 },
  { key: 'page_file_mb', label: 'settings.library.pageFile', min: 1 },
  { key: 'page_mb', label: 'settings.library.page', min: 1 },
  { key: 'page_state_mb', label: 'settings.library.pageState', min: 1, max: 32 },
  { key: 'min_free_mb', label: 'settings.library.free', min: 0 },
];

export function AssetLimitsSetting({ toast, t }: Props) {
  const [draft, setDraft] = useState<Record<keyof AssetLimits, string> | null>(null);
  const [saving, setSaving] = useState(false);

  const show = (limits: AssetLimits) => setDraft({
    file_mb: String(limits.file_mb), scope_mb: String(limits.scope_mb), min_free_mb: String(limits.min_free_mb),
    page_file_mb: String(limits.page_file_mb), page_mb: String(limits.page_mb),
    page_state_mb: String(limits.page_state_mb),
  });

  useEffect(() => {
    let gone = false;
    assetsApi.limits()
      .then(limits => { if (!gone) show(limits); })
      .catch(() => { /* The fields stay disabled: nothing false is shown. */ });
    return () => { gone = true; };
  }, []);

  const save = async () => {
    if (!draft) return;
    const number = (key: keyof AssetLimits) => Number(draft[key] || 'none');
    const asked: AssetLimits = {
      file_mb: number('file_mb'), scope_mb: number('scope_mb'), min_free_mb: number('min_free_mb'),
      page_file_mb: number('page_file_mb'), page_mb: number('page_mb'),
      page_state_mb: number('page_state_mb'),
    };
    const whole = FIELDS.every(({ key, min, max = Infinity }) => Number.isInteger(asked[key]) && asked[key] >= min && asked[key] <= max);
    if (!whole || asked.scope_mb < asked.file_mb || asked.page_mb < asked.page_file_mb) {
      toast(t('settings.library.invalid'), 'error');
      return;
    }
    setSaving(true);
    try {
      show(await assetsApi.setLimits(asked));
      toast(t('settings.library.saved'), 'success');
    } catch (cause) {
      toast(refusalWithFallback(cause), 'error');
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="set-section" data-testid="asset-limits">
      <div className="font-semibold">{t('settings.library.title')}</div>
      <p className="set-hint">{t('settings.library.hint')}</p>
      <div className="set-disk-policy">
        {FIELDS.map(({ key, label, min, max }) => (
          <label key={key} className="text-sm">
            {t(label)}{' '}
            <input
              className="set-input set-input-sm"
              type="number"
              min={min}
              max={max}
              value={draft?.[key] ?? ''}
              disabled={!draft || saving}
              onChange={event => { const { value } = event.target; setDraft(now => now && { ...now, [key]: value }); }}
              aria-label={t(label)}
            />
          </label>
        ))}
        <Button onClick={save} disabled={!draft || saving}>{t('settings.disk.savePolicy')}</Button>
      </div>
    </div>
  );
}
