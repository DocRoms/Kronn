import { useState } from 'react';
import { ConfirmDialog } from './ui/ConfirmDialog';
import { DoNotAskAgain } from './DoNotAskAgain';
import { useT } from '../lib/I18nContext';
import { useArmedConfirm } from '../hooks/useArmedConfirm';
import type { LivePageGateConfirm as GateConfirm } from '../hooks/useLivePageGate';

const CONFIRM_KEY = {
  approve: 'livePage.gate.approve',
  request_changes: 'livePage.gate.requestChanges',
  reject: 'livePage.gate.reject',
} as const;

/**
 * Kronn's own card for a Gate decision a Page asked for. The Page's markup is
 * written by its author: it may ask, only this card's click decides, one Gate
 * at a time, named by its workflow and step, and never the click that opened it.
 */
export function LivePageGateConfirm({ pending, ...answers }: GateConfirm) {
  return pending && <Card key={pending.request.requestId} pending={pending} {...answers} />;
}

function Card({ pending, confirm, cancel }: GateConfirm & { pending: NonNullable<GateConfirm['pending']> }) {
  const { t } = useT();
  const [remember, setRemember] = useState(false);
  const armedConfirm = useArmedConfirm(pending, () => confirm(remember));
  const { request, run } = pending;
  return (
    <ConfirmDialog
      open
      tone={request.decision === 'approve' ? 'primary' : 'danger'}
      title={t('livePage.gate.title', pending.workflow, run.current_step ?? '')}
      message={[
        t('livePage.gate.message'),
        ...(pending.project ? [t('livePage.gate.project', pending.project)] : []),
        ...(request.comment ? [t('livePage.gate.comment', request.comment)] : []),
      ].join('\n')}
      confirmLabel={t(CONFIRM_KEY[request.decision])}
      onConfirm={armedConfirm}
      onCancel={cancel}
    >
      <DoNotAskAgain
        checked={remember}
        onChange={setRemember}
        hint={t('livePage.remember.gate', t(CONFIRM_KEY[request.decision]))}
        always={pending.canRemember ? null
          : t(request.comment ? 'livePage.remember.commentAlways' : 'livePage.remember.gateAlways')}
      />
    </ConfirmDialog>
  );
}
