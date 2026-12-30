// P2 (2026-07) — recovery passphrase for the MCP-secrets encryption key.
//
// The backend keeps the key in the OS keychain + a sidecar, but every copy
// lives ON the machine: an OS reinstall or a lost data dir takes them all
// (exactly the 2026-06-30 incident — 13 plugin tokens unrecoverable). This
// section lets the user wrap the key under a passphrase (Argon2id, backend
// /config/recovery/*) and hands back a RECOVERY CODE to store off-machine.
// Strongly-offered but non-blocking: a nudge when unconfigured, never a gate.
import { settingsRefusal } from '../../lib/userError';
import { useState, useEffect } from 'react';
import { config as configApi } from '../../lib/api';
import { triggerDownload } from '../../lib/downloadBlob';
import type { ToastFn } from '../../hooks/useToast';
import { KeyRound, Copy, Download, ShieldCheck, AlertTriangle } from 'lucide-react';
import { RecoveryRestorePanel } from '../RecoveryRestorePanel';
import { StartNewKeyPanel } from '../StartNewKeyPanel';
import type { RecoveryStatus } from '../../types/generated';
import { clearCredentialLabel } from '../../lib/clearCredentials';
import { dropNotice } from '../../lib/notifications';
import { generateRecoveryPhrase } from '../../lib/recoveryPhrase';
import { Button } from '../ui/Button';
import { useConfirm } from '../ui/useConfirm';
import '../../pages/SettingsPage.css';
import { usePlural } from './usePlural';
import { isStrongDeclined } from '../../lib/strongConfirm';

interface RecoverySectionProps {
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
}

// Mirrors the backend's MIN_RECOVERY_PASSPHRASE_LEN. Length over composition
// rules (NIST): 12+ chars — ideally a few words — is memorable AND puts offline
// brute-force on a leaked export out of practical reach under Argon2id.
const MIN_PASSPHRASE_LEN = 12;

