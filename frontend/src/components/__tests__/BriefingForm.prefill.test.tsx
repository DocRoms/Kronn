// KT-1196 — the briefing form re-opens with the saved answers, and every
// project fact takes an optional note.

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { useEffect, useState } from 'react';
import { act, render, screen, fireEvent, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import type { BriefingDetectedDoc, BriefingFact, ProjectRule, SavedBriefing } from '../../types/generated';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import { BriefingForm } from '../BriefingForm';
import { BriefingProjectRules } from '../BriefingProjectRules';
import { cleanFactNotes, emptyProjectAnswers, projectUnanswered } from '../briefingProjectCards';
import { mergeSavedDocs } from '../briefingDocs';
import { projects as projectsApi } from '../../lib/api';

const mocked = (fn: unknown) => fn as ReturnType<typeof vi.fn>;

const ALL_FACTS: BriefingFact[] = [
  'tracker', 'tracker_key', 'forge', 'forge_repo', 'default_branch', 'commit_convention',
  'signoff', 'merge_strategy', 'review', 'release_cadence', 'environments', 'people',
];

const DETECTED: BriefingDetectedDoc[] = [
  { path: 'README.md', kind: 'readme', is_dir: false, last_commit: '2024-03-02' },
  { path: 'docs', kind: 'docs', is_dir: true, last_commit: null },
];

const SAVED: SavedBriefing = {
  purpose: 'News site\n\nTwo paragraphs',
  team: 'Four devs',
  maturity: 'Production',
  dependencies: '- Jira\n- Fastly',
  traps: 'Cache purge',
  additional: '',
  project: {
    ...emptyProjectAnswers(),
    tracker: 'jira',
    tracker_key: 'EW',
    forge: 'github',
    forge_repo: 'acme/front',
    review_policy: 'two_approvals',
    environments: [{ kind: 'production', url: 'https://www.example.com' }],
    people: [{ role: 'devops', name: 'Sam', contact: '#devops' }],
    notes: { review: '2 approbations, CODEOWNERS sur backend/', tracker_key: 'board EW only' },
  },
  existing_docs: {
    locations: [
      { path: 'README.md', kind: 'readme', state: 'reference', note: 'setup', source_of_truth: true, last_commit: '2024-03-02' },
    ],
  },
  project_rules: {
    rules: [
      { kind: 'rule', text: 'Every handler is tested', pattern: null },
      { kind: 'ban', text: 'No lodash', pattern: { kind: 'dependency', value: 'lodash' } },
    ],
  },
  td_to_tasks: true,
  cross_audit_agents: ['ClaudeCode', 'Codex'],
};

const wrap = () =>
  render(
    <I18nProvider>
      <BriefingForm
        projectId="p-prefill"
        onClose={() => {}}
        onSaved={() => {}}
        agent="ClaudeCode"
        tier="reasoning"
        review={false}
        toast={() => {}}
      />
    </I18nProvider>,
  );

const card = (key: string) => {
  const el = document.querySelector(`[data-card="${key}"]`);
  if (!el) throw new Error(`card ${key} missing`);
  return el as HTMLElement;
};
const note = (fact: BriefingFact) => {
  const el = document.querySelector(`input[data-note="${fact}"]`);
  if (!el) throw new Error(`note ${fact} missing`);
  return el as HTMLInputElement;
};
const checked = (key: string) =>
  within(card(key)).getAllByRole('radio').find(r => r.getAttribute('aria-checked') === 'true')?.textContent;
const submit = () => fireEvent.click(screen.getByRole('button', { name: /^(Save|Enregistrer|Guardar)$/i }));
const payload = () => mocked(projectsApi.saveBriefing).mock.calls[0][1];
/** Resolves in the microtask after the commit that draws `selector`, before any later task runs. */
const drawn = (selector: string) => new Promise<void>(resolve => {
  const observer = new MutationObserver(() => {
    if (document.querySelector(selector)) { observer.disconnect(); resolve(); }
  });
  observer.observe(document.body, { childList: true, subtree: true });
});

const ARCHITECTURE: BriefingDetectedDoc = { path: 'ARCHITECTURE.md', kind: 'markdown', is_dir: false, last_commit: '2024-05-01' };
const keep = (path: string) => screen.getByRole('checkbox', { name: `Garder ${path}` });
const addByHand = async (path: string) => {
  fireEvent.change(screen.getByRole('textbox', { name: 'Autre chemin de documentation' }), { target: { value: path } });
  fireEvent.click(screen.getByTestId('briefing-docs-add'));
  await waitFor(() => expect(document.querySelector(`[data-doc-path="${path}"]`)).not.toBeNull());
};

beforeEach(() => {
  vi.clearAllMocks();
  mocked(projectsApi.briefingDocs).mockResolvedValue(DETECTED);
});

describe('BriefingForm prefill (KT-1196)', () => {
  it('pre-fills every section from the saved briefing', async () => {
    mocked(projectsApi.savedBriefing).mockResolvedValueOnce(SAVED);
    wrap();
    await screen.findByTestId('briefing-prefilled');
    expect(projectsApi.savedBriefing).toHaveBeenCalledWith('p-prefill');

    const textareas = [...document.querySelectorAll('textarea')].map(t => t.value);
    expect(textareas).toEqual(['News site\n\nTwo paragraphs', 'Four devs', 'Production', '- Jira\n- Fastly', 'Cache purge', '']);

    expect(checked('tracker')).toBe('Jira');
    expect(checked('forge')).toBe('GitHub');
    expect(checked('review_policy')).toBe('Deux approbations');
    expect(screen.getByLabelText('Clé du projet')).toHaveValue('EW');
    expect(card('forge').querySelector('input:not([data-note])')).toHaveValue('acme/front');
    expect(card('environments').querySelector('input[type="url"]')).toHaveValue('https://www.example.com');
    expect(within(card('people')).getAllByRole('textbox').map(i => (i as HTMLInputElement).value))
      .toEqual(['Sam', '#devops', '']);
    expect(note('review')).toHaveValue('2 approbations, CODEOWNERS sur backend/');
    expect(note('tracker_key')).toHaveValue('board EW only');
    expect(note('forge')).toHaveValue('');

    const rules = within(screen.getByTestId('briefing-rules'));
    expect(rules.getByRole('textbox', { name: 'Ligne 1' })).toHaveValue('Every handler is tested');
    expect(within(rules.getByRole('radiogroup', { name: 'Ligne 1 : toujours ou jamais' }))
      .getByRole('radio', { name: 'Toujours' })).toHaveAttribute('aria-checked', 'true');
    expect(rules.getByRole('textbox', { name: 'Ligne 2' })).toHaveValue('No lodash');
    expect(rules.getByRole('combobox', { name: 'Motif vérifiable de la ligne 2' })).toHaveValue('dependency');
    expect(rules.getByRole('textbox', { name: 'Motif de la ligne 2' })).toHaveValue('lodash');

    expect(screen.getByTestId('briefing-td-to-tasks')).toBeChecked();
    expect(screen.getByTestId('briefing-cross-audit')).toBeChecked();
    expect(screen.getByTestId('briefing-cross-agent-ClaudeCode')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('briefing-cross-agent-Codex')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('briefing-cross-agent-Kiro')).toHaveAttribute('aria-checked', 'false');

    // The saved location keeps its answers; one detected since stays unchecked.
    const readme = await waitFor(() => {
      const el = document.querySelector('[data-doc-path="README.md"]');
      if (!el) throw new Error('README row missing');
      return el as HTMLElement;
    });
    expect(within(readme).getByRole('checkbox', { name: /README\.md$/ })).toBeChecked();
    expect(within(readme).getByRole('radio', { checked: true })).toHaveTextContent('Référence');
    expect(within(readme).getByDisplayValue('setup')).toBeInTheDocument();
    const docsRow = document.querySelector('[data-doc-path="docs"]') as HTMLElement;
    expect(within(docsRow).getAllByRole('checkbox')[0]).not.toBeChecked();
  });

  it('saving unchanged sends back exactly what was loaded', async () => {
    mocked(projectsApi.savedBriefing).mockResolvedValueOnce(SAVED);
    mocked(projectsApi.saveBriefing).mockResolvedValueOnce(true);
    wrap();
    await screen.findByTestId('briefing-prefilled');
    await waitFor(() => {
      const readme = document.querySelector('[data-doc-path="README.md"]') as HTMLElement | null;
      expect(readme).not.toBeNull();
      expect(within(readme as HTMLElement).getByRole('checkbox', { name: /README\.md$/ })).toBeChecked();
    });
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    const sent = payload();
    expect(sent.purpose).toBe(SAVED.purpose);
    expect(sent.team).toBe(SAVED.team);
    expect(sent.maturity).toBe(SAVED.maturity);
    expect(sent.dependencies).toBe(SAVED.dependencies);
    expect(sent.traps).toBe(SAVED.traps);
    expect(sent.additional).toBe('');
    expect(sent.project).toEqual(SAVED.project);
    expect(sent.existing_docs).toEqual({
      locations: [{ ...SAVED.existing_docs!.locations[0], last_commit: null }],
    });
    expect(sent.td_to_tasks).toBe(true);
    expect(sent.cross_audit_agents).toEqual(['ClaudeCode', 'Codex']);
    expect(sent.project_rules).toEqual(SAVED.project_rules);
  });

  // KT-2296 — the sections reported their rows from a passive effect, so a save
  // in the window between the draw and that effect sent none.
  it('a save sent as soon as the saved rows are drawn keeps their locations and rules', async () => {
    mocked(projectsApi.savedBriefing).mockResolvedValueOnce(SAVED);
    mocked(projectsApi.saveBriefing).mockResolvedValueOnce(true);
    const rows = drawn('[data-doc-path="docs"]');
    wrap();
    await rows;
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    expect(payload().existing_docs).toEqual({ locations: [{ ...SAVED.existing_docs!.locations[0], last_commit: null }] });
    expect(payload().project_rules).toEqual(SAVED.project_rules);
  });

  it('a save while the detection still runs keeps the saved locations', async () => {
    mocked(projectsApi.briefingDocs).mockReturnValue(new Promise(() => {}));
    mocked(projectsApi.savedBriefing).mockResolvedValueOnce(SAVED);
    mocked(projectsApi.saveBriefing).mockResolvedValueOnce(true);
    wrap();
    await screen.findByTestId('briefing-prefilled');
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    expect(payload().existing_docs).toEqual({ locations: [{ ...SAVED.existing_docs!.locations[0], last_commit: null }] });
  });

  // KT-2296 — the detection used to replace the rows shown: a path added by hand
  // while it ran was neither saved nor kept.
  it('a path added by hand while the detection runs is saved', async () => {
    mocked(projectsApi.briefingDocs).mockReturnValue(new Promise(() => {}));
    mocked(projectsApi.savedBriefing).mockResolvedValueOnce(SAVED);
    mocked(projectsApi.checkBriefingDoc).mockResolvedValueOnce(ARCHITECTURE);
    mocked(projectsApi.saveBriefing).mockResolvedValueOnce(true);
    wrap();
    await screen.findByTestId('briefing-prefilled');
    await addByHand('ARCHITECTURE.md');
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    expect(payload().existing_docs.locations.map((l: { path: string }) => l.path)).toEqual(['README.md', 'ARCHITECTURE.md']);
  });

  it('a path added by hand while the detection runs survives its answer', async () => {
    let answer: (docs: BriefingDetectedDoc[]) => void = () => {};
    mocked(projectsApi.briefingDocs).mockReturnValue(new Promise(resolve => { answer = resolve; }));
    mocked(projectsApi.savedBriefing).mockResolvedValueOnce(SAVED);
    mocked(projectsApi.checkBriefingDoc).mockResolvedValueOnce(ARCHITECTURE);
    mocked(projectsApi.saveBriefing).mockResolvedValueOnce(true);
    wrap();
    await screen.findByTestId('briefing-prefilled');
    await addByHand('ARCHITECTURE.md');
    await act(async () => { answer(DETECTED); });
    await waitFor(() => expect(document.querySelector('[data-doc-path="docs"]')).not.toBeNull());
    expect(keep('ARCHITECTURE.md')).toBeChecked();
    expect(keep('README.md')).toBeChecked();
    expect(keep('docs')).not.toBeChecked();
    expect(document.querySelector('[data-doc-path="README.md"]')).toHaveTextContent('2024-03-02');
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    expect(payload().existing_docs.locations.map((l: { path: string }) => l.path)).toEqual(['README.md', 'ARCHITECTURE.md']);
  });

  it('a path added by hand before the saved briefing answers survives it', async () => {
    let answer: (saved: SavedBriefing) => void = () => {};
    mocked(projectsApi.savedBriefing).mockReturnValueOnce(new Promise(resolve => { answer = resolve; }));
    mocked(projectsApi.checkBriefingDoc).mockResolvedValueOnce(ARCHITECTURE);
    wrap();
    await addByHand('ARCHITECTURE.md');
    await act(async () => { answer(SAVED); });
    await waitFor(() => expect(document.querySelector('[data-doc-path="docs"]')).not.toBeNull());
    expect([...document.querySelectorAll('[data-doc-path]')].map(row => row.getAttribute('data-doc-path')))
      .toEqual(['README.md', 'ARCHITECTURE.md', 'docs']);
    expect(keep('ARCHITECTURE.md')).toBeChecked();
  });

  it('a row unchecked while the detection runs stays unchecked when it answers', async () => {
    let answer: (docs: BriefingDetectedDoc[]) => void = () => {};
    mocked(projectsApi.briefingDocs).mockReturnValue(new Promise(resolve => { answer = resolve; }));
    mocked(projectsApi.savedBriefing).mockResolvedValueOnce(SAVED);
    wrap();
    await screen.findByTestId('briefing-prefilled');
    fireEvent.click(keep('README.md'));
    expect(keep('README.md')).not.toBeChecked();
    await act(async () => { answer(DETECTED); });
    await waitFor(() => expect(document.querySelector('[data-doc-path="docs"]')).not.toBeNull());
    expect(keep('README.md')).not.toBeChecked();
  });

  it("a saved path already added by hand keeps the reader's row when the saved briefing answers", async () => {
    let answer: (saved: SavedBriefing) => void = () => {};
    mocked(projectsApi.savedBriefing).mockReturnValueOnce(new Promise(resolve => { answer = resolve; }));
    mocked(projectsApi.checkBriefingDoc)
      .mockResolvedValueOnce(DETECTED[0])
      .mockResolvedValueOnce(ARCHITECTURE);
    wrap();
    await addByHand('README.md');
    fireEvent.change(screen.getByRole('textbox', { name: 'Note sur README.md' }), { target: { value: 'from the reader' } });
    await addByHand('ARCHITECTURE.md');
    fireEvent.click(keep('ARCHITECTURE.md'));
    await act(async () => {
      answer({
        ...SAVED,
        existing_docs: {
          locations: [
            SAVED.existing_docs!.locations[0],
            { path: 'ARCHITECTURE.md', kind: 'markdown', state: 'recent', note: 'saved note', source_of_truth: false, last_commit: null },
          ],
        },
      });
    });
    await waitFor(() => expect(document.querySelector('[data-doc-path="docs"]')).not.toBeNull());
    expect(screen.getByRole('textbox', { name: 'Note sur README.md' })).toHaveValue('from the reader');
    expect(keep('ARCHITECTURE.md')).not.toBeChecked();
  });

  it('without a saved briefing the form starts empty and keeps every detected location', async () => {
    wrap();
    await waitFor(() => expect(document.querySelector('[data-doc-path="docs"]')).not.toBeNull());
    expect(screen.queryByTestId('briefing-prefilled')).toBeNull();
    expect([...document.querySelectorAll('textarea')].every(t => t.value === '')).toBe(true);
    const docsRow = document.querySelector('[data-doc-path="docs"]') as HTMLElement;
    expect(within(docsRow).getAllByRole('checkbox')[0]).toBeChecked();
  });

  it('a click that only focuses a field does not stop the prefill', async () => {
    let resolve: (v: SavedBriefing) => void = () => {};
    mocked(projectsApi.savedBriefing).mockReturnValueOnce(new Promise<SavedBriefing>(r => { resolve = r; }));
    wrap();
    const purpose = document.querySelector('textarea') as HTMLTextAreaElement;
    fireEvent.click(purpose);
    fireEvent.focus(purpose);
    resolve(SAVED);
    await screen.findByTestId('briefing-prefilled');
    expect(purpose.value).toBe(SAVED.purpose);
    expect(screen.queryByTestId('briefing-late-prefill')).toBeNull();
  });

  it('after a real change, keeps the typed text, fills only the empty sections and offers the rest', async () => {
    let resolve: (v: SavedBriefing) => void = () => {};
    mocked(projectsApi.savedBriefing).mockReturnValueOnce(new Promise<SavedBriefing>(r => { resolve = r; }));
    mocked(projectsApi.saveBriefing).mockResolvedValue(true);
    wrap();
    const purpose = document.querySelector('textarea') as HTMLTextAreaElement;
    fireEvent.change(purpose, { target: { value: 'Typed first' } });
    resolve(SAVED);
    const notice = await screen.findByTestId('briefing-late-prefill');
    expect(purpose.value).toBe('Typed first');
    expect(screen.queryByTestId('briefing-prefilled')).toBeNull();
    // The saved location reaches the form through the docs section's effect:
    // wait for its row to be checked and the effect to land before saving.
    await waitFor(() => {
      const readme = document.querySelector('[data-doc-path="README.md"]') as HTMLElement | null;
      expect(readme).not.toBeNull();
      expect(within(readme as HTMLElement).getAllByRole('checkbox')[0]).toBeChecked();
    });
    await act(async () => {});

    // Saving now loses nothing the user did not change.
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    const sent = payload();
    expect(sent.purpose).toBe('Typed first');
    expect(sent.team).toBe(SAVED.team);
    expect(sent.traps).toBe(SAVED.traps);
    expect(sent.project).toEqual(SAVED.project);
    expect(sent.existing_docs.locations.map((l: { path: string }) => l.path)).toEqual(['README.md']);
    expect(sent.td_to_tasks).toBe(true);
    expect(sent.cross_audit_agents).toEqual(['ClaudeCode', 'Codex']);
    expect(sent.project_rules).toEqual(SAVED.project_rules);

    // « Charger le briefing enregistré » replaces the typed text too.
    fireEvent.click(within(notice).getByRole('button', { name: 'Charger le briefing enregistré' }));
    expect(purpose.value).toBe(SAVED.purpose);
    expect(screen.queryByTestId('briefing-late-prefill')).toBeNull();
    expect(screen.getByTestId('briefing-prefilled')).toBeInTheDocument();
  });

  it('after a real change to the project cards, the saved facts do not replace them', async () => {
    let resolve: (v: SavedBriefing) => void = () => {};
    mocked(projectsApi.savedBriefing).mockReturnValueOnce(new Promise<SavedBriefing>(r => { resolve = r; }));
    wrap();
    fireEvent.click(within(card('tracker')).getByRole('radio', { name: 'Linear' }));
    resolve(SAVED);
    await screen.findByTestId('briefing-late-prefill');
    expect(checked('tracker')).toBe('Linear');
    expect(document.querySelectorAll('textarea')[1]).toHaveValue(SAVED.team);
  });

  it('after a typed rule, the saved rules do not replace it until the whole briefing is loaded', async () => {
    let resolve: (v: SavedBriefing) => void = () => {};
    mocked(projectsApi.savedBriefing).mockReturnValueOnce(new Promise<SavedBriefing>(r => { resolve = r; }));
    mocked(projectsApi.saveBriefing).mockResolvedValue(true);
    wrap();
    fireEvent.click(screen.getByTestId('briefing-rules-add'));
    const rules = () => within(screen.getByTestId('briefing-rules'));
    fireEvent.change(rules().getByRole('textbox', { name: 'Ligne 1' }), { target: { value: 'Typed ban' } });
    resolve(SAVED);
    const notice = await screen.findByTestId('briefing-late-prefill');
    expect(rules().getByRole('textbox', { name: 'Ligne 1' })).toHaveValue('Typed ban');
    expect(rules().queryByRole('textbox', { name: 'Ligne 2' })).toBeNull();
    // An empty question is still filled from the saved briefing.
    expect(document.querySelectorAll('textarea')[1]).toHaveValue(SAVED.team);

    fireEvent.click(within(notice).getByRole('button', { name: 'Charger le briefing enregistré' }));
    expect(rules().getByRole('textbox', { name: 'Ligne 1' })).toHaveValue('Every handler is tested');
    expect(rules().getByRole('textbox', { name: 'Ligne 2' })).toHaveValue('No lodash');
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    expect(payload().project_rules).toEqual(SAVED.project_rules);
  });

  it('every project fact takes an optional note, sent trimmed with the answers', async () => {
    mocked(projectsApi.saveBriefing).mockResolvedValueOnce(true);
    wrap();
    const textareas = document.querySelectorAll('textarea');
    ['P', 'T', 'M', 'D', 'X'].forEach((v, i) => fireEvent.change(textareas[i], { target: { value: v } }));
    // The key and repository notes show with their field.
    expect(document.querySelector('input[data-note="tracker_key"]')).toBeNull();
    fireEvent.click(within(card('tracker')).getByRole('radio', { name: 'Jira' }));
    fireEvent.click(within(card('forge')).getByRole('radio', { name: 'GitHub' }));
    for (const fact of ALL_FACTS) {
      expect(note(fact)).toHaveAttribute('maxLength', '300');
      expect(note(fact).getAttribute('aria-label')).toMatch(/^Note \(facultatif\) — /);
      fireEvent.change(note(fact), { target: { value: `  how ${fact}  ` } });
    }
    submit();
    await waitFor(() => expect(projectsApi.saveBriefing).toHaveBeenCalledTimes(1));
    expect(payload().project.notes).toEqual(Object.fromEntries(ALL_FACTS.map(f => [f, `how ${f}`])));
  });
});

describe('briefing prefill helpers (KT-1196)', () => {
  it('cleanFactNotes drops empty notes and notes on a field the answers no longer carry', () => {
    const project = {
      ...emptyProjectAnswers(),
      tracker: 'github_issues' as const,
      notes: { tracker_key: 'stale', forge_repo: 'stale', review: '  ok  ', people: '   ' },
    };
    expect(cleanFactNotes(project)).toEqual({ review: 'ok' });
    expect(cleanFactNotes(emptyProjectAnswers())).toBeUndefined();
  });

  it('projectUnanswered is true only while no card and no note is filled', () => {
    expect(projectUnanswered(emptyProjectAnswers())).toBe(true);
    expect(projectUnanswered({ ...emptyProjectAnswers(), notes: { review: '  ' } })).toBe(true);
    expect(projectUnanswered({ ...emptyProjectAnswers(), notes: { review: 'x' } })).toBe(false);
    expect(projectUnanswered({ ...emptyProjectAnswers(), merge_strategy: 'squash' })).toBe(false);
  });

  it('mergeSavedDocs keeps the saved order and answers, and offers new locations unchecked', () => {
    const rows = mergeSavedDocs(DETECTED, [
      { path: 'docs', kind: 'docs', state: 'old', note: 'n', source_of_truth: false, last_commit: null },
      { path: 'gone.md', kind: 'markdown', state: 'partial', note: '', source_of_truth: false, last_commit: '2020-01-01' },
    ]);
    expect(rows.map(r => [r.path, r.included, r.state])).toEqual([
      ['docs', true, 'old'], ['gone.md', true, 'partial'], ['README.md', false, 'unknown'],
    ]);
    expect(rows[0].is_dir).toBe(true);
    expect(rows[1].last_commit).toBe('2020-01-01');
    expect(mergeSavedDocs(DETECTED, null).every(r => r.included)).toBe(true);
  });
});

// KT-2296 — in the form, the docs section's report re-renders it synchronously,
// which also flushes the rules' pending passive effect; alone, the editor shows
// whether it reports its rows in the commit that draws them.
describe('BriefingProjectRules report (KT-2296)', () => {
  it('reports the rules it is given in the commit that draws them', async () => {
    const onChange = vi.fn();
    const rules = SAVED.project_rules!.rules;
    const Host = () => {
      const [initial, setInitial] = useState<ProjectRule[] | null>(null);
      useEffect(() => { void Promise.resolve(rules).then(setInitial); }, []);
      return initial && <BriefingProjectRules initial={initial} onChange={onChange} />;
    };
    const rows = drawn('[data-rule-kind="rule"]');
    render(<I18nProvider><Host /></I18nProvider>);
    await rows;
    expect(onChange).toHaveBeenLastCalledWith(rules);
  });
});
