import { describe, expect, it } from 'vitest';
import { ANSWER_CUT_NOTE, comparableOutput, executionCost, hasOutput, isCutAnswer, fieldValue, mergeNoteParts, mergeTally, shadowReasonText, notePartsText, readableFieldValue, readableOutput, runSpend, runTokens, shadowLabel, shadowName } from '../shadowRuns';
import type { EvidenceFault, MergeNote, MergeRefusal, ShadowExecution, ShadowMergeReport, StepResult, StepShadowComparison } from '../../types/generated';
import { dictionaries } from '../i18n/testing';

describe('the merge note in the interface language (KT-2498)', () => {
  type Locale = keyof typeof dictionaries;
  const translator = (locale: Locale) => (key: string, ...args: (string | number)[]) => {
    let text = dictionaries[locale][key as keyof typeof dictionaries[Locale]] as string | undefined ?? key;
    args.forEach((arg, index) => { text = text.split(`{${index}}`).join(String(arg)); });
    return text;
  };
  const ENGLISH = 'The merged result was not published (point `p3` is marked verified but its evidence does not resolve: `src/gone.rs` does not exist): the main execution\'s output stands';
  const seen: MergeNote = {
    code: 'refused',
    refusal: { code: 'verified_unresolved', point: 'p3', fault: { code: 'missing_file', path: 'src/gone.rs' } },
  };

  it('words the refusal seen on a real run in fr, es and zh, its point and path as tokens', () => {
    const fr = mergeNoteParts({ note: ENGLISH, note_code: seen }, translator('fr'));
    expect(fr).toEqual([
      'Le résultat fusionné n\'a pas été publié (le point ', { code: 'p3' },
      ' est marqué vérifié, mais sa preuve ne se résout pas : ', { code: 'src/gone.rs' },
      ' n\'existe pas) : la sortie de l\'exécution principale est conservée.',
    ]);
    const es = mergeNoteParts({ note: ENGLISH, note_code: seen }, translator('es'));
    expect(notePartsText(es)).toContain('no se publicó');
    expect(es).toContainEqual({ code: 'src/gone.rs' });
    const zh = mergeNoteParts({ note: ENGLISH, note_code: seen }, translator('zh'));
    expect(notePartsText(zh)).toContain('合并结果未发布');
    expect(zh).toContainEqual({ code: 'p3' });
    const line = mergeNoteParts({ note_code: { code: 'refused', refusal: { code: 'kept_unresolved', point: 'p1', fault: { code: 'line_outside', path: 'a.rs', line: 9, lines: 5 } } } }, translator('en'));
    expect(line).toContainEqual({ code: 'a.rs:9' });
    expect(notePartsText(line)).toContain('it ends at line 5');
  });

  const FAULTS: EvidenceFault[] = [
    { code: 'no_evidence' }, { code: 'prose_only' }, { code: 'missing_step_output', reference: 'steps.x.output' },
    { code: 'outside_tree', path: 'a' }, { code: 'missing_file', path: 'a' }, { code: 'may_hold_secrets', path: 'a' },
    { code: 'not_a_file', path: 'a' }, { code: 'too_large', path: 'a' }, { code: 'unreadable', path: 'a' },
    { code: 'line_outside', path: 'a', line: 9, lines: 5 },
  ];
  const REFUSALS: MergeRefusal[] = [
    { code: 'no_provenance' }, { code: 'provenance_not_closed' }, { code: 'invalid_provenance', detail: 'EOF' },
    { code: 'no_result' }, { code: 'no_finder', point: 'p1' }, { code: 'verified_on_execution_only', point: 'p1' },
    ...FAULTS.map((fault): MergeRefusal => ({ code: 'verified_unresolved', point: 'p1', fault })),
    { code: 'shadow_only_unverified', point: 'p1' },
    ...FAULTS.map((fault): MergeRefusal => ({ code: 'kept_unresolved', point: 'p1', fault })),
    { code: 'dropped_in_result', point: 'p1' }, { code: 'no_point_listed' }, { code: 'no_point_kept' },
  ];
  const NOTES: MergeNote[] = [
    { code: 'no_shadow_output' }, { code: 'condense_timed_out', secs: 900 }, { code: 'condense_failed', detail: 'quota' },
    { code: 'agreement', statement: 'nothing to fix' },
    ...REFUSALS.map((refusal): MergeNote => ({ code: 'refused', refusal })),
  ];

  it('writes every code from the locale files, never a raw key, never the English note', () => {
    for (const locale of ['fr', 'en', 'es', 'zh'] as const) {
      for (const note_code of NOTES) {
        const text = notePartsText(mergeNoteParts({ note: 'ENGLISH NOTE', note_code }, translator(locale)));
        // The card shows tokens as code: a backtick would show as is.
        expect(text, `${locale} ${JSON.stringify(note_code)}`).not.toMatch(/wf\.shadow\.merge\.|ENGLISH NOTE|\{\d\}|`/);
      }
    }
  });

  it('shows the English note of a report stored before the code, or of a code not worded yet', () => {
    const fr = translator('fr');
    expect(mergeNoteParts({ note: ENGLISH }, fr)).toEqual([ENGLISH]);
    expect(mergeNoteParts({ note: ENGLISH, note_code: null }, fr)).toEqual([ENGLISH]);
    const newer = { code: 'refused', refusal: { code: 'from_a_newer_server' } } as unknown as MergeNote;
    expect(mergeNoteParts({ note: ENGLISH, note_code: newer }, fr)).toEqual([ENGLISH]);
    expect(mergeNoteParts({}, fr)).toEqual([]);
  });
});

describe('shadow outputs compared field by field (key order ignored)', () => {
  const main = '{"data":{"pr":2084,"verdict":"approve","blockers":[{"path":"a.ts","line":3}]},"status":"OK"}';
  const reordered = '{"status":"OK","data":{"blockers":[{"line":3,"path":"a.ts"}],"verdict":"approve","pr":2084}}';

  it('two outputs with the same fields in another order are the same', () => {
    expect(comparableOutput(reordered)).toBe(comparableOutput(main));
    expect(readableOutput(reordered)).toBe(readableOutput(main));
  });

  it('shows the keys in alphabetical order at every depth', () => {
    expect(readableOutput(reordered)).toBe([
      '{',
      '  "data": {',
      '    "blockers": [',
      '      {',
      '        "line": 3,',
      '        "path": "a.ts"',
      '      }',
      '    ],',
      '    "pr": 2084,',
      '    "verdict": "approve"',
      '  },',
      '  "status": "OK"',
      '}',
    ].join('\n'));
  });

  it('keeps the order of a list: it can carry meaning', () => {
    expect(comparableOutput('{"pistes":["a","b"]}')).not.toBe(comparableOutput('{"pistes":["b","a"]}'));
  });

  it('still tells a different value apart', () => {
    expect(comparableOutput(reordered.replace('approve', 'request_changes'))).not.toBe(comparableOutput(main));
  });
});

describe('an execution is named with the agent and model that answered', () => {
  const execution = (shadow_id: string | null, label: string, agent: string, model?: string) =>
    ({ shadow_id, label, identity: { agent, model } }) as unknown as ShadowExecution;

  it('shows the resolved model when known and a tier only as an unresolved model', () => {
    const t = (key: string, ...a: (string | number)[]) => (a.length ? `${key}|${a.join(',')}` : key);
    const known = { identity: { agent: 'ClaudeCode', model: 'tier:Default' }, model: 'claude-opus-4' } as unknown as ShadowExecution;
    expect(shadowLabel(known, 'Main', t)).toBe('Main (Claude Code · claude-opus-4)');
    expect(readableFieldValue(known, 'model', {}, 'W', t)).toBe('claude-opus-4');
    const unresolved = { identity: { agent: 'ClaudeCode', model: 'tier:Default' } } as unknown as ShadowExecution;
    expect(readableFieldValue(unresolved, 'model', {}, 'W', t))
      .toBe('wf.shadow.compare.tierUnresolved|wf.shadow.compare.tier.default');
  });

  it('adds the agent and the model after the name', () => {
    expect(shadowLabel(execution(null, '', 'ClaudeCode', 'claude-fable-5-2'), 'Main')).toBe('Main (Claude Code · claude-fable-5-2)');
    // KT-2289 — a shadow is named by what ran it; its label, else its id, is the note.
    expect(shadowLabel(execution('shadow-2', '', 'LiteLlm', 'glm-5.2'), 'Main')).toBe('LiteLLM · glm-5.2 (shadow-2)');
    expect(shadowLabel(execution('shadow', 'Local qwen', 'Ollama'), 'Main')).toBe('Ollama (Local qwen)');
  });

  it('names a shadow by its agent and model, its label never standing for them (KT-2289)', () => {
    expect(shadowName(execution('shadow', 'Local qwen', 'Ollama', 'qwen3.8'), 'Main')).toBe('Ollama · qwen3.8');
    // The label of the old model: kept out of the name, flagged in the note.
    const stale = execution('s1', 'qwen3.8:27b-mlx', 'Ollama', 'qwen4:35b-a3b-nvfp4');
    expect(shadowLabel(stale, 'Main')).toBe('Ollama · qwen4:35b-a3b-nvfp4 (s1)');
    expect(shadowLabel(stale, 'Main', (key, ...args) => `${key}:${args.join(',')}`))
      .toBe('Ollama · qwen4:35b-a3b-nvfp4 (s1, wf.shadow.labelOtherModel:qwen3.8:27b-mlx)');
    // A label that agrees with the model stays the note.
    expect(shadowLabel(execution('s2', 'Qwen 4 fast', 'Ollama', 'qwen4:35b-a3b-nvfp4'), 'Main')).toBe('Ollama · qwen4:35b-a3b-nvfp4 (Qwen 4 fast)');
  });
});

describe('an answer cut at its output budget (KT-2289)', () => {
  it('counts as an output, partial, while another failure does not', () => {
    const cut = { shadow_id: 's1', label: '', identity: { agent: 'Ollama', model: 'qwen4:35b' }, status: 'failed', output: `<html><canvas>\n\n${ANSWER_CUT_NOTE}\nreached its output budget` } as unknown as ShadowExecution;
    expect(isCutAnswer(cut)).toBe(true);
    expect(hasOutput(cut)).toBe(true);
    const crashed = { ...cut, output: 'Failed after 1 attempts. Last error: exit code 1' };
    expect(isCutAnswer(crashed)).toBe(false);
    expect(hasOutput(crashed)).toBe(false);
  });
});

describe('the merge read point by point', () => {
  const point = (id: string, verdict: string, found_by: string[], duplicate_of?: string) => ({ id, summary: id, verdict, found_by, verified: false, duplicate_of });
  // The shape of a real review merge: three points found by all, one by main and reworded by both shadows.
  const report = {
    points: [
      point('p1', 'kept', ['main', 'shadow:a', 'shadow:b']),
      point('p2', 'kept', ['main', 'shadow:a', 'shadow:b']),
      point('p3', 'kept', ['main']),
      point('p4', 'kept', ['main']),
      point('p5', 'duplicate', ['shadow:a', 'shadow:b'], 'p4'),
      point('p6', 'duplicate', ['shadow:b'], 'p4'),
      point('p7', 'dropped_unverified', ['shadow:a', 'shadow:b']),
      point('p8', 'dropped_unverified', ['shadow:a']),
      point('p9', 'kept', ['shadow:b']),
    ],
    contributions: ['main', 'shadow:a', 'shadow:b'].map(execution => ({ execution, kept: 0, unique: 0, duplicate: 0, dropped_unverified: 0 })),
  } as unknown as ShadowMergeReport;
  const tally = mergeTally(report);
  const row = (execution: string) => tally.rows.find(candidate => candidate.execution === execution)!;

  it('credits a point of the result to every execution that found it', () => {
    expect(row('main')).toMatchObject({ raised: 4, inResult: 4, alone: 1, dropped: 0 });
    expect(row('shadow:a')).toMatchObject({ raised: 5, inResult: 3, alone: 0, dropped: 2 });
  });

  it('counts a point reworded twice by one execution once, and what a shadow found alone', () => {
    expect(row('shadow:b')).toMatchObject({ raised: 5, inResult: 4, alone: 1, dropped: 1 });
  });

  it('every row adds up, and the summary counts distinct points', () => {
    for (const each of tally.rows) expect(each.raised).toBe(each.inResult + each.dropped);
    expect(tally).toMatchObject({ result: 5, alone: 2, dropped: 2 });
  });

  it('a rewording of a point that was left out is left out too', () => {
    const orphan = { ...report, points: [point('p1', 'dropped_unverified', ['main']), point('p2', 'duplicate', ['shadow:a'], 'p1')] } as unknown as ShadowMergeReport;
    expect(mergeTally(orphan)).toMatchObject({ result: 0, dropped: 2 });
  });
});

describe('what a run spent, every execution counted', () => {
  const step = (tokens: number, costs: (number | null)[] = []) => ({
    tokens_used: tokens,
    agent_provenance: costs.length ? { attempts: costs.map(cost_usd => ({ cost_usd })) } : null,
  }) as unknown as StepResult;
  const shadow = (tokens: number | null, cost: number | null) => ({ tokens_used: tokens, cost_usd: cost }) as unknown as ShadowExecution;
  const compared = (shadows: ShadowExecution[], merge?: { tokens_used: number; cost_usd: number | null }) =>
    ({ shadows, merge }) as unknown as StepShadowComparison;

  it('adds the shadows to the tokens and every known cost to the total', () => {
    // The step's 17 635 tokens already hold its merge pass (7 876).
    const run = { tokens_used: 17635, step_results: [step(0), step(17635, [1.396307])] };
    const spend = runSpend(run, [compared([shadow(39799, 0), shadow(58717, 0.157588)], { tokens_used: 7876, cost_usd: 1.41934 })]);
    expect(spend.tokens).toBe(17635 + 39799 + 58717);
    expect(spend.shadowTokens).toBe(39799 + 58717);
    expect(spend.cost).toBeCloseTo(1.396307 + 0.157588 + 1.41934, 6);
    expect(spend.partial).toBe(false);
  });

  it('sums the attempts of a step that retried', () => {
    const spend = runSpend({ tokens_used: 900, step_results: [step(900, [0.2, null, 0.3])] }, []);
    expect(spend.cost).toBeCloseTo(0.5, 6);
    expect(spend.partial).toBe(false);
  });

  it('gives a floor when an execution spent tokens without a cost', () => {
    const run = { tokens_used: 500, step_results: [step(500, [0.4])] };
    expect(runSpend(run, [compared([shadow(1200, null)])])).toMatchObject({ tokens: 1700, cost: 0.4, partial: true });
    expect(runSpend(run, [compared([shadow(0, 0)], { tokens_used: 300, cost_usd: null })]).partial).toBe(true);
  });

  it('has no cost when none was reported', () => {
    expect(runSpend({ tokens_used: 0, step_results: [step(0)] }, [])).toEqual({ tokens: 0, shadowTokens: 0, cost: null, partial: false });
    expect(runSpend({ tokens_used: 800, step_results: [step(800)] }, [])).toMatchObject({ cost: null, partial: true });
  });
});

describe('runTokens', () => {
  it('adds what the shadows spent to the steps of a run row', () => {
    expect(runTokens({ tokens_used: 900, shadow_tokens_used: 350 })).toBe(1250);
    expect(runTokens({ tokens_used: 0, shadow_tokens_used: 70 })).toBe(70);
  });
});

// KT-1946 — the comparison printed ids (`qp-…@8`, `custom-…@3`) for what an execution loaded.
describe('readableFieldValue', () => {
  const names = { quickPrompts: [{ id: 'qp-review', name: 'PR review' }], skills: [{ id: 'custom-rubric', name: 'pr-review-generic' }] };
  const ran = (prompt: string, skills: string[]) =>
    ({ shadow_id: null, identity: { agent: 'ClaudeCode', model: 'opus', prompt, skills } }) as unknown as ShadowExecution;

  it('names the Quick Prompt and the skills with their versions', () => {
    const execution = ran('qp-review@8', ['git-conventions', 'custom-rubric@9']);
    expect(readableFieldValue(execution, 'prompt', names, 'WRITTEN')).toBe('PR review v8');
    expect(readableFieldValue(execution, 'skills', names, 'WRITTEN')).toBe('git-conventions, pr-review-generic v9');
    // The stored value is untouched: it is what two executions are compared on.
    expect(fieldValue(execution, 'prompt')).toBe('qp-review@8');
  });

  it('says a prompt was written, keeps an id nothing names, and leaves the other fields alone', () => {
    const execution = ran('inline:3fa9', ['custom-gone@2']);
    expect(readableFieldValue(execution, 'prompt', names, 'WRITTEN')).toBe('WRITTEN');
    expect(readableFieldValue(execution, 'skills', {}, 'WRITTEN')).toBe('gone v2');
    expect(readableFieldValue(execution, 'agent', names, 'WRITTEN')).toBe('Claude Code');
    expect(readableFieldValue(ran('', []), 'prompt', names, 'WRITTEN')).toBe('');
  });
});

describe('the reasons of a merged result in the interface language (KT-2560)', () => {
  const t = (locale: keyof typeof dictionaries) => (key: string, ...args: (string | number)[]) => {
    let text = dictionaries[locale][key as keyof typeof dictionaries[typeof locale]] as string | undefined ?? key;
    args.forEach((arg, index) => { text = text.split(`{${index}}`).join(String(arg)); });
    return text;
  };

  it('words a code, its detail and its wait in each language', () => {
    expect(shadowReasonText('did_not_run', t('fr'))).toBe("n'a pas tourné dans ce run (hors de ses projets ou non échantillonnée)");
    expect(shadowReasonText('still_running: 120', t('es'))).toBe('aún en curso cuando la fusión dejó de esperar (120 s)');
    expect(shadowReasonText('failed: out of memory', t('en'))).toBe('failed: out of memory');
    expect(shadowReasonText('unproven', t('zh'))).toBe('仅凭某次执行的说法被标为已验证：已保留，但未验证');
  });

  it('shows a text that is not a code as it is', () => {
    expect(shadowReasonText('did not run in this run (outside its projects)', t('fr')))
      .toBe('did not run in this run (outside its projects)');
    expect(shadowReasonText('the agent wrote this', t('fr'))).toBe('the agent wrote this');
  });
});

describe('a cost LiteLLM did not return (KT-1937)', () => {
  const MISSING = 'the provider returned no cost for this model';
  const say = (locale: keyof typeof dictionaries, server: string | null, cost: number | null = null) => executionCost(
    cost, MISSING, false, key => String(dictionaries[locale][key as keyof typeof dictionaries.en]), server,
  );

  it('names where to set the price, in every language, for a LiteLLM model only', () => {
    for (const locale of ['fr', 'en', 'es', 'zh'] as const) {
      expect(say(locale, 'LiteLlm')).toContain('LiteLLM');
      expect(say(locale, 'Nvidia')).toBe(dictionaries[locale]['wf.cost.provider']);
      expect(say(locale, null)).toBe(dictionaries[locale]['wf.cost.provider']);
    }
    expect(say('en', 'LiteLlm', 0.5)).toBe('≥ $0.50 · unknown: set this model’s price in the LiteLLM administration');
  });
});