export function RecoverySection({ toast, t }: RecoverySectionProps) {
  const tp = usePlural(t);
  const [configured, setConfigured] = useState<boolean | null>(null);
  const [status, setStatus] = useState<RecoveryStatus | null>(null);
  const [passphrase, setPassphrase] = useState('');
  const [confirm, setConfirm] = useState('');
  const { confirm: askConfirm, dialog: confirmDialog } = useConfirm();
  // Replacing an existing passphrase must prove the current one (backend refuses otherwise).
  const [current, setCurrent] = useState('');
  // A recovery.key from before 0.14.3 may be replaced without its passphrase
  // once the user confirms (the backend keeps it; a restore still tries it).
  const [replaceUnverified, setReplaceUnverified] = useState(false);
  const [saving, setSaving] = useState(false);
  // The code is returned ONCE by /recovery/set — held only in component state,
  // never persisted UI-side.
  const [recoveryCode, setRecoveryCode] = useState<string | null>(null);

  useEffect(() => {
    configApi.getRecoveryStatus()
      .then(s => { setConfigured(s.configured); setStatus(s); })
      .catch(() => setConfigured(null));
  }, []);

  // A recovery.key for ANOTHER key, or a damaged one, is replaced without its
  // passphrase (the backend keeps it aside); a matching one needs it, and one
  // from before 0.14.3 needs it unless the user confirms.
  // Also a matching one whose passphrase is forgotten, once confirmed.
  const confirmable = !!status?.recovery_unverified || (!!configured && !!status?.matches_key);
  const confirmedUnverified = confirmable && replaceUnverified;
  const needsCurrent = !!configured && !status?.recovery_other_key && !status?.recovery_damaged
    && !confirmedUnverified;
  const canSave = passphrase.length >= MIN_PASSPHRASE_LEN && passphrase === confirm && !saving
    && (!needsCurrent || current.length > 0);

  // KT-1686 — the one-step flow: Kronn writes the phrase, the owner stores it
  // and says so. Held in component state only, like the recovery code.
  const [generated, setGenerated] = useState<string | null>(null);
  const storeGenerated = async () => {
    if (!generated || saving) return;
    setSaving(true);
    try {
      const res = await configApi.setRecovery(generated);
      setRecoveryCode(res.recovery_code);
      setConfigured(true);
      setStatus(s => (s ? { ...s, configured: true, matches_key: true } : s));
      setGenerated(null);
      dropNotice('key:beside-data');
      toast(t('settings.recovery.saved'), 'success');
    } catch (e) {
      if (isStrongDeclined(e)) return;
      // The answer can be lost after the backend stored the phrase: say what
      // is true now, not only that the call failed.
      const now = await configApi.getRecoveryStatus().catch(() => null);
      if (now?.configured && now.matches_key) {
        setConfigured(true);
        setStatus(now);
        setGenerated(null);
        dropNotice('key:beside-data');
        toast(t('settings.recovery.codeNotShown'), 'error');
      } else {
        toast(settingsRefusal(e, t), 'error');
      }
    } finally {
      setSaving(false);
    }
  };
  const copyGenerated = () => {
    if (!generated) return;
    navigator.clipboard.writeText(generated)
      .then(() => toast(t('common.copied'), 'success'))
      .catch(() => toast(t('settings.recovery.copyFailed'), 'error'));
  };

  const save = async () => {
    if (!canSave) return;
    setSaving(true);
    try {
      const res = needsCurrent
        ? await configApi.setRecovery(passphrase, current)
        : confirmedUnverified
          ? await configApi.setRecovery(passphrase, undefined, true)
          : await configApi.setRecovery(passphrase);
      setRecoveryCode(res.recovery_code);
      setConfigured(true);
      setStatus(s => (s ? { ...s, matches_key: true, recovery_other_key: false, recovery_unverified: false, recovery_damaged: false } : s));
      setReplaceUnverified(false);
      // The advice of the bell is answered, and a phrase Kronn wrote is void.
      setGenerated(null);
      dropNotice('key:beside-data');
      setPassphrase('');
      setConfirm('');
      setCurrent('');
      toast(t('settings.recovery.saved'), 'success');
    } catch (e) {
      if (isStrongDeclined(e)) return;
      toast(settingsRefusal(e, t), 'error');
    } finally {
      setSaving(false);
    }
  };

  // KT-1594: delete a kept config.toml. The backend checks again that every
  // credential in it is verified, and the strong confirmation applies.
  const [deleting, setDeleting] = useState<string | null>(null);
  const deleteSetAside = async (name: string) => {
    if (!(await askConfirm({ title: t('settings.recovery.deleteSetAsideConfirm', name), confirmLabel: t('settings.recovery.deleteSetAside') }))) return;
    setDeleting(name);
    try {
      await configApi.deleteSetAsideFile(name);
      toast(t('settings.recovery.setAsideDeleted', name), 'success');
      setStatus(await configApi.getRecoveryStatus());
    } catch (e) {
      if (isStrongDeclined(e)) return;
      toast(settingsRefusal(e, t), 'error');
    } finally {
      setDeleting(null);
    }
  };

  const copyCode = () => {
    if (!recoveryCode) return;
    navigator.clipboard.writeText(recoveryCode)
      .then(() => toast(t('settings.recovery.codeCopied'), 'success'))
      .catch(() => toast(t('settings.recovery.copyFailed'), 'error'));
  };

  const downloadCode = () => {
    if (!recoveryCode) return;
    triggerDownload('kronn-recovery-code.txt', new Blob([recoveryCode + '\n'], { type: 'text/plain' }));
  };

  // KT-2334 — a key no passphrase protects is one warning, not three: the
  // actionable one (create the phrase) first, then the copy count, then the nudge.
  const besideData = !!status && !status.key_locked && status.config_holds_key;
  const unprotected = besideData ? 'beside-data'
    : status && !status.key_locked && !status.matches_key && status.copies < 2 ? 'single-copy'
      : configured === false && !recoveryCode ? 'nudge'
        : null;

  return (
    <div id="settings-recovery" className="set-card">
      {confirmDialog}
      <div className="set-section">
        <div className="flex-row gap-4 set-section-header-lg">
          <KeyRound size={14} className="text-accent" />
          <span className="font-semibold text-lg">{t('settings.recovery.title')}</span>
          {configured === true && status?.matches_key !== false && (
            <span className="set-hint-xs flex-row gap-3" data-testid="recovery-configured-badge">
              <ShieldCheck size={12} /> {t('settings.recovery.configured')}
            </span>
          )}
        </div>
        <p className="set-hint">{t('settings.recovery.hint')}</p>

        {/* KT-1007: a locked key is restored here; a blob for another key, or
            a key store holding another key, is said plainly. */}
        {status?.key_locked && (
          <div className="set-expose-warn" data-testid="recovery-locked">
            <AlertTriangle size={13} />
            <span>{t('settings.recovery.lockedHint')}</span>
          </div>
        )}
        {status?.key_locked && (
          <RecoveryRestorePanel toast={toast} t={t} mode="restore" initiallyOpen onRestored={() => window.location.reload()} />
        )}
        {status?.key_locked && <StartNewKeyPanel t={t} onDone={() => window.location.reload()} />}
        {status && !status.key_locked && status.configured && !status.matches_key && (
          <div className="set-expose-warn" data-testid="recovery-mismatch">
            <AlertTriangle size={13} />
            <span>{t(status.recovery_other_key ? 'settings.recovery.otherKeyWarning' : 'settings.recovery.mismatchWarning')}</span>
          </div>
        )}
        {status && (status.stale_sources ?? []).length > 0 && (
          <div className="set-expose-warn" data-testid="recovery-stale">
            <AlertTriangle size={13} />
            <span>{t('settings.recovery.staleWarning', (status.stale_sources ?? []).join(', '))}</span>
          </div>
        )}
        {status && (status.invalid_sources ?? []).length > 0 && (
          <div className="set-expose-warn" data-testid="recovery-invalid">
            <AlertTriangle size={13} />
            <span>{t('settings.recovery.invalidWarning', (status.invalid_sources ?? []).join(', '))}</span>
          </div>
        )}
        {unprotected === 'single-copy' && status && (
          <div className="set-expose-warn" data-testid="recovery-single-copy">
            <AlertTriangle size={13} />
            <span>{t('settings.recovery.singleCopyWarning', status.copies)}</span>
          </div>
        )}
        {status && (status.locked_credentials ?? 0) > 0 && (
          <div className="set-expose-warn" data-testid="recovery-locked-credentials">
            <AlertTriangle size={13} />
            <span>{tp('settings.recovery.lockedCredentialsWarning', status.locked_credentials)}</span>
          </div>
        )}
        {status && !status.key_locked && status.credentials_unavailable && (
          <div className="set-expose-warn" data-testid="recovery-credentials-unavailable">
            <AlertTriangle size={13} />
            <span>{t('keyLocked.credentialsUnavailable', status.credentials_unavailable)}</span>
          </div>
        )}
        {status?.config_set_aside && (
          <div className="set-expose-warn" data-testid="recovery-config-set-aside">
            <AlertTriangle size={13} />
            <span>{status.config_set_aside}</span>
          </div>
        )}
        {unprotected === 'beside-data' && status && (
          <div className="set-expose-warn" data-testid="recovery-key-beside-data">
            <AlertTriangle size={13} />
            <div className="flex-col gap-3">
              <span className="font-semibold">{t('notif.protect.title')}</span>
              <span data-testid="recovery-key-beside-data-body">
                {t(configured && status.matches_key ? 'settings.recovery.phraseActive' : 'notif.protect.body')}
              </span>
              {!configured && generated === null && (
                <div>
                  <Button onClick={() => setGenerated(generateRecoveryPhrase())} data-testid="recovery-generate">
                    {t('notif.protect.create')}
                  </Button>
                </div>
              )}
              {generated !== null && (
                <div className="flex-col gap-3" data-testid="recovery-generated">
                  <span className="set-hint-xs">{t('settings.recovery.generatedHint')}</span>
                  <code data-testid="recovery-generated-phrase">{generated}</code>
                  <div className="flex-row gap-4">
                    <Button variant="ghost" icon={<Copy size={12} />} onClick={copyGenerated} data-testid="recovery-generated-copy">
                      {t('common.copy')}
                    </Button>
                    <Button disabled={saving} onClick={storeGenerated} data-testid="recovery-generated-stored">
                      {t('settings.recovery.generatedStored')}
                    </Button>
                    <Button disabled={saving} onClick={() => setGenerated(null)} data-testid="recovery-generated-cancel">
                      {t('common.cancel')}
                    </Button>
                  </div>
                </div>
              )}
              <details data-testid="recovery-key-beside-data-details">
                <summary>{t('settings.recovery.learnMore')}</summary>
                <span className="set-hint-xs">{t('keyLocked.keyBesideData')}</span>
              </details>
            </div>
          </div>
        )}
        {status && (status.clear_credentials ?? []).length > 0 && (
          <div className="set-expose-warn" data-testid="recovery-clear-credentials">
            <AlertTriangle size={13} />
            <div>
              <span>{t('settings.recovery.clearTitle')}</span>
              <ul>
                {(status.clear_credentials ?? []).map((c, i) => (
                  <li key={`${c.kind}-${c.name}-${c.provider}-${i}`}>
                    {clearCredentialLabel(c, t)}{' — '}
                    {t(c.verified ? 'settings.recovery.clearVerified' : 'settings.recovery.clearUnverified')}
                  </li>
                ))}
              </ul>
            </div>
          </div>
        )}
        {status && (status.set_aside_files ?? []).length > 0 && (
          <div data-testid="recovery-set-aside-files">
            <span className="font-semibold">{t('settings.recovery.setAsideTitle')}</span>
            <p className="set-hint-xs">{t('settings.recovery.setAsideHint')}</p>
            {(status.set_aside_files ?? []).map(file => (
              <div key={file.name} className="flex-col gap-2 mt-4" data-testid={`recovery-set-aside-${file.name}`}>
                <code>{file.name}</code>
                {file.holds_key && <span className="set-hint-xs">{t('settings.recovery.holdsKey')}</span>}
                <ul>
                  {file.credentials.map((c, i) => (
                    <li key={`${c.kind}-${c.name}-${c.provider}-${i}`}>
                      {clearCredentialLabel(c, t)}{' — '}
                      {t(c.verified ? 'settings.recovery.clearVerified' : 'settings.recovery.clearUnverified')}
                    </li>
                  ))}
                </ul>
                {file.blocker && (
                  <span className="set-hint-xs" data-testid={`recovery-set-aside-blocker-${file.name}`}>
                    {t(`settings.recovery.blocker.${file.blocker}`)}
                  </span>
                )}
                <div className="flex-row gap-4">
                  <Button
                    variant="danger"
                    disabled={!file.deletable || deleting !== null}
                    onClick={() => deleteSetAside(file.name)}
                    data-testid={`recovery-set-aside-delete-${file.name}`}
                  >
                    {t('settings.recovery.deleteSetAside')}
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
        {status && (status.rows_moved_from_files ?? []).length > 0 && (
          <div className="set-hint" data-testid="recovery-rows-moved">
            {t('settings.recovery.rowsMoved', (status.rows_moved_from_files ?? []).join('; '))}
          </div>
        )}
        {status && (status.file_key_moves_pending ?? []).length > 0 && (
          <div className="set-hint" data-testid="recovery-moves-pending">
            {t('settings.recovery.movesPending', (status.file_key_moves_pending ?? []).join('; '))}
          </div>
        )}
        {/* Rows a passphrase or code can bring back: undecryptable ones the next
            start does not move by itself, or rows kept in a locked-secrets file. */}
        {status && !status.key_locked
          && ((status.undecryptable_rows ?? 0) > (status.file_key_rows_pending ?? 0)
            || (status.locked_file_rows ?? 0) > 0) && (
          <RecoveryRestorePanel
            toast={toast}
            t={t}
            onRestored={() => window.location.reload()}
            lockedFileRows={status.locked_file_rows ?? 0}
          />
        )}

        {unprotected === 'nudge' && (
          <div className="set-expose-warn" data-testid="recovery-nudge">
            <AlertTriangle size={13} />
            <span>{t('settings.recovery.nudge')}</span>
          </div>
        )}

        {status?.key_locked ? null : recoveryCode ? (
          // One-time reveal of the code — the ONLY moment it's shown.
          <div data-testid="recovery-code-block">
            <div className="set-expose-warn">
              <AlertTriangle size={13} />
              <span>{t('settings.recovery.saveCodeWarning')}</span>
            </div>
            <code className="set-recovery-code" data-testid="recovery-code">{recoveryCode}</code>
            <div className="flex-row gap-8 mt-4">
              <Button variant="ghost" icon={<Copy size={13} />} onClick={copyCode}>
                {t('common.copy')}
              </Button>
              <Button icon={<Download size={13} />} onClick={downloadCode}>
                {t('settings.recovery.download')}
              </Button>
              <Button onClick={() => setRecoveryCode(null)}>
                {t('settings.recovery.doneSaved')}
              </Button>
            </div>
          </div>
        ) : (
          <div className="flex-col gap-2 mt-4">
            <label className="label">
              {configured ? t('settings.recovery.replaceLabel') : t('settings.recovery.setLabel')}
            </label>
            {/* Mnemonic suggestion only — deliberately NO what3words API call:
                sending the chosen place to a third party would leak the
                passphrase's source. The user visits the site themselves. The
                example link doubles as a format demo (dots + accents). */}
            <p className="set-hint-xs">
              {t('settings.recovery.mnemonicTip')}{' '}
              <a
                className="set-recovery-tip-link"
                href="https://what3words.com/%C3%A9chouer.ins%C3%A9rons.labeur"
                target="_blank"
                rel="noopener noreferrer"
              >
                what3words.com/échouer.insérons.labeur
              </a>
            </p>
            {configured && confirmable && (
              <label className="set-hint-xs flex-start gap-3">
                <input
                  type="checkbox"
                  checked={replaceUnverified}
                  onChange={e => setReplaceUnverified(e.target.checked)}
                  data-testid="recovery-replace-unverified"
                />
                {t(status?.recovery_unverified ? 'settings.recovery.replaceUnverified' : 'settings.recovery.forgotCurrent')}
              </label>
            )}
            {needsCurrent && (
              <input
                aria-label={t('settings.recovery.currentPlaceholder')}
                type="password"
                className="set-input"
                value={current}
                autoComplete="current-password"
                placeholder={t('settings.recovery.currentPlaceholder')}
                onChange={e => setCurrent(e.target.value)}
                data-testid="recovery-current"
              />
            )}
            <input
              aria-label={t('settings.recovery.passphrasePlaceholder')}
              type="password"
              className="set-input"
              value={passphrase}
              autoComplete="new-password"
              placeholder={t('settings.recovery.passphrasePlaceholder')}
              onChange={e => setPassphrase(e.target.value)}
              data-testid="recovery-passphrase"
            />
            <input
              aria-label={t('settings.recovery.confirmPlaceholder')}
              type="password"
              className="set-input"
              value={confirm}
              autoComplete="new-password"
              placeholder={t('settings.recovery.confirmPlaceholder')}
              onChange={e => setConfirm(e.target.value)}
              data-testid="recovery-confirm"
            />
            {passphrase.length > 0 && passphrase.length < MIN_PASSPHRASE_LEN && (
              <p className="set-hint-xs">{t('settings.recovery.tooShort', MIN_PASSPHRASE_LEN)}</p>
            )}
            {confirm.length > 0 && confirm !== passphrase && (
              <p className="set-hint-xs">{t('settings.recovery.mismatch')}</p>
            )}
            <div className="flex-row gap-4">
              {/* KT-1925 — the section's one solid action: it sets the passphrase. */}
              <Button variant="primary" disabled={!canSave} onClick={save} data-testid="recovery-save">
                {saving
                  ? t('common.loading')
                  : (configured ? t('settings.recovery.replaceBtn') : t('settings.recovery.setBtn'))}
              </Button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
