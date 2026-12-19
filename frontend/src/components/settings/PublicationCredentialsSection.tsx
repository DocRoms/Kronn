// KT-619 — enrolling the credentials that may publish an important card.
//
// The authority is typed in and held in component state for the length of one
// administration session. It is never stored: not in localStorage, not in a
// URL, not in a query string. Reloading the page asks again, which is the
// point — a secret that survives a reload is a secret sitting somewhere.

import { useCallback, useRef, useState } from 'react';
import { KeyRound, Lock, RotateCw, ShieldOff, Copy, Check } from 'lucide-react';
import { publicationCredentials as api } from '../../lib/api';
import { isStrongDeclined } from '../../lib/strongConfirm';
import type { GrantRole, HumanCredential } from '../../types/generated';
import './PublicationCredentials.css';
import type { ToastFn } from '../../hooks/useToast';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { useConfirm } from '../ui/useConfirm';
import '../../pages/SettingsPage.css';

interface Props {
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
}

/// Shown once, then gone. Kept out of the credential list on purpose.
interface Minted {
  label: string;
  secret: string;
}

export function PublicationCredentialsSection({ toast, t }: Props) {
  const [authority, setAuthority] = useState('');
  const [credentials, setCredentials] = useState<HumanCredential[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [label, setLabel] = useState('');
  const [role, setRole] = useState<GrantRole>('human');
  const [minted, setMinted] = useState<Minted | null>(null);
  const [copied, setCopied] = useState(false);
  /// Where the bootstrap secret landed after a rotation. A path, never a secret.
  const [relocated, setRelocated] = useState<string | null>(null);
  // `busy` is React state, so it is not observable until the next render. Two
  // synchronous events — a double click, Enter on a focused button while the
  // click lands — both see `busy === false` and both fire. For a mutation that
  // MINTS A SECRET that is one secret too many, so the gate is a ref, which
  // changes now.
  const inFlight = useRef(false);
  const { confirm, dialog: confirmDialog } = useConfirm();

  /// Run `work` at most once at a time, whatever the event loop does.
  const once = useCallback(async (work: () => Promise<void>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    try {
      await work();
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }, []);

  const load = useCallback(
    async (secret: string) => {
      setBusy(true);
      try {
        setCredentials(await api.list(secret));
      } catch {
        // The server refuses every wrong authority the same way, so the UI
        // says the same thing: telling the user which guard they tripped would
        // tell an attacker what to try next.
        setCredentials(null);
        // And drop any secret still on screen. After a failed reload we no
        // longer know whether it is current — it may have been rotated away by
        // the very call that failed — and a stale secret displayed as usable is
        // worse than showing none.
        setMinted(null);
        toast(t('settings.credentials.refused'), 'error');
      } finally {
        setBusy(false);
      }
    },
    [toast, t],
  );

  const unlock = async (event: React.FormEvent) => {
    event.preventDefault();
    if (authority.trim()) await load(authority.trim());
  };

  const enrol = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!label.trim()) return;
    await once(async () => {
      try {
        const created = await api.enrol(authority.trim(), role, label.trim());
        // The only moment this value exists outside the server.
        setMinted({ label: created.credential.label, secret: created.secret });
        setLabel('');
        await load(authority.trim());
      } catch (error) {
        // KT-2332: a closed code dialog enrols nothing and reports nothing.
        if (!isStrongDeclined(error)) toast(t('settings.credentials.enrolFailed'), 'error');
      }
    });
  };

  const revoke = async (credential: HumanCredential) => {
    const reason = window.prompt(t('settings.credentials.revokeReason', credential.label));
    if (reason === null) return;
    await once(async () => {
      try {
        await api.revoke(authority.trim(), credential.id, reason || '—');
        await load(authority.trim());
        toast(t('settings.credentials.revoked', credential.label), 'success');
      } catch (error) {
        if (!isStrongDeclined(error)) toast(t('settings.credentials.revokeFailed'), 'error');
      }
    });
  };

  const rotate = async (credential: HumanCredential) => {
    await once(async () => {
      try {
        const secret = await api.rotate(authority.trim(), credential.id);
        setMinted({ label: credential.label, secret });
        await load(authority.trim());
      } catch (error) {
        // A closed code dialog replaced nothing: the secret shown is still current.
        if (isStrongDeclined(error)) return;
        // The displayed secret may already be the one that was replaced, and a
        // stale secret shown as current is worse than none at all.
        setMinted(null);
        toast(t('settings.credentials.rotateFailed'), 'error');
      }
    });
  };

  /// Rotate the bootstrap secret itself — the way out when it may have leaked.
  ///
  /// The one who LOST it cannot come through here at all: proving you are the
  /// operator when you can no longer authenticate is a filesystem question, so
  /// that door is a `recover-admin-secret` file in the private directory,
  /// honoured at the next boot.
  const rotateAdmin = async () => {
    if (!(await confirm({
      title: t('settings.credentials.rotateAdmin'),
      message: t('settings.credentials.rotateAdminConfirm'),
      confirmLabel: t('settings.credentials.rotateAdmin'),
    }))) return;
    await once(async () => {
      try {
        const { path } = await api.rotateAdmin(authority.trim());
        // What the operator just typed no longer authenticates anything, so the
        // screen goes back to the lock rather than leaving a dead authority in
        // a field that looks live.
        setRelocated(path);
        setCredentials(null);
        setAuthority('');
        setMinted(null);
      } catch (error) {
        if (!isStrongDeclined(error)) toast(t('settings.credentials.rotateAdminFailed'), 'error');
      }
    });
  };

  const copySecret = async () => {
    if (!minted) return;
    try {
      await navigator.clipboard.writeText(minted.secret);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      // Clipboard access is refused often enough that failing silently would
      // look like the button doing nothing.
      toast(t('settings.credentials.copyFailed'), 'error');
    }
  };

  return (
    // KT-1923 — `credentials`: its anchor in Settings > Security.
    <section id="credentials" className="settings-section" aria-labelledby="credentials-heading">
      <h2 id="credentials-heading">
        <KeyRound size={18} aria-hidden="true" /> {t('settings.credentials.title')}
      </h2>
      <p className="settings-hint">{t('settings.credentials.intro')}</p>
      {confirmDialog}

      {relocated && (
        <div className="settings-callout" role="status">
          <p>
            <strong>{t('settings.credentials.rotatedAdmin')}</strong>
          </p>
          <code>{relocated}</code>
          <p className="settings-hint">{t('settings.credentials.rotatedAdminHint')}</p>
        </div>
      )}

      {credentials === null ? (
        // Locked, this is ONE thing to do, and it was reading as four: a
        // label, a field, a button and two paragraphs of prose with equal
        // weight, one of them a recovery procedure almost nobody needs. The
        // block now frames itself, the field carries its own one-line note,
        // and the way out of a lost secret waits behind a disclosure.
        <div className="settings-callout settings-locked">
          <p className="settings-locked-lead">
            <Lock size={15} aria-hidden="true" /> {t('settings.credentials.lockedLead')}
          </p>
          <form onSubmit={unlock} className="settings-row">
            <label htmlFor="credentials-authority">
              {t('settings.credentials.authorityLabel')}
            </label>
            <input
              id="credentials-authority"
              type="password"
              autoComplete="off"
              value={authority}
              onChange={(event) => setAuthority(event.target.value)}
              placeholder={t('settings.credentials.authorityPlaceholder')}
            />
            {/* KT-1925 — locked, unlocking is the section's one solid action. */}
            <Button type="submit" variant="primary" size="sm" disabled={busy || !authority.trim()}>
              {t('settings.credentials.unlock')}
            </Button>
            <p className="settings-hint">{t('settings.credentials.authorityHint')}</p>
          </form>
          {/* The operator who cannot get past this form is exactly the one no
              button here can help: the way back is a file in the private
              directory, so the screen says so instead of leaving them stuck —
              but it says it on demand, not over the shoulder of everyone who
              simply has their secret to hand. */}
          <details className="settings-locked-recovery">
            <summary>{t('settings.credentials.recoverySummary')}</summary>
            <p className="settings-hint">{t('settings.credentials.recoveryHint')}</p>
          </details>
        </div>
      ) : (
        <>
          <form onSubmit={enrol} className="settings-row">
            <label htmlFor="credentials-label">{t('settings.credentials.newLabel')}</label>
            <input
              id="credentials-label"
              value={label}
              onChange={(event) => setLabel(event.target.value)}
              maxLength={100}
            />
            <label htmlFor="credentials-role">{t('settings.credentials.newRole')}</label>
            <select
              id="credentials-role"
              value={role}
              onChange={(event) => setRole(event.target.value as GrantRole)}
            >
              <option value="human">{t('settings.credentials.role.human')}</option>
              <option value="orchestrator">
                {t('settings.credentials.role.orchestrator')}
              </option>
            </select>
            {/* Unlocked, enrolling a credential is the one solid action. */}
            <Button type="submit" variant="primary" size="sm" disabled={busy || !label.trim()}>
              {t('settings.credentials.enrol')}
            </Button>
          </form>

          {minted && (
            <div className="settings-callout" role="status">
              <p>
                <strong>{t('settings.credentials.mintedOnce', minted.label)}</strong>
              </p>
              <code>{minted.secret}</code>
              <IconButton
                size="sm"
                label={t('settings.credentials.copy')}
                icon={copied ? <Check size={14} /> : <Copy size={14} />}
                onClick={copySecret}
              />
              <p className="settings-hint">{t('settings.credentials.mintedHint')}</p>
            </div>
          )}

          <table className="settings-table">
            <caption className="sr-only">{t('settings.credentials.tableCaption')}</caption>
            <thead>
              <tr>
                <th scope="col">{t('settings.credentials.colLabel')}</th>
                <th scope="col">{t('settings.credentials.colRole')}</th>
                <th scope="col">{t('settings.credentials.colState')}</th>
                <th scope="col">{t('settings.credentials.colActions')}</th>
              </tr>
            </thead>
            <tbody>
              {credentials.length === 0 && (
                <tr>
                  <td colSpan={4}>{t('settings.credentials.empty')}</td>
                </tr>
              )}
              {credentials.map((credential) => (
                <tr key={credential.id} data-revoked={credential.revoked_at ? 'true' : 'false'}>
                  <td>{credential.label}</td>
                  <td>{t(`settings.credentials.role.${credential.role}`)}</td>
                  <td>
                    {credential.revoked_at
                      ? t('settings.credentials.stateRevoked', credential.revoked_reason || '—')
                      : t('settings.credentials.stateLive')}
                  </td>
                  <td>
                    <IconButton
                      size="sm"
                      variant="neutral"
                      label={t('settings.credentials.rotate', credential.label)}
                      icon={<RotateCw size={14} />}
                      onClick={() => rotate(credential)}
                      disabled={busy || Boolean(credential.revoked_at)}
                    />
                    {/* KT-1925 — red; its reason prompt is the confirmation (cancelling it revokes nothing). */}
                    <IconButton
                      size="sm"
                      variant="danger"
                      label={t('settings.credentials.revoke', credential.label)}
                      icon={<ShieldOff size={14} />}
                      onClick={() => revoke(credential)}
                      disabled={busy || Boolean(credential.revoked_at)}
                    />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>

          <div className="settings-row">
            {/* Rotating the bootstrap secret revokes the one typed above: red, and confirmed. */}
            <Button variant="danger" size="sm" icon={<RotateCw size={14} />} onClick={rotateAdmin} disabled={busy}>
              {t('settings.credentials.rotateAdmin')}
            </Button>
            <p className="settings-hint">{t('settings.credentials.rotateAdminHint')}</p>
          </div>
        </>
      )}
    </section>
  );
}
