import { RefreshCw } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { Notice } from './ui/Notice';

/** KT-1890 — what a page or a list shows when its first load failed: never its
 *  "nothing yet" state. `what` names the lists when only some are missing. */
export function LoadFailedNotice({ onRetry, what, className }: {
  onRetry: () => void;
  what?: string | undefined;
  className?: string | undefined;
}) {
  const { t } = useT();
  return (
    <Notice
      tone="danger"
      className={className}
      testId="load-failed"
      title={what ? t('common.loadFailed.titleOf', what) : t('common.loadFailed.title')}
      action={{ label: t('disc.loadRetry'), icon: <RefreshCw />, onClick: onRetry }}
    >
      {t('common.loadFailed.hint')}
    </Notice>
  );
}
