import { ConfirmDialog } from './ui/ConfirmDialog';
import { useArmedConfirm } from '../hooks/useArmedConfirm';
import type { LivePageRefreshConfirm as RefreshConfirm } from '../hooks/useLivePageRefresh';
import { useT } from '../lib/I18nContext';

/** Kronn's own card: a page asks for fresh data, this button runs the workflow it names. */
export function LivePageRefreshConfirm({ pending, confirm, cancel }: RefreshConfirm) {
  const { t } = useT();
  const armedConfirm = useArmedConfirm(pending, confirm);
  if (!pending) return null;
  return (
    <ConfirmDialog
      open
      tone="primary"
      title={t('livePage.refresh.title', pending.workflow)}
      message={t('livePage.refresh.message', pending.request.dataset)}
      confirmLabel={t('livePage.refresh.confirm')}
      onConfirm={armedConfirm}
      onCancel={cancel}
    />
  );
}
