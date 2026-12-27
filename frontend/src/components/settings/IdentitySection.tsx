import { LoadingState } from '../ui/LoadingState';
import { LoadFailedNotice } from '../LoadFailedNotice';
import { useEffect, useRef, useState } from 'react';
import { AtSign, ChevronDown, Copy, FileText, Network, ShieldCheck, UserCircle } from 'lucide-react';
import { config as configApi, contacts as contactsApi, setAuthToken, type NetworkExposure } from '../../lib/api';
import { settingsRefusal, userError } from '../../lib/userError';
import { isStrongDeclined } from '../../lib/strongConfirm';
import { invokeTauri, isTauriRuntime } from '../../lib/tauri';
import { flushUiPreferences } from '../../lib/uiPreferences';
import type { NetworkInfo } from '../../types/generated';
import type { ToastFn } from '../../hooks/useToast';
import { ContextHelp } from '../ContextHelp';
import { GravatarAvatar } from '../GravatarAvatar';
import { DesktopPortField } from './DesktopPortField';
import { Dropdown } from '../Dropdown';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import '../../pages/SettingsPage.css';

// KT-2370 — the user guide to pairing two Kronn, on the repository.
export const CONTACTS_GUIDE_URL =
  'https://github.com/DocRoms/Kronn/blob/main/docs/guides/contacts-and-shared-discussions.md';

function GuideLink({ t }: { t: (key: string) => string }) {
  return (
    <a href={CONTACTS_GUIDE_URL} target="_blank" rel="noopener noreferrer" className="set-guide-link" data-testid="contacts-guide-link">
      {t('contacts.guideLink')}
    </a>
  );
}

/** The profile fields saved to the server config, by their config name. */
type ProfileField = 'pseudo' | 'avatar_email' | 'bio';

interface IdentitySectionProps {
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
  /** The exposure toggle changed: exposing creates the network access token. */
  onExposureChange?: (exposure: NetworkExposure) => void;
}

