import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, screen, act, cleanup, fireEvent, within, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { WorkflowsPage } from '../WorkflowsPage';
import type { AgentProfile, Directive, Project, Skill } from '../../types/generated';

// KT-1924 — Automation › « Consignes des agents »: the one place skills,
// profiles and directives are created and edited. Its three tabs, the profile
// and directive sheets and forms, their pins, and a profile made the default
// of projects from its sheet. (The skill tab: WorkflowsPage.skills.test.tsx.)

const mockProfilesApi = vi.hoisted(() => ({
  list: vi.fn(), get: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn(), updatePersonaName: vi.fn(),
}));
const mockDirectivesApi = vi.hoisted(() => ({ list: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn() }));
const mockProjectsApi = vi.hoisted(() => ({
  usedSkills: vi.fn(), usedSkillFile: vi.fn(), setDefaultSkills: vi.fn(), setDefaultProfile: vi.fn(),
}));
const mockSkillsApi = vi.hoisted(() => ({
  list: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn(), security: vi.fn(), securityAll: vi.fn(),
}));

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: () => ({ connected: false, connectionState: 'connecting' }),
}));

vi.mock('../../lib/api', () => ({
  workflows: {
    list: vi.fn().mockResolvedValue([]), get: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn(), trigger: vi.fn(),
    listRuns: vi.fn().mockResolvedValue([]), countRuns: vi.fn().mockResolvedValue(0), getRun: vi.fn(), deleteRun: vi.fn(),
    deleteAllRuns: vi.fn(), cancelRun: vi.fn(), triggerStream: vi.fn(), exportWorkflow: vi.fn(), importWorkflow: vi.fn(),
    previewImport: vi.fn().mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] }),
    autoDisabled: vi.fn().mockResolvedValue([]), reenable: vi.fn().mockResolvedValue([]),
  },
  skills: mockSkillsApi,
  projects: mockProjectsApi,
  profiles: mockProfilesApi,
  directives: mockDirectivesApi,
  autoTriggersApi: { listDisabled: vi.fn().mockResolvedValue([]), toggle: vi.fn() },
  quickPrompts: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn(), batchRun: vi.fn(), compareAgents: vi.fn(), exportQp: vi.fn(), importQp: vi.fn() },
  quickApis: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn() },
  quickExecs: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn() },
  config: { getUiLanguage: vi.fn().mockResolvedValue('fr'), saveUiLanguage: vi.fn().mockResolvedValue(undefined), getServerConfig: vi.fn().mockResolvedValue({ default_model_tier: 'default' }) },
  mcps: {
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], customized_contexts: [], incompatibilities: [] }),
    registry: vi.fn().mockResolvedValue([]),
  },
  discussions: { create: vi.fn() },
  modelCatalogApi: { list: vi.fn().mockResolvedValue({ targets: [] }) },
  externalApi: { list: vi.fn().mockResolvedValue([]) },
}));

const profile = (over: Partial<AgentProfile> & Pick<AgentProfile, 'id' | 'name'>): AgentProfile => ({
  persona_name: '', role: '', avatar: '🤖', color: '#8b5cf6', category: 'Technical', persona_prompt: '# Persona\n',
  default_engine: null, is_builtin: false, token_estimate: 10, ...over,
} as AgentProfile);
const directive = (over: Partial<Directive> & Pick<Directive, 'id' | 'name'>): Directive => ({
  description: '', icon: '📋', category: 'Output', content: 'Rule.', is_builtin: false, token_estimate: 5, conflicts: [], ...over,
} as Directive);

