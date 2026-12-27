import { settingsRefusal } from '../lib/userError';
import { OLLAMA_CONTEXT_FLOOR, OLLAMA_CONTEXT_OVERRIDE_MAX } from '../lib/constants';
import { useState } from 'react';
import { ollama } from '../lib/api';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import type { AgentErrorContext } from '../lib/modelErrorEvent';

interface Props {
  context: AgentErrorContext;
  t: (key: string, ...args: (string | number)[]) => string;
}

export function ContextRaiseControl({ context, t }: Props) {
  const [tokens, setTokens] = useState(context.window_tokens);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const ceiling = Math.min(
    context.model_limit ?? OLLAMA_CONTEXT_OVERRIDE_MAX,
    OLLAMA_CONTEXT_OVERRIDE_MAX,
  );

  const step = useAsyncGuard(async (factor: number) => {
    const next = factor > 1
      ? Math.min(tokens * factor, ceiling)
      : Math.max(Math.round(tokens * factor), OLLAMA_CONTEXT_FLOOR);
    if (next === tokens) return;
    setBusy(true);
    setError(null);
    try {
      const result = await ollama.setContextOverride(context.model, next);
      setTokens(result.num_ctx ?? next);
      setWarnings(result.warnings);
    } catch (e) {
      setWarnings([]);
      setError(settingsRefusal(e, t, e instanceof Error ? e.message : t('disc.contextRaiseFailed')));
    } finally {
      setBusy(false);
    }
  });

  return (
    <div className="disc-context-raise" data-testid="disc-context-raise">
      <button
        type="button"
        className="disc-scan-btn"
        aria-label={t('disc.lowerContext')}
        disabled={busy || tokens <= OLLAMA_CONTEXT_FLOOR}
        onClick={() => step(0.5)}
      >
        −
      </button>
      <span className="disc-context-raise-value" aria-live="polite">
        {t('disc.contextTokens', tokens)}
      </span>
      <button
        type="button"
        className="disc-scan-btn"
        aria-label={t('disc.raiseContext')}
        disabled={busy || tokens >= ceiling}
        onClick={() => step(2)}
      >
        +
      </button>
      {warnings.length > 0 && (
        <span className="disc-auth-error-hint" role="status">
          {warnings.join(' · ')}
        </span>
      )}
      {error && (
        <span className="disc-auth-error-hint" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}
