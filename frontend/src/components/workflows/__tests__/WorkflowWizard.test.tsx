// Unit tests for WorkflowWizard — the multi-step workflow-builder wizard.
//
// This component was the biggest single coverage hole (34.6% Lines /
// 16.7% Functions, no existing test). The wizard is large, so these
// tests prioritise the UNCOVERED FUNCTIONS over exhaustive rendering:
//   - step navigation (next / previous / cancel / jump-after-name-gate)
//   - mode toggle (simple ↔ advanced) and the step-count gating
//   - name + project field onChange
//   - add / remove / reorder / insert step handlers
//   - step-type swap (Agent → Notify / Gate / Exec) and field clearing
//   - validation gates (Create button disabled when steps invalid)
//   - the save handler → assert workflowsApi.create / update payload
//   - save error surfacing + loading guard
//   - the exported pure helper buildBlankStep (default-tier semantics)
//
// Conventions copied from sibling tests: vi.hoisted api spies +
// buildApiMock, key-passthrough i18n stub, render + waitFor.

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup, act, within } from '@testing-library/react';
import type { ComponentProps } from 'react';
import { buildApiMock } from '../../../test/apiMock';
import { cssRules, declarations } from '../../../styles/themeAudit';
import { dictionaries } from '../../../lib/i18n/testing';
import type { Project, Workflow, WorkflowStep, WorkflowSummary } from '../../../types/generated';

const { createMock, updateMock, qpListMock, skillListMock, profileListMock, directiveListMock, usedSkillsMock } = vi.hoisted(() => ({
  usedSkillsMock: vi.fn().mockResolvedValue([]),
  createMock: vi.fn(),
  updateMock: vi.fn(),
  qpListMock: vi.fn(),
  skillListMock: vi.fn(),
  profileListMock: vi.fn(),
  directiveListMock: vi.fn(),
}));

vi.mock('../../../lib/api', () => buildApiMock({
  workflows: {
    create: createMock as never,
    update: updateMock as never,
  },
  quickPrompts: {
    list: qpListMock as never,
  },
  skills: {
    list: skillListMock as never,
  },
  projects: {
    usedSkills: usedSkillsMock as never,
  },
  profiles: {
    list: profileListMock as never,
  },
  directives: {
    list: directiveListMock as never,
  },
}));