const PROFILES = [
  profile({ id: 'custom-kai', name: 'Architect', persona_name: 'Kai', role: 'Designs systems', persona_prompt: 'Think in boundaries.' }),
  profile({ id: 'tech-lead', name: 'Tech lead', persona_name: 'Lea', is_builtin: true }),
];
const DIRECTIVES = [
  directive({ id: 'custom-terse', name: 'Terse', description: 'Short answers', content: 'Answer in three lines.' }),
  directive({ id: 'caveman', name: 'Caveman', is_builtin: true }),
];
const PROJECTS = [
  { id: 'p-alpha', name: 'Alpha', path: '/work/alpha', repo_url: null, default_skill_ids: [], default_profile_id: 'custom-kai' },
  { id: 'p-beta', name: 'Beta', path: '/work/beta', repo_url: null, default_skill_ids: [], default_profile_id: null },
] as unknown as Project[];
const AUTOMATION_ACTIONS = 'Créer ou importer';
const PROFILE_FAVORITES = 'kronn:automationProfileFavorites';
const DIRECTIVE_FAVORITES = 'kronn:automationDirectiveFavorites';

beforeEach(() => {
  mockSkillsApi.list.mockResolvedValue([{ id: 'review', name: 'Review', description: '', icon: '🔍', category: 'Domain', content: '', is_builtin: false, token_estimate: 1 } as Skill]);
  mockProjectsApi.usedSkills.mockResolvedValue([]);
  mockProfilesApi.list.mockResolvedValue(PROFILES);
  mockDirectivesApi.list.mockResolvedValue(DIRECTIVES);
  mockSkillsApi.securityAll.mockResolvedValue([]);
  mockSkillsApi.security.mockResolvedValue(null);
});

afterEach(() => {
  cleanup();
  for (const key of ['kronn:automationNavigation', 'kronn:automationCollapsedSections', 'kronn:automationGroupBy', 'kronn:automationLastOpened', PROFILE_FAVORITES, DIRECTIVE_FAVORITES]) {
    localStorage.removeItem(key);
  }
  vi.clearAllMocks();
});

const wrap = async (ui: React.ReactElement) => {
  await act(async () => { render(<I18nProvider>{ui}</I18nProvider>); });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
};
const page = (props: Partial<React.ComponentProps<typeof WorkflowsPage>> = {}) => (
  <WorkflowsPage projects={PROJECTS} {...props} />
);
const selection = (tab: 'skills' | 'profiles' | 'directives', resourceId: string | null = null) => ({ tab, resourceId, runId: null });

