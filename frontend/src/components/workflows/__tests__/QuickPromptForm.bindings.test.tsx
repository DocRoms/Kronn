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

    await waitFor(() => expect(screen.getByTestId('qp-environment-variables')).toBeInTheDocument());
    expect(screen.getByRole('button', { name: '{{env.API_TOKEN}}' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '{{env.GLOBAL_TOKEN}}' })).toBeInTheDocument();
    expect(apiMod.mcps.projectEnvironmentNames).toHaveBeenCalledWith('project-1');

    fireEvent.click(screen.getByRole('button', { name: '{{env.API_TOKEN}}' }));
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

    await act(async () => { resolveInitialA(['A_TOKEN']); });
    await waitFor(() => expect(screen.getByRole('button', { name: '{{env.A_TOKEN}}' })).toBeInTheDocument());

    const picker = screen.getByTestId('qp-project-picker');
    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'Project B' }));
    expect(screen.queryByTestId('qp-environment-variables')).toBeNull();

    // Switch back before B settles. Its late response must not repopulate
    // the current A project.
    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'Project A' }));
    await act(async () => { resolveDelayedB(['B_TOKEN']); });
    expect(screen.getByRole('button', { name: '{{env.A_TOKEN}}' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '{{env.B_TOKEN}}' })).toBeNull();
    await act(async () => { resolveLatestA(['A_TOKEN']); });
    await waitFor(() => expect(screen.getByRole('button', { name: '{{env.A_TOKEN}}' })).toBeInTheDocument());
    expect(screen.queryByRole('button', { name: '{{env.B_TOKEN}}' })).toBeNull();

    fireEvent.click(screen.getByTestId('qp-project-picker').parentElement!.querySelector('button')!);
    expect(screen.queryByTestId('qp-environment-variables')).toBeNull();

    fireEvent.focus(picker);
    fireEvent.click(screen.getByRole('option', { name: 'Project B' }));
    expect(screen.queryByTestId('qp-environment-variables')).toBeNull();
    await act(async () => { rejectB(new Error('request failed')); });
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

  it('renders the bindings block with one toggle per non-empty catalog', () => {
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
    expect(screen.getByTestId('qp-bindings-skills-toggle')).toBeInTheDocument();
    expect(screen.getByTestId('qp-bindings-profiles-toggle')).toBeInTheDocument();
    expect(screen.getByTestId('qp-bindings-directives-toggle')).toBeInTheDocument();
  });

  it('opens one section at a time (accordion)', () => {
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
    fireEvent.click(screen.getByTestId('qp-bindings-skills-toggle'));
    expect(screen.getByTestId('qp-bindings-skills-chips')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('qp-bindings-profiles-toggle'));
    // Switching sections closes the previous one.
    expect(screen.queryByTestId('qp-bindings-skills-chips')).toBeNull();
    expect(screen.getByTestId('qp-bindings-profiles-chips')).toBeInTheDocument();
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

    // Open each section and pick the first chip.
    fireEvent.click(screen.getByTestId('qp-bindings-skills-toggle'));
    fireEvent.click(screen.getByRole('button', { name: /Security/i }));
    fireEvent.click(screen.getByTestId('qp-bindings-profiles-toggle'));
    fireEvent.click(screen.getByRole('button', { name: /Codeur|coder/i }));
    fireEvent.click(screen.getByTestId('qp-bindings-directives-toggle'));
    fireEvent.click(screen.getByRole('button', { name: /concise/i }));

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
    // Counts on the closed toggle reflect prefilled bindings.
    const skillsToggle = screen.getByTestId('qp-bindings-skills-toggle');
    const profilesToggle = screen.getByTestId('qp-bindings-profiles-toggle');
    const directivesToggle = screen.getByTestId('qp-bindings-directives-toggle');
    expect(skillsToggle.textContent).toMatch(/1/);
    expect(profilesToggle.textContent).toMatch(/1/);
    expect(directivesToggle.textContent).toMatch(/1/);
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
    // Wait for the mount effect (configApi.getServerConfig) to resolve.
    await new Promise(r => setTimeout(r, 0));

    // Fill the minimum to enable the Save button. The form has 2
    // `.wf-input`s : [0] = icon (width 50), [1] = name. And 2
    // textareas : [0] = description, [1] = prompt template. The Save
    // button is `disabled` until both name + template are non-empty.
    const inputs = document.querySelectorAll('input.wf-input');
    const nameInput = inputs[1] as HTMLInputElement;
    const textareas = document.querySelectorAll('textarea');
    const templateTextarea = textareas[1] as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(nameInput, { target: { value: 'My QP' } });
      fireEvent.change(templateTextarea, { target: { value: 'do the thing' } });
    });
    // Wait for the disabled state to clear.
    await waitFor(() => {
      const btn = document.querySelector('.wf-create-btn') as HTMLButtonElement;
      expect(btn.disabled).toBe(false);
    });

    const saveBtn = document.querySelector('.wf-create-btn') as HTMLButtonElement;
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
    await new Promise(r => setTimeout(r, 0));

    const saveBtn = document.querySelector('.wf-create-btn') as HTMLButtonElement;
    if (!saveBtn) throw new Error('Save button not found');
    fireEvent.click(saveBtn);

    await waitFor(() => expect(onSave).toHaveBeenCalled());
    // Critical : the saved tier is the ORIGINAL economy, not the new
    // server default reasoning. Strict semantic enforced.
    expect(onSave.mock.calls[0][0].tier).toBe('economy');
  });
});
