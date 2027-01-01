import { useState } from 'react';
import { ConfirmDialog } from './ui/ConfirmDialog';
import { DoNotAskAgain } from './DoNotAskAgain';
import { useArmedConfirm } from '../hooks/useArmedConfirm';
import type { LivePageRefreshConfirm as RefreshConfirm } from '../hooks/useLivePageRefresh';
import { useT } from '../lib/I18nContext';

/** Kronn's own card: a page asks for fresh data, this button runs the workflow it names. */
export function LivePageRefreshConfirm({ pending, ...answers }: RefreshConfirm) {
  return pending && <Card key={pending.request.requestId} pending={pending} {...answers} />;
}

function Card({ pending, confirm, cancel }: RefreshConfirm & { pending: NonNullable<RefreshConfirm['pending']> }) {
  const { t } = useT();
  const [remember, setRemember] = useState(false);
  const armedConfirm = useArmedConfirm(pending, () => confirm(remember));
  const reason = pending.alwaysAsks ?? 'unknown';
  return (
    <ConfirmDialog
      open
      tone="primary"
      title={t('livePage.refresh.title', pending.workflow)}
      message={t('livePage.refresh.message', pending.request.dataset)}
      confirmLabel={t('livePage.refresh.confirm')}
      onConfirm={armedConfirm}
      onCancel={cancel}
    >
      <DoNotAskAgain
        checked={remember}
        onChange={setRemember}
        hint={t('livePage.remember.workflow')}
        alsoRuns={pending.alsoRuns}
        always={pending.canRemember ? null : t('livePage.remember.always', t(`pages.trust.reason.${reason}`))}
      />
    </ConfirmDialog>
  );
}
