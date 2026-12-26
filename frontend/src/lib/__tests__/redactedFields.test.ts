import { describe, expect, it } from 'vitest';
import {
  describeRedacted, exportRedactionNotice, keptFieldsIn, redactedFieldLabel, redactedFields,
} from '../redactedFields';
import fr from '../i18n/locales/fr';

const t = (key: string, ...args: (string | number)[]) =>
  args.reduce<string>((text, arg, i) => text.replace(`{${i}}`, String(arg)), key === 'imp.exportRedacted' ? '{0} masked: {1}' : key);

const tp = (key: string, count: number, ...args: (string | number)[]) => t(key, count, ...args);

const field = (name: string, path: string) => ({ kind: 'quick_api', resource_id: 'qa-1', name, field: path });

describe('redactedFields', () => {
  it('reads the list and drops malformed entries', () => {
    expect(redactedFields({ redacted_fields: [field('A', 'api_headers.Authorization'), { kind: 'x' }, null] }))
      .toEqual([field('A', 'api_headers.Authorization')]);
    expect(redactedFields({})).toEqual([]);
    expect(redactedFields(null)).toEqual([]);
  });

  it('describes a field by kind, resource and location', () => {
    expect(describeRedacted(field('Chartbeat', 'api_query.api_key'), t))
      .toBe('imp.redactedKind.quick_api « Chartbeat » : imp.redactedField.query');
  });
});

describe('redactedFieldLabel', () => {
  const frT = (key: string, ...args: (string | number)[]) =>
    args.reduce<string>((text, arg, i) => text.replace(`{${i}}`, String(arg)), (fr as Record<string, string>)[key] ?? key);

  it('names each path the export masks, an index from 1', () => {
    expect(redactedFieldLabel('notify_config.url', frT)).toBe('URL de notification');
    expect(redactedFieldLabel('notify_config.headers.X-Token', frT)).toBe('En-tête de notification X-Token');
    expect(redactedFieldLabel('api_headers.Authorization', frT)).toBe('En-tête Authorization');
    expect(redactedFieldLabel('trigger.api_query.key', frT)).toBe('Paramètre d’URL key');
    expect(redactedFieldLabel('api_body.auth.token', frT)).toBe('Corps de la requête');
    expect(redactedFieldLabel('args.3', frT)).toBe('Argument 4 de la commande');
    expect(redactedFieldLabel('exec_setup_args.0', frT)).toBe('Argument 1 de la commande de préparation');
    expect(redactedFieldLabel('collect_api_data.sources.0.quick_exec.command', frT)).toBe('Commande');
    expect(redactedFieldLabel('variables.0.control.default_value', frT)).toBe('Variable n° 1');
    expect(redactedFieldLabel('quick_prompt_variables.token', frT)).toBe('Variable token');
  });

  it('keeps an unknown path as it is', () => {
    expect(redactedFieldLabel('steps.0.custom', frT)).toBe('steps.0.custom');
  });

  it('describes a masked webhook URL by its step', () => {
    expect(describeRedacted({ kind: 'workflow_step', name: 'Daily › Notify', field: 'notify_config.url' }, frT))
      .toBe('Étape « Daily › Notify » : URL de notification');
  });

  it('names the line of a script where one value is masked (KT-2126)', () => {
    expect(describeRedacted({ kind: 'workflow_step', name: 'Review › sanitize', field: 'exec_args.1', line: 18 }, frT))
      .toMatch(/^Étape « Review › sanitize » : .+ · ligne 18$/);
  });
});

describe('exportRedactionNotice', () => {
  it('stays silent when nothing was masked or the file is not JSON', async () => {
    expect(await exportRedactionNotice(new Blob(['{"version":1}']), t, tp)).toBeNull();
    expect(await exportRedactionNotice(new Blob(['not json']), t, tp)).toBeNull();
  });

  it('counts every field and lists at most three', async () => {
    const fields = ['a', 'b', 'c', 'd'].map(n => field(n, `args.${n}`));
    const notice = await exportRedactionNotice(new Blob([JSON.stringify({ redacted_fields: fields })]), t, tp);
    expect(notice).toMatch(/^4 masked: /);
    expect(notice).toContain('« c »');
    expect(notice).not.toContain('« d »');
    expect(notice).toMatch(/\(\+1\)$/);
  });
});

// KT-2580 — the values a file holds in clear, by place.
describe('keptFieldsIn', () => {
  it('reads the places of the kept values, and nothing from another file', () => {
    const kept = { kind: 'workflow_step', resource_id: 'wf-1', name: 'Nightly › push', field: 'exec_args.1', step: 1, rollback: false, line: 2 };
    expect(keptFieldsIn(JSON.stringify({ kept_fields: [kept, null, { name: 'x' }] }))).toEqual([kept]);
    expect(keptFieldsIn(JSON.stringify({ kept_fields: 'x' }))).toEqual([]);
    expect(keptFieldsIn('{}')).toEqual([]);
    expect(keptFieldsIn('not JSON')).toEqual([]);
  });
});