describe('Automation › « Consignes des agents » (KT-1924)', () => {
  it('shows the three tabs of the management place with their counts, and switches between them', async () => {
    const onSelectionChange = vi.fn();
    await wrap(page({ selection: selection('profiles', 'custom-kai'), onSelectionChange }));
    const tabs = within(screen.getByTestId('instruction-tabs'));
    expect(screen.getByRole('heading', { level: 2, name: 'Consignes des agents' })).toBeInTheDocument();
    expect(tabs.getAllByRole('tab').map(tab => tab.textContent)).toEqual(['Skills1', 'Profils2', 'Directives2']);
    expect(tabs.getByRole('tab', { name: /Profils/ })).toHaveAttribute('aria-selected', 'true');
    await act(async () => { fireEvent.click(tabs.getByRole('tab', { name: /Directives/ })); });
    expect(onSelectionChange).toHaveBeenCalledWith(expect.objectContaining({ tab: 'directives' }), expect.anything());
  });

  // KT-2328 — a built-in ships its English name: the French screens read it by its id.
  it('shows a built-in profile and directive in French, a conflict by its name', async () => {
    mockProfilesApi.list.mockResolvedValue([
      profile({ id: 'qa-engineer', name: 'QA Engineer', persona_name: 'Sam', role: 'QA Engineer', is_builtin: true }),
    ]);
    mockDirectivesApi.list.mockResolvedValue([
      directive({ id: 'token-saver', name: 'Token Saver', description: 'Minimize token usage with concise, focused responses', is_builtin: true, conflicts: ['verbose'] }),
    ]);
    await wrap(page({ selection: selection('profiles', 'qa-engineer') }));
    expect(screen.getAllByText('Sam · Ingénieur qualité').length).toBeGreaterThan(0);
    expect(within(screen.getByTestId('profile-sheet')).getByTestId('profile-identity')).toHaveTextContent('Ingénieur qualité · Ingénieur qualité (QA)');
    expect(document.body.textContent).not.toContain('QA Engineer');
    cleanup();

    await wrap(page({ selection: selection('directives', 'token-saver') }));
    const sheet = screen.getByTestId('directive-sheet');
    expect(within(sheet).getByRole('heading', { level: 2, name: 'Économie de tokens' })).toBeInTheDocument();
    expect(sheet).toHaveTextContent('Réduit les tokens consommés par des réponses concises et ciblées');
    expect(within(within(sheet).getByTestId('directive-conflicts')).getByText('Détaillé')).toBeInTheDocument();
    expect(document.body.textContent).not.toMatch(/Token Saver|Minimize token usage/);
  });

  it('reads a profile in place, and makes it the default of a project from its sheet', async () => {
    mockProjectsApi.setDefaultProfile.mockResolvedValue(undefined);
    await wrap(page({ selection: selection('profiles', 'custom-kai') }));
    const sheet = screen.getByTestId('profile-sheet');
    expect(within(sheet).getByRole('heading', { level: 2, name: 'Kai' })).toBeInTheDocument();
    const defaults = within(sheet).getByTestId('profile-default-projects');
    expect(within(defaults).getByText('Profil par défaut de ces projets')).toBeInTheDocument();
    expect(within(defaults).getByRole('checkbox', { name: /Alpha/ })).toBeChecked();
    const beta = within(defaults).getByRole('checkbox', { name: /Beta/ });
    expect(beta).not.toBeChecked();
    await act(async () => { fireEvent.click(beta); });
    expect(mockProjectsApi.setDefaultProfile).toHaveBeenCalledWith('p-beta', 'custom-kai');
    expect(within(defaults).getByRole('checkbox', { name: /Beta/ })).toBeChecked();
  });

  it('pins a profile and a directive, each kind apart, and keeps the pins', async () => {
    await wrap(page({ selection: selection('profiles', 'custom-kai') }));
    const profileSheet = within(screen.getByTestId('profile-sheet'));
    await act(async () => { fireEvent.click(profileSheet.getByRole('button', { name: 'Ajouter aux favoris · Kai' })); });
    expect(JSON.parse(localStorage.getItem(PROFILE_FAVORITES) ?? '[]')).toEqual(['custom-kai']);
    expect(profileSheet.getByRole('button', { name: 'Retirer des favoris · Kai' })).toHaveAttribute('aria-pressed', 'true');    cleanup();

    await wrap(page({ selection: selection('directives', 'custom-terse') }));
    const directiveSheet = within(screen.getByTestId('directive-sheet'));
    await act(async () => { fireEvent.click(directiveSheet.getByRole('button', { name: 'Ajouter aux favoris · Terse' })); });
    expect(JSON.parse(localStorage.getItem(DIRECTIVE_FAVORITES) ?? '[]')).toEqual(['custom-terse']);
    expect(JSON.parse(localStorage.getItem(PROFILE_FAVORITES) ?? '[]')).toEqual(['custom-kai']);
  });

  it('edits every field of a custom profile, and tells the other lists to read the profiles again', async () => {
    const changed = vi.fn();
    window.addEventListener('kronn:profiles-changed', changed);
    mockProfilesApi.update.mockResolvedValue({ ...PROFILES[0], role: 'Reviews designs' });
    await wrap(page({ selection: selection('profiles', 'custom-kai') }));
    await act(async () => { fireEvent.click(within(screen.getByTestId('profile-sheet')).getByRole('button', { name: /Modifier/ })); });
    const form = screen.getByRole('region', { name: 'Modifier le profil' });
    fireEvent.change(within(form).getByRole('textbox', { name: 'Rôle' }), { target: { value: 'Reviews designs' } });
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /Enregistrer/ })); });
    expect(mockProfilesApi.update).toHaveBeenCalledWith('custom-kai', expect.objectContaining({
      name: 'Architect', persona_name: 'Kai', role: 'Reviews designs', persona_prompt: 'Think in boundaries.',
    }));
    expect(changed).toHaveBeenCalled();
    expect(screen.queryByRole('region', { name: 'Modifier le profil' })).toBeNull();
    // The first name did not change: its override is left alone.
    expect(mockProfilesApi.updatePersonaName).not.toHaveBeenCalled();
    window.removeEventListener('kronn:profiles-changed', changed);
  });

  it('writes a custom profile\'s new first name over the override the backend lays on it', async () => {
    mockProfilesApi.update.mockResolvedValue(PROFILES[0]);
    mockProfilesApi.updatePersonaName.mockResolvedValue({ ...PROFILES[0], persona_name: 'Kim' });
    await wrap(page({ selection: selection('profiles', 'custom-kai') }));
    await act(async () => { fireEvent.click(within(screen.getByTestId('profile-sheet')).getByRole('button', { name: /Modifier/ })); });
    const form = screen.getByRole('region', { name: 'Modifier le profil' });
    fireEvent.change(within(form).getByRole('textbox', { name: 'Prénom' }), { target: { value: 'Kim' } });
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /Enregistrer/ })); });
    expect(mockProfilesApi.update).toHaveBeenCalledWith('custom-kai', expect.objectContaining({ persona_name: 'Kim' }));
    expect(mockProfilesApi.updatePersonaName).toHaveBeenCalledWith('custom-kai', 'Kim');
    expect(mockProfilesApi.update.mock.invocationCallOrder[0])
      .toBeLessThan(mockProfilesApi.updatePersonaName.mock.invocationCallOrder[0]);
  });

  it('changes only the first name of a built-in profile', async () => {
    mockProfilesApi.updatePersonaName.mockResolvedValue(undefined);
    await wrap(page({ selection: selection('profiles', 'tech-lead') }));
    expect(screen.queryByTestId('profile-delete-tech-lead')).toBeNull();
    await act(async () => { fireEvent.click(within(screen.getByTestId('profile-sheet')).getByRole('button', { name: /Modifier/ })); });
    const form = screen.getByRole('region', { name: 'Modifier le profil' });
    expect(within(form).getByRole('textbox', { name: 'Nom *' })).toBeDisabled();
    fireEvent.change(within(form).getByRole('textbox', { name: 'Prénom' }), { target: { value: 'Leia' } });
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /Enregistrer/ })); });
    expect(mockProfilesApi.updatePersonaName).toHaveBeenCalledWith('tech-lead', 'Leia');
    expect(mockProfilesApi.update).not.toHaveBeenCalled();
  });

  it('creates a profile and a directive from the Automation menu', async () => {
    mockProfilesApi.create.mockResolvedValue(profile({ id: 'custom-rae', name: 'Reviewer' }));
    mockDirectivesApi.create.mockResolvedValue(directive({ id: 'custom-french', name: 'French' }));
    await wrap(page({ selection: selection('profiles') }));

    await act(async () => { fireEvent.click(screen.getAllByRole('button', { name: AUTOMATION_ACTIONS })[0]); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Nouveau profil' })); });
    const profileForm = screen.getByRole('region', { name: 'Nouveau profil' });
    fireEvent.change(within(profileForm).getByRole('textbox', { name: 'Nom *' }), { target: { value: 'Reviewer' } });
    fireEvent.change(within(profileForm).getByRole('textbox', { name: 'Persona (system prompt) *' }), { target: { value: 'Be precise.' } });
    await act(async () => { fireEvent.click(within(profileForm).getByRole('button', { name: /Créer un profil personnalisé/ })); });
    expect(mockProfilesApi.create).toHaveBeenCalledWith(expect.objectContaining({ name: 'Reviewer', persona_prompt: 'Be precise.' }));

    await act(async () => { fireEvent.click(screen.getAllByRole('button', { name: AUTOMATION_ACTIONS })[0]); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Nouvelle directive' })); });
    const directiveForm = screen.getByRole('region', { name: 'Nouvelle directive' });
    fireEvent.change(within(directiveForm).getByRole('textbox', { name: 'Nom *' }), { target: { value: 'French' } });
    fireEvent.change(within(directiveForm).getByRole('textbox', { name: 'Contenu (system prompt) *' }), { target: { value: 'Réponds en français.' } });
    await act(async () => { fireEvent.click(within(directiveForm).getByRole('button', { name: /Créer une directive personnalisée/ })); });
    expect(mockDirectivesApi.create).toHaveBeenCalledWith(expect.objectContaining({ name: 'French', content: 'Réponds en français.' }));
  });

  // KT-2326 — on these tabs « Créer avec l’IA » described a Quick Exec.
  it('offers to create a workflow with the AI from the profile and directive tabs', async () => {
    for (const tab of ['profiles', 'directives'] as const) {
      await wrap(page({ selection: selection(tab), onNavigateDiscussion: vi.fn() }));
      await act(async () => { fireEvent.click(screen.getAllByRole('button', { name: AUTOMATION_ACTIONS })[0]); });
      const ai = screen.getByRole('button', { name: /Créer avec l.IA/ });
      expect(ai, tab).toHaveTextContent('l\'IA vous génère le workflow complet');
      expect(ai, tab).not.toHaveTextContent(/Quick Exec|action rapide/);
      cleanup();
    }
  });

  it('edits a custom directive, and leaves a built-in one read-only', async () => {
    mockDirectivesApi.update.mockResolvedValue(DIRECTIVES[0]);
    await wrap(page({ selection: selection('directives', 'custom-terse') }));
    await act(async () => { fireEvent.click(within(screen.getByTestId('directive-sheet')).getByRole('button', { name: /Modifier/ })); });
    const form = screen.getByRole('region', { name: 'Modifier la directive' });
    fireEvent.change(within(form).getByRole('textbox', { name: 'Conflits' }), { target: { value: 'verbose' } });
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /Enregistrer/ })); });
    expect(mockDirectivesApi.update).toHaveBeenCalledWith('custom-terse', expect.objectContaining({ name: 'Terse', conflicts: ['verbose'] }));
    cleanup();

    await wrap(page({ selection: selection('directives', 'caveman') }));
    const sheet = screen.getByTestId('directive-sheet');
    expect(within(sheet).queryByRole('button', { name: /Modifier/ })).toBeNull();
    expect(screen.queryByTestId('directive-delete-caveman')).toBeNull();
  });

  it('deletes a custom profile once confirmed', async () => {
    mockProfilesApi.delete.mockResolvedValue(undefined);
    await wrap(page({ selection: selection('profiles', 'custom-kai') }));
    const remove = screen.getByTestId('profile-delete-custom-kai');
    fireEvent.click(remove);
    await act(async () => { fireEvent.click(screen.getByTestId('profile-delete-custom-kai')); });
    await waitFor(() => expect(mockProfilesApi.delete).toHaveBeenCalledWith('custom-kai'));
  });
});

