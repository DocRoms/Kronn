import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import type { AgentProfile, Directive, Project } from '../../types/generated';
import { ApiRequestError } from '../../lib/apiRequestError';

// KT-1924 — the profile and directive tabs of Automation › « Consignes des
// agents »: read in place, every field editable, a profile made the default
// of projects from its own sheet.

vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: Array<string | number>) => (args.length > 0 ? `${key}:${args.join('|')}` : key),
  }),
}));

import { DirectiveForm, DirectiveSheet, InstructionTabs, ProfileForm, ProfileSheet } from '../AgentInstructionSheets';

const profile = (over: Partial<AgentProfile> = {}): AgentProfile => ({
  id: 'custom-kai', name: 'Architect', persona_name: 'Kai', role: 'Designs systems', avatar: '🏗️', color: '#8b5cf6',
  category: 'Technical', persona_prompt: '# Kai\n\nThinks in **boundaries**.', default_engine: null, is_builtin: false,
  token_estimate: 40, ...over,
} as AgentProfile);
const directive = (over: Partial<Directive> = {}): Directive => ({
  id: 'custom-terse', name: 'Terse', description: 'Short answers', icon: '✂️', category: 'Output',
  content: 'Answer in **three** lines.', is_builtin: false, token_estimate: 12, conflicts: ['verbose'], ...over,
} as Directive);
const projects = [
  { id: 'alpha', name: 'Alpha', default_profile_id: 'custom-kai' },
  { id: 'beta', name: 'Beta', default_profile_id: 'other' },
  { id: 'gamma', name: 'Gamma', default_profile_id: null },
] as unknown as Project[];
const noop = () => {};

afterEach(cleanup);

describe('InstructionTabs', () => {
  it('offers Skills, Profiles and Directives as tabs with their count, and reports the one picked', () => {
    const onSelect = vi.fn();
    render(<InstructionTabs active="profiles" counts={{ skills: 4, profiles: 2, directives: 1 }} onSelect={onSelect} />);
    expect(screen.getByRole('heading', { level: 2, name: 'instructions.title' })).toBeInTheDocument();
    const tabs = screen.getAllByRole('tab');
    expect(tabs.map(tab => tab.textContent)).toEqual(['wf.tabSkills4', 'wf.tabProfiles2', 'wf.tabDirectives1']);
    expect(screen.getByRole('tab', { name: /wf.tabProfiles/ })).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(screen.getByRole('tab', { name: /wf.tabDirectives/ }));
    expect(onSelect).toHaveBeenCalledWith('directives');
  });
});

