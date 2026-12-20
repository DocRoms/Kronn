// KT-2451 — every sentence of a room's « Accès » panel about what an agent can
// do says what the launch enforces, per agent family, read in two locales.
import { describe, it, expect, vi, beforeAll, beforeEach } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import { loadLocale, t as translate } from '../../lib/i18n';
import type { DiscussionProjectGrant, DiscussionScope, Project } from '../../types/generated';
import type * as I18n from '../../lib/i18n';

const api = vi.hoisted(() => ({
  scope: vi.fn(),
  scopeLeftOut: vi.fn(async () => []),
  grantScope: vi.fn(),
  revokeScope: vi.fn(),
  approveScopeRequest: vi.fn(),
  declineScopeRequest: vi.fn(),
}));
const trustApi = vi.hoisted(() => ({ get: vi.fn(), instance: vi.fn() }));
const current = vi.hoisted(() => ({ locale: 'fr' as 'fr' | 'en' }));
vi.mock('../../lib/api', () => ({ discussions: api, trust: trustApi }));
vi.mock('../../lib/I18nContext', async () => {
  const i18n = await vi.importActual<typeof I18n>('../../lib/i18n');
  return {
    useT: () => ({
      t: (key: string, ...args: (string | number)[]) => i18n.t(current.locale, key, ...args),
      tp: (key: string, count: number, ...args: (string | number)[]) => i18n.tPlural(current.locale, key, count, ...args),
      locale: current.locale,
    }),
  };
});

import { DiscussionScopeSection } from '../DiscussionScope';

const projects = [
  { id: 'p1', name: 'front', path: '/p1' },
  { id: 'p2', name: 'api', path: '/p2' },
  { id: 'p3', name: 'infra', path: '/p3' },
] as unknown as Project[];

function grant(overrides: Partial<DiscussionProjectGrant>): DiscussionProjectGrant {
  return {
    id: 'g1', discussion_id: 'd1', project_id: 'p2', project_name: 'api', access: 'read', source: 'link',
    request_id: null, granted_by: 'romu', granted_at: '2026-10-16T10:00:00Z',
    revoked_by: null, revoked_at: null, revoked_reason: null, ...overrides,
  };
}

function scope(overrides: Partial<DiscussionScope> = {}): DiscussionScope {
  return {
    discussion_id: 'd1', primary_project_id: 'p1', grants: [], revoked: [], requests: [], fingerprint: 'fp-1', requestable: [],
    code_access: [], ...overrides,
  };
}

