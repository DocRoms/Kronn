// KT-1496 — the dialog that asks for the strong confirmation inline, on any
// action that returns a secret or destroys data while an authenticator is
// enrolled. It names the action and why (`lib/strongActions`), takes the code,
// and hands it back to the request that was refused (`lib/strongConfirm`). The
// code is spent on that one action.
import { useEffect, useId, useState, useSyncExternalStore } from 'react';
import { KeyRound } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { CONFIRMATION_LOCKED, STRONG_CONFIRMATION_REQUIRED, currentStrongPrompt, subscribeStrongPrompt } from '../lib/strongConfirm';
import { strongActionText } from '../lib/strongActions';
import { localizedRefusal } from '../lib/userError';
import { useCodeWindowSeconds } from '../hooks/useCodeWindow';
import { codeDuration, confirms, liveCodeWindow } from '../lib/strongCodeWindow';
import { TRUST_PROOF_SECTION, TrustSectionLink } from './TrustLevel';
import { LaunchReviewDetails } from './plugins/LaunchReview';
import './TrustLevel.css';

export function StrongConfirmDialog() {
  const prompt = useSyncExternalStore(subscribeStrongPrompt, currentStrongPrompt, currentStrongPrompt);
  if (!prompt) return null;
  // A new prompt is a new dialog: its input starts empty.
  return <Dialog key={`${prompt.method} ${prompt.path} ${prompt.message ?? ''}`} prompt={prompt} />;
}

function Dialog({ prompt }: { prompt: NonNullable<ReturnType<typeof currentStrongPrompt>> }) {
  const { t, tp, locale } = useT();
  const titleId = useId();
  const [code, setCode] = useState('');
  // KT-2152: with a code still valid the owner confirms without typing it. When
  // it ends while the dialog is open, the code field comes back.
  const left = useCodeWindowSeconds();
  const confirmOnly = left > 0 && confirms(liveCodeWindow(), prompt.worth?.covered);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') prompt.answer(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [prompt]);

  const submit = () => {
    if (confirmOnly) {
      prompt.answer(true);
      return;
    }
    const trimmed = code.trim();
    if (trimmed !== '') prompt.answer(trimmed);
  };
  // KT-2332: the action and its reason in words, never the route.
  const text = strongActionText(t, prompt.action);
  const refused = prompt.messageCode === STRONG_CONFIRMATION_REQUIRED
    ? t('strongConfirm.refused.wrong')
    : prompt.messageCode === CONFIRMATION_LOCKED
      ? t('strongConfirm.refused.locked')
      : prompt.refusal !== undefined ? localizedRefusal(prompt.refusal, t, tp, locale) : prompt.message;
  return (
    <div className="trust-backdrop" role="presentation" onClick={() => prompt.answer(null)}>
      <form
        className="trust-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="strong-confirm-dialog"
        onClick={event => event.stopPropagation()}
        onSubmit={event => {
          event.preventDefault();
          submit();
        }}
      >
        <h3 id={titleId} className="trust-dialog-title">
          <KeyRound size={16} aria-hidden="true" />
          {t(confirmOnly ? 'strongConfirm.titleValid' : 'strongConfirm.title')}
        </h3>
        {text.action && (
          <p className="trust-dialog-action" data-testid="strong-confirm-action">
            {t('strongConfirm.action', text.action)}
          </p>
        )}
        {prompt.action.launch && <LaunchReviewDetails review={prompt.action.launch} t={t} />}
        {prompt.action.credentialKeys && (
          <p className="trust-dialog-action" data-testid="strong-confirm-credential-keys">
            {t('strongConfirm.credentialKeys', prompt.action.credentialKeys.join(', '))}
          </p>
        )}
        {/* The reason says why a code is asked: with one still valid, none is. */}
        {!confirmOnly && <p className="trust-dialog-intro" data-testid="strong-confirm-why">{text.why}</p>}
        <p className="trust-code-worth" data-testid="strong-confirm-worth">
          {confirmOnly ? t('strongConfirm.worth.still', codeDuration(locale, left))
            : !prompt.worth ? t('strongConfirm.once')
            : !prompt.worth.covered ? t('strongConfirm.worth.always')
            : prompt.worth.valid_for_secs > 0
              ? t(prompt.worth.covered === 'approve' ? 'strongConfirm.worth.approve' : 'strongConfirm.worth.valid', codeDuration(locale, prompt.worth.valid_for_secs))
              : t('strongConfirm.worth.single')}
          {prompt.worth?.covered && !confirmOnly && (
            <>
              {' '}
              <TrustSectionLink section={TRUST_PROOF_SECTION} onFollow={() => prompt.answer(null)}>
                {t('strongConfirm.worth.set')}
              </TrustSectionLink>
            </>
          )}
        </p>
        {refused && (
          <p className="trust-blocked" role="alert" data-testid="strong-confirm-refused">
            {refused}
          </p>
        )}
        {!confirmOnly && (
          <label className="trust-proof">
            <span>{t('strongConfirm.label')}</span>
            <input
              type="text"
              autoComplete="one-time-code"
              spellCheck={false}
              autoFocus
              value={code}
              onChange={event => setCode(event.target.value)}
              placeholder="123456"
              data-testid="strong-confirm-input"
            />
          </label>
        )}
        <div className="trust-dialog-actions">
          <button type="button" className="trust-btn" onClick={() => prompt.answer(null)} data-testid="strong-confirm-cancel">
            {t('common.cancel')}
          </button>
          <button
            type="submit"
            className="trust-btn trust-btn-danger"
            autoFocus={confirmOnly}
            disabled={!confirmOnly && code.trim() === ''}
            data-testid="strong-confirm-submit"
          >
            {t('strongConfirm.confirm')}
          </button>
        </div>
      </form>
    </div>
  );
}
