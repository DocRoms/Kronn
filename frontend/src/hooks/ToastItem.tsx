import { useState } from 'react';
import { Check, Copy, X } from 'lucide-react';
import type { Toast } from './toastTypes';
import { useT } from '../lib/I18nContext';

export function ToastItem({ toast, onDismiss, onStepAside, onRestore }: {
  toast: Toast;
  onDismiss: () => void;
  onStepAside: () => void;
  onRestore: () => void;
}) {
  const { t } = useT();
  const [copied, setCopied] = useState(false);

  const handleCopy = () => {
    const payload = toast.copyable ?? toast.message;
    navigator.clipboard.writeText(payload).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1000);
    }).catch(() => {
      // Clipboard API can fail on insecure contexts or sandboxed iframes.
    });
  };

  const colorVar = toast.type === 'error' ? 'error'
    : toast.type === 'success' ? 'success'
    : toast.type === 'warning' ? 'warning'
    : 'cyan';

  // KT-252 — text paired with THIS background, spelled out rather than built
  // from a template. A dynamic `--kr-on-${type}` defeats the phantom-token
  // scanner in tokens-defined.test.ts, which is what caught it; written
  // literally, every pairing is verifiable by that test and by eye.
  const textVar = toast.type === 'error' ? 'var(--kr-on-error)'
    : toast.type === 'success' ? 'var(--kr-on-success)'
    : toast.type === 'warning' ? 'var(--kr-on-warning)'
    : 'var(--kr-on-cyan)';

  return (
    <div
      role="alert"
      aria-live={toast.type === 'error' || toast.type === 'warning' ? 'assertive' : 'polite'}
      className="kr-toast"
      data-type={toast.type}
      style={{
        padding: '10px 12px', borderRadius: 8, fontSize: 13,
        // The old `--kr-text-on-dark` meant "text on a DARK surface", and a
        // toast filled with bright yellow is not one: gotham rendered #ffd400
        // on #ffc800, a contrast of 1.00. The default theme was 1.55 and matrix
        // 1.12, so it was never a Batman-only bug.
        color: textVar,
        background: `rgba(var(--kr-${colorVar}-rgb), 0.95)`,
        border: `1px solid rgba(var(--kr-${colorVar}-rgb), 0.3)`,
        backdropFilter: 'blur(10px)',
        // KT-1883 — width, entry motion and pointer events in toastStack.css.
        display: 'flex', flexDirection: 'column', gap: 6,
      }}
    >
      <div style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
        {/* KT-2209 — `pre-line`: a message's line breaks (one kept item per line) show. */}
        <div style={{ flex: 1, wordBreak: 'break-word', whiteSpace: 'pre-line', userSelect: 'text' }}>
          {toast.message}
        </div>
        {toast.copyable && (
          <button
            type="button"
            onClick={handleCopy}
            aria-label={t('common.copy')}
            title={t('common.copy')}
            style={{
              display: 'inline-flex', alignItems: 'center', justifyContent: 'center',
              padding: 4, background: 'rgba(255,255,255,0.15)', border: 'none',
              borderRadius: 4, color: 'inherit', cursor: 'pointer', flexShrink: 0,
            }}
          >
            {copied ? <Check size={12} /> : <Copy size={12} />}
          </button>
        )}
        {toast.action && (
          <button
            type="button"
            className="kr-toast-action"
            onClick={() => {
              toast.action?.onSelect(onRestore);
              if (toast.action?.keepOpen) onStepAside(); else onDismiss();
            }}
          >
            {toast.action.label}
          </button>
        )}
        {toast.persistent && (
          <button
            type="button"
            onClick={onDismiss}
            aria-label={t('common.close')}
            title={t('common.close')}
            style={{
              display: 'inline-flex', alignItems: 'center', justifyContent: 'center',
              padding: 4, background: 'transparent', border: 'none', color: 'inherit',
              opacity: 0.8, cursor: 'pointer', flexShrink: 0,
            }}
          >
            <X size={12} />
          </button>
        )}
      </div>
      {toast.copyable && (
        <pre style={{
          margin: 0, padding: '6px 8px', fontSize: 11, lineHeight: 1.4,
          background: 'rgba(0,0,0,0.25)', borderRadius: 4, maxHeight: 240,
          overflow: 'auto', whiteSpace: 'pre-wrap', wordBreak: 'break-word',
          userSelect: 'text',
          fontFamily: 'var(--kr-font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)',
        }}>
          {toast.copyable}
        </pre>
      )}
    </div>
  );
}
