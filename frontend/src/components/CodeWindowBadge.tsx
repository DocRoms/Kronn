// KT-2152 — while a confirmation code stays valid, every page says for how long
// and lets the owner end it.
import { LockOpen } from 'lucide-react';
import { useCodeWindowSeconds } from '../hooks/useCodeWindow';
import { useT } from '../lib/I18nContext';
import { closeCodeWindow, codeDuration } from '../lib/strongCodeWindow';
import './TrustLevel.css';

export function CodeWindowBadge() {
  const { t, locale } = useT();
  const left = useCodeWindowSeconds();
  if (left === 0) return null;
  return (
    // Not a live region: it would be read aloud every second.
    <div className="trust-window-badge" role="group" aria-label={t('strongConfirm.window.label')} data-testid="code-window-badge">
      <LockOpen size={14} aria-hidden="true" />
      <span>{t('strongConfirm.window.left', codeDuration(locale, left, 'short'))}</span>
      <button type="button" className="trust-btn" onClick={closeCodeWindow} data-testid="code-window-end">
        {t('strongConfirm.window.end')}
      </button>
    </div>
  );
}
