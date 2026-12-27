import { OLLAMA_CONTEXT_FLOOR, OLLAMA_CONTEXT_OVERRIDE_MAX } from './constants';

const AGENT_ERROR_PREFIX = '[kronn:agent-error]\n';
const LEGACY_MODEL_ERROR_PREFIX = '[kronn:model-error]\n';

/** The structured context of an oversized-prompt refusal, when raising the
 *  local model's window is the remedy. Present only when the backend knows
 *  the per-model override can fix the limit (Ollama, machine-bound window). */
export interface AgentErrorContext {
  model: string;
  window_tokens: number;
  model_limit: number | null;
  origin: 'machine_ceiling' | 'model_estimate' | 'model_override';
}

export interface AgentErrorEvent {
  kind: 'model_error' | 'agent_error';
  status: number | null;
  summary: string;
  detail: string;
  tier: 'economy' | 'default' | 'reasoning';
  /** A fresh dispatch after a tool round may repeat an external action. */
  tool_rounds?: number;
  retry_dispatch_id: string | null;
  retried: boolean;
  context?: AgentErrorContext | null;
  /** False when no model would have started the turn; older cards lack it. */
  model_change: boolean;
}

const CONTEXT_ORIGINS = ['machine_ceiling', 'model_estimate', 'model_override'] as const;

function parseAgentErrorContext(value: unknown): AgentErrorContext | null {
  if (typeof value !== 'object' || value === null) return null;
  const candidate = value as Partial<Record<keyof AgentErrorContext, unknown>>;
  if (typeof candidate.model !== 'string' || candidate.model.trim() === '') return null;
  if (typeof candidate.window_tokens !== 'number'
    || !Number.isSafeInteger(candidate.window_tokens)
    || candidate.window_tokens < OLLAMA_CONTEXT_FLOOR
    || candidate.window_tokens >= OLLAMA_CONTEXT_OVERRIDE_MAX) return null;
  if (candidate.model_limit !== null
    && (typeof candidate.model_limit !== 'number'
      || !Number.isSafeInteger(candidate.model_limit)
      || candidate.model_limit <= candidate.window_tokens)) return null;
  if (!CONTEXT_ORIGINS.includes(candidate.origin as AgentErrorContext['origin'])) return null;
  return {
    model: candidate.model,
    window_tokens: candidate.window_tokens,
    model_limit: candidate.model_limit as number | null,
    origin: candidate.origin as AgentErrorContext['origin'],
  };
}

export function parseAgentErrorEvent(content: string): AgentErrorEvent | null {
  const payload = content.startsWith(AGENT_ERROR_PREFIX)
    ? content.slice(AGENT_ERROR_PREFIX.length)
    : content.startsWith(LEGACY_MODEL_ERROR_PREFIX)
      ? content.slice(LEGACY_MODEL_ERROR_PREFIX.length)
      : null;
  if (payload === null) return null;
  try {
    const parsed = JSON.parse(payload) as Partial<AgentErrorEvent>;
    if (!['model_error', 'agent_error'].includes(parsed.kind ?? '')
      || !(parsed.status === null || typeof parsed.status === 'number')
      || typeof parsed.summary !== 'string'
      || typeof parsed.detail !== 'string'
      || !['economy', 'default', 'reasoning'].includes(parsed.tier ?? '')) return null;
    return {
      ...parsed,
      retry_dispatch_id: typeof parsed.retry_dispatch_id === 'string'
        ? parsed.retry_dispatch_id
        : null,
      retried: parsed.retried === true,
      model_change: parsed.model_change !== false,
      // Validated separately: a malformed context must not discard the card.
      context: parseAgentErrorContext(parsed.context),
    } as AgentErrorEvent;
  } catch {
    return null;
  }
}

export const parseModelErrorEvent = parseAgentErrorEvent;
