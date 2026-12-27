// A step output as a person reads it in a run: the engine's envelope markers
// and routing signals are its bookkeeping, never shown (KT-2328).
import { clip } from './shadowRuns';

const START = '---STEP_OUTPUT---';
const END = '---END_STEP_OUTPUT---';
const SIGNAL_LINE = /^[ \t]*\[SIGNAL: [A-Za-z0-9_]+\][ \t]*$/gm;

interface Envelope {
  before: string;
  value: unknown;
  after: string;
}

/** The structured envelope of an output, when it has one that parses. */
function parseEnvelope(output: string): Envelope | null {
  const start = output.indexOf(START);
  if (start < 0) return null;
  const body = output.slice(start + START.length);
  // A fan-out envelope embeds a child's own envelope: its end marker is the last one.
  for (const end of new Set([body.lastIndexOf(END), body.indexOf(END)])) {
    if (end < 0) continue;
    try {
      return { before: output.slice(0, start), value: JSON.parse(body.slice(0, end)), after: body.slice(end + END.length) };
    } catch {
      // Try the other end marker.
    }
  }
  return null;
}

function withoutSignals(text: string): string {
  return text.replace(SIGNAL_LINE, '').replace(/\n{3,}/g, '\n\n').trim();
}

/** The full output: the envelope's JSON pretty-printed in place, without markers or signals. */
export function readableStepOutput(output: string): string {
  const envelope = parseEnvelope(output);
  if (!envelope) return withoutSignals(output.split(START).join('').split(END).join(''));
  const json = JSON.stringify(envelope.value, null, 2);
  return withoutSignals(`${envelope.before}\n${json}\n${envelope.after}`);
}

/** Markdown read as plain text: the words without their markup. */
function plainMarkdown(text: string): string {
  return text
    .replace(/```[\w-]*\n?/g, '')
    .replace(/^[ \t]*(?:#{1,6}|>+|[-*+]|\d+[.)])[ \t]+/gm, '')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/(\*\*|__)(.+?)\1/g, '$2')
    .replace(/\*(\S(?:[^*\n]*?\S)?)\*/g, '$1')
    .replace(/`([^`\n]*)`/g, '$1');
}

export interface OutputTranslator {
  t: (key: string, ...args: (string | number)[]) => string;
  tp: (key: string, count: number, ...args: (string | number)[]) => string;
}

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function count(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}

/** KT-2518 — a display label for a known engine result, never a rewrite of
 * the output read by templates. Check the recorded kind, not the current step. */
export function stepDisplaySummary(kind: string | null | undefined, output: string, { t }: OutputTranslator): string | null {
  if (kind === 'ApiCall' || kind === 'BatchApiCall') {
    // Only the engine's guard, never a phrase found in an API response.
    const guard = /^Security: Refusing to call (\S+) — DNS resolution failed: /.exec(output);
    if (guard) return t('run.guardDns', guard[1]);
    const address = /^Security: Refusing to call (\S+) — resolves to loopback\/private IP (\S+)$/.exec(output);
    if (address) return t('run.guardPrivate', address[1], address[2]);
    const host = /^Security: Refusing to call (\S+): plugin base URL is (\S+)$/.exec(output);
    if (host) return t('run.guardHost', host[1], host[2]);
    if (output === 'Security: Target URL has no host component') return t('run.guardNoHost');
    if (output.startsWith('Security: Target URL cannot be parsed: ')) return t('run.guardInvalid');
    return null;
  }
  if (kind !== 'TaskBoard' && kind !== 'PublishPageData') return null;
  const envelope = parseEnvelope(output);
  if (!envelope || envelope.before.trim() || withoutSignals(envelope.after)) return null;
  const value = envelope.value;
  if (!record(value) || value['status'] !== 'OK' || !record(value['data'])) return null;
  if (kind === 'TaskBoard') {
    const { tag, counts } = value['data'];
    if (typeof tag !== 'string' || !record(counts)) return null;
    const { todo, in_progress, done } = counts;
    if (!count(todo) || !count(in_progress) || !count(done)) return null;
    return t('run.boardSummary', tag, todo, in_progress, done);
  }
  const { page_id, data_revision, changed_datasets, unchanged_datasets, points_added } = value['data'];
  if (typeof page_id !== 'string' || !count(data_revision) || !count(points_added)
    || !Array.isArray(changed_datasets) || !Array.isArray(unchanged_datasets)) return null;
  return t('run.artifactSummary', page_id, data_revision, changed_datasets.length, unchanged_datasets.length, points_added);
}

/** The engine's English summary of a JsonData step for `data` (`json_data_step::build_summary`). */
function jsonDataSummary(data: unknown): string {
  if (Array.isArray(data)) return `JSON data (${data.length} item(s))`;
  if (data === null) return 'JSON data (null)';
  if (typeof data === 'object') return `JSON data (1 object, ${Object.keys(data as object).length} field(s))`;
  return 'JSON data (1 value)';
}

/** KT-2323 — that summary in the interface's language: the engine's stays English for the templates that read it. */
function localJsonDataSummary(data: unknown, { t, tp }: OutputTranslator): string {
  const detail = Array.isArray(data) ? tp('run.jsonDataItems', data.length)
    : data === null ? 'null'
      : typeof data === 'object' ? tp('wiz.jsonDataSummaryObject', Object.keys(data as object).length)
        : t('wiz.jsonDataSummaryScalar');
  return t('run.jsonDataSummary', detail);
}

/** KT-2340 — a summary the engine coded (`summary_code` + `summary_params`), worded here. */
function codedSummary(value: { summary_code?: unknown; summary_params?: unknown }, { t, tp }: OutputTranslator): string | null {
  const params = value.summary_params && typeof value.summary_params === 'object'
    ? value.summary_params as Record<string, unknown>
    : {};
  const count = (name: string) => {
    const number = Number(params[name]);
    return Number.isInteger(number) && number >= 0 ? number : null;
  };
  switch (value.summary_code) {
    case 'json_data_items': {
      const items = count('count');
      return items === null ? null : t('run.jsonDataSummary', tp('run.jsonDataItems', items));
    }
    case 'json_data_object': {
      const fields = count('fields');
      return fields === null ? null : t('run.jsonDataSummary', tp('wiz.jsonDataSummaryObject', fields));
    }
    case 'json_data_null': return t('run.jsonDataSummary', 'null');
    case 'json_data_value': return t('run.jsonDataSummary', t('wiz.jsonDataSummaryScalar'));
    default: return null;
  }
}

/** One line for a collapsed step: the envelope's summary (else its data), as text. */
export function stepOutputPreview(output: string, max = 160, translator?: OutputTranslator): string {
  const envelope = parseEnvelope(output);
  let text: string;
  if (envelope) {
    const value = envelope.value as { summary?: unknown; data?: unknown; summary_code?: unknown; summary_params?: unknown } | null;
    let summary = typeof value?.summary === 'string' ? value.summary.trim() : '';
    const coded = translator && value ? codedSummary(value, translator) : null;
    if (coded) {
      summary = coded;
    } else if (translator && summary && value && 'data' in value && summary === jsonDataSummary(value.data)) {
      // Runs recorded before the code existed carry only the English text.
      summary = localJsonDataSummary(value.data, translator);
    }
    text = summary || JSON.stringify(value && typeof value === 'object' && 'data' in value ? value.data : value) || '';
  } else {
    text = withoutSignals(output);
  }
  const line = clip(plainMarkdown(text).replace(/\s+/g, ' ').trim(), max);
  return line.clipped ? `${line.text}…` : line.text;
}