/** The sentences as each locale must word them. */
const WORDS = {
  fr: {
    everyProject: "Claude Code est en Accès complet : il modifie aussi ce projet et tous les projets enregistrés ; seule une consigne protège leurs identifiants.",
    everyProjectTools: "Ollama est en Accès complet : ses outils de fichiers modifient aussi ce projet et tous les projets enregistrés, jamais leurs identifiants.",
    container: 'Sous Docker, Codex tourne sans confinement à tous les niveaux : il peut modifier les projets ouverts en lecture.',
    noSandbox: "ne le modifie pas : cette machine n'a pas de bac à sable, l'agent n'a que les outils de Kronn.",
    codexSandbox: "le lit, ainsi que tout le disque tel quel, secrets compris, et ne modifie rien : cette machine n'a pas de bac à sable pour Codex en dessous de l'Accès complet.",
    openLevel: 'Modifier le niveau (Accès › Niveau)',
    notEnabled: "ne se lance qu'une fois activé.",
    openSettings: 'Ouvrir Réglages › Agents et modèles › Gemini CLI',
    noFileTools: "ne l'atteint pas : ce modèle n'utilise pas d'outils de fichiers.",
    unconfined: 'le modifie comme son propre projet (sans confinement)',
    fullHint: 'Les agents en Accès complet peuvent modifier tous les dépôts enregistrés, y compris les nouveaux. Un agent réglé plus bas garde les autorisations enregistrées.',
    readAllows: "Un agent en Accès complet, ou Codex sous Docker (sans confinement), n'est retenu que par une consigne ; en dessous de l'Accès complet, Codex sur une machine sans bac à sable lit le disque tel quel, secrets compris, et ne modifie rien.",
    hintFull: "Un agent en Accès complet, ou Codex sous Docker, n'est retenu que par une consigne ; en dessous de l'Accès complet, Codex sur une machine sans bac à sable lit le disque tel quel, secrets compris, et ne modifie rien.",
    hintShell: 'Sur macOS, le shell de Claude Code et de Codex lit aussi les projets non ouverts, secrets masqués ; sous Linux avec bubblewrap, ils lui restent fermés.',
  },
  en: {
    everyProject: 'Claude Code runs at Full access: it also edits this project and every registered project; only an instruction keeps it off their credentials.',
    everyProjectTools: 'Ollama runs at Full access: its file tools also edit this project and every registered project, never their credentials.',
    container: 'Under Docker, Codex runs unconfined at every level: it can edit projects opened for reading.',
    noSandbox: "does not edit it: this machine has no sandbox, so the agent has Kronn's tools only.",
    codexSandbox: 'reads it, and the whole disk as it is, secrets included, and edits nothing: this machine has no sandbox for Codex below Full access.',
    openLevel: 'Change the level (Access › Level)',
    notEnabled: 'starts only once enabled.',
    openSettings: 'Open Settings › Agents and models › Gemini CLI',
    noFileTools: 'does not reach it: this model uses no file tools.',
    unconfined: 'edits it like its own project (unconfined)',
    fullHint: 'Agents at Full access can edit every registered repository, new ones included. An agent set lower keeps the saved grants.',
    readAllows: 'An agent at Full access, or Codex under Docker (unconfined), is held back by an instruction only; below Full access, Codex on a machine with no sandbox reads the disk as it is, secrets included, and edits nothing.',
    hintFull: 'An agent at Full access, or Codex under Docker, is held back by an instruction only; below Full access, Codex on a machine with no sandbox reads the disk as it is, secrets included, and edits nothing.',
    hintShell: "On macOS, Claude Code's and Codex's shell also reads the projects not opened, secrets hidden; on Linux with bubblewrap, they stay closed to it.",
  },
} as const;

const LOCALES = ['fr', 'en'] as const;

beforeAll(async () => {
  await Promise.all(LOCALES.map(locale => loadLocale(locale)));
});

