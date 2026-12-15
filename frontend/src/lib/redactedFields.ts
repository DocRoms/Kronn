import type { RedactedField } from '../types/generated';
import type { TranslatePlural } from './i18n/plural';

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
    return t(key, capture === 'index' ? Number(match[1]) + 1 : match[1]);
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
