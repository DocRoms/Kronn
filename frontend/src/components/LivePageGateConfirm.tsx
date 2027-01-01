import { ConfirmDialog } from './ui/ConfirmDialog';
import { useT } from '../lib/I18nContext';
import { useArmedConfirm } from '../hooks/useArmedConfirm';
import type { LivePageGateConfirm as GateConfirm } from '../hooks/useLivePageRuns';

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
export function LivePageGateConfirm({ pending, confirm, cancel }: GateConfirm) {
  const { t } = useT();
  const armedConfirm = useArmedConfirm(pending, confirm);
  if (!pending) return null;
  const { request, run } = pending;
  return (
    <ConfirmDialog
      open
      tone={request.decision === 'approve' ? 'primary' : 'danger'}
      title={t('livePage.gate.title', run.workflow_name, run.current_step ?? '')}
      message={request.comment
        ? `${t('livePage.gate.message')}\n${t('livePage.gate.comment', request.comment)}`
        : t('livePage.gate.message')}
      confirmLabel={t(CONFIRM_KEY[request.decision])}
      onConfirm={armedConfirm}
      onCancel={cancel}
    />
  );
}
