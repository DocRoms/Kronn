// KT-1990 — what the run view offers per execution, and what the three delete
// confirmations (a run, every run, a workflow) say about the library Artifacts
// made from those runs, apart from the run's own working files, in every locale.
import { describe, expect, it } from 'vitest';
import en from '../i18n/locales/en';
import es from '../i18n/locales/es';
import fr from '../i18n/locales/fr';
import zh from '../i18n/locales/zh';
import { pluralForm } from '../i18n/plural';
import type { UILocale } from '../i18n';
import type { ShadowExecution, StepShadowComparison } from '../../types/generated';
import {
  artifactRowLabel, deleteAllRunsConfirmation, deleteRunConfirmation, htmlStateKey, offersMosaic,
  renderedExecutions, workflowDeleteImpact,
} from '../stepArtifacts';

const LOCALES = { en, es, fr, zh } as const;

/** A translator over one real locale dictionary, as the UI formats it. */
const translator = (dict: Record<string, string>) => (key: string, ...args: (string | number)[]) => {
  const template = dict[key];
  if (template === undefined) throw new Error(`missing ${key}`);
  return args.reduce<string>((text, arg, i) => text.replaceAll(`{${i}}`, String(arg)), template);
};

/** The plural reader of one locale: `<key>.one` / `<key>.other` with the count as `{0}`. */
const pluralTranslator = (locale: string, t: ReturnType<typeof translator>) =>
  (key: string, count: number, ...args: (string | number)[]) => t(`${key}.${pluralForm(locale as UILocale, count)}`, count, ...args);

const exec = (shadowId: string | null, extra: Partial<ShadowExecution> = {}): ShadowExecution => ({
  ...(shadowId !== null && { shadow_id: shadowId }),
  label: shadowId ?? '', status: 'success', identity: { agent: 'Ollama', prompt: 'inline:abc', skills: [] },
  output: 'x', html: 'complete', ...extra,
});

describe('step execution Artifacts', () => {
  it('tells every HTML state apart', () => {
    expect(htmlStateKey('complete')).toBeNull();
    expect(htmlStateKey('none')).toBe('wf.shadow.artifact.none');
    expect(htmlStateKey('cut_unclosed_fence')).toBe('wf.shadow.artifact.cutUnclosedFence');
    expect(htmlStateKey('cut_no_closing_tag')).toBe('wf.shadow.artifact.cutNoClosingTag');
    expect(htmlStateKey('cut_output')).toBe('wf.shadow.artifact.cutOutput');
    for (const dict of Object.values(LOCALES)) {
      for (const state of ['none', 'cut_unclosed_fence', 'cut_no_closing_tag', 'cut_output'] as const) {
        expect(dict[htmlStateKey(state)!]).toBeTruthy();
      }
    }
  });

  it('lists the renders of a step in mosaic order, and needs two', () => {
    const step: StepShadowComparison = {
      step_name: 'jeu', result_index: 0, main: exec(null),
      shadows: [exec('a', { html: 'none' }), exec('b'), exec('c', { html: 'cut_output', artifact_id: 'p-c' })],
    };
    expect(renderedExecutions(step).map(e => e.shadow_id ?? 'main')).toEqual(['main', 'b', 'c']);
    expect(offersMosaic(step)).toBe(true);
    expect(offersMosaic({ ...step, shadows: [exec('a', { html: 'none' })] })).toBe(false);
  });

  it('labels a library row by execution and model', () => {
    const main = { page_id: 'p', run_id: 'r', result_index: 0, step_name: 'jeu', shadow_id: '', label: 'main', created_at: '' };
    const link = { ...main, shadow_id: 'qwen', label: 'Qwen local', model: 'qwen3:30b' };
    // KT-2289 — a shadow's row is named by the model that answered; the label is a note.
    expect(artifactRowLabel(link, 'main')).toBe('qwen3:30b (Qwen local)');
    expect(artifactRowLabel(main, 'principale')).toBe('principale');
    expect(artifactRowLabel({ ...link, shadow_id: '', label: 'main' }, 'principale')).toBe('principale · qwen3:30b');
    expect(artifactRowLabel({ ...link, label: '' }, 'main')).toBe('qwen3:30b (qwen)');
    // A label naming another model gives way to the id.
    expect(artifactRowLabel({ ...link, label: 'Qwen 3.8 27B' }, 'main')).toBe('qwen3:30b (qwen)');
  });
});

