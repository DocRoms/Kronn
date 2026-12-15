// 0.8.5 — QuickPromptForm bindings (skills · profiles · directives).
//
// Pins the new binding pickers added by Phase 2:
//   - hidden when no catalogs are provided (graceful degradation)
//   - rendered when at least one catalog is non-empty
//   - accordion: only one section open at a time
//   - chip click toggles selection; submit forwards the picked ids in
//     skill_ids / profile_ids / directive_ids on the save payload
//
// Mocks the api module + uses I18nProvider so the picker labels resolve.

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import { I18nProvider } from '../../../lib/I18nContext';
import type { ReactElement } from 'react';
import type { Skill, AgentProfile, Directive, Project } from '../../../types/generated';

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});

import { QuickPromptForm } from '../QuickPromptForm';

const wrap = (ui: ReactElement) => render(<I18nProvider>{ui}</I18nProvider>);

const sampleSkills: Skill[] = [
  { id: 's1', name: 'Security', description: 'Sec audit', icon: '🔒', category: 'Domain', content: '', is_builtin: true, token_estimate: 100, license: null } as Skill,
  { id: 's2', name: 'Perf',     description: 'Perf audit', icon: '⚡', category: 'Domain', content: '', is_builtin: true, token_estimate: 100, license: null } as Skill,
];
const sampleProfiles: AgentProfile[] = [
  { id: 'p1', name: 'coder', persona_name: 'Codeur', role: 'Senior dev', avatar: '🧑‍💻', color: '#c8ff00', category: 'Technical', persona_prompt: '', is_builtin: true, token_estimate: 200 } as AgentProfile,
];
const sampleDirectives: Directive[] = [
  { id: 'd1', name: 'concise', description: 'Be brief', icon: '✂️', category: 'Output', content: '', is_builtin: true, token_estimate: 50 } as Directive,
];

beforeEach(() => { vi.clearAllMocks(); });