describe('ProfileSheet', () => {
  const renderSheet = (over: Partial<Parameters<typeof ProfileSheet>[0]> = {}) => render(
    <ProfileSheet profile={profile()} projects={projects} pinned={false} onTogglePinned={noop} onEdit={noop} onSetDefault={vi.fn().mockResolvedValue(undefined)} {...over} />,
  );

  it('names the persona, its role and origin, and renders its prompt or shows the source', () => {
    renderSheet();
    expect(screen.getByRole('heading', { level: 2, name: 'Kai' })).toBeInTheDocument();
    expect(screen.getByTestId('profile-identity')).toHaveTextContent('Architect · Designs systems');
    expect(screen.getByText('config.originPersonal')).toBeInTheDocument();
    expect(screen.getByText('instructions.availableEverywhere')).toBeInTheDocument();
    const content = screen.getByTestId('instruction-content');
    expect(within(content).getByText('boundaries').tagName).toBe('STRONG');
    fireEvent.click(within(content).getByRole('button', { name: 'projects.repositoryResources.content.source' }));
    expect(content).toHaveTextContent('Thinks in **boundaries**.');
  });

  // KT-2326 — the stored spelling (« claude-code ») was shown as is.
  it('names its default agent by its label, marked when this machine does not run it', () => {
    const { unmount } = renderSheet({ profile: profile({ default_engine: 'claude-code' }), installedAgents: ['ClaudeCode'] });
    expect(screen.getByTestId('profile-default-engine')).toHaveTextContent(/^Claude Code$/);
    unmount();
    renderSheet({ profile: profile({ default_engine: 'claude-code' }), installedAgents: ['Codex'] });
    expect(screen.getByTestId('profile-default-engine')).toHaveTextContent('profiles.engineUnavailable:Claude Code');
    expect(screen.queryByText('claude-code')).not.toBeInTheDocument();
  });

  // An agent left out of the usable ones is not always missing: it can be turned
  // off, or waiting for its sign-in (the usable list asks all three).
  it('says why its default agent cannot run: missing, turned off, or not signed in', () => {
    const state = (installed: boolean, enabled: boolean) => [
      { agent_type: 'ClaudeCode', installed, runtime_available: false, enabled },
    ];
    for (const [states, why] of [
      [state(false, true), 'profiles.engineNotInstalled'],
      [state(true, false), 'profiles.engineNotEnabled'],
      [state(true, true), 'profiles.engineNotSignedIn'],
      [[], 'profiles.engineUnavailable'],
    ] as const) {
      const { unmount } = renderSheet({ profile: profile({ default_engine: 'claude-code' }), installedAgents: ['Codex'], agentStates: states });
      expect(screen.getByTestId('profile-default-engine')).toHaveTextContent(`${why}:Claude Code`);
      unmount();
    }
  });

  it('makes it the default profile of a project, or lifts it, from its own sheet', async () => {
    const onSetDefault = vi.fn().mockResolvedValue(undefined);
    renderSheet({ onSetDefault });
    const section = screen.getByTestId('profile-default-projects');
    expect(within(section).getByText('instructions.profile.defaultOf')).toBeInTheDocument();
    expect(within(section).getByRole('checkbox', { name: /Alpha/ })).toBeChecked();
    expect(within(section).getByRole('checkbox', { name: /Beta/ })).not.toBeChecked();
    // Beta has another default: the sheet says so before it is replaced.
    expect(within(section).getByRole('checkbox', { name: /Beta/ }).closest('label')).toHaveTextContent('instructions.profile.otherDefault');

    await act(async () => { fireEvent.click(within(section).getByRole('checkbox', { name: /Gamma/ })); });
    expect(onSetDefault).toHaveBeenCalledWith('gamma', 'custom-kai');
    expect(within(section).getByRole('checkbox', { name: /Gamma/ })).toBeChecked();

    await act(async () => { fireEvent.click(within(section).getByRole('checkbox', { name: /Alpha/ })); });
    expect(onSetDefault).toHaveBeenCalledWith('alpha', null);
    expect(within(section).getByRole('checkbox', { name: /Alpha/ })).not.toBeChecked();
  });

  it('keeps the box as it was and reports why when the project refuses', async () => {
    const onError = vi.fn();
    renderSheet({ onSetDefault: vi.fn().mockRejectedValue(new Error('locked')), onError });
    const gamma = within(screen.getByTestId('profile-default-projects')).getByRole('checkbox', { name: /Gamma/ });
    await act(async () => { fireEvent.click(gamma); });
    expect(onError).toHaveBeenCalledWith('locked');
    expect(gamma).not.toBeChecked();
  });

  it('pins, edits, and deletes a custom profile after saying which projects lose it', async () => {
    const onTogglePinned = vi.fn();
    const onEdit = vi.fn();
    const onDelete = vi.fn().mockResolvedValue(undefined);
    renderSheet({ onTogglePinned, onEdit, onDelete });
    fireEvent.click(screen.getByRole('button', { name: 'wf.pin · Kai' }));
    expect(onTogglePinned).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: /skills.edit/ }));
    expect(onEdit).toHaveBeenCalledTimes(1);
    const remove = screen.getByTestId('profile-delete-custom-kai');
    fireEvent.click(remove);
    expect(screen.getByTestId('profile-delete-custom-kai-impact')).toHaveTextContent('instructions.profile.deleteImpact:1');
    await act(async () => { fireEvent.click(remove); });
    expect(onDelete).toHaveBeenCalledTimes(1);
  });

  it('offers no delete for a built-in profile, and says only its first name changes', () => {
    renderSheet({ profile: profile({ id: 'architect', is_builtin: true }) });
    expect(screen.queryByTestId('profile-delete-architect')).toBeNull();
    expect(screen.getByText('instructions.profile.builtinHint')).toBeInTheDocument();
    expect(screen.getByText('config.originKronn')).toBeInTheDocument();
  });
});

