import { describe, expect, it } from 'vitest';
import { ApiRequestError } from '../apiRequestError';
import { describeRedacted, exportKeeping, exportRedactionNotice, notifyUrlChoices, redactedFieldLabel, redactedFields } from '../redactedFields';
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
    expect(describeRedacted({ kind: 'workflow_step', resource_id: 'wf', name: 'Daily › Notify', field: 'notify_config.url' }, frT))
      .toBe('Étape « Daily › Notify » : URL de notification');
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

// KT-2329 — the notify URLs an export masks, and the file built keeping some.
describe('notify URL choices', () => {
  const url = (name: string, extra: object) => ({
    kind: 'workflow_step', resource_id: 'wf-1', name, field: 'notify_config.url', ...extra,
  });
  const PING = 'wf-1.steps.2.notify_config.url';
  const PING_KEEP = `${PING}#0123456789abcdef`;
  const ROLLBACK_KEEP = 'wf-1.on_failure.0.notify_config.url#fedcba9876543210';
  const keepable = url('Nightly › ping', { keep: PING_KEEP, place: PING });
  const refused = url('Nightly › slack', { keep_refused: 'secret', place: 'wf-1.steps.4.notify_config.url' });
  const rollback = url('Nightly › ping', { keep: ROLLBACK_KEEP, place: 'wf-1.on_failure.0.notify_config.url' });
  const refusedRollback = url('Nightly › slack', { keep_refused: 'secret', place: 'wf-1.on_failure.1.notify_config.url' });

  it('offers a notify URL only, by its entry, or says why it cannot be kept, and where each sits', () => {
    const choices = notifyUrlChoices([
      keepable, refused, rollback, refusedRollback,
      url('Nightly › old', {}),
      { kind: 'workflow_step', resource_id: 'wf-1', name: 'Nightly › ping', field: 'notify_config.headers.Authorization', keep: PING_KEEP },
      { kind: 'workflow_step', resource_id: 'wf-1', name: 'Nightly › gate', field: 'gate_notify_url', keep: 'wf-1.steps.3.gate_notify_url' },
    ]);
    expect(choices.map(choice => [choice.field.name, choice.keep, choice.refused, choice.place, choice.steps, choice.stepIndex])).toEqual([
      ['Nightly › ping', PING_KEEP, null, PING, 'steps', 2],
      ['Nightly › slack', null, 'secret', 'wf-1.steps.4.notify_config.url', 'steps', 4],
      ['Nightly › ping', ROLLBACK_KEEP, null, 'wf-1.on_failure.0.notify_config.url', 'on_failure', 0],
      // A rollback step whose URL cannot be kept is still a rollback step.
      ['Nightly › slack', null, 'secret', 'wf-1.on_failure.1.notify_config.url', 'on_failure', 1],
    ]);
  });

  const built = (fields: object[]) => ({ blob: new Blob([JSON.stringify({ redacted_fields: fields })]) });

  it('builds once with every URL masked when none is kept', async () => {
    const calls: string[][] = [];
    const result = await exportKeeping(async keep => { calls.push(keep); return built([keepable, refused]); }, []);
    expect(calls).toEqual([[]]);
    expect(result.urls.map(choice => choice.keep)).toEqual([PING_KEEP, null]);
    expect(result.kept).toEqual([]);
    expect(result.changed).toBeNull();
  });

  it('keeps only the entries the masked file still offers, then builds keeping them', async () => {
    const calls: string[][] = [];
    const kept = built([refused]);
    const result = await exportKeeping(async keep => {
      calls.push(keep);
      return keep.length > 0 ? kept : built([keepable, refused]);
    }, [PING_KEEP, 'wf-9.steps.0.notify_config.url#0123456789abcdef']);
    expect(calls).toEqual([[], [PING_KEEP]]);
    expect(result.file).toBe(kept);
    expect(result.kept).toEqual([PING_KEEP]);
    expect(result.urls).toHaveLength(2);
    expect(result.changed).toBeNull();
  });

  // The steps were reordered since the user ticked: the place now holds
  // another URL, offered under another entry. Nothing is kept, and it says so.
  it('keeps nothing and says so when a ticked URL is offered under another entry', async () => {
    const calls: string[][] = [];
    const moved = url('Nightly › eve', { keep: `${PING}#aaaaaaaaaaaaaaaa`, place: PING });
    const masked = built([moved]);
    const result = await exportKeeping(async keep => { calls.push(keep); return masked; }, [PING_KEEP]);
    expect(calls).toEqual([[]]);
    expect(result.file).toBe(masked);
    expect(result.kept).toEqual([]);
    expect(result.changed).toMatchObject({ code: 'export_keep_changed' });
  });

  // The server tells the same between the two builds: the masked file stays.
  it('keeps the masked file when the server says a URL changed', async () => {
    const masked = built([keepable]);
    const refusal = new ApiRequestError('changed', 'export_keep_changed', { success: false });
    const result = await exportKeeping(async keep => {
      if (keep.length > 0) throw refusal;
      return masked;
    }, [PING_KEEP]);
    expect(result.file).toBe(masked);
    expect(result.kept).toEqual([]);
    expect(result.changed).toBe(refusal);
    expect(result.urls.map(choice => choice.keep)).toEqual([PING_KEEP]);
  });

  it('lets any other refusal through', async () => {
    const refusal = new ApiRequestError('names nothing', 'export_keep_unknown', { success: false });
    await expect(exportKeeping(async keep => {
      if (keep.length > 0) throw refusal;
      return built([keepable]);
    }, [PING_KEEP])).rejects.toBe(refusal);
  });
});