describe.each(Object.entries(LOCALES))('delete confirmations (%s)', (locale, dict) => {
  const t = translator(dict as Record<string, string>);
  const tp = pluralTranslator(locale, t);

  it('deleting a run states how many library Artifacts go, apart from its working files', () => {
    const three = deleteRunConfirmation(t, tp, 3);
    expect(three).toContain(t('wf.deleteRunConfirm'));
    expect(three).toContain(tp('wf.deleteRunArtifacts', 3));
    expect(three).toContain('3');
    expect(deleteRunConfirmation(t, tp, null)).toContain(t('wf.deleteRunArtifactsUnknown'));
  });

  it('adds no sentence about Artifacts when there are none', () => {
    // The reworded first sentence is enough: most deletes take no Artifact.
    expect(deleteRunConfirmation(t, tp, 0)).toBe(t('wf.deleteRunConfirm'));
    expect(deleteAllRunsConfirmation(t, tp, 12, 0)).toBe(tp('wf.deleteAllRunsConfirm', 12));
    expect(workflowDeleteImpact(t, tp, 5, 0)).toBe(tp('wf.deleteImpact', 5));
    expect(dict).not.toHaveProperty('wf.deleteRunArtifactsNone');
    expect(dict).not.toHaveProperty('wf.deleteRunsArtifactsNone');
  });

  it('deleting every run of a workflow states the runs and the Artifacts', () => {
    const text = deleteAllRunsConfirmation(t, tp, 12, 4);
    expect(text).toContain(tp('wf.deleteAllRunsConfirm', 12));
    expect(text).toContain(tp('wf.deleteRunsArtifacts', 4));
  });

  it('deleting a workflow states the runs and the Artifacts made from them in one short sentence', () => {
    expect(workflowDeleteImpact(t, tp, 0, 0)).toBe(t('automation.deleteImpactNone'));
    const text = workflowDeleteImpact(t, tp, 5, 3);
    expect(text).toBe(t('wf.deleteImpactArtifacts', tp('wf.deleteImpactArtifacts.n0', 5), tp('wf.deleteImpactArtifacts.n1', 3)));
    expect(text).toContain('5');
    expect(text).toContain('3');
    expect(text).toMatch(/Artifact/);
    expect(workflowDeleteImpact(t, tp, 5, null)).toBe(tp('wf.deleteImpactArtifactsUnknown', 5));
  });

  it('keeps the workflow impact short: the line of a workflow card does not wrap', () => {
    // ConfirmDeleteButton shows the impact on one nowrap line beside the card's controls.
    const base = tp('wf.deleteImpact', 5).length;
    expect(workflowDeleteImpact(t, tp, 5, 3).length - base).toBeLessThanOrEqual(40);
    expect(workflowDeleteImpact(t, tp, 5, null).length - base).toBeLessThanOrEqual(55);
  });

  it('ends the Artifact sentences of the all-runs dialog with a period, as a run delete does', () => {
    for (const key of ['wf.deleteRunArtifacts.one', 'wf.deleteRunArtifacts.other', 'wf.deleteRunArtifactsUnknown', 'wf.deleteRunsArtifacts.one', 'wf.deleteRunsArtifacts.other', 'wf.deleteRunsArtifactsUnknown']) {
      expect(dict[key as keyof typeof dict]).toMatch(/[.。]$/);
    }
  });

  it('never calls a run working file an Artifact of the library', () => {
    // The run's own words say working files; the Artifact sentences name the library.
    for (const key of ['wf.deleteRunConfirm', 'wf.deleteAllRunsConfirm.one', 'wf.deleteAllRunsConfirm.other']) {
      expect(dict[key as keyof typeof dict]).not.toMatch(/artifact/i);
    }
    for (const key of ['wf.deleteRunArtifacts.one', 'wf.deleteRunArtifacts.other', 'wf.deleteRunsArtifacts.one', 'wf.deleteRunsArtifacts.other']) {
      expect(dict[key as keyof typeof dict]).toMatch(/Artifact/);
    }
  });
});
