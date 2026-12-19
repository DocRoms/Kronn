import { describe, expect, it } from 'vitest';
import { readableStepOutput, stepOutputPreview } from '../stepOutputText';

const envelope = (value: unknown, before = '', after = '') =>
  `${before}---STEP_OUTPUT---\n${JSON.stringify(value)}\n---END_STEP_OUTPUT---${after}`;

describe('stepOutputPreview', () => {
  it('shows the envelope summary, without markers or signals', () => {
    const output = envelope({ data: { ok: true }, status: 'OK', summary: '**Décision** : on garde le plan' }, '', '\n[SIGNAL: OK]');
    expect(stepOutputPreview(output)).toBe('Décision : on garde le plan');
  });

  it('falls back on the data when the summary is empty', () => {
    expect(stepOutputPreview(envelope({ data: { count: 2 }, status: 'OK', summary: '' }))).toBe('{"count":2}');
  });

  it('reads markdown as plain text and keeps one line', () => {
    const output = '## Verdict\n\n- **Décision** : `merge`\n- voir [la PR](https://example.test/1)\n[SIGNAL: APPROVED]';
    expect(stepOutputPreview(output)).toBe('Verdict Décision : merge voir la PR');
  });

  // KT-2323 — the engine writes a JsonData summary in English; the run reads it in its own language.
  it('translates the engine summary of a JsonData step, and only that one', () => {
    const translator = {
      t: (key: string, ...args: (string | number)[]) => `${key}(${args.join('|')})`,
      tp: (key: string, count: number) => `${key}#${count}`,
    };
    const json = (data: unknown, summary: string) => stepOutputPreview(envelope({ data, status: 'OK', summary }), 160, translator);
    expect(json({ a: 1 }, 'JSON data (1 object, 1 field(s))')).toBe('run.jsonDataSummary(wiz.jsonDataSummaryObject#1)');
    expect(json([1, 2, 3], 'JSON data (3 item(s))')).toBe('run.jsonDataSummary(run.jsonDataItems#3)');
    expect(json(7, 'JSON data (1 value)')).toBe('run.jsonDataSummary(wiz.jsonDataSummaryScalar())');
    expect(json(null, 'JSON data (null)')).toBe('run.jsonDataSummary(null)');
    // A summary that does not describe its data is another step's: kept as written.
    expect(json({ a: 1, b: 2 }, 'JSON data (1 object, 1 field(s))')).toBe('JSON data (1 object, 1 field(s))');
    expect(json({ a: 1 }, 'Synthèse prête')).toBe('Synthèse prête');
  });

  // KT-2340 — the engine codes its summary: the run words it from the code and its values.
  it('words a coded summary from its code, whatever its English text says', () => {
    const translator = {
      t: (key: string, ...args: (string | number)[]) => `${key}(${args.join('|')})`,
      tp: (key: string, count: number) => `${key}#${count}`,
    };
    const coded = (summary_code: string, summary_params: Record<string, string> = {}) =>
      stepOutputPreview(envelope({ data: { x: 1 }, status: 'OK', summary: 'English text', summary_code, summary_params }), 160, translator);
    expect(coded('json_data_items', { count: '3' })).toBe('run.jsonDataSummary(run.jsonDataItems#3)');
    expect(coded('json_data_object', { fields: '2' })).toBe('run.jsonDataSummary(wiz.jsonDataSummaryObject#2)');
    expect(coded('json_data_null')).toBe('run.jsonDataSummary(null)');
    expect(coded('json_data_value')).toBe('run.jsonDataSummary(wiz.jsonDataSummaryScalar())');
    // An unknown code, or a value that is not a count, keeps the text as written.
    expect(coded('json_data_later')).toBe('English text');
    expect(coded('json_data_items', { count: 'many' })).toBe('English text');
  });

  it('cuts a long output', () => {
    const preview = stepOutputPreview('a'.repeat(500), 20);
    expect(preview).toBe(`${'a'.repeat(20)}…`);
  });
});

describe('readableStepOutput', () => {
  it('prints the envelope JSON in place, with the text around it, and drops signals', () => {
    const output = envelope({ data: { n: 1 }, status: 'OK', summary: 's' }, 'exit 0 — 40 ms\n\n', '\n[SIGNAL: OK]\n[SIGNAL: exit_0]');
    const text = readableStepOutput(output);
    expect(text).not.toContain('STEP_OUTPUT');
    expect(text).not.toContain('[SIGNAL');
    expect(text.startsWith('exit 0 — 40 ms')).toBe(true);
    expect(text).toContain('"summary": "s"');
  });

  it('keeps a plain output as it is', () => {
    expect(readableStepOutput('**done**')).toBe('**done**');
  });
});
