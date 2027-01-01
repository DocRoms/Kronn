// KT-2772 — the revisions every Artifact keeps, unless it has a limit of its own.
import { useEffect, useState } from 'react';
import { pages as pagesApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import type { ToastFn } from '../../hooks/useToast';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import { refusalWithFallback } from '../../lib/userError';
import type { LivePagesHistory } from '../../types/generated';
import { revisionLimits, useRevisionRemoval } from '../useRevisionRemoval';

export function ArtifactHistorySetting({ toast }: { toast: ToastFn }) {
  const { t, tp } = useT();
  const { ask, confirmDialog, limitLabel, formatBytes } = useRevisionRemoval();
  const [all, setAll] = useState<LivePagesHistory | null>(null);

  useEffect(() => {
    let gone = false;
    pagesApi.allHistory()
      .then(read => { if (!gone) setAll(read); })
      .catch(() => { /* The field stays disabled: nothing false is shown. */ });
    return () => { gone = true; };
  }, []);

  const keep = useAsyncGuard(async (kept: number) => {
    try {
      const would = await pagesApi.allHistory(kept);
      const agreed = await ask({ ...would.removable, artifacts: would.removable_pages, always: true });
      if (agreed) setAll(await pagesApi.keepAllRevisions(kept, would.removable.seen));
    } catch (cause) {
      toast(refusalWithFallback(cause), 'error');
    }
  });

  return (
    <div className="set-section" data-testid="artifact-history">
      <div className="font-semibold">{t('settings.pageHistory.title')}</div>
      <p className="set-hint">{t('settings.pageHistory.hint')}</p>
      {all && (
        <p className="set-hint">
          {[tp('settings.pageHistory.revisions', all.revisions), tp('settings.pageHistory.artifacts', all.pages), formatBytes(all.bytes)].join(' · ')}
        </p>
      )}
      <div className="set-disk-policy">
        <label className="text-sm">
          {t('settings.pageHistory.kept')}{' '}
          <select
            className="set-input set-input-sm cursor-pointer"
            value={all?.kept ?? ''}
            disabled={!all}
            aria-label={t('settings.pageHistory.kept')}
            onChange={event => void keep(Number(event.target.value))}
          >
            {!all && <option value="" />}
            <option value={0}>{limitLabel(0)}</option>
            {revisionLimits(all?.kept).map(kept => <option key={kept} value={kept}>{limitLabel(kept)}</option>)}
          </select>
        </label>
      </div>
      {confirmDialog}
    </div>
  );
}