describe.each(LOCALES)('the room access panel in %s (KT-2451)', locale => {
  const words = WORDS[locale];
  const t = (key: string, ...args: (string | number)[]) => translate(locale, key, ...args);
  const renderSection = (primaryProjectId: string | null = 'p1') => render(
    <DiscussionScopeSection discussionId="d1" primaryProjectId={primaryProjectId} projects={projects} toast={vi.fn()} t={t} />,
  );

  beforeEach(() => {
    current.locale = locale;
    [...Object.values(api), ...Object.values(trustApi)].forEach(fn => fn.mockReset());
  });

  it('says under a Lecture project which agents edit it anyway', async () => {
    api.scope.mockResolvedValue(scope({
      grants: [grant({ id: 'g-read', access: 'read' }), grant({ id: 'g-plan', project_id: 'p3', project_name: 'infra', access: 'plan' })],
      code_access: [
        { agent: 'ClaudeCode', edit: 'unconfined', read: 'every_project' },
        { agent: 'Ollama', edit: 'opened', read: 'every_project_tools' },
        { agent: 'Codex', edit: 'unconfined', read: 'container' },
        { agent: 'GeminiCli', edit: 'not_enabled', read: 'reads' },
      ],
    }));
    renderSection();
    const line = await screen.findByTestId('disc-scope-grant-g-read');
    const list = within(line).getByTestId('disc-scope-read-agents');
    // KT-2542 — laid out as the Modification list: same block, one dot per agent.
    expect(list).toHaveClass('disc-scope-agents');
    expect(list.querySelectorAll('li .disc-scope-agent-dot')).toHaveLength(3);
    const text = list.textContent ?? '';
    expect(text).toContain(words.everyProject);
    expect(text).toContain(words.everyProjectTools);
    expect(text).toContain(words.container);
    expect(text).not.toContain('Gemini');
    expect(text).not.toMatch(/access\.[a-z]/);
    // A project opened for its tasks keeps its files read-only the same way.
    const plan = within(screen.getByTestId('disc-scope-grant-g-plan')).getByTestId('disc-scope-read-agents');
    expect(plan.textContent).toContain(words.everyProject);
  });

  // KT-2542 — « accordé par human » showed the stored English actor.
  it('names who granted and revoked as the interface does, a pseudo as written', async () => {
    api.scope.mockResolvedValue(scope({ grants: [
      grant({ id: 'g-human', granted_by: 'human' }),
      grant({ id: 'g-level', project_id: 'p3', project_name: 'infra', granted_by: 'trust level full' }),
      grant({ id: 'g-old', project_id: 'p4', project_name: 'docs', granted_by: 'romu', revoked_by: 'human', revoked_at: '2026-10-16T11:00:00Z' }),
    ] }));
    renderSection();
    const human = await screen.findByTestId('disc-scope-grant-g-human');
    expect(human.textContent).toContain(t('disc.humanAuthor'));
    expect(screen.getByTestId('disc-scope-grant-g-level').textContent).toContain(t('trust.level.full'));
    expect(document.body.textContent).not.toContain('trust level');
    if (locale === 'fr') expect(document.body.textContent).not.toMatch(/\bhuman\b/);
  });

  it('names no Lecture line when every agent only reads it', async () => {
    api.scope.mockResolvedValue(scope({
      grants: [grant({ id: 'g-read', access: 'read' })],
      code_access: [{ agent: 'ClaudeCode', edit: 'opened', read: 'reads' }],
    }));
    renderSection();
    const line = await screen.findByTestId('disc-scope-grant-g-read');
    expect(within(line).queryByTestId('disc-scope-read-agents')).toBeNull();
  });

  it('says why each agent does not edit a Modification project, and where to change it', async () => {
    api.scope.mockResolvedValue(scope({
      grants: [grant({ id: 'g-code', project_id: 'p3', project_name: 'infra', access: 'code' })],
      code_access: [
        { agent: 'ClaudeCode', edit: 'no_sandbox', read: 'reads' },
        { agent: 'Codex', edit: 'codex_sandbox', read: 'reads' },
        { agent: 'GeminiCli', edit: 'not_enabled', read: 'reads' },
        { agent: 'Ollama', edit: 'no_file_tools', read: 'reads' },
        { agent: 'Vibe', edit: 'unconfined', read: 'every_project' },
      ],
    }));
    renderSection();
    const agents = await screen.findByTestId('disc-scope-agents');
    const line = (agent: string) => within(agents).getByTestId(`disc-scope-agent-${agent}`);
    expect(line('ClaudeCode').textContent).toContain(words.noSandbox);
    expect(line('Codex').textContent).toContain(words.codexSandbox);
    const level = within(line('Codex')).getByRole('link', { name: words.openLevel });
    expect(level.getAttribute('href')).toBe('#access-panel-level');
    expect(line('GeminiCli').textContent).toContain(words.notEnabled);
    const settings = within(line('GeminiCli')).getByRole('link', { name: words.openSettings });
    expect(settings.getAttribute('href')).toContain('settings-agent-config');
    expect(line('Ollama').textContent).toContain(words.noFileTools);
    expect(line('Vibe').textContent).toContain(words.unconfined);
    expect(agents.textContent).not.toMatch(/access\.[a-z]/);
  });

  it('names no agent under a grant of a room without a project', async () => {
    api.scope.mockResolvedValue(scope({
      primary_project_id: null,
      grants: [grant({ id: 'g-code', project_id: 'p3', access: 'code' })],
      code_access: [{ agent: 'ClaudeCode', edit: 'opened', read: 'reads' }],
    }));
    renderSection(null);
    await screen.findByTestId('disc-scope-grant-g-code');
    expect(screen.queryByTestId('disc-scope-agents')).toBeNull();
  });

  it('promises closed credentials only to a confined agent', async () => {
    api.scope.mockResolvedValue(scope());
    renderSection();
    const section = await screen.findByTestId('disc-scope-section');
    await screen.findByTestId('disc-scope-none');
    expect(section.textContent).toContain(words.hintFull);
    expect(section.textContent).toContain(words.hintShell);
    expect(screen.getByTestId('disc-scope-add-allows').textContent).toContain(words.readAllows);
  });

  it('says at Accès complet that an agent set lower keeps the saved grants', async () => {
    api.scope.mockResolvedValue(scope({ full_access_projects: { p2: 'api' } }));
    renderSection();
    const section = await screen.findByTestId('disc-scope-section');
    await within(section).findByText(words.fullHint);
  });
});