describe('QuickPromptForm bindings (0.8.5)', () => {
  it('lists only project-available environment names and inserts the recommended syntax', async () => {
    const apiMod = await import('../../../lib/api');
    (apiMod.mcps.projectEnvironmentNames as ReturnType<typeof vi.fn>)
      .mockResolvedValueOnce(['API_TOKEN', 'GLOBAL_TOKEN']);
    wrap(
      <QuickPromptForm
        editPrompt={{
          id: 'qp-env', name: 'Environment', icon: '⚡', prompt_template: 'Inspect ',
          pinned: false, variables: [], agent: 'ClaudeCode', project_id: 'project-1',
          skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', description: '',
          created_at: new Date().toISOString(), updated_at: new Date().toISOString(),
        }}
        projects={[]}
        onSave={vi.fn()}
        onCancel={() => {}}
      />
    );

    expect(apiMod.mcps.projectEnvironmentNames).not.toHaveBeenCalled();
    const toggle = screen.getByTestId('qp-environment-toggle');
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle);
    await screen.findByRole('button', { name: 'API_TOKEN' });
    expect(screen.getByRole('button', { name: 'API_TOKEN' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'GLOBAL_TOKEN' })).toBeInTheDocument();
    expect(apiMod.mcps.projectEnvironmentNames).toHaveBeenCalledWith('project-1');

    const search = screen.getByRole('searchbox');
    fireEvent.change(search, { target: { value: 'api_' } });
    expect(screen.queryByText('GLOBAL_TOKEN')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'API_TOKEN' }));
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByDisplayValue('Inspect {{env.API_TOKEN}}')).toBeInTheDocument();
  });

  it('clears stale environment names across project changes, clears, and failed requests', async () => {
    const apiMod = await import('../../../lib/api');
    let resolveInitialA!: (names: string[]) => void;
    let resolveDelayedB!: (names: string[]) => void;
    let resolveLatestA!: (names: string[]) => void;
    let rejectB!: (reason?: unknown) => void;
    const initialA = new Promise<string[]>(resolve => { resolveInitialA = resolve; });
    const delayedB = new Promise<string[]>(resolve => { resolveDelayedB = resolve; });
    const latestA = new Promise<string[]>(resolve => { resolveLatestA = resolve; });
    const failedB = new Promise<string[]>((_resolve, reject) => { rejectB = reject; });
    (apiMod.mcps.projectEnvironmentNames as ReturnType<typeof vi.fn>)
      .mockImplementationOnce(() => initialA)
      .mockImplementationOnce(() => delayedB)
      .mockImplementationOnce(() => latestA)
      .mockImplementationOnce(() => failedB);
    wrap(
      <QuickPromptForm
        editPrompt={{
          id: 'qp-env-race', name: 'Environment', icon: '⚡', prompt_template: '',
          pinned: false, variables: [], agent: 'ClaudeCode', project_id: 'project-a',
          skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', description: '',
          created_at: new Date().toISOString(), updated_at: new Date().toISOString(),
        }}
        projects={[
          { id: 'project-a', name: 'Project A', path: '/tmp/a' } as Project,
          { id: 'project-b', name: 'Project B', path: '/tmp/b' } as Project,
        ]}
        onSave={vi.fn()}
        onCancel={() => {}}
      />
    );

    const open = () => fireEvent.click(screen.getByTestId('qp-environment-toggle'));
    open();
    await act(async () => { resolveInitialA(['A_TOKEN']); });
    await waitFor(() => expect(screen.getByRole('button', { name: 'A_TOKEN' })).toBeInTheDocument());

    const picker = screen.getByTestId('qp-project-picker');
    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'Project B' }));
    expect(screen.queryByTestId('qp-environment-variables')).toBeNull();

    open();
    // Switch back before B settles. Its late response must not repopulate
    // the current A project.
    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'Project A' }));
    open();
    await act(async () => { resolveDelayedB(['B_TOKEN']); });
    expect(screen.queryByText('A_TOKEN')).toBeNull();
    expect(screen.queryByRole('button', { name: 'B_TOKEN' })).toBeNull();
    await act(async () => { resolveLatestA(['A_TOKEN']); });
    await waitFor(() => expect(screen.getByRole('button', { name: 'A_TOKEN' })).toBeInTheDocument());
    expect(screen.queryByRole('button', { name: 'B_TOKEN' })).toBeNull();

    fireEvent.click(screen.getByTestId('qp-project-picker').parentElement!.querySelector('button')!);
    expect(screen.queryByTestId('qp-environment-variables')).toBeNull();

    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'Project B' }));
    expect(screen.queryByTestId('qp-environment-variables')).toBeNull();
    open();
    await act(async () => { rejectB(new Error('request failed')); });
    const panel = screen.getByTestId('qp-environment-variables');
    expect(panel).not.toHaveTextContent('A_TOKEN');
    (apiMod.mcps.projectEnvironmentNames as ReturnType<typeof vi.fn>).mockResolvedValueOnce([]);
    await act(async () => { fireEvent.click(panel.querySelector('button')!); });
    expect(screen.getByRole('status')).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'Escape' });
    expect(screen.queryByTestId('qp-environment-variables')).toBeNull();
  });

  it('hides the bindings block when no catalogs are provided', () => {
    wrap(
      <QuickPromptForm
        projects={[]}
        onSave={vi.fn()}
        onCancel={() => {}}
      />
    );
    expect(screen.queryByTestId('qp-bindings')).toBeNull();
  });

  it('renders the bindings block with the shared picker, one section per non-empty catalog (KT-1924)', () => {
    wrap(
      <QuickPromptForm
        projects={[]}
        skills={sampleSkills}
        profiles={sampleProfiles}
        directives={sampleDirectives}
        onSave={vi.fn()}
        onCancel={() => {}}
      />
    );
    expect(screen.getByTestId('qp-bindings')).toBeInTheDocument();
    const bindings = screen.getByTestId('qp-bindings');
    expect(bindings).not.toHaveAttribute('open');
    fireEvent.click(bindings.querySelector('summary')!);
    const picker = screen.getByTestId('qp-bindings-picker');
    expect(picker.querySelector('[data-section="skills"]')).not.toBeNull();
    expect(picker.querySelector('[data-section="profiles"]')).not.toBeNull();
    expect(picker.querySelector('[data-section="directives"]')).not.toBeNull();
  });

  it('one search filters every kind at once', () => {
    wrap(
      <QuickPromptForm
        projects={[]}
        skills={sampleSkills}
        profiles={sampleProfiles}
        directives={sampleDirectives}
        onSave={vi.fn()}
        onCancel={() => {}}
      />
    );
    const bindings = screen.getByTestId('qp-bindings');
    expect(bindings).not.toHaveAttribute('open');
    fireEvent.click(bindings.querySelector('summary')!);
    const picker = screen.getByTestId('qp-bindings-picker');
    fireEvent.change(picker.querySelector('input[type="search"]')!, { target: { value: 'brief' } });
    expect(picker.querySelector('[data-section="skills"]')).toBeNull();
    expect(picker.querySelector('[data-section="profiles"]')).toBeNull();
    expect(screen.getByRole('button', { name: /concise/i })).toBeInTheDocument();
  });

  it('forwards the picked skill / profile / directive ids on save', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    wrap(
      <QuickPromptForm
        projects={[]}
        skills={sampleSkills}
        profiles={sampleProfiles}
        directives={sampleDirectives}
        onSave={onSave}
        onCancel={() => {}}
      />
    );
    // Fill required fields (name + prompt template).
    const [iconInput, nameInput] = screen.getAllByRole('textbox');
    void iconInput; // keep the destructure positional
    fireEvent.change(nameInput, { target: { value: 'My QP' } });
    const promptArea = screen.getByPlaceholderText(/Analysez le ticket|Analyse the ticket|Analiza el ticket/i);
    fireEvent.change(promptArea, { target: { value: 'Hello {{name}}' } });

    fireEvent.click(screen.getByTestId('qp-bindings').querySelector('summary')!);
    // Pick one of each kind in the shared picker.
    fireEvent.click(screen.getByRole('button', { name: /Security/i }));
    fireEvent.click(screen.getByRole('button', { name: /Codeur|coder/i }));
    fireEvent.click(screen.getByRole('button', { name: /concise/i, pressed: false }));

    // Save.
    fireEvent.click(screen.getByRole('button', { name: /qp.save|Save|Enregistrer|Guardar/i }));

    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    const payload = onSave.mock.calls[0][0];
    expect(payload.skill_ids).toEqual(['s1']);
    expect(payload.profile_ids).toEqual(['p1']);
    expect(payload.directive_ids).toEqual(['d1']);
  });

  it('initial state respects editPrompt bindings', () => {
    wrap(
      <QuickPromptForm
        editPrompt={{
          id: 'qp-x', name: 'Edit me', icon: '⚡', prompt_template: 'foo',
          pinned: false,
          variables: [], agent: 'ClaudeCode',
          project_id: null,
          skill_ids: ['s1'], profile_ids: ['p1'], directive_ids: ['d1'],
          tier: 'default', description: '',
          created_at: new Date().toISOString(), updated_at: new Date().toISOString(),
        }}
        projects={[]}
        skills={sampleSkills}
        profiles={sampleProfiles}
        directives={sampleDirectives}
        onSave={vi.fn()}
        onCancel={() => {}}
      />
    );
    // The prefilled bindings read as picked chips, and the block counts them.
    const picked = screen.getByTestId('qp-bindings-picker').querySelector('[data-section="picked"]') as HTMLElement;
    expect(picked.querySelectorAll('button')).toHaveLength(3);
    expect(picked).toHaveTextContent('Security');
    expect(picked).toHaveTextContent('Codeur');
    expect(picked).toHaveTextContent('concise');
    expect(screen.getByTestId('qp-bindings').textContent).toMatch(/3/);
  });
});

