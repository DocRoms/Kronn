// KT-2212 (owner decision, 5 December 2026) — a human's refusal of an agent's
// Quick Exec line blocks its command in the project: the trust level no longer
// approves an agent line running it there. A line waiting because of a block
// says why, with « Lever le blocage ». Lifting is the human's only, explicit
// (a confirmation step), and asks the authenticator code when one is enrolled,
// as raising a level does: the trust routes take the code in their body.
import { useState } from 'react';
import { ShieldAlert } from 'lucide-react';
import { trust as trustApi } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import { askStrongCode, CONFIRMATION_LOCKED, isCodeRefusal, StrongConfirmExhausted } from '../lib/strongConfirm';
import { localizedRefusal } from '../lib/userError';
import { formatResourceDate } from '../lib/formatResourceDate';
import { useT } from '../lib/I18nContext';
import type { QuickExecBinaryBlock } from '../types/generated';
import './QuickExecActivation.css';

const LIFT_PATH = '/api/trust/quick-exec-blocks/lift';
/** Wrong codes before the lift gives up (the server locks at five anyway). */
const MAX_CODES = 5;

/** Lift `block`: the confirmation, then the code. With an authenticator
 * enrolled the code is asked before the first request, as a level raise asks
 * it, so a lift never spends a request on a missing code; the server still
 * asks for one if this read was wrong (round 8). */
async function liftBlock(block: QuickExecBinaryBlock): Promise<boolean> {
  let proof: string | undefined;
  let enrolled = false;
  try {
    enrolled = (await trustApi.overview())?.proof.enrolled === true;
  } catch {
    // Unknown: the server asks for the code, without counting a failure.
  }
  if (enrolled) {
    const code = await askStrongCode('POST', LIFT_PATH, null);
    if (code === null) return false;
    proof = code;
  }
  for (let asked = 0; ; asked += 1) {
    try {
      await trustApi.liftQuickExecBlock({
        project_id: block.project_id,
        binary: block.binary,
        confirmed: true,
        ...(proof !== undefined && { proof }),
      });
      return true;
    } catch (error) {
      // A wrong code, or the lock after repeated ones, which a backup code lifts: ask again.
      if (!(error instanceof ApiRequestError) || !isCodeRefusal(error.code)) throw error;
      if (asked >= MAX_CODES) throw new StrongConfirmExhausted(error);
      // The dialog words the refusal of the code just sent, and a lock met before any: a backup code lifts it.
      const shown = proof !== undefined || error.code === CONFIRMATION_LOCKED;
      const code = await askStrongCode('POST', LIFT_PATH, shown ? error.message : null, shown ? { messageCode: error.code } : {});
      if (code === null) return false;
      proof = code;
    }
  }
}

export function QuickExecBlockNote({ block, onLifted, showReason = true }: {
  block: QuickExecBinaryBlock;
  /** Called once the block is lifted, so the caller reads the lines again. */
  onLifted?: () => void;
  /** Without it, the lift control alone (a list that says the rest). */
  showReason?: boolean;
}) {
  const { t, tp, locale } = useT();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lifted, setLifted] = useState(false);

  const onConfirm = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      if (await liftBlock(block)) {
        setLifted(true);
        setConfirming(false);
        onLifted?.();
      }
    } catch (cause) {
      setError(localizedRefusal(cause, t, tp, locale));
    } finally {
      setBusy(false);
    }
  };

  if (lifted) {
    return (
      <p className="qe-activation-card__hint" role="status" data-testid="qe-block-lifted">
        {t('qeBlock.lifted', block.binary)}
      </p>
    );
  }
  return (
    <div className="qe-activation-block" data-testid="qe-block-note" data-binary={block.binary}>
      {showReason && (
        <p className="qe-activation-card__hint">
          <ShieldAlert size={12} aria-hidden="true" />{' '}
          {t('qeBlock.note', block.binary, formatResourceDate(block.refused_at, locale))}
        </p>
      )}
      <div className="qe-activation-card__actions">
        {!confirming ? (
          <button
            type="button"
            className="qe-activation-btn"
            data-kind="secondary"
            onClick={() => setConfirming(true)}
          >
            {t('qeBlock.lift')}
          </button>
        ) : (
          <>
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="primary"
              disabled={busy}
              onClick={() => { void onConfirm(); }}
            >
              {t('qeBlock.confirm', block.binary)}
            </button>
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="secondary"
              disabled={busy}
              onClick={() => { setConfirming(false); setError(null); }}
            >
              {t('qeBlock.cancel')}
            </button>
          </>
        )}
      </div>
      {error && <p role="alert" className="qe-activation-card__error">{error}</p>}
    </div>
  );
}