describe('DirectiveSheet', () => {
  it('describes the directive, its conflicts, its content, and edits or deletes a custom one', async () => {
    const onEdit = vi.fn();
    const onDelete = vi.fn().mockResolvedValue(undefined);
    render(<DirectiveSheet directive={directive()} pinned onTogglePinned={noop} onEdit={onEdit} onDelete={onDelete} />);
    expect(screen.getByRole('heading', { level: 2, name: 'Terse' })).toBeInTheDocument();
    expect(screen.getByText('Short answers')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'wf.unpin · Terse' })).toHaveAttribute('aria-pressed', 'true');
    // KT-2328 — a conflict reads as the directive's name, never its id.
    expect(within(screen.getByTestId('directive-conflicts')).getByText('builtin.directive.verbose.name')).toBeInTheDocument();
    expect(within(screen.getByTestId('instruction-content')).getByText('three').tagName).toBe('STRONG');
    fireEvent.click(screen.getByRole('button', { name: /skills.edit/ }));
    expect(onEdit).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('directive-delete-custom-terse'));
    await act(async () => { fireEvent.click(screen.getByTestId('directive-delete-custom-terse')); });
    expect(onDelete).toHaveBeenCalledTimes(1);
  });

  it('links a third-party directive to its source, and leaves a built-in one read-only', () => {
    render(<DirectiveSheet directive={directive({ is_builtin: true, source_url: 'https://example.com/terse', conflicts: [] })} pinned={false} onTogglePinned={noop} />);
    expect(screen.getByRole('link', { name: /directives.source/ })).toHaveAttribute('href', 'https://example.com/terse');
    expect(screen.getByText('config.originExternal')).toBeInTheDocument();
    expect(screen.queryByTestId('directive-conflicts')).toBeNull();
    expect(screen.queryByRole('button', { name: /skills.edit/ })).toBeNull();
    expect(screen.getByText('instructions.builtinHint')).toBeInTheDocument();
  });

  it('never links a source that is not a web address', () => {
    render(<DirectiveSheet directive={directive({ source_url: 'javascript:alert(1)' })} pinned={false} onTogglePinned={noop} />);
    expect(screen.queryByRole('link')).toBeNull();
  });
});

