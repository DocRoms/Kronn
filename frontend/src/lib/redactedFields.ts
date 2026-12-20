import type { RedactedField } from '../types/generated';
import { ApiRequestError } from './apiRequestError';
import type { TranslatePlural } from './i18n/plural';
import { sha256Hex } from './sha256';

type Translate = (key: string, ...args: (string | number)[]) => string;

/** The fields an export masked, read defensively from any parsed bundle. */
export function redactedFields(parsed: unknown): RedactedField[] {
  const list = (parsed as { redacted_fields?: unknown } | null)?.redacted_fields;
  if (!Array.isArray(list)) return [];
  return list.filter((item): item is RedactedField =>
    typeof item === 'object' && item !== null
    && typeof (item as RedactedField).name === 'string'
    && typeof (item as RedactedField).field === 'string');
}

/** Same as `redactedFields`, from the raw file text; empty when it is not JSON. */
export function redactedFieldsIn(content: string): RedactedField[] {
  try {
    return redactedFields(JSON.parse(content));
  } catch {
    return [];
  }
}

/** KT-2329 — the fields an export masks, by their dotted path (export_secrets.rs):
 *  a pattern, its label and whether its capture is an index (shown from 1). */
const FIELD_LABELS: ReadonlyArray<readonly [RegExp, string, 'index'?]> = [
  [/^notify_config\.url$/, 'imp.redactedField.notifyUrl'],
  [/^notify_config\.headers\.(.+)$/, 'imp.redactedField.notifyHeader'],
  [/^notify_config\.body_template$/, 'imp.redactedField.notifyBody'],
  [/^gate_notify_url$/, 'imp.redactedField.gateNotifyUrl'],
  [/(?:^|\.)api_headers\.(.+)$/, 'imp.redactedField.header'],
  [/(?:^|\.)api_query\.(.+)$/, 'imp.redactedField.query'],
  [/(?:^|\.)api_path_params\.(.+)$/, 'imp.redactedField.pathParam'],
  [/(?:^|\.)api_body(?:\.|$)/, 'imp.redactedField.body'],
  [/^api_endpoint_path$/, 'imp.redactedField.endpoint'],
  [/^exec_setup_command$/, 'imp.redactedField.setupCommand'],
  [/^exec_setup_args\.(\d+)$/, 'imp.redactedField.setupArg', 'index'],
  [/(?:^|\.)(?:exec_)?command$/, 'imp.redactedField.command'],
  [/(?:^|\.)(?:exec_)?args\.(\d+)\.line\.(\d+)$/, 'imp.redactedField.argLine', 'index'],
  [/(?:^|\.)(?:exec_)?args\.(\d+)$/, 'imp.redactedField.arg', 'index'],
  [/^exec_stdin$/, 'imp.redactedField.stdin'],
  [/^prompt_template$/, 'imp.redactedField.prompt'],
  [/^description$/, 'imp.redactedField.description'],
  [/^variables\.(\d+)\./, 'imp.redactedField.variableNumber', 'index'],
  [/(?:^|[._])variables\.(.+)$/, 'imp.redactedField.variable'],
  [/^json_data_payload(?:\.|$)/, 'imp.redactedField.jsonData'],
];

/** A masked field's readable name; an unknown path stays as it is. */
export function redactedFieldLabel(path: string, t: Translate): string {
  for (const [pattern, key, capture] of FIELD_LABELS) {
    const match = pattern.exec(path);
    if (!match) continue;
    if (match[1] === undefined) return t(key);
    const first = capture === 'index' ? Number(match[1]) + 1 : match[1];
    // A script's literal: the line of the argument it sits on.
    return match[2] === undefined ? t(key, first) : t(key, first, Number(match[2]));
  }
  return path;
}

export function describeRedacted(field: RedactedField, t: Translate): string {
  const kind = t(`imp.redactedKind.${field.kind}`);
  return `${kind} « ${field.name} » : ${redactedFieldLabel(field.field, t)}`;
}

/** Notice to show after an export download, or null when nothing was masked. */
export async function exportRedactionNotice(blob: Blob, t: Translate, tp: TranslatePlural): Promise<string | null> {
  const fields = redactedFieldsIn(await blob.text());
  if (!fields.length) return null;
  const listed = fields.slice(0, 3).map(field => describeRedacted(field, t)).join(' ; ');
  const more = fields.length > 3 ? ` (+${fields.length - 3})` : '';
  return tp('imp.exportRedacted', fields.length, `${listed}${more}`);
}

/** KT-2329 — a Notify step URL the export masked: every one is, by default.
 *  `keep` is the entry offered to keep it, bound to its value; `refused` why
 *  it cannot be. */
