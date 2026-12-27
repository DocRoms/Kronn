import { useEffect, useState } from 'react';
import { DatabaseZap, X } from 'lucide-react';
import { config } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import { safeGetItem, safeSetItem } from '../../lib/safeStorage';
import { settingsSectionPath } from '../../lib/routes';
import { AppLink } from '../AppLink';
import { Button } from '../ui/Button';
import './RunRetentionBanner.css';

export const RUN_RETENTION_BANNER_KEY = 'kronn:runRetentionBannerDismissed';
/** KT-2335 — below this size the base is not growing in a way worth a warning:
 *  retention is off by default, and a fresh install must open without one. */
export const RUN_RETENTION_WARN_BYTES = 256 * 1024 * 1024;
/** Past this size a dismissal no longer hides the banner. */
export const RUN_RETENTION_REAPPEAR_BYTES = 2 * 1024 * 1024 * 1024;
export const RETENTION_FOCUS_TARGET = 'run-payload-retention';

interface Props {
  /** Known retention window; when omitted the banner reads it from the server config. */
  retentionDays?: number;
  /** A plain click on the setting link, in this tab: navigate (or, on
   *  Configuration itself, scroll) to `/config#run-payload-retention`. */
  onOpenSetting: () => void;
}

/** Shown while run payload retention is off and the base has grown: the database
 *  keeps every run output. */
export function RunRetentionBanner({ retentionDays, onOpenSetting }: Props) {
  const { t } = useT();
  const formatBytes = useFormatBytes();
  const [fetched, setFetched] = useState<number | null>(null);
  const [bytes, setBytes] = useState<number | null>(null);
  const [dismissed, setDismissed] = useState(() => safeGetItem(RUN_RETENTION_BANNER_KEY) === '1');
  const days = retentionDays ?? fetched;
  const off = days === 0;

  useEffect(() => {
    if (retentionDays !== undefined) return;
    let live = true;
    config.getServerConfig()
      .then(cfg => { if (live) setFetched(cfg.run_payload_retention_days ?? null); })
      .catch(() => { /* no banner without the setting */ });
    return () => { live = false; };
  }, [retentionDays]);

  // Only the file size is shown: the per-table walk takes seconds on a large base.
  useEffect(() => {
    if (!off) return;
    let live = true;
    config.dbUsage({ sizeOnly: true })
      .then(usage => { if (live) setBytes(usage.file_bytes); })
      .catch(() => { /* the size is a detail of the banner */ });
    return () => { live = false; };
  }, [off]);

  const grown = bytes !== null && bytes >= RUN_RETENTION_WARN_BYTES;
  const large = bytes !== null && bytes >= RUN_RETENTION_REAPPEAR_BYTES;
  if (!off || !grown || (dismissed && !large)) return null;

  const dismiss = () => {
    safeSetItem(RUN_RETENTION_BANNER_KEY, '1');
    setDismissed(true);
  };

  return (
    <section className="rr-banner" role="note" data-testid="run-retention-banner">
      <DatabaseZap size={18} aria-hidden="true" />
      <div className="rr-banner-body">
        <strong>{t('config.runRetentionBannerTitle')}</strong>
        <span>{t('config.runRetentionBannerSize', formatBytes(bytes))}</span>
        <div className="rr-banner-actions">
          <AppLink className="rr-btn" to={settingsSectionPath(RETENTION_FOCUS_TARGET)} onNavigate={onOpenSetting}>
            {t('config.runRetentionBannerOpen')}
          </AppLink>
          <Button size="sm" variant="ghost" icon={<X size={12} />} onClick={dismiss}>
            {t('config.runRetentionBannerDismiss')}
          </Button>
        </div>
      </div>
    </section>
  );
}