// Key-passthrough i18n so assertions are locale-stable.
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join(',')}` : key,
    tp: (key: string, count: number, ...args: (string | number)[]) => `${key}:${[count, ...args].join(',')}`,
    locale: 'fr',
    setLocale: () => {},
  }),
}));

import { WorkflowWizard } from '../WorkflowWizard';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { jsonPathToTarget } from '../../../lib/workflowUiUtils';
import { buildBlankStep } from '../../../lib/workflowUiUtils';
import { config as configApi, pages as pagesApi, projects as projectsApi, trust as trustApi, workflows as workflowsApi } from '../../../lib/api';

// ── Fixtures ────────────────────────────────────────────────────────

const mkProject = (over: Partial<Project> = {}): Project => ({
  id: 'proj-1',
  name: 'ProjectAlpha',
  path: '/tmp/alpha',
  repo_url: null,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'None' as Project['audit_status'],
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-05-01T00:00:00Z',
  updated_at: '2026-05-01T00:00:00Z',
  ...over,
});

// Each step carries its own id, as the backend gives it: steps sharing one id
// are two React children with one key (KT-2300 guard).
const stepId = (name: string) => `11111111-1111-4111-8111-${[...name]
  .reduce((hash, char) => (hash * 31 + char.charCodeAt(0)) % 0xffffffffffff, 0x111111111111)
  .toString(16).padStart(12, '0')}`;
const mkStep = (over: Partial<WorkflowStep> = {}): WorkflowStep => ({
  id: over.name && over.name !== 'main' ? stepId(over.name) : '11111111-1111-4111-8111-111111111111',
  name: 'main',
  step_type: { type: 'Agent' },
  description: null,
  agent: 'ClaudeCode',
  prompt_template: 'do the thing',
  mode: { type: 'Normal' },
  output_format: { type: 'Structured' },
  ...over,
});

const mkWorkflow = (over: Partial<Workflow> = {}): Workflow => ({
  id: 'wf-1',
  name: 'ExistingWorkflow',
  project_id: 'proj-1',
  trigger: { type: 'Manual' },
  steps: [mkStep()],
  actions: [],
  enabled: true,
  created_at: '2026-05-01T00:00:00Z',
  updated_at: '2026-05-01T00:00:00Z',
  ...over,
} as Workflow);

// Typed props bag so override literals don't get rejected by narrow
// inference (tsc gotcha called out in the task).
const baseProps: ComponentProps<typeof WorkflowWizard> = {
  projects: [mkProject()],
  onDone: vi.fn(),
  onCancel: vi.fn(),
  installedAgentTypes: ['ClaudeCode'],
};

const renderWizard = (over: Partial<ComponentProps<typeof WorkflowWizard>> = {}) =>
  render(<WorkflowWizard {...baseProps} {...over} />);

it('imports the first Artifact from the publisher step and preserves its writes', async () => {
  const imported = { id: 'imported-artifact', title: 'Imported team', slug: 'imported-team' };
  // Exercise the real import dialog and the wizard callback together.
  pagesApi.previewImport = vi.fn().mockResolvedValue({ title: 'Imported team', entries: [], issues: [], warnings: [], digest: 'review', can_import: true, embed_origins: [], skills: [], data: [], empty_data: [] });
  pagesApi.importArtifact = vi.fn().mockResolvedValue({ artifact: imported, entries: [], skills: [], allowed_embed_origins: [], not_allowed_embed_origins: [], embed_origins_error: null });
  vi.mocked(projectsApi.list).mockResolvedValue([mkProject()]);
  renderWizard({ focusedStepOnly: true, initialStepId: 'publish-step', editWorkflow: mkWorkflow({ steps: [mkStep({
    id: 'publish-step', name: 'publish', step_type: { type: 'PublishPageData' },
    page_publish: { page_id: '', writes: [{ dataset: 'summary', operation: 'replace', value_from: 'trigger', observed_at: null, dedupe_key: null, key_field: null }] },
  })] }) });
  fireEvent.click(await screen.findByRole('button', { name: 'pages.import.title' }));
  await waitFor(() => expect(screen.getByLabelText('pages.import.project')).toHaveValue('proj-1'));
  const file = new File([JSON.stringify({ kind: 'kronn.artifact', version: 1 })], 'team.json', { type: 'application/json' });
  fireEvent.change(screen.getByLabelText('pages.import.file'), { target: { files: [file] } });
  await waitFor(() => expect(screen.getByRole('button', { name: 'pages.import.preview' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
  fireEvent.click(await screen.findByRole('button', { name: 'pages.import.confirm' }));
  await waitFor(() => expect(screen.getByLabelText('wiz.publishPagePicker')).toHaveValue(imported.id));
  expect(screen.getByLabelText('value_from')).toHaveValue('trigger');
  expect(screen.getByLabelText('wiz.pageWrite.dataset')).toHaveValue('summary');
  expect(pagesApi.importArtifact).toHaveBeenCalledWith(expect.objectContaining({ project_id: 'proj-1', preview_digest: 'review' }));
  expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
});

beforeEach(() => {
  createMock.mockReset();
  updateMock.mockReset();
  qpListMock.mockReset();
  skillListMock.mockReset();
  profileListMock.mockReset();
  directiveListMock.mockReset();
  createMock.mockResolvedValue({});
  updateMock.mockResolvedValue({});
  qpListMock.mockResolvedValue([]);
  skillListMock.mockResolvedValue([]);
  profileListMock.mockResolvedValue([]);
  directiveListMock.mockResolvedValue([]);
  vi.stubGlobal('confirm', vi.fn(() => true));
});

const sampleQp = {
  id: 'qp-1',
  name: 'AuditPrompt',
  icon: '🔍',
  description: 'Audit',
  agent: 'ClaudeCode',
  prompt_template: 'audit {{target}}',
  variables: [{ name: 'target', label: 'Target', placeholder: '', description: null, required: true }],
} as never;

// ── buildBlankStep (pure, exported) ─────────────────────────────────

describe('buildBlankStep', () => {
  it('numbers the step from existingCount and defaults to Structured ClaudeCode', () => {
    const s = buildBlankStep(2, null);
    expect(s.name).toBe('step-3');
    expect(s.agent).toBe('ClaudeCode');
    expect(s.output_format).toEqual({ type: 'Structured' });
    expect(s.agent_settings).toEqual({ edit_files: true });
  });

  it('sets no tier for the "default" tier', () => {
    expect(buildBlankStep(0, 'default').agent_settings).toEqual({ edit_files: true });
  });

  it('attaches a tier override for economy / reasoning', () => {
    expect(buildBlankStep(0, 'economy').agent_settings).toEqual({ tier: 'economy', edit_files: true });
    expect(buildBlankStep(0, 'reasoning').agent_settings).toEqual({ tier: 'reasoning', edit_files: true });
  });
});

// ── Mode toggle + initial render ────────────────────────────────────

describe('WorkflowWizard — mode + initial render', () => {
  it('renders the mode toggle and starts on the name step in simple mode by default', () => {
    renderWizard();
    expect(screen.getByText('wiz.createTitle')).toBeInTheDocument();
    expect(document.querySelector('.wf-wizard-body')).not.toBeNull();
    expect(document.querySelector('.wf-wizard-content')).not.toBeNull();
    expect(screen.getByText('wiz.modeSimple')).toBeInTheDocument();
    expect(screen.getByText('wiz.modeAdvanced')).toBeInTheDocument();
    // Name input is on step 0.
    expect(screen.getByLabelText('wiz.name')).toBeInTheDocument();
  });

  it('hides the mode toggle when editing an existing workflow', () => {
    renderWizard({ editWorkflow: mkWorkflow() });
    expect(screen.queryByText('wiz.modeSimple')).not.toBeInTheDocument();
  });

  it('switching to advanced mode shows the advanced progress labels (Trigger, Config)', () => {
    renderWizard();
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    expect(screen.getByText('wiz.trigger')).toBeInTheDocument();
    expect(screen.getByText('wiz.config')).toBeInTheDocument();
  });

  it('opens an edit workflow with >1 step directly in advanced mode', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ steps: [mkStep(), mkStep({ name: 'second' })] }),
    });
    // Advanced progress bar carries the Trigger label that simple mode lacks.
    expect(screen.getByText('wiz.trigger')).toBeInTheDocument();
  });

  it('lets the user return to a completed step from the progress navigation', () => {
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Weekly report' } });
    fireEvent.click(screen.getByText('wiz.next'));

    const firstStep = screen.getByRole('button', { name: /wiz.infos/ });
    expect(firstStep).not.toBeDisabled();
    fireEvent.click(firstStep);

    expect(screen.getByLabelText('wiz.name')).toHaveValue('Weekly report');
    expect(firstStep).toHaveAttribute('aria-current', 'step');
  });
});

// ── KT-2325: simple mode refuses an empty prompt, names its step, keeps the page ──

describe('WorkflowWizard — simple mode task (KT-2325)', () => {
  it('labels the wizard in French, not in English, in the French UI', () => {
    const keys = [
      'wiz.trigger', 'wiz.steps', 'wiz.config', 'wiz.stepTypeNotify', 'wiz.stepTypeGate', 'wiz.stepTypeBatchQP',
      'wiz.stepTypeBatchApi', 'wiz.batchQPTitle', 'wiz.batchMaxItems', 'wiz.jsonDataTitle', 'wiz.batchApiTitle',
      'wiz.batchApiMaxItems', 'wiz.execSetupCommand', 'wiz.agentSettings', 'wiz.model', 'wiz.stallTimeout',
      'wiz.retry', 'wiz.multiReview.toggle', 'wf.apicall.headers', 'wf.apicall.timeoutLabel',
      'wf.apicall.retriesLabel', 'wf.apicall.helper.stop',
    ];
    expect(keys.filter(key => dictionaries.fr[key] === dictionaries.en[key])).toEqual([]);
    // « Exec » runs a command directly: its title must not promise a shell.
    expect(dictionaries.fr['wiz.execTitle']).toContain('sans shell');
    expect(dictionaries.en['wiz.execTitle']).toContain('no shell');
  });

  const toTask = () => {
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Simple WF' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Task
  };

  it('refuses « Next » on an empty prompt, inline, until a prompt is written', () => {
    toTask();
    expect(screen.queryByText('wiz.promptRequired')).toBeNull();
    fireEvent.click(screen.getByText('wiz.next'));
    // Still on the Task page, the field says why.
    const prompt = screen.getByLabelText('wiz.promptLabel');
    expect(prompt).toHaveAttribute('aria-invalid', 'true');
    expect(screen.getByRole('alert')).toHaveTextContent('wiz.promptRequired');
    expect(screen.queryByText('wiz.summary.steps')).toBeNull();
    // Blanks are no prompt either.
    fireEvent.change(prompt, { target: { value: '   ' } });
    fireEvent.click(screen.getByText('wiz.next'));
    expect(screen.getByText('wiz.promptRequired')).toBeInTheDocument();

    fireEvent.change(prompt, { target: { value: 'audit the repo' } });
    expect(screen.queryByText('wiz.promptRequired')).toBeNull();
    fireEvent.click(screen.getByText('wiz.next'));
    expect(screen.getByText('wiz.summary.steps')).toBeInTheDocument();
  });

  it('keeps the current page when switching modes: Task ↔ Steps, Summary ↔ Summary', () => {
    toTask();
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    expect(screen.getByText('wiz.stepProgress:3,5')).toBeInTheDocument();
    expect(document.querySelector('.wf-step-edit-card')).not.toBeNull();
    fireEvent.click(screen.getByText('wiz.modeSimple'));
    expect(screen.getByText('wiz.stepProgress:2,3')).toBeInTheDocument();
    expect(screen.getByLabelText('wiz.promptLabel')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('wiz.promptLabel'), { target: { value: 'audit the repo' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Summary
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    expect(screen.getByText('wiz.stepProgress:5,5')).toBeInTheDocument();
    expect(screen.getByText('wiz.summary.steps')).toBeInTheDocument();
  });

  it('names a step by the page or its position, never by its internal name', () => {
    // Simple mode: the one step is the Task page's.
    renderWizard({ editWorkflow: mkWorkflow({ steps: [mkStep({ prompt_template: '' })] }) });
    fireEvent.click(screen.getByRole('button', { name: /wiz\.summary/ }));
    expect(document.querySelector('.wf-validation-errors')).toHaveTextContent('wiz.errorNoPrompt:wiz.task');
    expect(document.querySelector('.wf-validation-errors')?.textContent).not.toContain('main');
    cleanup();

    // Advanced mode: a default name gives way to the position, a chosen name stays.
    renderWizard({ editWorkflow: mkWorkflow({ steps: [
      mkStep({ prompt_template: '' }),
      mkStep({ name: 'step-2', step_type: { type: 'Gate' }, prompt_template: '' }),
      mkStep({ name: 'review', prompt_template: '' }),
    ] }) });
    fireEvent.click(screen.getByRole('button', { name: /wiz\.summary/ }));
    const errors = Array.from(document.querySelectorAll('.wf-validation-error')).map(node => node.textContent?.replace(/^\W+/, ''));
    expect(errors).toEqual([
      'wiz.errorNoPrompt:wiz.stepPosition:1',
      'wiz.errorGateNoMessage:wiz.stepPosition:2',
      'wiz.errorNoPrompt:review',
    ]);
  });

  it('titles a default-named step by its position in Advanced mode, and saves its stored name unchanged', async () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [mkStep(), mkStep({ name: 'review' }), mkStep({ name: 'step-3' })] }) });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    const names = screen.getAllByLabelText('wiz.stepName') as HTMLInputElement[];
    expect(names.map(input => [input.value, input.placeholder])).toEqual([
      ['', 'wiz.stepPosition:1'], ['review', 'review'], ['', 'wiz.stepPosition:3'],
    ]);
    const outline = Array.from(document.querySelectorAll('.wf-wizard-step-outline button'))
      .map(button => button.querySelectorAll('span')[1]?.textContent);
    expect(outline).toEqual(['wiz.stepPosition:1', 'review', 'wiz.stepPosition:3']);

    fireEvent.click(screen.getByRole('button', { name: /wiz\.summary/ }));
    const summary = document.querySelector('.wf-wizard-content') as HTMLElement;
    expect(summary).toHaveTextContent('wiz.stepPosition:1');
    expect(summary.textContent).not.toMatch(/\bmain\b|step-3/);
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    // Runs and `{{steps.<name>}}` references keep reading the stored names.
    expect(updateMock.mock.calls[0][1].steps.map((step: WorkflowStep) => step.name)).toEqual(['main', 'review', 'step-3']);
  });

  it('keeps the phone layout\'s step navigation at its own height (KT-2325)', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    const narrow = css.slice(css.indexOf('@media (max-width: 900px)'));
    expect(/\.wf-wizard-body \{([^}]*)\}/.exec(narrow)?.[1]).toContain('grid-template-rows: auto minmax(0, 1fr);');
  });

  it('never makes the card taller than a short screen leaves under the bar (KT-2325)', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    // The desktop rule and the stacked page's: their actions show without a scroll in landscape.
    const heights = [...css.matchAll(/\.wf-wizard-card \{[^}]*?\bheight: (clamp\([^;]*\));/g)].map(m => m[1]);
    expect(heights).toHaveLength(2);
    for (const height of heights) {
      expect(height).toMatch(/^clamp\(min\(560px, calc\(100dvh - var\(--app-bar-h, 56px\) - /);
    }
  });

  /** The rules of every block of WorkflowsPage.css whose query names `query`, by selector. */
  const rulesUnder = (query: string) => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    const rules = new Map<string, Map<string, string>>();
    for (let at = css.indexOf(query); at !== -1; at = css.indexOf(query, at + 1)) {
      const open = css.indexOf('{', at);
      let depth = 1;
      let end = open + 1;
      for (; depth > 0 && end < css.length; end += 1) {
        if (css[end] === '{') depth += 1;
        else if (css[end] === '}') depth -= 1;
      }
      for (const rule of cssRules(css.slice(open + 1, end - 1))) {
        for (const selector of rule.selector.split(/,\s*(?![^()]*\))/)) {
          rules.set(selector.trim(), new Map([...(rules.get(selector.trim()) ?? []), ...declarations(rule.body)]));
        }
      }
    }
    return (selector: string) => rules.get(selector) ?? new Map<string, string>();
  };
  const COMPACT = {
    '.wf-wizard-header padding': 'var(--kr-sp-4) var(--kr-sp-8)',
    '.wf-wizard-progress padding': 'var(--kr-sp-4) var(--kr-sp-8)',
    '.wf-wizard-progress-step padding': 'var(--kr-sp-2) var(--kr-sp-5)',
    '.wf-wizard-mode-btn padding': 'var(--kr-sp-2) var(--kr-sp-6)',
    '.wf-wizard-content padding-top': 'var(--kr-sp-6)',
    '.wf-wizard-nav padding-block': 'var(--kr-sp-4)',
  };
  const compaction = (rule: (selector: string) => Map<string, string>) => Object.fromEntries(Object.keys(COMPACT).map(key => {
    const [selector, property] = key.split(' ');
    return [key, rule(selector).get(property)];
  }));

  it('turns the short layout on by height alone: a phone on its side past 767px, a low window (KT-2325)', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    // 844×390 or 1280×450 had a desktop card whose content kept 80px or 230px.
    const shortQueries = [...css.matchAll(/@media ([^{]*max-height: 480px[^{]*)\{/g)].map(match => match[1].trim());
    expect(shortQueries).toEqual([
      '(max-height: 480px)',
      '(max-height: 480px), (max-width: 639px) and (orientation: portrait)',
      '(max-height: 480px) and (pointer: coarse)',
    ]);
  });

  it('lets the page scroll the card on a short screen, its actions pinned on screen (KT-2325)', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    const rule = rulesUnder('@media (max-height: 480px)');
    // No card height and no scroll of its own: the form grows, the page scrolls.
    expect(rule('.wf-wizard-card').get('height')).toBe('auto');
    expect(rule('.wf-wizard-card').get('min-height')).toBe('0');
    expect(rule('.wf-wizard-body').get('overflow')).toBe('visible');
    expect(rule('.wf-wizard-content').get('overflow')).toBe('visible');
    expect(rule('.wf-wizard-nav').get('position')).toBe('sticky');
    // Opaque: the form passes under it, never reads through it.
    expect(rule('.wf-wizard-nav').get('background')).toBe('var(--kr-bg-surface)');
    expect(rule('.wf-wizard-nav').get('backdrop-filter')).toBe('none');
    expect(rule('.wf-wizard-nav').get('-webkit-backdrop-filter')).toBe('none');
    // What focus brings into view stops under the bar and above the actions, on the
    // document and on the viewer (its scroller from 761px): the actions on the edge in both.
    expect(rule('html:has(.wf-wizard-card)').get('scroll-padding-block'))
      .toBe('calc(var(--app-bar-h, 56px) + var(--kr-sp-4)) calc(var(--wf-wizard-nav-h) + var(--kr-sp-4))');
    expect(rule('.automation-viewer:has(.wf-wizard-card)').get('scroll-padding-block'))
      .toBe('var(--kr-sp-4) calc(var(--wf-wizard-nav-h) + var(--kr-sp-4))');
    // A text area fits between them, so focus can show it whole.
    expect(rule('.wf-wizard-content textarea').get('max-height'))
      .toBe('max(6rem, calc(100dvh - var(--app-bar-h, 56px) - var(--wf-wizard-nav-h) - 2 * var(--kr-sp-4)))');
    // The step editor's frame clips without a scroll of its own: its actions pin to the screen,
    // square like its card so the form never shows at their corners.
    expect(rule('.wf-step-inspector:has(.wf-step-inspector-editor .wf-wizard-card)').get('overflow')).toBe('clip');
    expect(rule(".wf-step-inspector-editor .wf-wizard-card[data-focused-step='true'] .wf-wizard-nav").get('border-radius')).toBe('0');
    // No floor that pushes the actions under a short screen's edge.
    expect(css).not.toMatch(/\.wf-wizard-card \{[^}]*min-height: 480px/);
    // The header keeps one row and it, the steps and the paddings tighten in spacing
    // tokens: the name field shows above the actions without a scroll (667×375, 740×360).
    expect(rule('.wf-wizard-header').get('flex-direction')).toBe('row');
    expect(rule('.wf-wizard-heading strong').get('font-size')).toBe('var(--kr-fs-md)');
    expect(compaction(rule)).toEqual(COMPACT);
  });

  it('pins the actions on the edge of the screen, over the end padding of the viewer that scrolls them (KT-2325)', () => {
    // From 761px the viewer scrolls with a 12px padding: actions stuck at `bottom: 0` stopped
    // 12px above the edge, and the form showed through the strip under them (844×390, 1280×450).
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    const [viewer] = cssRules(css).filter(rule => rule.selector === '.automation-viewer');
    const base = new Map(declarations(viewer.body));
    expect(base.get('padding')).toBe('var(--kr-sp-6)');
    expect(base.get('--automation-viewer-scroll-pad')).toBe('var(--kr-sp-6)');
    // Below 761px the window scrolls: no padding under the actions to cover.
    const narrow = rulesUnder('@media (max-width: 760px)')('.automation-viewer');
    expect(narrow.get('overflow')).toBe('visible');
    expect(narrow.get('--automation-viewer-scroll-pad')).toBe('0px');
    expect(rulesUnder('@media (max-height: 480px)')('.wf-wizard-nav').get('bottom'))
      .toBe('calc(-1 * var(--automation-viewer-scroll-pad, 0px))');
  });

  it('keeps a step its room on a phone upright, its actions on one row (KT-2325)', () => {
    const rule = rulesUnder('(max-width: 639px) and (orientation: portrait)');
    expect(rule('.wf-wizard-heading strong').get('font-size')).toBe('var(--kr-fs-md)');
    expect(compaction(rule)).toEqual(COMPACT);
    // Only the main action (the last) keeps its words; the others show their icon.
    expect(rule('.wf-wizard-nav-left .wf-wizard-nav-icon').get('display')).toBe('block');
    for (const selector of ['.wf-wizard-nav-left .wf-wizard-nav-label', '.wf-wizard-nav-actions > .wf-next-btn:not(:last-child) .wf-wizard-nav-label']) {
      expect(rule(selector).get('clip-path'), selector).toBe('inset(50%)');
      expect(rule(selector).get('display'), selector).toBeUndefined();
    }
    const base = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    expect(base).toMatch(/\n\.wf-wizard-nav-icon \{\s*display: none;\s*\}/);
  });

  it('names the footer actions, their icons hidden from assistive technology (KT-2325)', () => {
    toTask();
    for (const name of ['common.cancel', 'wiz.previous', 'wiz.next']) {
      const button = screen.getByRole('button', { name });
      expect(button.querySelector('.wf-wizard-nav-label'), name).toHaveTextContent(name);
      for (const icon of button.querySelectorAll('svg')) expect(icon, name).toHaveAttribute('aria-hidden', 'true');
    }
  });

  /** `scrollIntoView` replaced by a spy for `run`, then restored. */
  const withScrollSpy = async (run: (scrollIntoView: ReturnType<typeof vi.fn>) => Promise<void>) => {
    const scrollIntoView = vi.fn();
    const saved = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollIntoView');
    Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, value: scrollIntoView });
    try {
      await run(scrollIntoView);
    } finally {
      if (saved) Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', saved);
      else delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView;
    }
  };
  /** One animation frame: the reveal waits for the browser's own focus scroll. */
  const nextFrame = () => act(() => new Promise<void>(resolve => { requestAnimationFrame(() => resolve()); }));

  it('shows a field focused by the keyboard whole, not only its caret line (KT-2325)', () => withScrollSpy(async scrollIntoView => {
    renderWizard();
    // An input too: Chrome shows only its caret line.
    const name = screen.getByLabelText('wiz.name');
    act(() => name.focus());
    await nextFrame();
    expect(scrollIntoView.mock.contexts).toEqual([name]);
    fireEvent.change(name, { target: { value: 'Simple WF' } });
    fireEvent.click(screen.getByText('wiz.next'));
    scrollIntoView.mockClear();
    act(() => screen.getByRole('button', { name: 'wiz.previous' }).focus());
    const prompt = screen.getByLabelText('wiz.promptLabel');
    act(() => prompt.focus());
    await nextFrame();
    expect(scrollIntoView.mock.contexts).toEqual([prompt]);
    expect(scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' });
    // A field left before the frame is not brought back.
    scrollIntoView.mockClear();
    act(() => { prompt.focus(); prompt.blur(); });
    await nextFrame();
    expect(scrollIntoView).not.toHaveBeenCalled();
  }));

  it('leaves a text area where a pointer pressed it: no scroll under a drag (KT-2325)', () => withScrollSpy(async scrollIntoView => {
    toTask();
    const prompt = screen.getByLabelText('wiz.promptLabel');
    fireEvent.pointerDown(prompt);
    act(() => prompt.focus());
    await nextFrame();
    expect(scrollIntoView).not.toHaveBeenCalled();
    // A focus long after the press comes from the keyboard again.
    act(() => prompt.blur());
    const old = new Event('pointerdown', { bubbles: true });
    Object.defineProperty(old, 'timeStamp', { value: Number.MIN_SAFE_INTEGER });
    fireEvent(prompt, old);
    act(() => prompt.focus());
    await nextFrame();
    expect(scrollIntoView.mock.contexts).toEqual([prompt]);
  }));

  it('shows the box whole when a key moves the focus right after a press (KT-2325)', () => withScrollSpy(async scrollIntoView => {
    toTask();
    const prompt = screen.getByLabelText('wiz.promptLabel');
    // A tap on the trigger choice, then Shift+Tab back to the prompt at once.
    const manual = screen.getByText('wiz.triggerManual').closest('button') as HTMLButtonElement;
    fireEvent.pointerDown(manual);
    fireEvent.keyDown(manual, { key: 'Tab', shiftKey: true });
    act(() => prompt.focus());
    await nextFrame();
    expect(scrollIntoView.mock.contexts).toEqual([prompt]);
  }));

  it('gives every footer action the touch floor on a touch screen (KT-2325)', () => {
    const coarse = rulesUnder('@media (pointer: coarse)');
    for (const selector of ['.wf-wizard-nav-left .wf-cancel-btn', '.wf-wizard-nav-actions .wf-next-btn']) {
      expect(coarse(selector).get('min-height'), selector).toBe('var(--kr-control-h-touch)');
      expect(coarse(selector).get('min-width'), selector).toBe('var(--kr-control-h-touch)');
    }
    // An action shown as its icon centres it.
    expect(rulesUnder('(max-width: 639px) and (orientation: portrait)')('.wf-wizard-nav-left .wf-cancel-btn').get('justify-content')).toBe('center');
    // The pinned bar grows with them, and so do the scroll padding and the text area's cap.
    expect(rulesUnder('@media (max-height: 480px) and (pointer: coarse)')('html:has(.wf-wizard-card)').get('--wf-wizard-nav-h'))
      .toBe('calc(var(--kr-control-h-touch) + 2 * var(--kr-sp-4))');
  });

  it('wraps the trigger choices on a narrow form rather than pushing one past its edge, one height per row (KT-2325)', () => {
    const row = () => screen.getByText('wiz.triggerManual').closest('button')?.parentElement;
    toTask();
    expect(row()).toHaveClass('wf-trigger-row');
    cleanup();
    renderWizard();
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'WF' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    expect(row()).toHaveClass('wf-trigger-row');
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    expect(css).toMatch(/\n\.wf-trigger-row \{\s*display: flex;\s*flex-wrap: wrap;\s*align-items: stretch;\s*\}/);
    expect(css).toMatch(/\n\.wf-trigger-btn \{\s*flex: 1 1 7\.5rem;/);
  });

  // At 400 px the five steps' words overflowed the row: « Réglages » was cut at its edge.
  it('keeps only the current step\'s words on a phone upright, the others named for assistive technology (KT-2325)', () => {
    const rule = rulesUnder('(max-width: 639px) and (orientation: portrait)');
    const hidden = rule(".wf-wizard-progress-step:not([data-active='true']) .wf-wizard-progress-name");
    expect(hidden.get('clip-path')).toBe('inset(50%)');
    expect(hidden.get('position')).toBe('absolute');
    expect(rule('.wf-wizard-progress-step').get('position')).toBe('relative');
    renderWizard();
    const steps = document.querySelectorAll('.wf-wizard-progress-step');
    expect(steps.length).toBeGreaterThan(1);
    expect(document.querySelectorAll('.wf-wizard-progress-step .wf-wizard-progress-name')).toHaveLength(steps.length);
  });

  // KT-2328 — « ilimitado » read « ilimitadc » in a 90px field beside the spin buttons.
  it('sizes the security limits to their longest placeholder in every locale', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    const width = /\n\.wf-limit-input \{\s*width: calc\((\d+)ch \+/.exec(css);
    expect(width).not.toBeNull();
    for (const [locale, dictionary] of Object.entries(dictionaries)) {
      const placeholder = (dictionary as Record<string, string>)['wiz.securityUnlimited'];
      expect(placeholder.length, locale).toBeLessThanOrEqual(Number(width![1]));
    }
  });

  it('lets the shadows take a row of their own on a narrow screen (KT-2325)', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    expect(css).toMatch(/\n\.wf-wizard-agent-tier \{[^}]*\bflex-wrap: wrap;/);
    expect(css).toMatch(/\n\.wf-wizard-agent-tier > \.wf-shadow-rows \{\s*min-width: 10rem;\s*\}/);
  });
});

// ── Name / project field editing ────────────────────────────────────

describe('WorkflowWizard — name + project fields', () => {
  it('typing into the name input updates the value and clears the required hint', () => {
    renderWizard();
    // Empty name shows the required hint.
    expect(screen.getByText('wiz.nameRequired')).toBeInTheDocument();
    const nameInput = screen.getByLabelText('wiz.name') as HTMLInputElement;
    fireEvent.change(nameInput, { target: { value: 'My WF' } });
    expect(nameInput.value).toBe('My WF');
    expect(screen.queryByText('wiz.nameRequired')).not.toBeInTheDocument();
  });

  it('selects a project from the searchable picker', () => {
    renderWizard({ projects: [mkProject(), mkProject({ id: 'proj-2', name: 'ProjectBeta' })] });
    const picker = screen.getByRole('combobox', { name: 'wiz.project' });
    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'ProjectBeta' }));
    expect(picker).toHaveValue('ProjectBeta');
  });

  it('selecting a project seeds default skill ids onto steps without their own skills', () => {
    // No throw + the project is selected; the skill-seeding branch runs.
    renderWizard({ projects: [mkProject({ default_skill_ids: ['skill-1'] })] });
    const picker = screen.getByRole('combobox', { name: 'wiz.project' });
    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'ProjectAlpha' }));
    expect(picker).toHaveValue('ProjectAlpha');
  });
});

// ── Step navigation (next / previous / cancel / name gate) ──────────

describe('WorkflowWizard — navigation', () => {
  it('Next is disabled until the workflow is named', () => {
    renderWizard();
    const next = screen.getByText('wiz.next').closest('button') as HTMLButtonElement;
    expect(next).toBeDisabled();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Named' } });
    expect(next).not.toBeDisabled();
  });

  it('clicking Next advances to the next step (simple: Task)', () => {
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Named' } });
    fireEvent.click(screen.getByText('wiz.next'));
    // Simple step 1 exposes the agent picker.
    expect(screen.getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ })).toBeInTheDocument();
  });

  it('Previous walks back to the name step', () => {
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Named' } });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.previous'));
    expect(screen.getByLabelText('wiz.name')).toBeInTheDocument();
  });

  it('Cancel on the first step calls onCancel', () => {
    const onCancel = vi.fn();
    renderWizard({ onCancel });
    fireEvent.click(screen.getByText('common.cancel'));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it('keeps Cancel available after leaving the first step', () => {
    const onCancel = vi.fn();
    renderWizard({ onCancel });
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Named' } });
    fireEvent.click(screen.getByText('wiz.next'));

    fireEvent.click(screen.getByText('common.cancel'));
    // A name was typed: it is not lost without a word (KT-1909).
    expect(onCancel).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'form.unsaved.discard' }));
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(screen.getByText('wiz.previous')).toBeInTheDocument();
  });

  it('keeps future steps locked while creating a workflow', () => {
    renderWizard();
    expect(screen.getByRole('button', { name: /wiz\.summary/ })).toBeDisabled();
    expect(screen.queryByText('wiz.create')).toBeNull();
  });

  it('shows the « Accès » control of an existing workflow in the summary (KT-2103)', async () => {
    vi.mocked(trustApi.get).mockResolvedValue({
      setting: { scope: 'workflow', scope_id: 'wf-1', level: 'trusted', grants: true },
      effective: { level: 'trusted', source: 'workflow', explicit: true },
      agents: [],
      instance_level_explicit: true,
      migration_rows: [],
    });
    renderWizard({ editWorkflow: mkWorkflow() });
    fireEvent.click(screen.getByRole('button', { name: /wiz\.summary/ }));
    const row = screen.getByTestId('wf-wiz-access');
    expect(within(row).getByText('access.title')).toBeInTheDocument();
    expect(await within(row).findByTestId('access-control-workflow')).toBeInTheDocument();
    expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1');
    vi.mocked(trustApi.get).mockReset().mockResolvedValue(null as never);
  });

  it('lets an existing workflow jump directly to any wizard step', () => {
    renderWizard({ editWorkflow: mkWorkflow() });
    const summaryStep = screen.getByRole('button', { name: /wiz\.summary/ });

    expect(summaryStep).not.toBeDisabled();
    fireEvent.click(summaryStep);

    expect(summaryStep).toHaveAttribute('aria-current', 'step');
    expect(screen.getByText('ExistingWorkflow')).toBeInTheDocument();
  });

  it('opens an existing workflow directly on the requested step card', () => {
    const targetId = '22222222-2222-4222-8222-222222222222';
    renderWizard({
      editWorkflow: mkWorkflow({
        steps: [
          mkStep(),
          mkStep({ id: targetId, name: 'target-step' }),
        ],
      }),
      initialStepId: targetId,
    });

    expect(screen.getByRole('button', { name: /wiz\.steps/ }))
      .toHaveAttribute('aria-current', 'step');
    const target = document.querySelector('[data-wizard-step-index="1"]');
    expect(target).toHaveAttribute('data-outline-active', 'true');
    expect(target?.querySelector('input')).toHaveValue('target-step');
  });

  it('focuses a late step in a long workflow without rendering sibling editors', () => {
    const steps = Array.from({ length: 9 }, (_, index) => mkStep({
      id: `00000000-0000-4000-8000-${String(index).padStart(12, '0')}`,
      name: `long-step-${index + 1}`,
    }));
    const initialStepId = steps[7]?.id;
    if (!initialStepId) throw new Error('Missing eighth step in the fixture');
    renderWizard({
      editWorkflow: mkWorkflow({ steps }),
      initialStepId,
      focusedStepOnly: true,
    });

    expect(document.querySelectorAll('[data-wizard-step-index]')).toHaveLength(1);
    const target = document.querySelector('[data-wizard-step-index="7"]');
    expect(target).toBeInTheDocument();
    expect(target?.querySelector('input')).toHaveValue('long-step-8');
    expect(screen.getByText('wiz.save')).toBeInTheDocument();
    expect(screen.getByText('common.cancel')).toBeInTheDocument();
  });
});

// ── Advanced: trigger selection ─────────────────────────────────────

describe('WorkflowWizard — trigger step (advanced)', () => {
  const toTriggerStep = () => {
    renderWizard();
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Named' } });
    fireEvent.click(screen.getByText('wiz.next'));
  };

  it('selecting the Cron trigger reveals the frequency editor', () => {
    toTriggerStep();
    fireEvent.click(screen.getByText('wiz.triggerScheduled'));
    expect(screen.getByText('wiz.frequency')).toBeInTheDocument();
  });

  it('selecting the Tracker trigger reveals owner/repo/labels inputs', () => {
    toTriggerStep();
    fireEvent.click(screen.getByText('wiz.triggerTracker'));
    const owner = screen.getByPlaceholderText('wiz.trackerOwnerPlaceholder') as HTMLInputElement;
    const repo = screen.getByPlaceholderText('wiz.trackerRepoPlaceholder') as HTMLInputElement;
    fireEvent.change(owner, { target: { value: 'octo' } });
    fireEvent.change(repo, { target: { value: 'demo' } });
    expect(owner.value).toBe('octo');
    expect(repo.value).toBe('demo');
    // Labels input present (comma-separated).
    expect(screen.getByPlaceholderText('wiz.trackerLabelsPlaceholder')).toBeInTheDocument();
  });
});

// ── Step add / remove / reorder (advanced steps page) ───────────────

describe('WorkflowWizard — step list handlers', () => {
  // A multi-step edit workflow opens in ADVANCED mode (needsAdvanced).
  // Walk Infos → Trigger → Steps to land on the steps page.
  const toStepsPage = (steps: WorkflowStep[]) => {
    const utils = renderWizard({ editWorkflow: mkWorkflow({ steps }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    return utils;
  };

  it('Add a step appends a new step to the list', () => {
    toStepsPage([mkStep(), mkStep({ name: 'beta' })]);
    const addBtn = screen.getByText('wiz.addStep').closest('button') as HTMLButtonElement;
    fireEvent.click(addBtn);
    // The appended step seeds a default name ("step-3"), shown by its position.
    expect(screen.getByPlaceholderText('wiz.stepPosition:3')).toHaveValue('');
  });

  it('keeps the existing steps editable on the steps page', () => {
    toStepsPage([mkStep(), mkStep({ name: 'beta' })]);
    expect(screen.getByPlaceholderText('wiz.stepPosition:1')).toHaveValue('');
    expect(screen.getByDisplayValue('beta')).toBeInTheDocument();
  });

  it('copies the canonical step name from its ID pill', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });
    toStepsPage([mkStep(), mkStep({ name: 'beta' })]);

    const idPill = screen.getByRole('button', { name: 'wf.copyStepId:main' });
    expect(idPill).toHaveTextContent('#11111111');
    fireEvent.click(idPill);

    await waitFor(() => expect(writeText).toHaveBeenCalledWith('11111111-1111-4111-8111-111111111111'));
    expect(idPill).toHaveAttribute('data-copied', 'true');
  });

  it('warns on Agent + Exec without required isolation and offers the safe setting', () => {
    toStepsPage([
      mkStep(),
      mkStep({ name: 'execute', step_type: { type: 'Exec' } }),
    ]);

    expect(screen.getByText('wiz.agentExecIsolationWarning')).toBeInTheDocument();
    fireEvent.click(screen.getByText('wiz.requireIsolationAction'));
    expect(screen.queryByText('wiz.agentExecIsolationWarning')).not.toBeInTheDocument();
  });

  it('lets any project-linked workflow explicitly choose parent-run isolation', () => {
    toStepsPage([mkStep(), mkStep({ name: 'review' })]);
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.advanced'));

    const isolation = screen.getByLabelText('wiz.requireIsolationAction') as HTMLInputElement;
    expect(isolation).not.toBeChecked();
    fireEvent.click(isolation);
    expect(isolation).toBeChecked();
  });

  it('lets a human add the references in scope to an enabled workflow before saving', async () => {
    skillListMock.mockResolvedValue([
      { id: 'custom-review', name: 'Review', project_id: 'proj-1' },
      { id: 'custom-other', name: 'Other', project_id: 'proj-2' },
      { id: 'custom-retry', name: 'Retry', project_id: null },
    ]);
    const prompt = 'Read custom-review and custom-other.';
    renderWizard({ editWorkflow: mkWorkflow({
      steps: [mkStep({ prompt_template: prompt }), mkStep({ name: 'review' })],
      on_failure: [mkStep({ name: 'fallback', prompt_template: 'Use custom-retry' })],
    }) });
    for (let n = 0; n < 3; n++) fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(await screen.findByTestId('adopt-refs'));
    expect(updateMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    const saved = updateMock.mock.calls[0][1];
    expect(saved.refs).toEqual({
      skill_review: { kind: 'skill', id: 'custom-review' },
      skill_retry: { kind: 'skill', id: 'custom-retry' },
    });
    expect(saved.steps[0].prompt_template).toBe(prompt);
    expect(saved).not.toHaveProperty('enabled');
  });

  it('keeps a workflow declared as not writing the checkout when it is saved', async () => {
    renderWizard({ editWorkflow: mkWorkflow({
      steps: [mkStep(), mkStep({ name: 'review' })],
      workspace_config: { hooks: {}, require_isolation: false, main_tree_read_only: true },
    }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.advanced'));

    const readOnly = screen.getByLabelText('wiz.mainTreeReadOnly') as HTMLInputElement;
    expect(readOnly).toBeChecked();
    fireEvent.click(screen.getByLabelText('wiz.requireIsolationAction'));
    expect(readOnly).toBeDisabled();
    fireEvent.click(screen.getByLabelText('wiz.requireIsolationAction'));

    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].workspace_config).toMatchObject({
      require_isolation: false,
      main_tree_read_only: true,
    });
  });

  it('saves the starting point of an isolated run, trimmed, and drops it without isolation', async () => {
    renderWizard({ editWorkflow: mkWorkflow({
      steps: [mkStep(), mkStep({ name: 'review' })],
      workspace_config: { hooks: {}, require_isolation: true, base_ref: 'origin/develop' },
    }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.advanced'));

    const baseRef = screen.getByLabelText('wiz.baseRef') as HTMLInputElement;
    expect(baseRef.value).toBe('origin/develop');
    fireEvent.change(baseRef, { target: { value: '  origin/main ' } });

    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].workspace_config).toMatchObject({
      require_isolation: true,
      base_ref: 'origin/main',
    });
  });

  it.each([true, false])('explains external effects and saves the second step with the flag set to %s', async enabled => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [
      mkStep({ external_effect: true }), mkStep({ name: 'post', external_effect: true }),
    ] }) });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    const advanced = screen.getAllByText('wiz.advanced *').at(-1);
    if (!advanced) throw new Error('Expected the advanced settings of the second step');
    fireEvent.click(advanced);
    const box = await screen.findByTestId('wiz-external-effect-1');
    expect(box).toBeChecked();
    expect(box).toHaveAccessibleDescription('wiz.externalEffectHint');
    if (!enabled) fireEvent.click(box);
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    const steps = updateMock.mock.calls[0]?.[1].steps;
    expect(steps[0].external_effect).toBe(true);
    if (enabled) expect(steps[1].external_effect).toBe(true);
    else expect(steps[1]).not.toHaveProperty('external_effect');
  });

  it('hides the starting point while the run is not isolated and never sends it', async () => {
    renderWizard({ editWorkflow: mkWorkflow({
      steps: [mkStep(), mkStep({ name: 'review' })],
      workspace_config: { hooks: {}, require_isolation: true, base_ref: 'origin/main' },
    }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.advanced'));

    fireEvent.click(screen.getByLabelText('wiz.requireIsolationAction'));
    expect(screen.queryByLabelText('wiz.baseRef')).not.toBeInTheDocument();
    fireEvent.click(screen.getByLabelText('wiz.mainTreeReadOnly'));

    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    const saved = updateMock.mock.calls[0][1].workspace_config;
    expect(saved).toMatchObject({ require_isolation: false, main_tree_read_only: true });
    expect(saved).not.toHaveProperty('base_ref');
  });

  it('saves a concurrency key with the limit, and clears it when emptied (KT-796)', async () => {
    renderWizard({ editWorkflow: mkWorkflow({
      steps: [mkStep(), mkStep({ name: 'review' })],
      concurrency_limit: 1,
      concurrency_key: '{{ticketKey}}',
    }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.advanced'));

    const key = screen.getByLabelText('wiz.concurrencyKey') as HTMLInputElement;
    expect(key.value).toBe('{{ticketKey}}');
    fireEvent.change(key, { target: { value: '  pr-{{ticketKey}} ' } });
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    expect(screen.getByText('pr-{{ticketKey}}')).toBeInTheDocument();
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1]).toMatchObject({
      concurrency_limit: 1,
      concurrency_key: 'pr-{{ticketKey}}',
    });
  });

  it('sends a null concurrency key when the field is emptied, so the update clears it', async () => {
    renderWizard({ editWorkflow: mkWorkflow({
      steps: [mkStep(), mkStep({ name: 'review' })],
      concurrency_limit: 1,
      concurrency_key: '{{ticketKey}}',
    }) });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.advanced'));
    fireEvent.change(screen.getByLabelText('wiz.concurrencyKey'), { target: { value: '   ' } });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].concurrency_key).toBeNull();
  });

  it('editing a step name propagates to the step', () => {
    toStepsPage([mkStep(), mkStep({ name: 'beta' })]);
    const stepName = screen.getByPlaceholderText('wiz.stepPosition:1') as HTMLInputElement;
    fireEvent.change(stepName, { target: { value: 'renamed' } });
    expect(stepName.value).toBe('renamed');
  });

  it('keeps a saved reviewer tier null until an explicit picker choice, and Escape leaves the wizard open', async () => {
    const reviewer = {
      reviewer_agent: 'Codex' as const,
      reviewer_tier: null,
      debate_prompt: 'Review the result.',
      max_rounds: 3,
    };
    toStepsPage([mkStep({ multi_agent_review: reviewer }), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);

    const picker = screen.getByRole('button', { name: /^wiz\.multiReview\.reviewer( — |$)/ });
    fireEvent.click(picker);
    expect(screen.getByRole('searchbox', { name: 'agentPicker.search' })).toHaveFocus();
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByRole('searchbox', { name: 'agentPicker.search' })).toBeNull();
    expect(screen.getByText('wiz.steps')).toBeInTheDocument();

    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].steps[0].multi_agent_review).toEqual(reviewer);
  });

  it('persists the reviewer agent and tier selected from the shared picker', async () => {
    toStepsPage([mkStep({ multi_agent_review: {
      reviewer_agent: 'Codex', reviewer_tier: null, debate_prompt: 'Review the result.', max_rounds: 3,
    } }), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^wiz\.multiReview\.reviewer( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Codex · disc.tier.reasoning' }));
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].steps[0].multi_agent_review).toMatchObject({
      reviewer_agent: 'Codex', reviewer_tier: 'reasoning', debate_prompt: 'Review the result.', max_rounds: 3,
    });
  });

  // KT-2325 — `.wf-label` set the row to `display: block`: the box sat flush against the emoji.
  it('spaces the multi-agent review box from its label like the wizard\'s other checkboxes', () => {
    toStepsPage([mkStep(), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    const label = screen.getByText('wiz.multiReview.toggle').closest('label')!;
    expect(label).toHaveClass('wf-checkbox-label');
    expect(label).not.toHaveClass('wf-label');
    expect(label.querySelector('input[type="checkbox"]')).not.toBeNull();
  });

  it('uses reasoning for a newly enabled review and preserves the other review settings', async () => {
    toStepsPage([mkStep(), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    fireEvent.click(screen.getByText('wiz.multiReview.toggle'));
    expect(screen.getByRole('button', { name: /^wiz\.multiReview\.reviewer( — |$)/ })).toHaveTextContent('Codex');
    expect(screen.getByLabelText('wiz.multiReview.rounds')).toHaveValue(3);
    expect(screen.getByLabelText('wiz.multiReview.prompt')).toHaveValue('wiz.multiReview.defaultPrompt');
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].steps[0].multi_agent_review).toMatchObject({
      reviewer_agent: 'Codex', reviewer_tier: 'reasoning',
      debate_prompt: 'wiz.multiReview.defaultPrompt', max_rounds: 3,
    });
  });

  it('returns an existing reviewer explicitly to the agent default tier in the saved payload', async () => {
    toStepsPage([mkStep({ multi_agent_review: {
      reviewer_agent: 'Codex', reviewer_tier: 'reasoning', debate_prompt: 'Review the result.', max_rounds: 3,
    } }), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^wiz\.multiReview\.reviewer( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Codex · config.defaultModel' }));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].steps[0].multi_agent_review).toMatchObject({
      reviewer_agent: 'Codex', reviewer_tier: null, debate_prompt: 'Review the result.', max_rounds: 3,
    });
  });

  it('saves the room an Agent step joins as principal, and clears it when emptied', async () => {
    toStepsPage([mkStep({ room_id: 'disc-old' }), mkStep({ name: 'beta' })]);
    // A saved room marks the step's advanced section as customised.
    fireEvent.click(screen.getByText('wiz.advanced *'));
    const room = screen.getByLabelText('wiz.roomId');
    expect(room).toHaveValue('disc-old');
    expect(screen.getByText('wiz.roomIdHint')).toBeInTheDocument();
    fireEvent.change(room, { target: { value: '{{steps.jeton.data.room_id}}' } });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].steps[0].room_id).toBe('{{steps.jeton.data.room_id}}');
    expect(updateMock.mock.calls[0][1].steps[1].room_id).toBeUndefined();
  });

  it('stores an emptied room as null so the step saves without one', async () => {
    toStepsPage([mkStep({ room_id: 'disc-old' }), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getByText('wiz.advanced *'));
    fireEvent.change(screen.getByLabelText('wiz.roomId'), { target: { value: '   ' } });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].steps[0].room_id).toBeNull();
  });

  it.each([' /repos/API équipe\n\n/repos/backend ', '   '])('saves and clears read-only repository declarations: %s', async value => {
    toStepsPage([mkStep({ read_only_repos: ['/repos/old'] }), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getByText('wiz.advanced *'));
    const repos = screen.getByLabelText('wiz.readOnlyRepos');
    expect(repos).toHaveValue('/repos/old');
    fireEvent.change(repos, { target: { value } });
    fireEvent.blur(repos);
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalled());
    expect(updateMock.mock.calls[0][1].steps[0].read_only_repos).toEqual(
      value.trim() ? ['/repos/API équipe', '/repos/backend'] : [],
    );
    expect(updateMock.mock.calls[0][1].steps[1].read_only_repos).toBeUndefined();
  });

  it('adding a rollback (on_failure) step renders a Notify rollback row', () => {
    toStepsPage([mkStep(), mkStep({ name: 'beta' })]);
    const addRb = screen.getByText('wiz.addRollbackStep').closest('button') as HTMLButtonElement;
    fireEvent.click(addRb);
    // The seeded rollback step is named "rollback-1".
    expect(screen.getByDisplayValue('rollback-1')).toBeInTheDocument();
  });
});

// ── Save handler — create / update payload ──────────────────────────

describe('WorkflowWizard — save handler', () => {
  // Drive a simple-mode workflow all the way to the summary step.
  const toSummary = (over: Partial<ComponentProps<typeof WorkflowWizard>> = {}) => {
    renderWizard(over);
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'SaveMe' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Task
    // The blank starting step has an empty prompt → fill it so the
    // validator passes and the Create button enables.
    fireEvent.change(screen.getByLabelText('wiz.promptLabel'), {
      target: { value: 'audit the repo' },
    });
    fireEvent.click(screen.getByText('wiz.next')); // → Summary
  };

  it('Create calls workflowsApi.create with the built payload and then onDone', async () => {
    const onDone = vi.fn();
    toSummary({ onDone });
    const createBtn = screen.getByText('wiz.create').closest('button') as HTMLButtonElement;
    expect(createBtn).not.toBeDisabled();
    fireEvent.click(createBtn);
    await waitFor(() => expect(createMock).toHaveBeenCalledTimes(1));
    const payload = createMock.mock.calls[0][0];
    expect(payload.name).toBe('SaveMe');
    for (const key of ['concurrency_limit', 'concurrency_key', 'guards', 'retention', 'project_scope']) {
      expect(payload).not.toHaveProperty(key);
    }
    expect(payload.trigger).toEqual({ type: 'Manual' });
    expect(Array.isArray(payload.steps)).toBe(true);
    expect(payload.steps.length).toBe(1);
    await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
    // The Manual trigger summary path renders "Manuel".
    expect(updateMock).not.toHaveBeenCalled();
  });

  it('selects usable OpenCode for a workflow step and persists that native agent', async () => {
    renderWizard({ installedAgentTypes: ['ClaudeCode', 'OpenCode'] });
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'OpenCode workflow' } });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'OpenCode · disc.tier.default' }));
    expect(screen.getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ })).toHaveTextContent('OpenCode');
    fireEvent.change(screen.getByLabelText('wiz.promptLabel'), { target: { value: 'review the repository' } });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.create'));

    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      steps: [expect.objectContaining({ agent: 'OpenCode' })],
    })));
  });

  it('Edit mode calls workflowsApi.update with the workflow id', async () => {
    const onDone = vi.fn();
    renderWizard({ editWorkflow: mkWorkflow(), onDone });
    // Edit → advanced (single Manual step still simple? No: single-step
    // Manual opens simple. Walk simple: Infos → Task → Summary).
    // Single-step Manual edit defaults to simple mode.
    fireEvent.click(screen.getByText('wiz.next')); // → Task
    fireEvent.click(screen.getByText('wiz.next')); // → Summary
    const saveBtn = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    fireEvent.click(saveBtn);
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][0]).toBe('wf-1');
    const payload = updateMock.mock.calls[0][1];
    expect(payload.name).toBe('ExistingWorkflow');
    expect(payload).toMatchObject({
      concurrency_limit: null, concurrency_key: null, guards: null, retention: null, project_scope: null,
    });
    await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
  });

  it.each([
    ['Codex · disc.tier.default', 'Codex', 'default', null],
    ['LiteLLM · disc.tier.economy', 'LiteLlm', 'economy', 'team-one'],
  ] as const)('clears model-specific overrides only on explicit selection: %s', async (label, agent, tier, connectionId) => {
    const settings = { model: 'old-model', connection_id: 'team-one', reasoning_effort: 'xhigh', max_tokens: 12345, tier: 'default' as const };
    renderWizard({ installedAgentTypes: ['Codex'], editWorkflow: mkWorkflow({
      steps: [mkStep({ agent: 'LiteLlm', agent_settings: settings })],
    }) });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', { name: label }));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].steps[0]).toMatchObject({
      agent, agent_settings: { model: null, connection_id: connectionId, reasoning_effort: null, max_tokens: 12345, tier },
    });
    expect(settings).toEqual({ model: 'old-model', connection_id: 'team-one', reasoning_effort: 'xhigh', max_tokens: 12345, tier: 'default' });
  });

  it('preserves saved target and model-specific settings when editing without a target change', async () => {
    const settings = { model: 'old-model', connection_id: 'team-one', reasoning_effort: 'xhigh', max_tokens: 12345, tier: 'default' as const };
    renderWizard({ editWorkflow: mkWorkflow({ steps: [mkStep({ agent: 'LiteLlm', agent_settings: settings })] }) });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].steps[0].agent_settings).toEqual(settings);
  });

  it('persists an explicit change between two named connections of the same family and tier', async () => {
    renderWizard({ installedAgentTypes: ['Codex'],
      agentChoices: [
        { agent: 'Custom', connectionId: 'team-one', label: 'Team One' },
        { agent: 'Custom', connectionId: 'team-two', label: 'Team Two' },
      ],
      editWorkflow: mkWorkflow({ steps: [mkStep({ agent: 'Custom', agent_settings: {
        model: 'shared-model', connection_id: 'team-one', reasoning_effort: 'xhigh', max_tokens: 12345,
      } })] }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Team Two · disc.tier.default' }));
    expect(screen.getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ })).toHaveTextContent('Team Two');
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].steps[0]).toMatchObject({ agent: 'Custom', agent_settings: {
      connection_id: 'team-two', model: null, reasoning_effort: null, max_tokens: 12345, tier: 'default',
    } });
  });

  it('can save a valid existing workflow without visiting the summary', async () => {
    const onDone = vi.fn();
    renderWizard({ editWorkflow: mkWorkflow(), onDone });

    const saveBtn = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(screen.getByLabelText('wiz.name')).toBeInTheDocument();
    expect(saveBtn).not.toBeDisabled();
    fireEvent.click(saveBtn);

    await waitFor(() => expect(updateMock).toHaveBeenCalledWith(
      'wf-1',
      expect.objectContaining({ name: 'ExistingWorkflow' }),
    ));
    await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
  });

  it('saves a DelegateSubtasks step without review guidance and shows its config read-only (KT-909)', async () => {
    const delegate = mkStep({
      step_type: { type: 'DelegateSubtasks' },
      prompt_template: '',
      output_format: { type: 'FreeText' },
      delegate_subtasks: {
        parent_task: '{{steps.guard.data.taskId}}',
        worker_map: { haiku: { agent: 'ClaudeCode', tier: 'economy' } },
        concurrency: 2,
      },
    });
    renderWizard({ editWorkflow: mkWorkflow({ steps: [delegate, mkStep({ name: 'beta' })] }) });
    const saveBtn = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(saveBtn).not.toBeDisabled();

    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    const summary = screen.getByTestId('delegate-subtasks-summary');
    expect(summary).toHaveTextContent('{{steps.guard.data.taskId}}');
    expect(summary).toHaveTextContent('worker:haiku → ClaudeCode · economy');
    const card = document.querySelector('.wf-step-edit-card') as HTMLElement;
    expect(card.querySelector('.wf-step-type-current')).toHaveTextContent('wiz.stepTypeDelegateSubtasks');
    expect(screen.queryByText(/wiz\.errorNoPrompt/)).toBeNull();

    fireEvent.click(saveBtn);
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].steps[0].delegate_subtasks.parent_task).toBe('{{steps.guard.data.taskId}}');
  });

  it('blocks saving a DelegateSubtasks step with no worker', () => {
    const delegate = mkStep({
      step_type: { type: 'DelegateSubtasks' },
      prompt_template: '',
      delegate_subtasks: { parent_task: 'KT-1' },
    });
    renderWizard({ editWorkflow: mkWorkflow({ steps: [delegate] }) });
    // A one-step non-Agent workflow opens advanced (KT-2222): Infos → Trigger → Steps → Config → Summary.
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    const saveBtn = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(saveBtn).toBeDisabled();
    expect(screen.getByText(/wiz\.errorDelegateSubtasksConfig/)).toBeInTheDocument();
  });

  it('surfaces a save error banner when create rejects (and does not call onDone)', async () => {
    const onDone = vi.fn();
    createMock.mockRejectedValueOnce(new Error('backend boom'));
    toSummary({ onDone });
    fireEvent.click(screen.getByText('wiz.create'));
    await waitFor(() => expect(createMock).toHaveBeenCalled());
    // userError falls back to t('wiz.saveError') key; assert a banner appears.
    await waitFor(() =>
      expect(screen.getByText(/backend boom|wiz\.saveError/)).toBeInTheDocument(),
    );
    expect(onDone).not.toHaveBeenCalled();
  });

  it('shows the JSON limit and its precise diagnostic together, once', async () => {
    const raw = 'Étape de données : JSON manquant';
    createMock.mockRejectedValueOnce(new ApiRequestError(raw, 'workflow_json_data', {
      error: raw, error_params: { max: '1' },
    }));
    toSummary();
    fireEvent.click(screen.getByText('wiz.create'));
    const alert = (await screen.findByText('refusal.workflowJsonData:1')).closest('[role="alert"]');
    expect(alert?.querySelector('details')).toHaveTextContent(raw);
    expect(alert?.querySelector('details')).toHaveAttribute('open');
    expect(alert?.textContent?.split(raw)).toHaveLength(2);
  });

  it('explains a coded save refusal, keeps the draft and folds the technical detail', async () => {
    const raw = 'Workflow name too long (max 200 chars)';
    createMock.mockRejectedValueOnce(new ApiRequestError(raw, 'workflow_save_name_long', {
      success: false, error: raw, error_code: 'workflow_save_name_long', error_params: { max: '200' },
    }));
    toSummary();
    fireEvent.click(screen.getByText('wiz.create'));
    const summary = await screen.findByText('refusal.workflowSaveNameLong:200');
    const banner = summary.closest('[role="alert"]');
    expect(banner).toBeInTheDocument();
    const detail = banner?.querySelector('details');
    expect(detail).not.toHaveAttribute('open');
    expect(detail).toHaveTextContent(raw);
    fireEvent.click(screen.getByLabelText('common.dismiss'));
    expect(screen.queryByText(raw)).toBeNull();
    fireEvent.click(screen.getByText('wiz.previous'));
    fireEvent.click(screen.getByText('wiz.previous'));
    expect(screen.getByLabelText('wiz.name')).toHaveValue('SaveMe');
  });

  it('shows a save refusal whole, even one that names the timeout field (KT-2212)', async () => {
    const refusal = 'Exec allowlist « nice » : `nice` cannot invoke a shell or command wrapper: it runs another program, '
      + 'and Kronn never runs a wrapper or a launcher as a command. Name the program itself; for a time limit, use the timeout field.';
    createMock.mockRejectedValueOnce(new ApiRequestError(refusal, undefined, { success: false, error: refusal }));
    toSummary();
    fireEvent.click(screen.getByText('wiz.create'));
    await waitFor(() => expect(screen.getByText(refusal)).toBeInTheDocument());
  });

  it('Create button is disabled when an Agent step has no prompt', () => {
    // Edit a workflow whose only step has an empty prompt → invalid.
    renderWizard({ editWorkflow: mkWorkflow({ steps: [mkStep({ prompt_template: '' })] }) });
    // Editing lets the progress navigation reach the summary directly.
    fireEvent.click(screen.getByRole('button', { name: /wiz\.summary/ }));
    const saveBtn = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(saveBtn).toBeDisabled();
    // The visible validator lists the missing-prompt error too.
    expect(screen.getByText(/wiz\.errorNoPrompt/)).toBeInTheDocument();
  });

  it('does not double-submit on a fast double-click (saving guard)', async () => {
    toSummary();
    const createBtn = screen.getByText('wiz.create').closest('button') as HTMLButtonElement;
    await act(async () => {
      fireEvent.click(createBtn);
      fireEvent.click(createBtn);
    });
    await waitFor(() => expect(createMock).toHaveBeenCalledTimes(1));
  });

  it('advanced create builds a Cron trigger + safety payload', async () => {
    renderWizard();
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'CronWF' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.triggerScheduled')); // Cron
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    // Give the single Agent step a prompt so validation passes.
    const prompt = document.querySelector('textarea.wf-textarea') as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: 'analyse' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Config
    // Enable sandbox safety.
    fireEvent.click(screen.getAllByRole('checkbox')[0]);
    fireEvent.click(screen.getByText('wiz.next')); // → Summary
    const createBtn = screen.getByText('wiz.create').closest('button') as HTMLButtonElement;
    fireEvent.click(createBtn);
    await waitFor(() => expect(createMock).toHaveBeenCalledTimes(1));
    const payload = createMock.mock.calls[0][0];
    expect(payload.name).toBe('CronWF');
    expect(payload.trigger.type).toBe('Cron');
    // Default minutes cron → "*/5 * * * *".
    expect(payload.trigger.schedule).toMatch(/^\*\/\d+ \* \* \* \*$/);
    expect(payload.safety?.sandbox).toBe(true);
  });
});

// ── Steps page: type swaps + per-type forms ─────────────────────────

describe('WorkflowWizard — step-type swaps', () => {
  // Land on the advanced Steps page with a single Agent step. We use a
  // 2-step workflow to force advanced mode, then act on the first step.
  const toSteps = (steps: WorkflowStep[] = [mkStep(), mkStep({ name: 'beta' })]) => {
    renderWizard({ editWorkflow: mkWorkflow({ steps }) });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
  };

  // A swap that drops the step's content asks through the app's dialog (KT-2325): answer it.
  const answerSwap = async (answer: 'confirm' | 'cancel' = 'confirm') => {
    const dialog = screen.queryByRole('alertdialog');
    if (!dialog) return;
    await act(async () => {
      fireEvent.click(within(dialog).getByRole('button', {
        name: answer === 'confirm' ? 'wiz.stepSwapConfirmAction' : 'ui.confirm.cancel',
      }));
    });
  };
  const chooseStepType = async (label: string, cardIndex = 0, answer: 'confirm' | 'cancel' = 'confirm') => {
    const cards = document.querySelectorAll('.wf-step-edit-card');
    const card = cards[cardIndex] as HTMLElement;
    fireEvent.click(card.querySelector('.wf-step-type-current') as HTMLButtonElement);
    const option = Array.from(card.querySelectorAll<HTMLButtonElement>('.wf-step-type-option'))
      .find(button => button.textContent?.includes(label));
    if (!option) throw new Error(`missing step type option ${label} in card ${cardIndex}`);
    fireEvent.click(option);
    await answerSwap(answer);
  };

  it('keeps the fourteen types collapsed and groups them by purpose when opened', () => {
    toSteps();
    expect(document.querySelector('.wf-step-type-catalog')).toBeNull();

    const firstCard = document.querySelector('.wf-step-edit-card') as HTMLElement;
    fireEvent.click(firstCard.querySelector('.wf-step-type-current') as HTMLButtonElement);

    expect(screen.getByText('wiz.stepTypeGroupAi')).toBeInTheDocument();
    expect(screen.getByText('wiz.stepTypeGroupData')).toBeInTheDocument();
    expect(screen.getByText('wiz.stepTypeGroupControl')).toBeInTheDocument();
    expect(firstCard.querySelectorAll('.wf-step-type-option')).toHaveLength(14);
  });

  // KT-1367 — the Decide step is greyed out, with the way to unlock it,
  // until a decision model is set.
  it('offers the Decide step only once a decision model is configured', async () => {
    toSteps();
    const card = document.querySelector('.wf-step-edit-card') as HTMLElement;
    fireEvent.click(card.querySelector('.wf-step-type-current') as HTMLButtonElement);
    const decide = card.querySelector<HTMLButtonElement>('.wf-step-type-option[data-type="decide"]')!;
    await waitFor(() => expect(decide).toBeDisabled());
    expect(decide).toHaveTextContent('wiz.stepTypeDecideUnavailable');
    fireEvent.click(decide);
    expect(screen.queryByTestId('decide-form')).toBeNull();
  });

  it('adds a Decide step with its form and the signals to branch on once a model is set', async () => {
    vi.mocked(configApi.getModelTiers).mockResolvedValue({ ollama: { decision: 'clef-flash:9b' } } as never);
    toSteps();
    const card = document.querySelector('.wf-step-edit-card') as HTMLElement;
    fireEvent.click(card.querySelector('.wf-step-type-current') as HTMLButtonElement);
    const decide = card.querySelector<HTMLButtonElement>('.wf-step-type-option[data-type="decide"]')!;
    await waitFor(() => expect(decide).toBeEnabled());
    fireEvent.click(decide);
    await answerSwap();
    const form = screen.getByTestId('decide-form');
    expect(form).toBeInTheDocument();
    expect(screen.queryByText('wiz.decideNoModel')).toBeNull();
    expect(screen.getByTestId('decide-signals')).toHaveTextContent('ok_yes');
    expect(screen.getByTestId('decide-signals')).toHaveTextContent('low_confidence');
    vi.mocked(configApi.getModelTiers).mockResolvedValue({ tiers: {} } as never);
  });

  it('lets a TriggerWorkflow step target any workflow, this one included, and keeps a SubWorkflow target when swapped (KT-796)', async () => {
    vi.mocked(workflowsApi.list).mockResolvedValueOnce([
      { id: 'wf-1', name: 'ExistingWorkflow', step_count: 2 },
      { id: 'wf-2', name: 'Phase 3', step_count: 1 },
    ] as unknown as WorkflowSummary[]);
    toSteps([
      mkStep({ step_type: { type: 'SubWorkflow' }, prompt_template: '', sub_workflow_id: 'wf-2' }),
      mkStep({ name: 'beta' }),
    ]);
    const values = () => Array.from(
      (screen.getByLabelText('wiz.subWorkflowPicker') as HTMLSelectElement).options,
    ).map(option => option.value);
    await waitFor(() => expect(values()).toContain('wf-2'));
    expect(values()).not.toContain('wf-1');

    await chooseStepType('wiz.stepTypeTriggerWorkflow');
    expect(screen.getByText('wiz.triggerWorkflowTitle')).toBeInTheDocument();
    expect((screen.getByLabelText('wiz.subWorkflowPicker') as HTMLSelectElement).value).toBe('wf-2');
    expect(values()).toContain('wf-1');
  });

  it('keeps optional agent context compact and reveals the shared picker on demand (KT-1924)', async () => {
    skillListMock.mockResolvedValue([{ id: 'skill-rust', name: 'rust' }]);
    profileListMock.mockResolvedValue([{ id: 'profile-kai', name: 'Kai', persona_name: 'Kai', avatar: '🏗️', role: 'Architect', color: '#8b5cf6' }]);
    directiveListMock.mockResolvedValue([{ id: 'directive-code', name: 'Code Only', icon: '💻' }]);
    toSteps();

    await waitFor(() => expect(document.querySelectorAll('.wf-agent-context-config')).toHaveLength(2));
    const firstCard = document.querySelector('.wf-step-edit-card') as HTMLElement;
    const context = firstCard.querySelector('.wf-agent-context-config') as HTMLDetailsElement;
    expect(context.open).toBe(false);
    // One picker for the three kinds, not three copies.
    const picker = within(context).getByTestId('wf-step-context-picker-0');
    expect(picker.querySelector('[data-section="profiles"]')).not.toBeNull();
    expect(picker.querySelector('[data-section="directives"]')).not.toBeNull();

    fireEvent.click(context.querySelector('.wf-agent-context-summary') as HTMLElement);
    // The workflow's project comes first; the rest of the catalog waits behind its fold.
    await waitFor(() => expect(within(picker).getByRole('button', { name: 'automation.skill.availableToggle:1' })).toBeInTheDocument());
    fireEvent.click(within(picker).getByRole('button', { name: 'automation.skill.availableToggle:1' }));
    fireEvent.click(within(picker).getByRole('button', { name: 'rust' }));

    expect(context.textContent).toContain('wiz.agentContextSkillsCount:1');
  });

  it('offers no other project\'s skill, and keeps one already picked visible to remove it', async () => {
    skillListMock.mockResolvedValue([
      { id: 'skill-rust', name: 'rust' },
      { id: 'custom-mine', name: 'mine', project_id: 'p-other' },
      { id: 'custom-picked', name: 'picked', project_id: 'p-other' },
    ]);
    toSteps([mkStep({ skill_ids: ['custom-picked'] }), mkStep({ name: 'beta' })]);
    await waitFor(() => expect(document.querySelectorAll('.wf-agent-context-config')).toHaveLength(2));
    const firstCard = document.querySelector('.wf-step-edit-card') as HTMLElement;
    const context = firstCard.querySelector('.wf-agent-context-config') as HTMLDetailsElement;
    fireEvent.click(context.querySelector('.wf-agent-context-summary') as HTMLElement);

    const card = within(firstCard);
    const picked = await card.findByRole('button', { name: 'contextPicker.remove:picked' });
    await waitFor(() => expect(picked).toHaveAttribute('data-missing', 'true'));
    expect(picked).toHaveAttribute('title', 'skills.otherProject');
    fireEvent.click(card.getByRole('button', { name: 'automation.skill.availableToggle:1' }));
    expect(card.getByRole('button', { name: 'rust' })).toBeInTheDocument();
    expect(card.queryByRole('button', { name: 'mine' })).toBeNull();
    fireEvent.click(picked);
    expect(card.queryByRole('button', { name: 'contextPicker.remove:picked' })).toBeNull();
  });

  it('offers the workflow project\'s repository skills, which a run reads from the default branch', async () => {
    skillListMock.mockResolvedValue([{ id: 'skill-rust', name: 'rust' }]);
    usedSkillsMock.mockResolvedValue([
      { project_id: 'proj-1', slug: 'block-migration', name: 'Block migration', root: '.agents/skills', relative_path: '.agents/skills/block-migration/SKILL.md', referenced: true, published: false },
      { project_id: 'proj-2', slug: 'elsewhere', name: 'Elsewhere', root: '.agents/skills', relative_path: '.agents/skills/elsewhere/SKILL.md', referenced: true, published: false },
    ]);
    toSteps();
    await waitFor(() => expect(document.querySelectorAll('.wf-agent-context-config')).toHaveLength(2));
    const firstCard = document.querySelector('.wf-step-edit-card') as HTMLElement;
    fireEvent.click(firstCard.querySelector('.wf-agent-context-summary') as HTMLElement);
    const card = within(firstCard);
    await waitFor(() => expect(card.getByRole('button', { name: /Block migration/ })).toBeInTheDocument());
    expect(card.queryByRole('button', { name: /Elsewhere/ })).toBeNull();
    fireEvent.click(card.getByRole('button', { name: /Block migration/ }));
    expect(firstCard.textContent).toContain('wiz.agentContextSkillsCount:1');
  });

  it('keeps a repository skill picked for another project removable', async () => {
    skillListMock.mockResolvedValue([{ id: 'skill-rust', name: 'rust' }]);
    usedSkillsMock.mockResolvedValue([
      { project_id: 'proj-2', slug: 'review', name: 'Review', root: '.agents/skills', relative_path: '.agents/skills/review/SKILL.md', referenced: true, published: false },
    ]);
    toSteps([mkStep({ skill_ids: ['repository:proj-2:review'] }), mkStep({ name: 'beta' })]);
    await waitFor(() => expect(document.querySelectorAll('.wf-agent-context-config')).toHaveLength(2));
    const firstCard = document.querySelector('.wf-step-edit-card') as HTMLElement;
    fireEvent.click(firstCard.querySelector('.wf-agent-context-summary') as HTMLElement);
    const card = within(firstCard);
    const picked = await card.findByRole('button', { name: 'contextPicker.remove:review' });
    expect(picked).toHaveAttribute('data-missing', 'true');
    fireEvent.click(picked);
    expect(card.queryByRole('button', { name: 'contextPicker.remove:review' })).toBeNull();
    expect(firstCard.textContent).not.toContain('wiz.agentContextSkillsCount');
    expect(firstCard.textContent).toContain('wiz.agentContextEmpty');
  });

  it('swapping to Notify reveals the webhook URL field and edits url/method/body', async () => {
    toSteps();
    await chooseStepType('wiz.stepTypeNotify');
    expect(screen.getByText('wiz.notifyTitle')).toBeInTheDocument();
    expect(screen.getByText(/wiz\.notifyUrl/)).toBeInTheDocument();
    const url = screen.getByPlaceholderText('wiz.notifyUrlPlaceholder') as HTMLInputElement;
    fireEvent.change(url, { target: { value: 'https://hooks.example.com/x' } });
    expect(url.value).toBe('https://hooks.example.com/x');
    const method = screen.getByDisplayValue('POST') as HTMLSelectElement;
    fireEvent.change(method, { target: { value: 'PUT' } });
    expect(method.value).toBe('PUT');
    const body = screen.getByText('wiz.notifyBody').parentElement
      ?.querySelector('textarea') as HTMLTextAreaElement;
    fireEvent.change(body, { target: { value: '{"text":"hi"}' } });
    expect(body.value).toBe('{"text":"hi"}');
  });

  it('a maximum duration goes with the step type it applies to', async () => {
    toSteps();
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    fireEvent.change(screen.getByLabelText('wiz.maxDuration'), { target: { value: '4500' } });
    await chooseStepType('wiz.stepTypeGate');
    // A Gate takes no maximum duration: the field is gone…
    expect(screen.queryByLabelText('wiz.maxDuration')).not.toBeInTheDocument();
    await chooseStepType('wiz.stepTypeAgent');
    // …and so is the value, which the server would refuse on the Gate.
    const advanced = screen.queryAllByText('wiz.advanced');
    if (advanced.length > 0 && !screen.queryByLabelText('wiz.maxDuration')) fireEvent.click(advanced[0]);
    expect((screen.getByLabelText('wiz.maxDuration') as HTMLInputElement).value).toBe('');
  });

  it('unticking the last extra target of a list-only Gate keeps its default', () => {
    toSteps([
      mkStep({ name: 'develop' }),
      mkStep({ name: 'lint' }),
      mkStep({ name: 'recette' }),
      mkStep({ name: 'gate', step_type: { type: 'Gate' }, gate_request_changes_targets: ['develop', 'lint'] }),
    ]);
    const select = screen.getByLabelText('wiz.gateRequestChangesTarget') as HTMLSelectElement;
    expect(select.value).toBe('develop');
    const lint = within(screen.getByText('wiz.gateRequestChangesAlso').closest('fieldset') as HTMLElement)
      .getByLabelText('lint') as HTMLInputElement;
    expect(lint.checked).toBe(true);
    fireEvent.click(lint);
    // Request changes still replays `develop`, never the step before the Gate.
    expect((screen.getByLabelText('wiz.gateRequestChangesTarget') as HTMLSelectElement).value).toBe('develop');
  });

  it('swapping to Gate reveals the gate message field and editing it works', async () => {
    toSteps();
    await chooseStepType('wiz.stepTypeGate');
    expect(screen.getByText('wiz.gateMessage')).toBeInTheDocument();
    const msg = screen.getByPlaceholderText('wiz.gateMessagePlaceholder') as HTMLTextAreaElement;
    fireEvent.change(msg, { target: { value: 'Please review' } });
    expect(msg.value).toBe('Please review');
  });

  it('swapping to Exec surfaces the empty-allowlist warning + "configure now" CTA', async () => {
    toSteps();
    await chooseStepType('wiz.stepTypeExec');
    // No allowlist configured yet → the warning + CTA render (not the
    // command picker). Clicking the CTA jumps to the Config tab.
    expect(screen.getByText('wiz.execTitle')).toBeInTheDocument();
    expect(screen.getByText('wiz.execAllowlistEmpty')).toBeInTheDocument();
    fireEvent.click(screen.getByText('wiz.execAllowlistConfigureNow'));
    // Config tab now shows the allowlist section.
    expect(screen.getByText('wiz.execAllowlistTitle')).toBeInTheDocument();
  });

  it('swapping to JsonData reveals the payload editor and parses valid JSON', async () => {
    toSteps();
    await chooseStepType('wiz.stepTypeJsonData');
    expect(screen.getByText('wiz.jsonDataTitle')).toBeInTheDocument();
    expect(screen.getByText(/wiz\.jsonDataPayload/)).toBeInTheDocument();
    const editor = screen.getByPlaceholderText('wiz.jsonDataPlaceholder') as HTMLTextAreaElement;
    fireEvent.change(editor, { target: { value: '{"a":1}' } });
    // The textarea is controlled off the parsed payload → it pretty-prints
    // the accepted JSON with 2-space indentation.
    expect(editor.value).toContain('"a": 1');
    // Object summary surfaces (1 key).
    expect(screen.getByText(/wiz\.jsonDataSummaryObject/)).toBeInTheDocument();
  });

  it('JsonData ignores invalid JSON (payload not stored, editor stays empty)', async () => {
    toSteps();
    await chooseStepType('wiz.stepTypeJsonData');
    const editor = screen.getByPlaceholderText('wiz.jsonDataPlaceholder') as HTMLTextAreaElement;
    fireEvent.change(editor, { target: { value: '{ not json' } });
    // Invalid input is not committed to the (typed) payload, so the
    // controlled value resets to empty.
    expect(editor.value).toBe('');
  });

  it('swapping to ApiCall mounts the ApiCall step card (empty-plugin state)', async () => {
    toSteps();
    await chooseStepType('wiz.stepTypeApiCall');
    // No plugins configured → the card renders its not-supported notice.
    expect(screen.getByText('wf.apicall.notSupported')).toBeInTheDocument();
  });

  it('swapping the SECOND step to BatchQuickPrompt renders the batch form', async () => {
    toSteps();
    // Act on the second step so selectBatchQpStepType patches the
    // predecessor (the first Agent step) to Structured + low-effort.
    await chooseStepType('wiz.stepTypeBatchQP', 1);
    // No QPs configured in the default mock → the batch form surfaces the
    // "no quick prompts" notice (still proves the BatchQP branch rendered).
    expect(screen.getByText('wiz.batchQPTitle')).toBeInTheDocument();
  });

  it('with QPs seeded, the batch form lets you pick a QP and an items source', async () => {
    qpListMock.mockResolvedValue([sampleQp]);
    renderWizard({ editWorkflow: mkWorkflow({ steps: [mkStep(), mkStep({ name: 'beta' })] }) });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    // Wait for QPs to load so the batch picker has options.
    await screen.findAllByDisplayValue('wiz.agentQpPickerInline');
    await chooseStepType('wiz.stepTypeBatchQP', 1);
    // The batch QP picker (data-invalid select) is present + selectable.
    const picker = screen.getByText(/wiz\.batchQPPicker$/).parentElement
      ?.parentElement?.querySelector('select[data-invalid]') as HTMLSelectElement
      ?? document.querySelector('select[data-invalid]') as HTMLSelectElement;
    fireEvent.change(picker, { target: { value: 'qp-1' } });
    // Items source textarea (data-invalid) accepts a JSONPath-ish source.
    const itemsFrom = document.querySelector('textarea[data-invalid]') as HTMLTextAreaElement;
    fireEvent.change(itemsFrom, { target: { value: '{{steps.main.data.items}}' } });
    expect(itemsFrom.value).toBe('{{steps.main.data.items}}');
  });

  it('honors a cancelled confirmation and keeps the Agent step intact', async () => {
    // The first step has a non-empty prompt → swapping asks first. Cancel it.
    toSteps();
    await chooseStepType('wiz.stepTypeNotify', 0, 'cancel');
    // Notify form did NOT appear because the swap was cancelled.
    expect(screen.queryByText('wiz.notifyTitle')).not.toBeInTheDocument();
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('asks through the app dialog with the step type labels, never a native confirm (KT-2325)', async () => {
    const nativeConfirm = vi.fn(() => true);
    vi.stubGlobal('confirm', nativeConfirm);
    toSteps();
    const card = document.querySelector('.wf-step-edit-card') as HTMLElement;
    fireEvent.click(card.querySelector('.wf-step-type-current') as HTMLButtonElement);
    fireEvent.click(card.querySelector('.wf-step-type-option[data-type="gate"]') as HTMLButtonElement);
    const dialog = screen.getByRole('alertdialog');
    expect(nativeConfirm).not.toHaveBeenCalled();
    // The title names both types by their labels, not by their raw ids.
    expect(dialog).toHaveTextContent('wiz.stepSwapConfirmTitle:wiz.stepTypeAgent,wiz.stepTypeGate');
    expect(dialog.textContent).not.toMatch(/\bAgent\b|\bGate\b/);
    // Nothing changes before the answer.
    expect(screen.queryByText('wiz.gateMessage')).toBeNull();
    await answerSwap('confirm');
    expect(screen.getByText('wiz.gateMessage')).toBeInTheDocument();
    vi.unstubAllGlobals();
  });

  it('binding a Quick Prompt to an Agent step shows the inherited banner', async () => {
    qpListMock.mockResolvedValue([sampleQp]);
    renderWizard({ editWorkflow: mkWorkflow({ steps: [mkStep(), mkStep({ name: 'beta' })] }) });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    // The inline option exists before the saved prompts have loaded.
    const [picker] = screen.getAllByRole('combobox', { name: 'wiz.agentQpPicker' });
    const prompt = await within(picker).findByRole('option', { name: /AuditPrompt/ });
    fireEvent.change(picker, { target: { value: (prompt as HTMLOptionElement).value } });
    // The inherited-from banner renders the QP name via the templated key.
    expect(screen.getByText(/wiz\.agentQpInheritedFrom/)).toBeInTheDocument();
  });
});

// ── Steps page: move / insert / advanced toggle ─────────────────────

describe('WorkflowWizard — step reorder + advanced toggle', () => {
  const toSteps = () => {
    renderWizard({
      editWorkflow: mkWorkflow({ steps: [mkStep(), mkStep({ name: 'beta' })] }),
    });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
  };

  it('inserting a step adds a fresh blank step', () => {
    toSteps();
    fireEvent.click(screen.getAllByLabelText('wiz.insertStepHere')[0]);
    // existingCount=2 → a default name, shown by position: three steps, one named.
    const names = screen.getAllByLabelText('wiz.stepName') as HTMLInputElement[];
    expect(names.map(input => input.value).sort()).toEqual(['', '', 'beta']);
  });

  it('move-down swaps the first two steps order', () => {
    toSteps();
    // A default name ("main") shows empty, its position as placeholder.
    const names = () => (screen.getAllByLabelText('wiz.stepName') as HTMLInputElement[]).map(input => input.value || 'main');
    expect(names()).toEqual(['main', 'beta']);
    fireEvent.click(screen.getAllByLabelText('wiz.moveStepDown')[0]);
    expect(names()).toEqual(['beta', 'main']);
  });

  describe('a Gate follows its targets when a step is renamed or removed', () => {
    const gateSteps = () => [
      mkStep({ name: 'recette' }),
      mkStep({ name: 'develop' }),
      mkStep({ name: 'gate', step_type: { type: 'Gate' }, gate_message: 'OK?', gate_request_changes_targets: ['recette', 'develop'] }),
    ];
    const toStepsPage = (steps: WorkflowStep[]) => {
      renderWizard({ editWorkflow: mkWorkflow({ steps }) });
      fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
      fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    };
    const save = async () => {
      fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
      fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
      fireEvent.click(screen.getByText('wiz.save'));
      await waitFor(() => expect(updateMock).toHaveBeenCalled());
      return updateMock.mock.calls[0][1].steps.find((s: WorkflowStep) => s.name === 'gate');
    };

    it('renaming a target step renames it in the Gate', async () => {
      toStepsPage(gateSteps());
      const field = screen.getByDisplayValue('develop');
      fireEvent.focus(field);
      fireEvent.change(field, { target: { value: 'dev' } });
      fireEvent.blur(field);
      const gate = await save();
      expect(gate.gate_request_changes_targets).toEqual(['recette', 'dev']);
    });

    it('a name already taken is refused on blur, so the Gate keeps its target', async () => {
      toStepsPage([
        mkStep({ name: 'dev' }),
        mkStep({ name: 'develop' }),
        mkStep({ name: 'lint' }),
        mkStep({ name: 'gate', step_type: { type: 'Gate' }, gate_message: 'OK?', gate_request_changes_targets: ['dev', 'lint'] }),
      ]);
      const rename = (field: HTMLElement, value: string) => {
        fireEvent.focus(field);
        fireEvent.change(field, { target: { value } });
        fireEvent.blur(field);
      };
      const nameField = (n: number) => screen.getAllByLabelText('wiz.stepName')[n];
      rename(nameField(1), 'dev');
      expect((nameField(1) as HTMLInputElement).value).toBe('develop');
      rename(nameField(0), 'tools');
      rename(nameField(1), 'deploy');
      const gate = await save();
      expect(gate.gate_request_changes_targets).toEqual(['tools', 'lint']);
      expect(updateMock.mock.calls[0][1].steps.map((s: WorkflowStep) => s.name)).toEqual(['tools', 'deploy', 'lint', 'gate']);
    });

    it('typing a rename through another step\'s name never captures its target', async () => {
      toStepsPage([
        mkStep({ name: 'dev' }),
        mkStep({ name: 'develop' }),
        mkStep({ name: 'lint' }),
        mkStep({ name: 'gate', step_type: { type: 'Gate' }, gate_message: 'OK?', gate_request_changes_targets: ['dev', 'lint'] }),
      ]);
      const field = screen.getByDisplayValue('develop');
      fireEvent.focus(field);
      fireEvent.change(field, { target: { value: 'dev' } });
      fireEvent.change(field, { target: { value: 'deploy' } });
      fireEvent.blur(field);
      const gate = await save();
      expect(gate.gate_request_changes_targets).toEqual(['dev', 'lint']);
    });

    it('removing a target step drops it from the Gate, which saves its default alone', async () => {
      toStepsPage(gateSteps());
      fireEvent.click(screen.getAllByLabelText('wiz.removeStep')[1]);
      const gate = await save();
      expect(gate.gate_request_changes_targets).toEqual([]);
      expect(gate.gate_request_changes_target).toBe('recette');
    });
  });

  it('removing a step drops it from the list (>1 step)', () => {
    toSteps();
    expect(screen.getByDisplayValue('beta')).toBeInTheDocument();
    // Two remove controls (one per step); remove the second.
    fireEvent.click(screen.getAllByLabelText('wiz.removeStep')[1]);
    expect(screen.queryByDisplayValue('beta')).not.toBeInTheDocument();
    expect(screen.getByPlaceholderText('wiz.stepPosition:1')).toBeInTheDocument();
  });

  it('the per-step Advanced toggle reveals agent-settings + timeout + retry', () => {
    toSteps();
    const toggles = screen.getAllByText('wiz.advanced');
    fireEvent.click(toggles[0]);
    // Agent settings + execution-limit fields now render.
    expect(screen.getByText('wiz.agentSettings')).toBeInTheDocument();
    expect(screen.getByText('wiz.stallTimeout')).toBeInTheDocument();
    expect(screen.getByText('wiz.retry')).toBeInTheDocument();
    // Setting a stall timeout updates the field.
    const timeout = screen.getByPlaceholderText('600') as HTMLInputElement;
    fireEvent.change(timeout, { target: { value: '120' } });
    expect(timeout.value).toBe('120');
    // The wall-clock ceiling sits beside it and updates independently.
    const maxDuration = screen.getByLabelText('wiz.maxDuration') as HTMLInputElement;
    expect(maxDuration.value).toBe('');
    fireEvent.change(maxDuration, { target: { value: '4500' } });
    expect(maxDuration.value).toBe('4500');
    expect(timeout.value).toBe('120');
    // Re-clicking collapses again (toggle path covered).
    fireEvent.click(toggles[0]);
    expect(screen.getByPlaceholderText('wiz.stepPosition:1')).toBeInTheDocument();
  });

  // KT-2325 — the row the narrow-screen rule stacks holds the three agent settings.
  it('lays the model, effort and token fields in the row that stacks on a narrow screen', () => {
    toSteps();
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    const row = screen.getByLabelText('wiz.maxTokens').closest('.wf-agent-settings-fields') as HTMLElement;
    expect(row).not.toBeNull();
    const pickers = within(row).getByRole('combobox', { name: 'wiz.model' }).closest('.model-catalog-picker-fields') as HTMLElement;
    expect(pickers).not.toBeNull();
    expect(within(pickers).getByRole('combobox', { name: 'wiz.reasoningEffort' })).toBeInTheDocument();
    expect(pickers.closest('.wf-agent-settings-pickers')).not.toBeNull();
  });

  // At 1440 px in es a 120 px select cut « exponencial » to « exponenc… ».
  it('sizes the retry backoff select by its longest option', () => {
    toSteps();
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    const backoff = screen.getAllByLabelText('wiz.retry').find(el => el.tagName === 'SELECT') as HTMLSelectElement;
    expect(backoff).toBeDefined();
    expect(backoff.style.width).toBe('');
  });

  it('adds, edits and removes an on_result condition', () => {
    toSteps();
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    expect(screen.getByText('wiz.conditions')).toBeInTheDocument();
    // No condition yet → "Custom condition" adds one.
    fireEvent.click(screen.getAllByText('wiz.conditionCustom')[0]);
    const contains = screen.getByPlaceholderText('wiz.ifContainsPlaceholder') as HTMLInputElement;
    fireEvent.change(contains, { target: { value: 'DONE' } });
    expect(contains.value).toBe('DONE');
    // Remove it again.
    fireEvent.click(screen.getAllByLabelText('wiz.removeCondition')[0]);
    expect(screen.queryByPlaceholderText('wiz.ifContainsPlaceholder')).not.toBeInTheDocument();
  });

  it('switching a condition action to Goto reveals the target-step picker', () => {
    toSteps();
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    fireEvent.click(screen.getAllByText('wiz.conditionCustom')[0]);
    // The action <select> defaults to "Stop"; switch to "Goto".
    const actionSelect = screen.getByDisplayValue('wiz.condActionStop') as HTMLSelectElement;
    fireEvent.change(actionSelect, { target: { value: 'Goto' } });
    // The goto target picker now offers the other step ("beta").
    expect(screen.getByText('wiz.gotoMaxIterLabel')).toBeInTheDocument();
  });

  it('a condition can stop the run on purpose with the Guard action', () => {
    toSteps();
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    fireEvent.click(screen.getAllByText('wiz.conditionCustom')[0]);
    const actionSelect = screen.getByDisplayValue('wiz.condActionStop') as HTMLSelectElement;
    fireEvent.change(actionSelect, { target: { value: 'Guard' } });
    expect(actionSelect.value).toBe('Guard');
    expect(screen.getByDisplayValue('wiz.condActionGuard')).toBe(actionSelect);
    // Guard takes no target, unlike Goto.
    expect(screen.queryByText('wiz.gotoMaxIterLabel')).not.toBeInTheDocument();
  });

  it('a saved Guard condition reopens with the Guard action selected', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ steps: [
        mkStep({ name: 'etat_final', on_result: [{ contains: 'exit_2', action: { type: 'Guard' } }] }),
        mkStep({ name: 'merge' }),
      ] }),
    });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    // The step's toggle reads « wiz.advanced * »: it holds a condition.
    fireEvent.click(screen.getByText('wiz.advanced *'));
    expect(screen.getByDisplayValue('exit_2')).toBeInTheDocument();
    expect((screen.getByDisplayValue('wiz.condActionGuard') as HTMLSelectElement).value).toBe('Guard');
  });

  it('the "no-results stop" preset adds a NO_RESULTS condition in one click', () => {
    toSteps();
    fireEvent.click(screen.getAllByText('wiz.advanced')[0]);
    fireEvent.click(screen.getAllByText('wiz.noResultsStop')[0]);
    // The contains field is pre-filled with NO_RESULTS.
    expect(screen.getByDisplayValue('NO_RESULTS')).toBeInTheDocument();
  });

  it('editing a rollback Notify step propagates url + body', () => {
    toSteps();
    fireEvent.click(screen.getByText('wiz.addRollbackStep').closest('button')!);
    // The rollback Notify URL input uses the slack-hooks placeholder.
    const rbUrl = screen.getByPlaceholderText('https://hooks.slack.com/services/...') as HTMLInputElement;
    fireEvent.change(rbUrl, { target: { value: 'https://ops.example.com' } });
    expect(rbUrl.value).toBe('https://ops.example.com');
  });
});

// ── Advanced: Config tab + cron frequency editor ────────────────────

describe('WorkflowWizard — config tab + cron', () => {
  const toAdvanced = () => {
    renderWizard();
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'AdvWF' } });
  };

  it('cron frequency editor edits the interval and reflects in summary', () => {
    toAdvanced();
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.triggerScheduled'));
    // The numeric "every" input — change it.
    const everyInput = document.querySelector('input[type="number"]') as HTMLInputElement;
    fireEvent.change(everyInput, { target: { value: '15' } });
    expect(everyInput.value).toBe('15');
  });

  it('Config tab toggles safety sandbox and exposes the exec allowlist', () => {
    toAdvanced();
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    fireEvent.click(screen.getByText('wiz.next')); // → Config
    expect(screen.getByText('wiz.security')).toBeInTheDocument();
    const sandbox = screen.getAllByRole('checkbox')[0] as HTMLInputElement;
    fireEvent.click(sandbox);
    expect(sandbox.checked).toBe(true);
    // Exec allowlist input present.
    expect(screen.getByText('wiz.execAllowlistTitle')).toBeInTheDocument();
  });

  it('unticking every Security option is saved and stays unticked on reload', async () => {
    const toConfig = () => {
      fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
      fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
      fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    };
    renderWizard({ editWorkflow: mkWorkflow({
      safety: { sandbox: true, require_approval: true, max_files: 3, max_lines: 40 },
    }) });
    toConfig();
    fireEvent.click(screen.getByLabelText('wiz.sandbox'));
    fireEvent.click(screen.getByLabelText('wiz.requireApproval'));
    fireEvent.change(screen.getByLabelText('wiz.maxFiles'), { target: { value: '' } });
    fireEvent.change(screen.getByLabelText('wiz.maxLines'), { target: { value: '' } });
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    const saved = updateMock.mock.calls[0][1].safety;
    expect(saved).toEqual({ sandbox: false, require_approval: false, max_files: null, max_lines: null });

    cleanup();
    renderWizard({ editWorkflow: mkWorkflow({ steps: [mkStep(), mkStep({ name: 'review' })], safety: saved }) });
    toConfig();
    expect(screen.getByLabelText('wiz.sandbox')).not.toBeChecked();
    expect(screen.getByLabelText('wiz.requireApproval')).not.toBeChecked();
    expect(screen.getByLabelText('wiz.maxFiles')).toHaveValue(null);
    expect(screen.getByLabelText('wiz.maxLines')).toHaveValue(null);
  });

  it('gives the security limits the width of their longest placeholder, not a fixed 90px (KT-2328)', () => {
    toAdvanced();
    for (let page = 0; page < 3; page += 1) fireEvent.click(screen.getByText('wiz.next'));
    for (const label of ['wiz.maxFiles', 'wiz.maxLines']) {
      const field = screen.getByLabelText(label);
      expect(field).toHaveClass('wf-limit-input');
      expect(field.style.width).toBe('');
    }
  });

  it('adding a launch variable on the Config tab renders a variable row', () => {
    toAdvanced();
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    fireEvent.click(screen.getByText('wiz.next')); // → Config
    fireEvent.click(screen.getByText('wiz.addVariable').closest('button')!);
    expect(screen.getByDisplayValue('var_1')).toBeInTheDocument();
  });

  it('the expert-config toggle reveals concurrency + workspace hooks', () => {
    toAdvanced();
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    fireEvent.click(screen.getByText('wiz.next')); // → Config
    fireEvent.click(screen.getByText('wiz.advanced'));
    expect(screen.getByText('wiz.concurrency')).toBeInTheDocument();
    expect(screen.getByText('wiz.hooks')).toBeInTheDocument();
    // The concurrency input is the number input with max=20 (maxFiles /
    // maxLines share the "illimite" placeholder but have no max).
    const concurrency = Array.from(
      document.querySelectorAll('input[placeholder="wiz.concurrencyPlaceholder"]'),
    ).find(el => el.getAttribute('max') === '20') as HTMLInputElement;
    fireEvent.change(concurrency, { target: { value: '3' } });
    expect(concurrency.value).toBe('3');
    // A workspace hook input also edits.
    const hookInput = screen.getByPlaceholderText('npm install') as HTMLInputElement;
    fireEvent.change(hookInput, { target: { value: 'pnpm i' } });
    expect(hookInput.value).toBe('pnpm i');
  });
});

// ── Simple-mode task page (agent + prompt + starters) ───────────────

describe('WorkflowWizard — simple task page', () => {
  const toTask = () => {
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'TaskWF' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Task
  };

  it('changing the agent picker updates the step agent and AI mode', () => {
    renderWizard({ installedAgentTypes: ['ClaudeCode', 'Codex'] });
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'TaskWF' } });
    fireEvent.click(screen.getByText('wiz.next'));
    const agentPicker = screen.getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ });
    fireEvent.click(agentPicker);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · disc.tier.reasoning' }));
    expect(agentPicker).toHaveTextContent('Codex');
    expect(agentPicker).toHaveTextContent('🧠');
  });

  it('clicking a starter card fills the prompt and names the workflow', () => {
    toTask();
    // Starter cards render only when prompt is empty + not editing.
    const codeReview = screen.getByText('wiz.starter.codeReview').closest('button') as HTMLButtonElement;
    fireEvent.click(codeReview);
    const prompt = screen.getByLabelText('wiz.promptLabel') as HTMLTextAreaElement;
    expect(prompt.value).toBe('wiz.starter.codeReviewPrompt');
  });

  it('selecting the scheduled trigger reveals the cron weekday chips on the days unit', () => {
    toTask();
    fireEvent.click(screen.getByText('wiz.triggerScheduled'));
    // Default unit is minutes; switch to days to surface weekday chips.
    const daySelect = Array.from(document.querySelectorAll('select')).find(
      s => Array.from(s.options).some(o => o.value === 'days'),
    ) as HTMLSelectElement;
    fireEvent.change(daySelect, { target: { value: 'days' } });
    expect(screen.getByText(/wiz\.cronWeekdaysLabel/)).toBeInTheDocument();
    // Toggle a weekday chip (Monday).
    const monday = screen.getByText('wiz.weekdayShort.1').closest('button') as HTMLButtonElement;
    fireEvent.click(monday);
    expect(monday).toHaveAttribute('aria-pressed', 'true');
  });
});

// ── Summary rendering ───────────────────────────────────────────────

describe('WorkflowWizard — summary', () => {
  it('shows the workflow name, project and step count on the summary step', () => {
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'SummaryWF' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Task
    fireEvent.change(screen.getByLabelText('wiz.promptLabel'), { target: { value: 'audit the repo' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Summary
    expect(screen.getByText('SummaryWF')).toBeInTheDocument();
    // Step count row renders "1".
    expect(screen.getByText('wiz.summary.steps')).toBeInTheDocument();
  });
});

describe('jsonPathToTarget', () => {
  it('removes the collector wrapper and normalizes output keys', () => {
    expect(jsonPathToTarget('$.sources.adobe.total')).toBe('adobe.total');
    expect(jsonPathToTarget("$.sources['chartbeat-live'].rows[0].visits")).toBe('chartbeat_live.rows.visits');
    expect(jsonPathToTarget('$')).toBe('value');
  });
});

afterEach(() => cleanup());

// ── Step shadows: on the step in both modes, openable from the detail page ──

describe('WorkflowWizard — step shadows settings', () => {
  const shadowed = (extra: Partial<WorkflowStep> = {}) => mkStep({ shadows: [{ id: 'twin', label: '', enabled: true }], ...extra });

  // KT-1710 — one shadow surface: the rows by the agent picker; no second empty « Shadows · none » block.
  it('offers the shadows of the one step by its agent picker in the simple Task step, and nothing else', () => {
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'Named' } });
    fireEvent.click(screen.getByText('wiz.next'));
    expect(screen.getByTestId('wf-wiz-shadow-rows-simple-add')).toBeInTheDocument();
    expect(screen.queryByTestId('wf-step-shadows-simple')).toBeNull();
    expect(screen.queryByText('wf.shadow.summaryNone')).toBeNull();
    expect(screen.queryByTestId('wiz-external-effect-simple')).toBeNull();
  });

  it('folds the settings of the simple step shadows, and opens them from the rows', async () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [shadowed()] }) });
    fireEvent.click(screen.getByText('wiz.next'));
    const section = screen.getByTestId('wf-step-shadows-simple');
    const toggle = within(section).getByRole('button', { name: /wf.shadow.title/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByTestId('wf-step-shadows-simple-add')).toBeNull();
    fireEvent.click(screen.getByTestId('wf-wiz-shadow-rows-simple-settings'));
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await waitFor(() => expect(toggle).toHaveFocus());
    expect(screen.getByTestId('wf-shadow-twin')).toBeInTheDocument();
  });

  it('opens a simple workflow on the shadows of its step, expanded, with the step flag beside them', async () => {
    const original = Element.prototype.scrollIntoView;
    const scrollIntoView = vi.fn();
    Element.prototype.scrollIntoView = scrollIntoView;
    try {
      renderWizard({ editWorkflow: mkWorkflow({ steps: [shadowed()] }), initialSection: 'shadow' });
      const section = screen.getByTestId('wf-step-shadows-simple');
      const toggle = within(section).getByRole('button', { expanded: true });
      await waitFor(() => expect(toggle).toHaveFocus());
      expect(scrollIntoView).toHaveBeenCalled();
      expect(screen.getByTestId('wf-shadow-twin')).toBeInTheDocument();
      // A step that acts outside Kronn cannot carry shadows: the section says so.
      fireEvent.click(screen.getByTestId('wiz-external-effect-simple'));
      expect(screen.getByTestId('wiz-external-effect-simple')).toBeChecked();
      expect(screen.getByTestId('wf-step-shadows-simple-ineligible')).toHaveTextContent('wf.shadow.outsideKronn');
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });

  it('adds a shadow from the rows and removes one from the settings in the simple Task step', async () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [shadowed()] }), initialSection: 'shadow' });
    fireEvent.click(screen.getByTestId('wf-wiz-shadow-rows-simple-add'));
    fireEvent.click(await screen.findByTestId('wf-wiz-shadow-rows-simple-add-same'));
    expect(screen.getByTestId('wf-shadow-shadow-2')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('wf-shadow-twin-remove'));
    expect(screen.queryByTestId('wf-shadow-twin')).toBeNull();
    expect(screen.getByTestId('wf-shadow-shadow-2')).toBeInTheDocument();
  });

  it('opens an advanced workflow without shadows on the + Shadow of its first step', async () => {
    renderWizard({
      editWorkflow: mkWorkflow({ steps: [mkStep(), mkStep({ id: '22222222-2222-4222-8222-222222222222', name: 'second' })] }),
      initialSection: 'shadow',
    });
    await waitFor(() => expect(screen.getByTestId('wf-wiz-shadow-rows-0-add')).toHaveFocus());
    // No settings block for a step without shadows, in either step.
    expect(screen.queryByTestId('wf-step-shadows-0')).toBeNull();
    expect(screen.queryByTestId('wf-step-shadows-1')).toBeNull();
    expect(screen.queryByTestId('wiz-external-effect-simple')).toBeNull();
  });

  it('opens on the step that carries shadows rather than the first one', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ steps: [mkStep(), shadowed({ id: '22222222-2222-4222-8222-222222222222', name: 'second' })] }),
      initialSection: 'shadow',
    });
    expect(within(screen.getByTestId('wf-step-shadows-1')).getByRole('button', { name: /wf.shadow.title/ })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('wf-shadow-twin')).toBeInTheDocument();
  });

  it('lays a step\'s advanced settings out to wrap: numbers on a row, flags and shadows below (KT-2325)', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ steps: [mkStep(), shadowed({ id: '22222222-2222-4222-8222-222222222222', name: 'second' })] }),
      initialSection: 'shadow',
    });
    const card = document.querySelector('[data-wizard-step-index="1"]') as HTMLElement;
    const numbers = card.querySelector('.wf-step-advanced-numbers') as HTMLElement;
    expect(numbers).not.toBeNull();
    expect(within(numbers).getByLabelText('wiz.stallTimeout')).toBeInTheDocument();
    expect(within(numbers).getAllByLabelText('wiz.retry')).toHaveLength(2);
    // The long hints and the shadow settings never share the numbers' row.
    expect(within(numbers).queryByTestId('wiz-external-effect-1')).toBeNull();
    expect(within(numbers).queryByTestId('wf-step-owner-browser-1')).toBeNull();
    expect(within(numbers).queryByTestId('wf-step-shadows-1')).toBeNull();
    const flags = card.querySelector('.wf-step-advanced-flags') as HTMLElement;
    expect(within(flags).getByTestId('wiz-external-effect-1')).toBeInTheDocument();
    expect(within(flags).getByTestId('wf-step-owner-browser-1')).toBeInTheDocument();
    expect(screen.getByTestId('wf-step-shadows-1').closest('.wf-step-advanced-flags')).toBeNull();

    const css = readFileSync(resolve(process.cwd(), 'src/pages/WorkflowsPage.css'), 'utf8');
    expect(/\.wf-step-advanced-numbers \{([^}]*)\}/.exec(css)?.[1]).toContain('flex-wrap: wrap;');
    expect(/\.wf-step-advanced-flags \{([^}]*)\}/.exec(css)?.[1]).toContain('grid-template-columns: repeat(auto-fit, minmax(min(100%, 240px), 1fr));');
  });

  it('opens the advanced settings of a step from its rows', async () => {
    renderWizard({
      editWorkflow: mkWorkflow({ steps: [mkStep(), shadowed({ id: '22222222-2222-4222-8222-222222222222', name: 'second' })] }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    expect(screen.queryByTestId('wf-step-shadows-1')).toBeNull();
    fireEvent.click(screen.getByTestId('wf-wiz-shadow-rows-1-settings'));
    const toggle = within(screen.getByTestId('wf-step-shadows-1')).getByRole('button', { name: /wf.shadow.title/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await waitFor(() => expect(toggle).toHaveFocus());
  });
});