// 0.8.6 phase 4 — Default model tier consumption (audit gap #2, 2026-05-22).
// Pin the strict-semantic contract :
//   - NEW QPs (no editPrompt) pre-fill from ServerConfig.default_model_tier
//   - EDITED QPs keep their saved tier (NEVER auto-bump on settings change)
// Without these tests, a refactor that swaps the order of the two effects
// could silently break either path : new QPs always-default, or edited QPs
// retroactively bumped to the new settings tier.

describe('QuickPromptForm — default model tier (0.8.6 phase 4)', () => {
  it('NEW QP : reads default_model_tier from ServerConfig and passes it on save', async () => {
    const apiMod = await import('../../../lib/api');
    (apiMod.config.getServerConfig as ReturnType<typeof vi.fn>).mockResolvedValueOnce({
      default_model_tier: 'reasoning',
    });
    const onSave = vi.fn().mockResolvedValue(undefined);
    wrap(
      <QuickPromptForm
        projects={[]}
        skills={sampleSkills}
        profiles={sampleProfiles}
        directives={sampleDirectives}
        onSave={onSave}
        onCancel={() => {}}
      />
    );
    const nameInput = screen.getByPlaceholderText(/Analyse ticket|Analyze Jira|Analizar ticket/i);
    const templateTextarea = screen.getByPlaceholderText(/Analysez le ticket|Analyse the ticket|Analiza el ticket/i);
    await act(async () => {
      fireEvent.change(nameInput, { target: { value: 'My QP' } });
      fireEvent.change(templateTextarea, { target: { value: 'do the thing' } });
    });
    const saveBtn = screen.getByRole('button', { name: /Save|Enregistrer|Guardar/i });
    expect(saveBtn).toBeEnabled();
    await act(async () => { fireEvent.click(saveBtn); });

    await waitFor(() => {
      expect(onSave).toHaveBeenCalled();
    });
    // The payload carries the saved default tier — proves the form
    // consumed `default_model_tier` instead of falling back to 'default'.
    expect(onSave.mock.calls[0][0].tier).toBe('reasoning');
  });

  it('EDIT mode : keeps editPrompt.tier even if default_model_tier disagrees (strict semantic)', async () => {
    // The user might set default to 'reasoning' tomorrow ; existing QPs
    // saved with tier='economy' MUST keep that. No silent retroactive
    // bump (would 10x cost on legacy QPs).
    const apiMod = await import('../../../lib/api');
    (apiMod.config.getServerConfig as ReturnType<typeof vi.fn>).mockResolvedValueOnce({
      default_model_tier: 'reasoning',
    });
    const onSave = vi.fn().mockResolvedValue(undefined);
    wrap(
      <QuickPromptForm
        editPrompt={{
          id: 'qp-legacy', name: 'Old QP', icon: '', prompt_template: 'do x',
          pinned: false,
          variables: [], agent: 'ClaudeCode', project_id: null,
          skill_ids: [], profile_ids: [], directive_ids: [],
          tier: 'economy', description: '',
          created_at: new Date().toISOString(), updated_at: new Date().toISOString(),
        }}
        projects={[]}
        skills={sampleSkills}
        profiles={sampleProfiles}
        directives={sampleDirectives}
        onSave={onSave}
        onCancel={() => {}}
      />
    );
    const saveBtn = screen.getByRole('button', { name: /Save|Enregistrer|Guardar/i });
    await act(async () => { fireEvent.click(saveBtn); });

    await waitFor(() => expect(onSave).toHaveBeenCalled());
    // Critical : the saved tier is the ORIGINAL economy, not the new
    // server default reasoning. Strict semantic enforced.
    expect(onSave.mock.calls[0][0].tier).toBe('economy');
  });
});