describe('ProfileForm', () => {
  const field = (form: HTMLElement, name: string) => within(form).getByRole('textbox', { name });

  it('creates a profile from every field, once the name and the persona are there', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<ProfileForm installedAgents={['ClaudeCode']} onSave={onSave} onCancel={noop} />);
    const form = screen.getByRole('region', { name: 'instructions.profile.newTitle' });
    const save = within(form).getByRole('button', { name: /profiles.createCustom/ });
    expect(save).toBeDisabled();
    fireEvent.change(field(form, 'profiles.name *'), { target: { value: ' Reviewer ' } });
    fireEvent.change(field(form, 'profiles.personaName'), { target: { value: 'Rae' } });
    fireEvent.change(field(form, 'profiles.role'), { target: { value: 'Reads diffs' } });
    fireEvent.change(field(form, 'profiles.avatar'), { target: { value: '🔎' } });
    fireEvent.change(within(form).getByRole('combobox', { name: 'profiles.defaultEngine' }), { target: { value: 'ClaudeCode' } });
    fireEvent.change(within(form).getByRole('combobox', { name: 'profiles.category' }), { target: { value: 'Business' } });
    fireEvent.change(field(form, 'profiles.persona *'), { target: { value: 'Be precise.' } });
    expect(save).toBeEnabled();
    await act(async () => { fireEvent.click(save); });
    expect(onSave).toHaveBeenCalledWith({
      name: 'Reviewer', persona_name: 'Rae', role: 'Reads diffs', avatar: '🔎', color: '#c8a0ff',
      category: 'Business', persona_prompt: 'Be precise.', default_engine: 'ClaudeCode',
    });
  });

  // KT-2326 — the default agent is picked from the installed agents, the colour shows as a swatch.
  const engineOf = (form: HTMLElement) => within(form).getByRole('combobox', { name: 'profiles.defaultEngine' });
  const optionsOf = (select: HTMLElement) => within(select).getAllByRole('option').map(option => [option.getAttribute('value'), option.textContent]);

  it('offers only the installed agents as the default one, and shows the colour as a swatch', () => {
    render(<ProfileForm installedAgents={['ClaudeCode', 'Codex']} onSave={vi.fn()} onCancel={noop} />);
    const form = screen.getByRole('region', { name: 'instructions.profile.newTitle' });
    expect(optionsOf(engineOf(form))).toEqual([['', 'profiles.noDefaultEngine'], ['ClaudeCode', 'Claude Code'], ['Codex', 'Codex']]);
    expect(screen.queryByTestId('profile-no-installed-agent')).toBeNull();
    const swatch = form.querySelector('input[type="color"]');
    expect(swatch).toHaveValue('#c8a0ff');
    fireEvent.change(swatch!, { target: { value: '#112233' } });
    expect(within(form).getByText('#112233')).toBeInTheDocument();
  });

  it('keeps a saved default as it is spelt, and marks one this machine no longer runs as not installed', async () => {
    const { unmount } = render(<ProfileForm editProfile={profile({ default_engine: 'claude-code' })} installedAgents={['ClaudeCode', 'Codex']} onSave={vi.fn()} onCancel={noop} />);
    let engine = engineOf(screen.getByRole('region', { name: 'instructions.profile.editTitle' }));
    expect(engine).toHaveValue('claude-code');
    expect(optionsOf(engine)).toEqual([['', 'profiles.noDefaultEngine'], ['claude-code', 'Claude Code'], ['Codex', 'Codex']]);
    unmount();

    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<ProfileForm editProfile={profile({ default_engine: 'Vibe' })} installedAgents={['ClaudeCode']} onSave={onSave} onCancel={noop} />);
    const form = screen.getByRole('region', { name: 'instructions.profile.editTitle' });
    engine = engineOf(form);
    expect(engine).toHaveValue('Vibe');
    expect(optionsOf(engine)).toEqual([['', 'profiles.noDefaultEngine'], ['Vibe', 'profiles.engineUnavailable:Vibe'], ['ClaudeCode', 'Claude Code']]);
    // Saved untouched, it is not dropped.
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /skills.saveChanges/ })); });
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ default_engine: 'Vibe' }));
  });

  it('says that no agent is installed when there is none to choose', () => {
    const agentStates = [{ agent_type: 'Codex', installed: true, runtime_available: false, enabled: false }];
    render(<ProfileForm editProfile={profile({ default_engine: 'Codex' })} installedAgents={[]} agentStates={agentStates} onSave={vi.fn()} onCancel={noop} />);
    const form = screen.getByRole('region', { name: 'instructions.profile.editTitle' });
    const engine = engineOf(form);
    expect(optionsOf(engine)).toEqual([['', 'profiles.noDefaultEngine'], ['Codex', 'profiles.engineNotEnabled:Codex']]);
    const hint = screen.getByTestId('profile-no-installed-agent');
    expect(hint).toHaveTextContent('profiles.noInstalledAgent');
    expect(engine).toHaveAccessibleDescription('profiles.noInstalledAgent');
  });

  it('edits a custom profile, and shows why the server refused', async () => {
    const onSave = vi.fn().mockRejectedValue(new Error('name taken'));
    render(<ProfileForm editProfile={profile()} onSave={onSave} onCancel={noop} />);
    const form = screen.getByRole('region', { name: 'instructions.profile.editTitle' });
    expect(field(form, 'profiles.name *')).toHaveValue('Architect');
    fireEvent.change(field(form, 'profiles.persona *'), { target: { value: 'New persona.' } });
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /skills.saveChanges/ })); });
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ name: 'Architect', persona_prompt: 'New persona.' }));
    expect(within(form).getByRole('alert')).toHaveTextContent('name taken');
  });

  it('changes only the first name of a built-in profile', async () => {
    const onSave = vi.fn();
    const onSavePersonaName = vi.fn().mockResolvedValue(undefined);
    const onCancel = vi.fn();
    render(<ProfileForm editProfile={profile({ is_builtin: true })} onSave={onSave} onSavePersonaName={onSavePersonaName} onCancel={onCancel} />);
    const form = screen.getByRole('region', { name: 'instructions.profile.editTitle' });
    expect(within(form).getByText('instructions.profile.builtinHint')).toBeInTheDocument();
    expect(field(form, 'profiles.name *')).toBeDisabled();
    expect(field(form, 'profiles.persona *')).toBeDisabled();
    fireEvent.change(field(form, 'profiles.personaName'), { target: { value: ' Kaia ' } });
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /skills.saveChanges/ })); });
    expect(onSavePersonaName).toHaveBeenCalledWith('Kaia');
    expect(onSave).not.toHaveBeenCalled();
    fireEvent.click(within(form).getByRole('button', { name: 'common.cancel' }));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });
});