// KT-2268 — the skill sheet of « Consignes des agents » shows the KT-2257 scan
// in its security slot, with KT-2257's states and words (never « safe »).
describe('Automation › Consignes des agents › skill scan (KT-2268)', () => {
  it('shows the skill\'s scan state on its sheet', async () => {
    mockSkillsApi.security.mockResolvedValue({
      skill_id: 'review', subject: 'review', hash: 'abc123', report: { state: 'flagged', findings: [], complete: true, incomplete_reasons: [] },
    });
    await wrap(page({ selection: selection('skills', 'review') }));
    const slot = await screen.findByTestId('skill-security');
    await waitFor(() => expect(within(slot).getByTestId('scan-state')).toHaveTextContent('Signaux trouvés'));
    expect(mockSkillsApi.security).toHaveBeenCalledWith('review');
  });

  it('says « no signal » as no guarantee, never as safe', async () => {
    mockSkillsApi.security.mockResolvedValue({
      skill_id: 'review', subject: 'review', hash: 'abc123', report: { state: 'no_signal', findings: [], complete: true, incomplete_reasons: [] },
    });
    await wrap(page({ selection: selection('skills', 'review') }));
    const slot = await screen.findByTestId('skill-security');
    await waitFor(() => expect(within(slot).getByTestId('scan-state')).toHaveTextContent('Aucun signal trouvé — pas une garantie'));
  });
});