export interface NotifyUrlChoice {
  field: RedactedField;
  keep: string | null;
  refused: string | null;
  /** Where it sits, whether it can be kept or not: the workflow's steps or
   *  its rollback steps (`on_failure`), at `stepIndex`. */
  place: string | null;
  workflowId: string;
  steps: 'steps' | 'on_failure';
  stepIndex: number | null;
}

const PLACE = /\.(steps|on_failure)\.(\d+)\.notify_config\.url$/;

/** Where the URL an offered entry names sits: the entry without the tag of its value. */
export function keepPlace(entry: string): string {
  return entry.replace(/#[^#]*$/, '');
}

/** The entry that keeps a URL: the one offered and the SHA-256 of the value
 *  the user was shown. The server keeps the URL only when it is both, so one
 *  flipped and back around the dialog's read stays masked. */
export function keepShown(offered: string, value: string): string {
  return `${offered}#${sha256Hex(value)}`;
}

/** The offered entry a kept one carries: without the digest of the value shown. */
export function offerOf(entry: string): string {
  return entry.replace(/#[^#]*$/, '');
}

/** The Notify step URLs among the fields an export masked. */
export function notifyUrlChoices(fields: RedactedField[]): NotifyUrlChoice[] {
  return fields
    .filter(field => field.kind === 'workflow_step' && field.field === 'notify_config.url'
      && (typeof field.keep === 'string' || typeof field.keep_refused === 'string'))
    .map(field => {
      const keep = typeof field.keep === 'string' ? field.keep : null;
      const place = typeof field.place === 'string' ? field.place : keep && keepPlace(keep);
      const at = place ? PLACE.exec(place) : null;
      return {
        field,
        keep,
        refused: keep ? null : field.keep_refused ?? null,
        place: place || null,
        workflowId: field.resource_id,
        steps: at?.[1] === 'on_failure' ? 'on_failure' : 'steps',
        stepIndex: at ? Number(at[2]) : null,
      };
    });
}

/** The URLs an export masks that no row offers to keep: a Gate's, and the
 *  notify URL a step other than Notify carries. */
export function otherMaskedUrls(fields: RedactedField[]): number {
  const offered = new Set(notifyUrlChoices(fields).map(url => url.field));
  return fields.filter(field => field.kind === 'workflow_step' && !offered.has(field)
    && (field.field === 'gate_notify_url' || field.field === 'notify_config.url')).length;
}

/** KT-2329 — an export built again: once with every Notify URL masked, which
 *  gives the rows the dialog offers, then keeping the entries of `kept`
 *  (`keepShown`) it still offers. An entry is bound to the URL it was
 *  offered for: one whose step now holds another URL, or one Kronn refuses,
 *  is not kept, and `changed` says so, as the server does when the URL is no
 *  longer the one offered and shown (nothing is then kept, and the rows are
 *  read again). A URL a change of the file left out is no longer kept.
 *  `alsoMasked` counts the URLs masked that no row offers. */
export async function exportKeeping<F extends { blob: Blob }>(
  build: (keep: string[]) => Promise<F>,
  kept: string[],
): Promise<{
  file: F; text: string; urls: NotifyUrlChoice[]; kept: string[]; changed: ApiRequestError | null; alsoMasked: number;
}> {
  const masked = await build([]);
  const text = await masked.blob.text();
  const fields = redactedFieldsIn(text);
  const urls = notifyUrlChoices(fields);
  const alsoMasked = otherMaskedUrls(fields);
  const offered = new Set(urls.flatMap(url => (url.keep ? [url.keep] : [])));
  // Every row says where it sits, offered or refused.
  const places = new Set(urls.flatMap(url => (url.place ? [url.place] : [])));
  const still = kept.filter(entry => offered.has(offerOf(entry)));
  const changed = kept.some(entry => !offered.has(offerOf(entry)) && places.has(keepPlace(offerOf(entry))))
    ? new ApiRequestError('A notify URL changed since it was offered', 'export_keep_changed')
    : null;
  if (still.length === 0) return { file: masked, text, urls, kept: [], changed, alsoMasked };
  try {
    const file = await build(still);
    return { file, text: await file.blob.text(), urls, kept: still, changed, alsoMasked };
  } catch (error) {
    if (!(error instanceof ApiRequestError && error.code === 'export_keep_changed')) throw error;
    // The rows are read again: a box never carries the entry of a URL its row no longer shows.
    try {
      const again = await build([]);
      const againText = await again.blob.text();
      const againFields = redactedFieldsIn(againText);
      return {
        file: again, text: againText, urls: notifyUrlChoices(againFields), kept: [], changed: error,
        alsoMasked: otherMaskedUrls(againFields),
      };
    } catch {
      return { file: masked, text, urls, kept: [], changed: error, alsoMasked };
    }
  }
}