describe('DirectiveForm', () => {
  it('creates a directive with its conflicts read from the comma list', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<DirectiveForm onSave={onSave} onCancel={noop} />);
    const form = screen.getByRole('region', { name: 'instructions.directive.newTitle' });
    const save = within(form).getByRole('button', { name: /directives.createCustom/ });
    expect(save).toBeDisabled();
    fireEvent.change(within(form).getByRole('textbox', { name: 'directives.name *' }), { target: { value: 'French' } });
    fireEvent.change(within(form).getByRole('textbox', { name: 'directives.description' }), { target: { value: 'Answers in French' } });
    fireEvent.change(within(form).getByRole('combobox', { name: 'directives.category' }), { target: { value: 'Language' } });
    fireEvent.change(within(form).getByRole('textbox', { name: 'directives.conflicts' }), { target: { value: 'english, , english , spanish' } });
    fireEvent.change(within(form).getByRole('textbox', { name: 'directives.content *' }), { target: { value: 'Réponds en français.' } });
    await act(async () => { fireEvent.click(save); });
    expect(onSave).toHaveBeenCalledWith({
      name: 'French', icon: '📋', description: 'Answers in French', category: 'Language',
      content: 'Réponds en français.', conflicts: ['english', 'spanish'],
    });
  });

  it('edits a directive, keeping its fields, and sends no conflicts once they are cleared', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<DirectiveForm editDirective={directive()} onSave={onSave} onCancel={noop} />);
    const form = screen.getByRole('region', { name: 'instructions.directive.editTitle' });
    expect(within(form).getByRole('textbox', { name: 'directives.conflicts' })).toHaveValue('verbose');
    fireEvent.change(within(form).getByRole('textbox', { name: 'directives.conflicts' }), { target: { value: '' } });
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /skills.saveChanges/ })); });
    const saved = onSave.mock.lastCall?.[0];
    expect(saved).toMatchObject({ name: 'Terse', icon: '✂️' });
    expect(saved).not.toHaveProperty('conflicts');
  });
});

it.each(['profile', 'directive'])('localizes a failed %s deletion in place', async kind => {
  const onDelete = vi.fn().mockRejectedValue(new ApiRequestError('IO detail', 'instruction_delete_failed'));
  const props = { pinned: false, onTogglePinned: noop, onDelete };
  render(kind === 'profile'
    ? <ProfileSheet profile={profile()} projects={projects} onEdit={noop} onSetDefault={vi.fn()} {...props} />
    : <DirectiveSheet directive={directive()} {...props} />);
  const id = kind === 'profile' ? 'profile-delete-custom-kai' : 'directive-delete-custom-terse';
  const button = screen.getByTestId(id);
  fireEvent.click(button);
  fireEvent.click(button);
  expect(await screen.findByTestId(id + '-error')).toHaveTextContent('refusal.instructionDeleteFailed');
  expect(onDelete).toHaveBeenCalledOnce();
});
