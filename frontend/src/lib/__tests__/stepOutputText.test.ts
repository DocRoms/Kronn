import { t } from '../i18n';
import { describe, expect, it } from 'vitest';
import { readableStepOutput, stepDisplaySummary, stepOutputPreview } from '../stepOutputText';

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

describe('stepDisplaySummary', () => {
  const language = { t: (key: string, ...args: (string | number)[]) => [key, ...args].join('|'), tp: () => '' };
  it.each([
    ['fr', 'Tableau', 'publié', 'Appel bloqué'],
    ['en', 'Board', 'published', 'Request blocked'],
    ['es', 'Tablero', 'publicado', 'Solicitud bloqueada'],
    ['zh', '看板', '已发布', '请求被阻止'],
  ] as const)('presents the same stored outputs in %s', (locale, board, published, blocked) => {
    const reader = { t: t.bind(null, locale), tp: () => '' };
    const output = (data: unknown) => envelope({ data, status: 'OK' }, '', '\n[SIGNAL: OK]');
    const tasks = output({ tag: 'guide', counts: { todo: 3, in_progress: 2, done: 1 } });
    const page = output({ page_id: 'guide', data_revision: 8, changed_datasets: ['x'], unchanged_datasets: [], points_added: 4 });
    const guard = 'Security: Refusing to call host.test — DNS resolution failed: no records';
    const label = stepDisplaySummary('TaskBoard', tasks, reader);
    expect(label).toContain(board);
    expect(label).toMatch(/guide.*3.*2.*1/);
    const artifact = stepDisplaySummary('PublishPageData', page, reader);
    expect(artifact).toContain(published);
    expect(artifact).toMatch(/guide.*8.*1.*0.*4/);
    expect(stepDisplaySummary('ApiCall', guard, reader)).toContain(blocked);
    expect(stepDisplaySummary('ApiCall', guard, reader)).not.toContain('no records');
  });

  it('uses the recorded board counts, leaving user text and malformed records alone', () => {
    const board = (done: unknown) => envelope({ status: 'OK', data: { tag: 'guide', counts: { todo: 2, in_progress: 0, done } } });
    expect(stepDisplaySummary('TaskBoard', board(1), language)).toBe('run.boardSummary|guide|2|0|1');
    expect(stepDisplaySummary('TaskBoard', board(-1), language)).toBeNull();
    expect(stepDisplaySummary('Agent', board(1), language)).toBeNull();
    expect(stepDisplaySummary('PublishPageData', board(1), language)).toBeNull();
  });

  it('separates a blocked request from the resolver detail without rewriting arbitrary prose', () => {
    const error = 'Security: Refusing to call host.test — DNS resolution failed: no records';
    expect(stepDisplaySummary('ApiCall', error, language)).toBe('run.guardDns|host.test');
    expect(stepDisplaySummary('ApiCall', 'quoted: ' + error, language)).toBeNull();
    expect(stepDisplaySummary('Agent', error, language)).toBeNull();
    expect(stepDisplaySummary('ApiCall', 'Security: Refusing to call host.test — resolves to loopback/private IP ::1', language))
      .toBe('run.guardPrivate|host.test|::1');
  });
});
