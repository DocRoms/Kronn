/**
 * KT-2289 — a shadow is named by the agent and model that run it; its label is a
 * note. A label Kronn generated follows a model change, and a label naming another
 * model or provider is flagged, never shown as if true.
 */
import { AGENT_LABELS } from './constants';
import type { ShadowAgent } from '../types/generated';

const FAMILIES = 'gpt|o\\d|claude|opus|sonnet|haiku|fable|qwen|qwq|llama|gemini|gemma|mistral|mixtral|codestral|devstral|magistral|deepseek|kimi|glm|phi|grok|nemotron|minimax|granite|command';
/** A word that names a model: an Ollama `name:tag`, or a known family with a version. */
const MODEL_WORD = new RegExp(`^(?=[^\\d]*\\d)(?:[\\w.-]+:[\\w.-]+|(?:${FAMILIES})[\\w.:-]*)$`, 'i');
/** « Qwen 3.8 » or « DeepSeek v4.1 » is written for `qwen3.8`, `deepseek4.1`: the family joins its version. */
const SPACED_VERSION = new RegExp(`\\b(${FAMILIES})\\s+v?(?=\\d)`, 'gi');

const normal = (text: string | undefined) => (text ?? '').trim().toLowerCase();
/** Letters and digits only: « Opus 5.5 » and `claude-opus-5-5` compare alike. */
const squash = (text: string | undefined) => normal(text).replace(/[^\p{L}\p{N}]/gu, '');

/** The models a label names, as written. */
function modelWords(label: string): string[] {
  return label.replace(SPACED_VERSION, '$1').split(/[^\w.:-]+/).map(word => word.replace(/^[.:-]+|[.:-]+$/g, '')).filter(word => MODEL_WORD.test(word));
}

/** The providers (Kronn agents) a label names, as agent types. */
function providerWords(label: string): string[] {
  const text = ` ${normal(label).replace(/[^\w]+/g, ' ')} `;
  return Object.entries(AGENT_LABELS)
    .filter(([, name]) => text.includes(` ${normal(name).replace(/[^\w]+/g, ' ')} `))
    .map(([agent]) => agent);
}

/**
 * Whether a label names a model or a provider other than the one that runs. An
 * unknown model (`''`) is never contradicted; a model word matches when either
 * contains the other, separators aside (« qwen4 » names `qwen4:35b-a3b-nvfp4`).
 */
export function labelNamesAnotherModel(label: string | undefined, ran: { agent: string; model?: string }): boolean {
  if (!label?.trim()) return false;
  const model = squash(ran.model);
  const otherModel = model !== '' && modelWords(label).some(word => {
    const named = squash(word);
    return !model.includes(named) && !named.includes(model);
  });
  const providers = providerWords(label);
  // « Claude Code » also names « Claude »; only a provider word that is not the agent's counts.
  const ranName = normal(AGENT_LABELS[ran.agent] ?? ran.agent);
  const otherProvider = providers.length > 0 && !providers.includes(ran.agent)
    && providers.every(agent => !ranName.includes(normal(AGENT_LABELS[agent] ?? agent)));
  return otherModel || otherProvider;
}

/**
 * The label after the shadow's agent or model changed: a label Kronn generated
 * (the model, the agent, or `Agent · model` of the old choice) follows the new
 * one; a label the human wrote stays as written. `nameOf` gives `Agent · model`.
 */
export function relabelForAgent(
  label: string,
  previous: ShadowAgent | undefined,
  next: ShadowAgent | undefined,
  nameOf: (agent: ShadowAgent | undefined) => string,
): string {
  const current = normal(label);
  if (!current) return label;
  const oldModel = previous?.model ?? '';
  if (oldModel && current === normal(oldModel)) return next?.model ?? '';
  if (current === normal(nameOf(previous))) return nameOf(next);
  const oldAgent = previous ? AGENT_LABELS[previous.agent] ?? previous.agent : '';
  if (oldAgent && current === normal(oldAgent)) return next ? AGENT_LABELS[next.agent] ?? next.agent : '';
  return label;
}
