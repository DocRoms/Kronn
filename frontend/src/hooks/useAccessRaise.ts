// KT-2103 — one path for every access write: it is sent as asked, and only
// when the server measures a raise and refuses it for the missing gates does
// the raise confirmation open, to send it again with them.
import { useCallback, useRef, useState } from 'react';
import { trust as trustApi } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import { useT } from '../lib/I18nContext';
import { userError } from '../lib/userError';
import { announceAccessChange } from './useAccessLevel';
import type { AgentType, TrustLevel, TrustOverview } from '../types/generated';

/** What a raise sends besides the write itself. */
export interface RaiseGates {
  acknowledged_risks: boolean;
  acknowledged_vault_unprotected: boolean;
  proof?: string;
}

/** One write, as the confirmation names it and sends it again. */
export interface AccessWrite {
  /** The level it sets; null for a reset, whose effect only the server measures. */
  level: TrustLevel | null;
  /** The agent it concerns; null for the scope itself. */
  agent: AgentType | null;
  send: (gates?: RaiseGates) => Promise<unknown>;
}

/** The `error_code` of a trust write's refusal (`api::trust`). */
export const TRUST_REFUSAL = {
  /** A raise sent without `acknowledged_risks` (400): the confirmation opens. */
  raise: 'raise_confirmation_required',
  vault: 'vault_unprotected_acknowledgement_required',
  /** The code is missing, wrong or already used (403). */
  code: 'strong_confirmation_required',
  notEnrolled: 'not_enrolled',
  locked: 'confirmation_locked',
  enrolmentPending: 'enrolment_pending',
  /** The levels changed between the measure and the write (409). */
  changed: 'access_changed',
} as const;

const refusal = (error: unknown) => (error instanceof ApiRequestError ? error.code : undefined);

export function useAccessRaise({ report, onDone }: { report: (message: string) => void; onDone?: () => void }) {
  const { t } = useT();
  const [overview, setOverview] = useState<TrustOverview | null>(null);
  const [pending, setPending] = useState<AccessWrite | null>(null);
  const [proof, setProof] = useState('');
  const [proofError, setProofError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);

  const reloadOverview = useCallback(() => {
    Promise.resolve()
      .then(() => trustApi.overview())
      .then(loaded => { if (loaded) setOverview(loaded); })
      .catch(() => /* nothing to raise until it is read */ undefined);
  }, []);

  /** Runs one write at a time: two quick clicks never send two requests. */
  const guarded = async (action: () => Promise<void>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    try {
      await action();
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  const succeeded = () => {
    onDone?.();
    announceAccessChange();
  };

  /** A 409 reloads every access view: what was confirmed is no longer what is
   *  stored. A refused proof keeps the dialog, with the message it has for it. */
  const failed = (error: unknown) => {
    switch (refusal(error)) {
      case TRUST_REFUSAL.changed:
        setPending(null);
        report(t('access.conflict'));
        announceAccessChange();
        return;
      case TRUST_REFUSAL.code:
        setProofError(t('access.raise.codeRequired'));
        return;
      // The lockout is shown from the overview, read again after any refusal.
      case TRUST_REFUSAL.locked:
        return;
      case TRUST_REFUSAL.notEnrolled:
        report(t('trust.panel.proofMissing'));
        return;
      case TRUST_REFUSAL.enrolmentPending:
        report(t('trust.proof.statusPending'));
        return;
      case TRUST_REFUSAL.vault:
        report(t('trust.control.vaultUnavailable'));
        return;
      default:
        report(userError(error));
    }
  };

  const submit = (write: AccessWrite) => guarded(async () => {
    try {
      await write.send();
      succeeded();
    } catch (error) {
      if (refusal(error) !== TRUST_REFUSAL.raise) {
        failed(error);
        return;
      }
      try {
        const loaded = await trustApi.overview();
        if (loaded) setOverview(loaded);
        setProof('');
        setProofError(null);
        setPending(write);
      } catch (loadError) {
        report(userError(loadError));
      }
    }
  });

  const confirm = () => guarded(async () => {
    if (!pending) return;
    const enrolled = overview?.proof.enrolled === true;
    const code = proof.trim();
    if (enrolled && code === '') {
      setProofError(t('access.raise.codeRequired'));
      return;
    }
    try {
      await pending.send({
        acknowledged_risks: true,
        acknowledged_vault_unprotected: overview != null && !overview.sandbox.protected,
        ...(enrolled && { proof: code }),
      });
      setPending(null);
      succeeded();
    } catch (error) {
      failed(error);
      // A refused code may have started a lockout: show it as it is now.
      reloadOverview();
    }
  });

  return {
    overview, reloadOverview, pending, busy, proof, proofError,
    setProof: (value: string) => { setProof(value); setProofError(null); },
    submit, confirm, cancel: () => setPending(null),
  };
}