export function IdentitySection({ toast, t, onExposureChange }: IdentitySectionProps) {
  const [pseudo, setPseudo] = useState('');
  const [avatarEmail, setAvatarEmail] = useState('');
  // The preview follows the address once typing pauses: one avatar request, not one per key.
  const [previewEmail, setPreviewEmail] = useState('');
  const [bio, setBio] = useState('');
  // KT-2372 — what the server holds, so a field is saved once, when it is left
  // (or on Enter), and never on each keystroke: with an authenticator each save
  // asks for the code.
  const persisted = useRef<Record<ProfileField, string>>({ pseudo: '', avatar_email: '', bio: '' });
  const inFlight = useRef<Partial<Record<ProfileField, string>>>({});
  const [savedPseudo, setSavedPseudo] = useState('');
  const [globalContext, setGlobalContext] = useState('');
  const [globalContextDirty, setGlobalContextDirty] = useState(false);
  const [globalContextMode, setGlobalContextMode] = useState('always');
  const [serverDomain, setServerDomain] = useState('');
  const [networkInfo, setNetworkInfo] = useState<NetworkInfo | null>(null);
  const [exposure, setExposure] = useState<NetworkExposure | null>(null);
  // KT-1596 — why the last exposure change was refused, in the backend's words,
  // and the TLS proxy declaration being edited.
  const [exposeRefusal, setExposeRefusal] = useState<string | null>(null);
  const [proxyOrigin, setProxyOrigin] = useState('');
  const [proxyBusy, setProxyBusy] = useState(false);
  const [proxyInviteCode, setProxyInviteCode] = useState<string | null>(null);
  // KT-1650 — a pairing code is invite code + a one-time secret; shown once.
  const [pairingCode, setPairingCode] = useState<string | null>(null);
  const [pairingBusy, setPairingBusy] = useState(false);
  const [showConnectionGuide, setShowConnectionGuide] = useState(false);
  const [p2pEnabled, setP2pEnabled] = useState<boolean | null>(null);
  const [frontendOrigins, setFrontendOrigins] = useState('');
  const [frontendOriginsDirty, setFrontendOriginsDirty] = useState(false);
  const isTauri = isTauriRuntime();

  // KT-1890 — a form that is not read is never offered as an empty one.
  const [load, setLoad] = useState<'loading' | 'ready' | 'failed'>('loading');
  const [loadAttempt, setLoadAttempt] = useState(0);
  useEffect(() => {
    let live = true;
    void Promise.all([configApi.getServerConfig(), configApi.getGlobalContext(), configApi.getGlobalContextMode()]).then(([config, context, mode]) => {
      if (!live) return;
      setGlobalContext(context ?? '');
      setGlobalContextMode(mode ?? 'always');
      setLoad('ready');
      if (!config) return;
      setServerDomain(config.domain ?? '');
      setPseudo(config.pseudo ?? '');
      setAvatarEmail(config.avatar_email ?? '');
      setPreviewEmail(config.avatar_email ?? '');
      setBio(config.bio ?? '');
      persisted.current = { pseudo: config.pseudo ?? '', avatar_email: config.avatar_email ?? '', bio: config.bio ?? '' };
      setSavedPseudo(config.pseudo ?? '');
      setP2pEnabled(config.p2p_enabled ?? false);
      setFrontendOrigins((config.frontend_origins ?? []).join('\n'));
    }).catch(() => { if (live) setLoad('failed'); });
    return () => { live = false; };
  }, [loadAttempt]);

  useEffect(() => {
    const timer = window.setTimeout(() => setPreviewEmail(avatarEmail), 400);
    return () => window.clearTimeout(timer);
  }, [avatarEmail]);

  useEffect(() => {
    contactsApi.networkInfo().then(setNetworkInfo).catch(() => { /* the addresses stay hidden until they are read */ });
  }, [savedPseudo, serverDomain]);

  useEffect(() => {
    configApi.getNetworkExposure().then(loaded => {
      setExposure(loaded);
      setProxyOrigin(loaded?.public_origin ?? '');
    }).catch(() => { /* an unread exposure stays unknown */ });
  }, []);

  // Behind a TLS proxy the invite names the proxy's https address, which only
  // the backend knows how to spell.
  const proxyDeclared = !!exposure?.tls_terminated_by_proxy;
  useEffect(() => {
    if (!proxyDeclared) return;
    let live = true;
    contactsApi.inviteCode().then(code => { if (live) setProxyInviteCode(code); })
      .catch(() => { if (live) setProxyInviteCode(null); });
    return () => { live = false; };
  }, [proxyDeclared, exposure?.public_origin, savedPseudo]);

  const generatePairingCode = async () => {
    setPairingBusy(true);
    try {
      setPairingCode(await contactsApi.pairingCode());
    } catch (error) {
      reportSaveError(error);
    } finally {
      setPairingBusy(false);
    }
  };

  const refusalMessage = (error: unknown) => settingsRefusal(error, t);

  const adoptExposure = (updated: NetworkExposure) => {
    // Declaring a proxy withdraws the loopback bypass: the local UI keeps the token
    // the reply hands over, or its very next call would be refused.
    if (updated.issued_auth_token) setAuthToken(updated.issued_auth_token);
    const kept: NetworkExposure = { ...updated, issued_auth_token: null };
    setExposure(kept);
    setProxyOrigin(kept.public_origin ?? '');
    onExposureChange?.(kept);
  };

  const declareProxy = async (declared: boolean) => {
    setExposeRefusal(null);
    setProxyBusy(true);
    try {
      // Withdrawing while exposed would leave plain-HTTP exposure: switch it off too.
      adoptExposure(await configApi.setNetworkExposure(
        declared ? !!exposure?.exposed : false,
        declared
          ? { tls_terminated_by_proxy: true, public_origin: proxyOrigin.trim() }
          : { tls_terminated_by_proxy: false },
      ));
    } catch (error) {
      if (!isStrongDeclined(error)) setExposeRefusal(refusalMessage(error));
    } finally {
      setProxyBusy(false);
    }
  };

  const restartApp = async () => {
    try {
      // The relaunched app may come back on another origin (port fallback).
      await flushUiPreferences();
      await invokeTauri('restart_app');
    } catch { /* Web mode or restart unavailable. */ }
  };

  // A declined code is a choice, not a failure: nothing to report (KT-2332).
  const reportSaveError = (error: unknown) => {
    if (isStrongDeclined(error)) return;
    toast(t('common.actionFailed', settingsRefusal(error, t, userError(error))), 'error');
  };

  const saveProfileField = async (field: ProfileField, value: string) => {
    if (value === persisted.current[field] || inFlight.current[field] === value) return;
    inFlight.current[field] = value;
    try {
      await configApi.setServerConfig({ [field]: value });
      persisted.current[field] = value;
      if (field === 'pseudo') setSavedPseudo(value);
      toast(t('settings.identitySaved'), 'success');
    } catch (error) {
      // Closing the code dialog is a choice, not a failure: one line, in the
      // interface's language, and the typed value stays to save again.
      if (isStrongDeclined(error)) toast(t('settings.identityNotSaved'), 'info');
      else reportSaveError(error);
    } finally {
      delete inFlight.current[field];
    }
  };

  const saveOnEnter = (event: React.KeyboardEvent<HTMLInputElement>, field: ProfileField, value: string) => {
    if (event.key === 'Enter') void saveProfileField(field, value);
  };
  const inviteHost = networkInfo?.advertised_host ?? window.location.hostname;
  const invitePort = networkInfo?.port ?? (window.location.port || '3140');
  // Exposure asked for with nothing carrying TLS: this boot serves nobody, and a
  // plain LAN invite would name a port that is closed or in clear (KT-1596).
  const plainBlocked = !!exposure?.plain_http_blocked && !exposure.in_docker;
  const inviteCode = proxyDeclared
    ? (proxyInviteCode ?? '')
    : `kronn:${pseudo}@${inviteHost}:${invitePort}`;
  // KT-2370 — natively Kronn listens on loopback: its code serves this machine
  // only, and another machine needs the declared TLS proxy (`kronns:` codes).
  const loopbackInvite = !proxyDeclared && !exposure?.in_docker
    && ['127.0.0.1', '[::1]', 'localhost'].includes(inviteHost);

  return (
    <div id="settings-identity" className="set-card set-identity-card">
      <div className="set-section">
        <div className="flex-row gap-4 set-section-header-lg">
          <UserCircle size={14} className="text-accent" />
          <span className="font-semibold text-lg">{t('settings.identity')}</span>
        </div>
        <p className="set-hint">{t('settings.identityHint')}</p>

        {load === 'loading' && <LoadingState message={t('common.loading')} />}
        {load === 'failed' && <LoadFailedNotice what={t('settings.identity')} onRetry={() => { setLoad('loading'); setLoadAttempt(attempt => attempt + 1); }} />}
        {load === 'ready' && <div className="set-identity-stack">
          <section className="set-identity-panel" data-kind="profile">
            <div className="set-identity-panel-head">
              <div className="set-identity-panel-icon"><UserCircle size={16} /></div>
              <div>
                <h3>{t('settings.identityProfileTitle')}</h3>
                <p>{t('settings.identityProfileHint')}</p>
              </div>
            </div>

            <div className="set-identity-profile-grid">
              <aside className="set-identity-preview" aria-label={t('settings.identityPreview')}>
                <GravatarAvatar
                  email={previewEmail.includes('@') ? previewEmail : null}
                  size={96}
                  alt={t('settings.identityAvatarAlt')}
                  className="set-gravatar-img"
                  fallback={pseudo ? (
                    <div className="set-avatar-circle" data-variant="accent">
                      {pseudo.slice(0, 2).toUpperCase()}
                    </div>
                  ) : (
                    <div className="set-avatar-circle" data-variant="empty">?</div>
                  )}
                />
                <div className="set-identity-preview-copy">
                  <strong>{pseudo || t('settings.identityAnonymous')}</strong>
                  <p>{bio || t('settings.identityBioFallback')}</p>
                </div>
                <span className="set-identity-visibility">
                  <ShieldCheck size={11} />
                  {t('settings.identityVisibleInDiscussions')}
                </span>
              </aside>

              <div className="set-identity-fields">
                <div className="set-identity-fields-grid">
                  <div>
                    <label className="set-form-label" htmlFor="identity-pseudo">{t('settings.pseudo')}</label>
                    <input
                      id="identity-pseudo"
                      type="text"
                      value={pseudo}
                      placeholder={t('settings.pseudoPlaceholder')}
                      onChange={event => setPseudo(event.target.value)}
                      onBlur={() => { void saveProfileField('pseudo', pseudo); }}
                      onKeyDown={event => saveOnEnter(event, 'pseudo', pseudo)}
                      className="set-input"
                    />
                  </div>
                  <div>
                    <label className="set-form-label" htmlFor="identity-avatar-email">{t('settings.avatarEmail')}</label>
                    <input
                      id="identity-avatar-email"
                      type="email"
                      value={avatarEmail}
                      placeholder={t('settings.avatarEmailPlaceholder')}
                      onChange={event => setAvatarEmail(event.target.value)}
                      onBlur={() => { void saveProfileField('avatar_email', avatarEmail); }}
                      onKeyDown={event => saveOnEnter(event, 'avatar_email', avatarEmail)}
                      className="set-input"
                    />
                    <div className="set-hint-xs">
                      {t('settings.avatarHint')}{' '}
                      <a href="https://gravatar.com" target="_blank" rel="noopener noreferrer">gravatar.com</a>
                    </div>
                  </div>
                </div>
                <div>
                  <div className="set-identity-label-row">
                    <label className="set-form-label" htmlFor="identity-bio">{t('settings.bio')}</label>
                    <ContextHelp title={t('settings.bioInfoTitle')} align="end">
                      <p>{t('settings.bioInfoInjection')}</p>
                      <p>{t('settings.bioInfoCli')}</p>
                    </ContextHelp>
                  </div>
                  <textarea
                    id="identity-bio"
                    value={bio}
                    placeholder={t('settings.bioPlaceholder')}
                    onChange={event => setBio(event.target.value)}
                    onBlur={() => { void saveProfileField('bio', bio); }}
                    className="set-input set-identity-bio"
                    rows={3}
                  />
                  <div className="set-hint-xs">{t('settings.bioHint')}</div>
                  <div className="set-hint-xs" data-testid="identity-save-hint">{t('settings.identitySaveHint')}</div>
                </div>
              </div>
            </div>
          </section>

          <section className="set-identity-panel" data-kind="context">
            <div className="set-identity-panel-head set-identity-context-head">
              <div className="set-identity-panel-icon"><FileText size={16} /></div>
              <div className="flex-1">
                <div className="set-identity-title-row">
                  <h3>{t('settings.identityContextTitle')}</h3>
                  <ContextHelp title={t('settings.globalContextInfoTitle')}>
                    <p>{t('settings.globalContextInfoInjection')}</p>
                    <p>{t('settings.globalContextInfoCli')}</p>
                  </ContextHelp>
                </div>
                <p>{t('settings.identityContextHint')}</p>
              </div>
              <div className="set-identity-context-mode">
                <span>{t('settings.identityContextMode')}</span>
                <Dropdown<'always' | 'no_project' | 'never'>
                  value={globalContextMode as 'always' | 'no_project' | 'never'}
                  options={[
                    { value: 'always', label: t('settings.gcModeAlways') },
                    { value: 'no_project', label: t('settings.gcModeNoProject') },
                    { value: 'never', label: t('settings.gcModeNever') },
                  ]}
                  onChange={value => {
                    setGlobalContextMode(value);
                    // KT-2335 — saved on change like the context beside it, so it says so too.
                    configApi.saveGlobalContextMode(value)
                      .then(() => toast(t('settings.globalContextModeSaved'), 'success'))
                      .catch(reportSaveError);
                  }}
                  ariaLabel={t('settings.globalContext')}
                  testId="settings-global-context-mode"
                />
              </div>
            </div>
            <textarea
              aria-label={t('settings.globalContext')}
              value={globalContext}
              placeholder={t('settings.globalContextPlaceholder')}
              onChange={event => {
                setGlobalContext(event.target.value);
                setGlobalContextDirty(true);
              }}
              onBlur={() => {
                if (!globalContextDirty) return;
                configApi.saveGlobalContext(globalContext).then(() => {
                  toast(t('settings.globalContextSaved'), 'success');
                  setGlobalContextDirty(false);
                }).catch(error => {
                  console.warn('Failed to save global context:', error);
                  toast(t('settings.globalContextSaveFailed', settingsRefusal(error, t, userError(error))), 'error');
                });
              }}
              className="set-input set-identity-context-input"
              rows={7}
            />
            <div className="set-identity-context-foot">
              <span>{t('settings.globalContextHint')}</span>
              <span className="set-identity-save-state" data-dirty={globalContextDirty} role="status">
                {globalContextDirty ? t('settings.globalContextPending') : t('settings.globalContextAutoSave')}
              </span>
            </div>
          </section>

          <section className="set-identity-panel" data-kind="network">
            <div className="set-identity-panel-head">
              <div className="set-identity-panel-icon"><Network size={16} /></div>
              <div className="flex-1">
                <h3>{t('settings.identityNetworkTitle')}</h3>
                <p>{t('settings.identityNetworkHint')}</p>
              </div>
              <span className="set-identity-network-state" data-exposed={!!exposure?.exposed}>
                {exposure?.exposed && !plainBlocked ? t('settings.networkReachable') : t('settings.networkLocalOnly')}
              </span>
            </div>

            {exposure?.in_docker ? (
              <div className="set-expose-warn" role="note" data-testid="expose-docker-note">
                <strong>{t('settings.exposeDockerTitle')}</strong>{' '}
                {t('settings.exposeDockerNote', exposure.kronn_bind ?? '127.0.0.1')}
              </div>
            ) : (
              <button
                type="button"
                role="switch"
                data-testid="expose-network-toggle"
                aria-checked={!!exposure?.exposed}
                className="set-identity-network-toggle"
                disabled={exposure === null}
                onClick={async () => {
                  setExposeRefusal(null);
                  try {
                    adoptExposure(await configApi.setNetworkExposure(!exposure?.exposed));
                  } catch (error) {
                    // The backend says what is needed (TLS or a declared proxy): show it
                    // where the toggle is, not in a toast that vanishes.
                    if (!isStrongDeclined(error)) setExposeRefusal(refusalMessage(error));
                  }
                }}
              >
                <span>
                  <strong>{t('settings.exposeNetwork')}</strong>
                  <small>{t('settings.exposeNetworkHint')}</small>
                </span>
                <span className="set-toggle-track" data-on={!!exposure?.exposed} aria-hidden="true">
                  <span className="set-toggle-thumb" style={{ left: exposure?.exposed ? 15 : 1 }} />
                </span>
              </button>
            )}

            {exposeRefusal && (
              <div className="set-expose-warn" role="alert" data-testid="expose-refusal">{exposeRefusal}</div>
            )}
            {plainBlocked ? (
              <div className="set-expose-warn" role="alert" data-testid="expose-plain-http-blocked">
                {t('settings.exposePlainBlocked')}
              </div>
            ) : exposure?.exposed && (
              <div className="set-expose-warn" role="note">{t('settings.exposeSecurityNote')}</div>
            )}
            {exposure && !exposure.in_docker && (
              <div className="set-expose-proxy" data-testid="expose-proxy">
                <strong>{t('settings.exposeProxyTitle')}</strong>
                <p className="set-hint-xs">{t('settings.exposeProxyHint')}</p>
                {exposure.tls_declared_by_env ? (
                  <div className="set-hint-xs" data-testid="expose-proxy-env">{t('settings.exposeProxyEnv')}</div>
                ) : (
                  <>
                    <label className="set-form-label" htmlFor="expose-proxy-origin">{t('settings.exposeProxyOrigin')}</label>
                    <input
                      id="expose-proxy-origin"
                      data-testid="expose-proxy-origin"
                      className="set-input"
                      type="url"
                      value={proxyOrigin}
                      placeholder={t('settings.exposeProxyOriginPlaceholder')}
                      onChange={event => setProxyOrigin(event.target.value)}
                    />
                    <div className="set-expose-proxy-actions">
                      <Button
                        size="sm"
                        data-testid="expose-proxy-save"
                        disabled={proxyBusy || !proxyOrigin.trim()}
                        onClick={() => declareProxy(true)}
                      >
                        {t('settings.exposeProxySave')}
                      </Button>
                      {exposure.tls_terminated_by_proxy && (
                        <Button
                          size="sm"
                          data-testid="expose-proxy-withdraw"
                          disabled={proxyBusy}
                          onClick={() => declareProxy(false)}
                        >
                          {t('settings.exposeProxyWithdraw')}
                        </Button>
                      )}
                    </div>
                  </>
                )}
              </div>
            )}
            {exposure?.restart_required && !exposure.in_docker && (
              <div className="set-expose-restart" role="alert">
                <span>{t('settings.exposeRestartRequired')}</span>
                {isTauri ? (
                  <Button size="sm" onClick={restartApp}>
                    {t('settings.exposeRestartBtn')}
                  </Button>
                ) : (
                  <code className="set-ollama-cmd">./kronn restart</code>
                )}
              </div>
            )}

            {isTauri && <DesktopPortField toast={toast} onRestart={restartApp} />}

            <button
              type="button"
              role="switch"
              data-testid="p2p-toggle"
              aria-checked={!!p2pEnabled}
              className="set-identity-network-toggle"
              disabled={p2pEnabled === null}
              onClick={async () => {
                try {
                  await configApi.setServerConfig({ p2p_enabled: !p2pEnabled });
                  setP2pEnabled(!p2pEnabled);
                } catch (error) {
                  reportSaveError(error);
                }
              }}
            >
              <span>
                <strong>{t('settings.p2pAccept')}</strong>
                <small>{t('settings.p2pAcceptHint')}</small>
              </span>
              <span className="set-toggle-track" data-on={!!p2pEnabled} aria-hidden="true">
                <span className="set-toggle-thumb" style={{ left: p2pEnabled ? 15 : 1 }} />
              </span>
            </button>
            <div className="set-expose-warn" role="note">{t('settings.p2pWarning')}</div>

            <div>
              <label className="set-form-label" htmlFor="identity-frontend-origins">{t('settings.frontendOrigins')}</label>
              <textarea
                id="identity-frontend-origins"
                data-testid="frontend-origins"
                value={frontendOrigins}
                placeholder="http://my-mac.tailnet.ts.net:3140"
                onChange={event => {
                  setFrontendOrigins(event.target.value);
                  setFrontendOriginsDirty(true);
                }}
                onBlur={() => {
                  if (!frontendOriginsDirty) return;
                  const list = frontendOrigins.split('\n').map(line => line.trim()).filter(Boolean);
                  configApi.setServerConfig({ frontend_origins: list }).then(() => {
                    setFrontendOriginsDirty(false);
                    toast(t('settings.frontendOriginsSaved'), 'success');
                  }).catch(reportSaveError);
                }}
                className="set-input"
                rows={2}
              />
              <div className="set-hint-xs">{t('settings.frontendOriginsHint')}</div>
            </div>

            {pseudo && plainBlocked ? (
              <div className="set-identity-invite-empty" data-testid="invite-blocked">{t('settings.identityInviteBlocked')}</div>
            ) : pseudo ? (
              <div className="set-invite-box">
                <div className="set-invite-head">
                  <div>
                    <strong>{t('contacts.inviteCode')}</strong>
                    <p>{t('contacts.inviteHint')}</p>
                  </div>
                  {networkInfo?.tailscale_ip && networkInfo.advertised_host === networkInfo.tailscale_ip && (
                    <span className="set-tailscale-badge">Tailscale {networkInfo.tailscale_ip}</span>
                  )}
                </div>
                {/* KT-2372 — the address alone pairs nobody: shown, not offered to share. */}
                <div className="set-invite-code-row" data-testid="invite-address">
                  <AtSign size={14} aria-hidden="true" />
                  <code className="set-invite-code">{inviteCode}</code>
                </div>
                <div className="set-hint-xs">{t('contacts.pairingHint')}</div>
                <div className="set-invite-code-row">
                  <Button
                    size="sm"
                    onClick={generatePairingCode}
                    disabled={pairingBusy}
                    data-testid="pairing-code-generate"
                  >
                    {t('contacts.pairingGenerate')}
                  </Button>
                </div>
                {pairingCode && (
                  <div className="set-invite-code-row">
                    <AtSign size={14} aria-hidden="true" />
                    <code className="set-invite-code" data-testid="pairing-code">{pairingCode}</code>
                    <IconButton
                      size="sm"
                      onClick={() => {
                        navigator.clipboard.writeText(pairingCode);
                        toast(t('disc.copied'), 'success');
                      }}
                      label={t('disc.copy')}
                      icon={<Copy size={12} />}
                    />
                  </div>
                )}
                {networkInfo?.tailscale_ip && networkInfo.advertised_host === networkInfo.tailscale_ip && (
                  <div className="set-hint-xs">{t('contacts.tailscaleHint')}</div>
                )}
                {loopbackInvite && (
                  <div className="set-hint-xs" data-testid="invite-loopback-hint">
                    {t('contacts.loopbackHint')} <GuideLink t={t} />
                  </div>
                )}
              </div>
            ) : (
              <div className="set-identity-invite-empty">{t('settings.identityInviteNeedsPseudo')}</div>
            )}

            <button
              type="button"
              className="set-identity-guide-toggle"
              aria-expanded={showConnectionGuide}
              onClick={() => setShowConnectionGuide(open => !open)}
            >
              <span>
                <strong>{t('contacts.guideTitle')}</strong>
                <small>{t('settings.identityGuideHint')}</small>
              </span>
              <ChevronDown size={15} data-expanded={showConnectionGuide} />
            </button>

            {showConnectionGuide && (
              <div className="set-guide-box">
                <ol className="set-identity-guide-steps">
                  <li><span>1</span><div>{t('contacts.guideStep1')}</div></li>
                  <li><span>2</span><div>{t('contacts.guideStep2')}</div></li>
                  <li><span>3</span><div>{t('contacts.guideStep3')}</div></li>
                  <li><span>4</span><div>{t('contacts.guideStep4')}</div></li>
                </ol>

                {/* Natively Kronn listens on loopback only: a LAN address in the code
                    would name a port nobody answers on (KT-2370). */}
                {exposure?.in_docker && networkInfo && networkInfo.detected_ips.length > 0 && (
                  <div className="set-guide-inner">
                    <div className="text-xs font-semibold text-muted mb-3">{t('contacts.detectedIps')}</div>
                    {networkInfo.detected_ips.map((detected, index) => {
                      const isActive = detected.ip === networkInfo.advertised_host;
                      return (
                        <button
                          key={index}
                          onClick={async () => {
                            if (isActive) return;
                            // Chosen once saved: a declined code or a refusal keeps the address.
                            try {
                              await configApi.setServerConfig({ domain: detected.ip });
                            } catch (error) {
                              reportSaveError(error);
                              return;
                            }
                            setServerDomain(detected.ip);
                            contactsApi.networkInfo().then(setNetworkInfo).catch(() => { /* the addresses stay hidden until they are read */ });
                            toast(t('contacts.ipSelected'), 'success');
                          }}
                          className="set-ip-btn"
                          data-active={isActive}
                          title={isActive ? '' : t('contacts.clickToUse')}
                        >
                          <span className="set-ip-kind" data-kind={detected.kind}>{detected.kind.toUpperCase()}</span>
                          <code className="text-secondary mono">{detected.ip}</code>
                          <span className="text-ghost flex-1">{detected.label}</span>
                          {isActive && (
                            <span className="text-accent font-semibold set-ip-active">
                              {'✓'} {t('contacts.usedInCode')}
                            </span>
                          )}
                        </button>
                      );
                    })}
                  </div>
                )}

                <div className="set-guide-inner set-identity-network-help">
                  <strong>{t('contacts.guideNetworkTitle')}</strong>
                  <p>{t('contacts.guideNetwork')}</p>
                  <p><GuideLink t={t} /></p>
                </div>
              </div>
            )}
          </section>
        </div>}
      </div>
    </div>
  );
}
