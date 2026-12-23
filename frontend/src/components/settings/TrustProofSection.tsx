// KT-1492 — Settings › Authenticator: the strong confirmation that raising a
// trust level needs. A code from any TOTP app (Proton, Microsoft, Google,
// KeePassXC) or one of ten single-use recovery codes. Changing or disabling it
// needs a proof of the current one.
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Copy, KeyRound } from 'lucide-react';
import { trust as trustApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { encodeQr } from '../../lib/qr';
import { ApiRequestError } from '../../lib/apiRequestError';
import { localizedRefusal } from '../../lib/userError';
import { useLockExpiry } from '../../hooks/useLockExpiry';
import type { TrustEnrolment, TrustOverview, TrustProofView } from '../../types/generated';
import { TRUST_PROOF_SECTION } from '../TrustLevel';
import { CodeValiditySetting } from './CodeValiditySetting';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { useConfirm } from '../ui/useConfirm';
import '../TrustLevel.css';

const CHANGED = 'kronn:trust-changed';
const QUIET_ZONE = 4;

/** The seed as an authenticator draws it: scannable, with the manual key beside it. */
export function QrImage({ text, label }: { text: string; label: string }) {
  const qr = useMemo(() => encodeQr(text, 'M'), [text]);
  if (!qr) return null;
  const size = qr.size + QUIET_ZONE * 2;
  const path = qr.modules
    .flatMap((row, y) => row.map((dark, x) => (dark ? `M${x + QUIET_ZONE} ${y + QUIET_ZONE}h1v1h-1z` : '')))
    .join('');
  return (
    <svg
      className="trust-qr"
      role="img"
      aria-label={label}
      viewBox={`0 0 ${size} ${size}`}
      shapeRendering="crispEdges"
      data-testid="trust-proof-qr"
    >
      <rect width={size} height={size} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  );
}

/** The manual key in groups of four, as it is easier to copy by eye. */
// The default data folders, quoted for the space in macOS's "Application Support".
const MAC_COMMAND = 'cat "$HOME/Library/Application Support/com.kronn.kronn/human-admin-secret"';
const LINUX_COMMAND = 'cat "$HOME/.config/kronn/human-admin-secret"';
const WINDOWS_COMMAND = 'Get-Content "$env:APPDATA\\kronn\\kronn\\config\\human-admin-secret"';
// A drive-letter path comes from Windows, where cmd.exe has no `cat`; PowerShell's Get-Content reads it.
const showCommand = (path: string) => (/^[A-Za-z]:[\\/]/.test(path) ? `Get-Content "${path}"` : `cat "${path}"`);
const grouped = (secret: string) => secret.replace(/(.{4})/g, '$1 ').trim();

/** A command the owner runs in a terminal, with a copy button; without a clipboard
 *  the text is selected instead, ready for Cmd/Ctrl-C. */
function CopyablePath({ value, testId }: { value: string; testId: string }) {
  const { t } = useT();
  const ref = useRef<HTMLElement>(null);
  const select = () => {
    const node = ref.current;
    const selection = window.getSelection?.();
    if (!node || !selection) return;
    const range = document.createRange();
    range.selectNodeContents(node);
    selection.removeAllRanges();
    selection.addRange(range);
  };
  const copy = () => {
    if (!navigator.clipboard?.writeText) { select(); return; }
    navigator.clipboard.writeText(value).catch(select);
  };
  return (
    <span className="trust-path">
      <code ref={ref} className="set-code" data-testid={testId}>{value}</code>
      <IconButton size="sm" label={t('disc.copy')} icon={<Copy size={11} />} onClick={copy} />
    </span>
  );
}

/** A sentence with `{0}` replaced by an element. */
function withSlot(text: string, slot: ReactNode) {
  const [before, after = ''] = text.split('{0}');
  return <>{before}{slot}{after}</>;
}

export function TrustProofSection() {
  const { t, tp } = useT();
  const [status, setStatus] = useState<TrustProofView | null>(null);
  const [sandbox, setSandbox] = useState<TrustOverview['sandbox'] | null>(null);
  const [enrolment, setEnrolment] = useState<TrustEnrolment | null>(null);
  const [code, setCode] = useState('');
  const [proof, setProof] = useState('');
  const [adminSecret, setAdminSecret] = useState('');
  const [recovery, setRecovery] = useState<string[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [replacing, setReplacing] = useState(false);
  // KT-2334 — one refusal at a time, beside the action, in the interface's language.
  const [failure, setFailure] = useState<string | null>(null);
  const { confirm: askConfirm, dialog: confirmDialog } = useConfirm();

  const load = useCallback(() => {
    Promise.resolve()
      .then(() => trustApi.overview())
      .then(overview => {
        setStatus(overview?.proof ?? null);
        setSandbox(overview?.sandbox ?? null);
      })
      .catch(() => setStatus(null));
  }, []);
  useEffect(() => {
    load();
    window.addEventListener(CHANGED, load);
    return () => window.removeEventListener(CHANGED, load);
  }, [load]);

  useLockExpiry(status?.locked_for_secs ?? 0, load);

  // A code field shown by a click takes the focus: the owner types the code next.
  const codeRef = useRef<HTMLInputElement>(null);
  const proofRef = useRef<HTMLInputElement>(null);
  const adminRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (enrolment) codeRef.current?.focus();
  }, [enrolment]);
  useEffect(() => {
    if (replacing) (proofRef.current?.value === '' ? proofRef : adminRef).current?.focus();
  }, [replacing]);
  // A refused code: its field takes the focus back, the text selected.
  useEffect(() => {
    if (!failure) return;
    const field = (enrolment ? codeRef : proofRef).current;
    field?.focus();
    field?.select();
  }, [failure, enrolment]);

  const refusal = (error: unknown, wrongCode: string) => {
    switch (error instanceof ApiRequestError ? error.code : undefined) {
      case 'strong_confirmation_required': return t(wrongCode);
      case 'confirmation_locked': return t('strongConfirm.refused.locked');
      case 'enrolment_pending': return t('trust.proof.statusPending');
      case 'not_enrolled': return t('trust.panel.proofMissing');
      default: return localizedRefusal(error, t);
    }
  };

  const run = async (work: () => Promise<void>, wrongCode = 'strongConfirm.refused.wrong') => {
    setBusy(true);
    setFailure(null);
    try {
      await work();
    } catch (error) {
      setFailure(refusal(error, wrongCode));
    } finally {
      setBusy(false);
      load();
    }
  };

  const begin = () => run(async () => {
    setEnrolment(await trustApi.enrolProof(status?.enrolled ? proof.trim() : undefined, adminSecret.trim()));
    setProof('');
    setCode('');
    setReplacing(false);
  });
  const confirm = () => run(async () => {
    const issued = await trustApi.confirmProof(code.trim(), adminSecret.trim());
    setRecovery(issued.codes);
    setEnrolment(null);
    setCode('');
    setAdminSecret('');
    window.dispatchEvent(new CustomEvent(CHANGED));
  }, 'trust.proof.error.firstCode');
  const renew = () => run(async () => {
    const issued = await trustApi.renewRecoveryCodes(proof.trim());
    setRecovery(issued.codes);
    setProof('');
  });
  const cancelPending = () => run(async () => {
    await trustApi.disableProof(undefined, adminSecret.trim());
    setAdminSecret('');
    window.dispatchEvent(new CustomEvent(CHANGED));
  });
  const disable = () => run(async () => {
    await trustApi.disableProof(proof.trim());
    setProof('');
    setRecovery(null);
    window.dispatchEvent(new CustomEvent(CHANGED));
  });

  if (!status) return null;
  const locked = status.locked_for_secs > 0;
  const path = status.admin_secret_path;
  const dir = status.data_dir;
  // Without a resolved path there is no command to give: name the file and where it usually lives.
  const pathSlot = path
    ? <CopyablePath value={status.in_docker ? path : showCommand(path)} testId="trust-proof-admin-secret-path" />
    : <span>{t('trust.proof.adminSecretFile')}</span>;
  const dirSlot = dir ? <code className="set-code" data-testid="trust-proof-data-dir">{dir}</code> : null;
  const firstHint = !path ? 'trust.proof.adminSecretHintNoPath'
    : status.in_docker ? 'trust.proof.adminSecretHintDocker' : 'trust.proof.adminSecretHint';
  // The first enrolment (and a replacement, which a single code handed to an
  // agent must not allow) is authorised by the admin secret: until a code is
  // enrolled, nothing else proves who is asking. Once enrolled, the field only
  // shows when the owner starts a replacement.
  const adminField = (
    <label className="trust-proof">
      <span>{t('trust.proof.adminSecret')}</span>
      <input
        ref={adminRef}
        type="password"
        autoComplete="off"
        value={adminSecret}
        onChange={event => { setAdminSecret(event.target.value); setFailure(null); }}
        data-testid="trust-proof-admin-secret"
      />
    </label>
  );
  const failureLine = failure && (
    <p className="trust-blocked" role="alert" data-testid="trust-proof-error">{failure}</p>
  );
  const badge = status.enrolled
    ? { on: 'true', label: tp('trust.proof.badgeActive', status.recovery_codes_left) }
    : status.pending
      ? { on: 'pending', label: t('trust.proof.badgePending') }
      : { on: 'false', label: t('trust.proof.badgeNone') };

  return (
    <div id={TRUST_PROOF_SECTION} className="set-card" data-testid="trust-proof-section">
      {confirmDialog}
      <div className="set-section trust-proof-section">
        <div className="flex-row gap-4 set-section-header-lg">
          <KeyRound size={14} className="text-accent" aria-hidden="true" />
          <span className="font-semibold text-lg">{t('trust.proof.title')}</span>
          <span className="set-auth-badge" data-on={badge.on} data-testid="trust-proof-badge">{badge.label}</span>
        </div>
        <p className="set-meta">{t('trust.proof.hint')}</p>

        {recovery && (
          <div className="trust-recovery" role="alert" data-testid="trust-proof-recovery">
            <strong>{t('trust.proof.recoveryTitle')}</strong>
            <p className="set-meta">{t('trust.proof.recoveryHint')}</p>
            <ul>
              {recovery.map(item => <li key={item}><code>{item}</code></li>)}
            </ul>
            <div className="trust-actions">
              <Button
                variant="ghost"
                onClick={() => void navigator.clipboard?.writeText(recovery.join('\n'))}
                data-testid="trust-proof-copy"
              >
                {t('trust.proof.copy')}
              </Button>
              <Button onClick={() => setRecovery(null)} data-testid="trust-proof-saved">
                {t('trust.proof.saved')}
              </Button>
            </div>
          </div>
        )}

        {!status.enrolled && (
          <>
            <p className="set-meta">{t('trust.proof.hintDestructive')}</p>
            <p className="set-meta">{t('trust.proof.hintAgent')}</p>
            <p className="set-meta" data-testid="trust-proof-status">
              {status.pending ? t('trust.proof.statusPending') : t('trust.proof.statusNone')}
            </p>
            <p className="set-meta" data-testid="trust-proof-suggest">{t('trust.proof.suggest')}</p>
            {sandbox && !sandbox.protected && (
              <p className="set-expose-warn" role="note" data-testid="trust-proof-unprotected">
                {t('trust.proof.adminSecretWhoUnprotected')}
              </p>
            )}
          </>
        )}

        {enrolment && (
          <div className="trust-enrol" data-testid="trust-proof-enrol">
            <p>{t('trust.proof.scan')}</p>
            <QrImage text={enrolment.uri} label={t('trust.proof.qrLabel')} />
            <p className="set-meta">{t('trust.proof.manualKey')}</p>
            <code className="trust-secret" data-testid="trust-proof-secret">{grouped(enrolment.secret)}</code>
            <label className="trust-proof">
              <span>{t('trust.proof.firstCode')}</span>
              <input
                ref={codeRef}
                type="text"
                inputMode="numeric"
                autoComplete="one-time-code"
                value={code}
                onChange={event => { setCode(event.target.value); setFailure(null); }}
                placeholder="123456"
                data-testid="trust-proof-code"
              />
            </label>
            {failureLine}
            {/* KT-1925 — while enrolling, confirming the first code is the section's one solid action. */}
            <Button
              variant="primary"
              disabled={busy || code.trim() === '' || adminSecret.trim() === ''}
              onClick={() => void confirm()}
              data-testid="trust-proof-confirm"
            >
              {t('trust.proof.confirm')}
            </Button>
          </div>
        )}

        {!enrolment && !status.enrolled && (
          <>
            <h4 className="trust-step-title">{t('trust.proof.step1')}</h4>
            <p className="set-meta" data-testid="trust-proof-admin-hint">{withSlot(t(firstHint), pathSlot)}</p>
            {!path && (
              <ul className="set-meta trust-path-list" data-testid="trust-proof-admin-commands">
                <li>macOS : <CopyablePath value={MAC_COMMAND} testId="trust-proof-admin-command-mac" /></li>
                <li>Linux : <CopyablePath value={LINUX_COMMAND} testId="trust-proof-admin-command-linux" /></li>
                <li>{t('trust.proof.windowsLabel')} <CopyablePath value={WINDOWS_COMMAND} testId="trust-proof-admin-command-windows" /></li>
                <li>{t('trust.proof.adminSecretDockerNote')}</li>
              </ul>
            )}
            {adminField}
            <p className="set-meta">{t('trust.proof.adminSecretWho')}</p>
            {dirSlot && (
              <p className="set-meta" data-testid="trust-proof-lost">{withSlot(t('trust.proof.adminSecretLost'), dirSlot)}</p>
            )}
            <div className="trust-actions">
              {/* Before an enrolment, starting it is the section's one solid action. */}
              <Button
                variant="primary"
                disabled={busy || adminSecret.trim() === ''}
                onClick={() => void begin()}
                data-testid="trust-proof-begin"
              >
                {t('trust.proof.begin')}
              </Button>
              {status.pending && (
                // Cancelling revokes the enrolment in progress: red, and confirmed.
                <Button
                  variant="danger"
                  disabled={busy || adminSecret.trim() === ''}
                  onClick={async () => {
                    if (!(await askConfirm({ title: t('trust.proof.cancelPendingConfirm'), confirmLabel: t('trust.proof.cancelPending') }))) return;
                    void cancelPending();
                  }}
                  data-testid="trust-proof-cancel-pending"
                >
                  {t('trust.proof.cancelPending')}
                </Button>
              )}
            </div>
            {failureLine}
          </>
        )}

        {!enrolment && status.enrolled && (
          <>
            <p className="set-meta" data-testid="trust-proof-status">
              {tp('trust.proof.statusEnrolled', status.recovery_codes_left)}
            </p>
            {locked && (
              <p className="trust-blocked" role="alert" data-testid="trust-proof-locked">
                {t('trust.panel.proofLocked', String(status.locked_for_secs))}
              </p>
            )}
            <label className="trust-proof">
              <span>{t('trust.proof.actionCode')}</span>
              <input
                ref={proofRef}
                type="text"
                autoComplete="one-time-code"
                value={proof}
                onChange={event => { setProof(event.target.value); setFailure(null); }}
                placeholder="123456"
                data-testid="trust-proof-action-code"
              />
            </label>
            {replacing && (
              <>
                {adminField}
                <p className="set-meta" data-testid="trust-proof-admin-hint">
                  {withSlot(t('trust.proof.adminSecretHintReplace'), pathSlot)}
                </p>
              </>
            )}
            <div className="trust-actions">
              {replacing ? (
                <>
                  <Button
                    disabled={busy || proof.trim() === '' || adminSecret.trim() === ''}
                    onClick={() => void begin()}
                    data-testid="trust-proof-replace"
                  >
                    {t('trust.proof.replaceStart')}
                  </Button>
                  <Button
                    disabled={busy}
                    onClick={() => { setReplacing(false); setAdminSecret(''); }}
                    data-testid="trust-proof-replace-cancel"
                  >
                    {t('trust.proof.replaceCancel')}
                  </Button>
                </>
              ) : (
                <Button
                  disabled={busy}
                  onClick={() => setReplacing(true)}
                  data-testid="trust-proof-replace-open"
                >
                  {t('trust.proof.replace')}
                </Button>
              )}
              <Button
                disabled={busy || proof.trim() === ''}
                onClick={() => void renew()}
                data-testid="trust-proof-renew"
              >
                {t('trust.proof.renew')}
              </Button>
              {/* KT-1925 — turning the authenticator off revokes it: red, and confirmed. */}
              <Button
                variant="danger"
                disabled={busy || proof.trim() === ''}
                onClick={async () => {
                  if (!(await askConfirm({ title: t('trust.proof.disableConfirm'), confirmLabel: t('trust.proof.disable') }))) return;
                  void disable();
                }}
                data-testid="trust-proof-disable"
              >
                {t('trust.proof.disable')}
              </Button>
            </div>
            {failureLine}
            <CodeValiditySetting />
            <p className="set-meta" data-testid="trust-proof-reset">
              {withSlot(t('trust.proof.reset'), dirSlot ?? t('trust.proof.dataDirFallback'))}
            </p>
          </>
        )}
      </div>
    </div>
  );
}
