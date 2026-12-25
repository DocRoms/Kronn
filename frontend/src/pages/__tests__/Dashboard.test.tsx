import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, screen, act, cleanup, fireEvent } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { withDashboardRoutes } from '../../test/routerWrapper';

// Dashboard now opens its own WS (audit_finished toast) — never a real
// socket in tests.
vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })),
}));
// The activity bell subscribes to the socket too; it is not under test here,
// and it would take the place of Dashboard's handler as the latest subscriber.
vi.mock('../../hooks/useActivityOverview', () => ({
  useActivityOverview: () => ({ overview: null, failed: false, updatedAt: null, refetch: vi.fn() }),
}));

// Mock ALL API modules used by Dashboard and its children
vi.mock('../../lib/api', () => ({
  // Settings > Usage mounts TelemetryCoveragePanel when the lazy route opens.
  // Empty coverage is the honest neutral: no sessions, nothing claimed.
  telemetry: { coverage: vi.fn().mockResolvedValue([]) },
  measuredRatio: vi.fn(() => null),
  // KT-1320 — ProjectCard lists the named connections the audit picker offers.
  externalApi: { list: vi.fn().mockResolvedValue([]) },
  projects: {
    list: vi.fn().mockResolvedValue([]),
    scan: vi.fn().mockResolvedValue([]),
    newFolder: vi.fn().mockResolvedValue(null),
    create: vi.fn(),
    delete: vi.fn(),
    installTemplate: vi.fn(),
    auditStream: vi.fn(),
    // 0.8.3 (#311) — ProjectCard polls these at mount; without stubs
    // the mocked module returns undefined and the cards crash silently.
    auditStatus: vi.fn().mockResolvedValue(null),
    auditResumable: vi.fn().mockResolvedValue(null),
    docProvenance: vi.fn().mockResolvedValue({ docs: [], to_reconfirm: 0 }),
    agentFiles: vi.fn().mockResolvedValue({ policy: 'repo' }),
    githubConnection: vi.fn().mockResolvedValue({
      project_id: '', mode: 'not_connected', state: 'not_connected', machine_token_available: false,
      machine_token_source: null, on_github: false, scope: null, connected_on_upgrade: false, updated_at: null,
    }),
    auditStatusAll: vi.fn().mockResolvedValue([]),
    auditHistory: vi.fn().mockResolvedValue([]),
    auditTimeline: vi.fn().mockResolvedValue([]),
    auditEvidence: vi.fn().mockResolvedValue({
      project_id: '', status: 'NoTemplate', kind: 'no_documentation',
      state_file: 'docs/.kronn.json', runtime_workspace: '.kronn/',
      audit_runs: 0, interrupted_runs: 0, interruption_rate_percent: 0,
      resumable_after_step: null,
    }),
    contextAudit: vi.fn().mockResolvedValue({
      project_id: '',
      audit: {
        files: [], per_agent: [], proposal: [], findings: [],
        no_convention_found: true,
      },
      rendered: '',
      drift: null,
    }),
    // 0.8.7 — ProjectCard polls antiHalluStatus at mount.
    antiHalluStatus: vi.fn().mockResolvedValue({ present: false, file_exists: false }),
    injectAntiHallu: vi.fn().mockResolvedValue({ status: 'ok', result: 'noop' }),
  },
  mcps: {
    registry: vi.fn().mockResolvedValue([]),
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], customized_contexts: [] }),
  },
  agents: {
    detect: vi.fn().mockResolvedValue([]),
    install: vi.fn(),
    uninstall: vi.fn(),
    toggle: vi.fn(),
  },
  discussions: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    create: vi.fn(),
    delete: vi.fn(),
    update: vi.fn(),
    sendMessageStream: vi.fn(),
    runAgent: vi.fn(),
    _streamSSE: vi.fn(),
  },
  planning: {
    list: vi.fn().mockResolvedValue({ items: [], next_cursor: null }),
  },
  config: {
    getLanguage: vi.fn().mockResolvedValue('fr'),
    getUiLanguage: vi.fn().mockResolvedValue('fr'),
    saveUiLanguage: vi.fn().mockResolvedValue(undefined),
    getSttModel: vi.fn().mockResolvedValue(null),
    saveSttModel: vi.fn().mockResolvedValue(undefined),
    getTtsVoices: vi.fn().mockResolvedValue({}),
    saveTtsVoice: vi.fn().mockResolvedValue(undefined),
    getAgentAccess: vi.fn().mockResolvedValue(null),
  },
  skills: {
    list: vi.fn().mockResolvedValue([]),
  },
  profiles: {
    list: vi.fn().mockResolvedValue([]),
  },
  workflows: {
    list: vi.fn().mockResolvedValue([]),
  },
  pages: { capability: vi.fn().mockResolvedValue({ activated: false, activated_at: null }) },
}));

import { discussions as discussionsApi, projects as projectsApi } from '../../lib/api';
import { Dashboard } from '../Dashboard';
import type { DiscussionListItem, Project } from '../../types/generated';

beforeEach(() => {
  // The lists a spec feeds the page must not outlive it: back to empty.
  vi.mocked(projectsApi.list).mockReset().mockResolvedValue([]);
  vi.mocked(discussionsApi.list).mockReset().mockResolvedValue([]);
  vi.useFakeTimers({ shouldAdvanceTime: true });
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: false,
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  });
});

afterEach(() => {
  vi.useRealTimers();
  cleanup();
  localStorage.clear();
  document.title = 'Kronn';
});

const wrap = async (ui: React.ReactElement) => {
  let result: ReturnType<typeof render>;
  await act(async () => {
    result = render(<I18nProvider>{withDashboardRoutes(ui)}</I18nProvider>);
  });
  await act(async () => { await new Promise(r => setTimeout(r, 0)); });
  return result!;
};

const makeDiscussion = (id: string, msgCount: number): DiscussionListItem => ({
  // KT-595 — the list carries the pending-decision count now.
  pending_question_count: 0,
  no_agent: false,
  id,
  project_id: null,
  title: `Discussion ${id}`,
  agent: 'ClaudeCode',
  language: 'fr',
  participants: ['ClaudeCode'],
  messages: [],
  message_count: msgCount, non_system_message_count: msgCount,
  archived: false, pinned: false, pin_first_message: false,
  tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
  workspace_mode: 'Direct',
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
  awaiting_agent: false,
});

const makeProject = (id: string, name: string, org?: string): Project => ({
  id,
  name,
  path: org ? `/repos/${org}/${name}` : `/repos/${name}`,
  repo_url: null,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'NoTemplate',
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
});

describe('Dashboard — unseen badge & document.title', () => {
  it('does not render project loading content above the project master/detail layout', async () => {
    let resolveProjects!: (projects: Project[]) => void;
    vi.mocked(projectsApi.list).mockReturnValueOnce(new Promise(resolve => {
      resolveProjects = resolve;
    }));

    act(() => {
      render(<I18nProvider>{withDashboardRoutes(<Dashboard onReset={vi.fn()} />)}</I18nProvider>);
    });

    const main = document.querySelector('.dash-main');
    const projectPage = main?.querySelector('.project-page');
    expect(projectPage).not.toBeNull();
    expect(main?.querySelector(':scope > .dash-loading-bar')).toBeNull();
    expect(projectPage?.querySelector('.project-detail-loading')).toHaveTextContent('Chargement des projets');

    await act(async () => {
      resolveProjects([]);
      await Promise.resolve();
    });
  });

  it('shows unseen badge on discussions tab when on another page', async () => {
    const disc = makeDiscussion('d1', 3);
    vi.mocked(discussionsApi.list).mockResolvedValue([disc]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    const badge = screen.queryByText('3');
    expect(badge).toBeTruthy();
  });

  it('updates document.title with unseen count', async () => {
    const disc = makeDiscussion('d1', 5);
    vi.mocked(discussionsApi.list).mockResolvedValue([disc]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    expect(document.title).toBe('(5) Kronn');
  });

  // KT-2335 — the tour's archived demo discussion kept the badge up while the
  // list, where archives sit apart, showed nothing to read.
  it('leaves an archived discussion out of the unseen count', async () => {
    vi.mocked(discussionsApi.list).mockResolvedValue([
      makeDiscussion('d1', 2),
      { ...makeDiscussion('d2', 7), archived: true },
    ]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    expect(document.title).toBe('(2) Kronn');
  });

  it('shows no badge when all messages are seen', async () => {
    const disc = makeDiscussion('d1', 3);
    vi.mocked(discussionsApi.list).mockResolvedValue([disc]);
    localStorage.setItem('kronn:lastSeenMsgCount', JSON.stringify({ d1: 3 }));

    await wrap(<Dashboard onReset={vi.fn()} />);

    expect(document.title).toBe('Kronn');
  });

  it('refetches discussions when tab becomes visible', async () => {
    vi.mocked(discussionsApi.list).mockResolvedValue([]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    vi.mocked(discussionsApi.list).mockClear();

    const original = document.visibilityState;
    Object.defineProperty(document, 'visibilityState', { value: 'visible', configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
    });

    expect(vi.mocked(discussionsApi.list)).toHaveBeenCalled();

    Object.defineProperty(document, 'visibilityState', { value: original, configurable: true });
  });
});

describe('Dashboard — project list', () => {
  it('renders projects grouped by parent directory', async () => {
    const projects = [
      makeProject('p1', 'frontend', 'acme'),
      makeProject('p2', 'backend', 'acme'),
      makeProject('p3', 'solo-project'),
    ];
    // Give repo_url to acme projects so getProjectGroup extracts org name
    projects[0].repo_url = 'git@github.com:acme/frontend.git';
    projects[1].repo_url = 'git@github.com:acme/backend.git';
    vi.mocked(projectsApi.list).mockResolvedValue(projects);
    vi.mocked(discussionsApi.list).mockResolvedValue([]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    const body = document.body.textContent!;
    // Project names should be visible
    expect(body).toContain('frontend');
    expect(body).toContain('backend');
    expect(body).toContain('solo-project');
    // Org group header should appear for the acme group
    expect(body).toContain('acme');
  });

  it('renders search input that filters projects', async () => {
    const projects = [
      makeProject('p1', 'react-app'),
      makeProject('p2', 'rust-api'),
      makeProject('p3', 'vue-dashboard'),
      makeProject('p4', 'go-service'),
    ];
    vi.mocked(projectsApi.list).mockResolvedValue(projects);
    vi.mocked(discussionsApi.list).mockResolvedValue([]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    // All projects visible initially
    expect(document.body.textContent!).toContain('react-app');
    expect(document.body.textContent!).toContain('rust-api');

    // Type in search to filter
    const searchInput = document.body.querySelector('input[placeholder]') as HTMLInputElement;
    expect(searchInput).toBeTruthy();
    await act(async () => {
      fireEvent.change(searchInput, { target: { value: 'react' } });
    });

    // Only matching project should remain visible
    expect(document.body.textContent!).toContain('react-app');
    expect(document.body.textContent!).not.toContain('rust-api');
    expect(document.body.textContent!).not.toContain('vue-dashboard');
    expect(document.body.textContent!).not.toContain('go-service');
  });

  it('renders the new-project action in the project aside instead of the global nav', async () => {
    vi.mocked(projectsApi.list).mockResolvedValue([]);
    vi.mocked(discussionsApi.list).mockResolvedValue([]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    const newProjectButton = document.querySelector('[data-tour-id="new-project-btn"]');
    expect(newProjectButton).toBeTruthy();
    expect(newProjectButton?.closest('.collection-shell-titlebar')).toBeTruthy();
    expect(newProjectButton?.closest('nav')).toBeNull();
  });
});

describe('Dashboard — mobile responsive', () => {
  it('hides text labels on nav buttons when on mobile viewport', async () => {
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: query.includes('1099'),
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });

    vi.mocked(projectsApi.list).mockResolvedValue([]);
    vi.mocked(discussionsApi.list).mockResolvedValue([]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    // On mobile, nav buttons should have title attributes (for accessibility)
    // but should NOT display text labels inline (only icons)
    const navButtons = Array.from(document.body.querySelectorAll('.dash-nav-tabs [title]'));
    const tabButtons = navButtons.filter(b => {
      const title = b.getAttribute('title');
      return title && ['Projets', 'Discussions', 'MCPs', 'Workflows', 'Config'].includes(title);
    });

    // Each nav tab button should have a title attribute
    expect(tabButtons.length).toBeGreaterThan(0);

    // On mobile, the text label is hidden — button textContent should NOT contain the full label
    // (it only shows the icon, which renders as empty text in jsdom)
    for (const btn of tabButtons) {
      const title = btn.getAttribute('title')!;
      // The button text should NOT include the label (text is hidden on mobile)
      const textContent = btn.textContent ?? '';
      expect(textContent).not.toContain(title);
    }

    // Restore default matchMedia
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: false,
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });
  });
});

describe('Dashboard — Ctrl+Enter keyboard shortcuts', () => {
  it('bootstrap and clone forms open via new project button', async () => {
    vi.mocked(projectsApi.list).mockResolvedValue([]);
    vi.mocked(discussionsApi.list).mockResolvedValue([]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    const newProjectBtn = document.querySelector('[data-tour-id="new-project-btn"]') as HTMLButtonElement | null;
    expect(newProjectBtn).toBeTruthy();

    await act(async () => { newProjectBtn!.click(); });
    // No agent is usable here: the modal opens on the local folder (KT-2335).
    await act(async () => { document.querySelector<HTMLElement>('[data-tour-id="tab-bootstrap"]')!.click(); });

    // Both tabs should be visible: Bootstrap and Clone
    const body = document.body.textContent!;
    expect(body).toContain('Bootstrap');
    expect(body).toContain('Cloner');

    // Bootstrap form inputs should be present (name + description)
    const inputs = document.body.querySelectorAll('input');
    const nameInput = Array.from(inputs).find(i => i.placeholder === 'my-awesome-project');
    expect(nameInput).toBeTruthy();

    // The form wrapper should have onKeyDown (Ctrl+Enter support)
    // We verify by checking that a div wraps the form content
    const textareas = document.body.querySelectorAll('textarea');
    expect(textareas.length).toBeGreaterThan(0);
  });

  it('clone tab shows URL input', async () => {
    vi.mocked(projectsApi.list).mockResolvedValue([]);
    vi.mocked(discussionsApi.list).mockResolvedValue([]);

    await wrap(<Dashboard onReset={vi.fn()} />);

    // Open modal
    const newProjectBtn = document.querySelector('[data-tour-id="new-project-btn"]') as HTMLButtonElement;
    await act(async () => { newProjectBtn.click(); });

    // Switch to clone tab
    const cloneTab = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Cloner'));
    expect(cloneTab).toBeTruthy();
    await act(async () => { cloneTab!.click(); });

    // URL input should appear
    const inputs = document.body.querySelectorAll('input');
    const urlInput = Array.from(inputs).find(i => i.placeholder?.includes('github.com'));
    expect(urlInput).toBeTruthy();
  });
});

describe('Dashboard — audit_finished toast (0.9.0)', () => {
  // The WS hook is module-mocked; capture the handler Dashboard registers
  // so tests can inject audit_finished frames directly.
  const fireWs = async (msg: unknown) => {
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    const handler = vi.mocked(useWebSocket).mock.calls.at(-1)?.[0];
    expect(handler, 'Dashboard must register a WS handler').toBeTruthy();
    await act(async () => { handler!(msg as never); });
  };

  it('complete audit → success toast with the project name', async () => {
    await wrap(<Dashboard onReset={vi.fn()} />);
    await fireWs({
      type: 'audit_finished', project_id: 'p-x', status: 'complete',
      last_completed_step: 16, total_steps: 16, warned_steps: [], discussion_id: 'd1',
    });
    // Real fr i18n: the success copy mentions the validation discussion.
    expect(await screen.findByText(/Audit terminé —/)).toBeTruthy();
  });

  it('KT-2569 — the CI result of a linked pull request reaches the bell, the newest one only', async () => {
    const { getNotifications } = await import('../../lib/notifications');
    await wrap(<Dashboard onReset={vi.fn()} />);
    const news = (ci: string) => fireWs({
      type: 'pull_request_ci_changed', discussion_id: 'd1', repository: 'docroms/kronn', number: 12, ci,
    });
    await news('red');
    await news('green');
    const found = getNotifications().notices.filter(notice => notice.kind === 'pull_request_ci');
    expect(found).toHaveLength(1);
    expect(found[0]).toMatchObject({ args: ['green', 'docroms/kronn#12'], link: '/discussions/d1', seen: false });
    const update = {
      type: 'pull_request_ci_changed', discussion_id: 'd1', repository: 'docroms/kronn', number: 12,
      ci: 'green', reviews: 'Revues en attente · masking, sandboxing',
    };
    await fireWs(update);
    await fireWs(update);
    const latest = getNotifications().notices.filter(notice => notice.kind === 'pull_request_ci');
    expect(latest).toHaveLength(1);
    expect(latest[0].args).toEqual(['green', `docroms/kronn#12\n${update.reviews}`]);
  });

  it('interrupted with no warned step → warning toast falls back to position, never "?"', async () => {
    await wrap(<Dashboard onReset={vi.fn()} />);
    await fireWs({
      type: 'audit_finished', project_id: 'p-x', status: 'interrupted',
      last_completed_step: 12, total_steps: 16, warned_steps: [], discussion_id: null,
    });
    const toast = await screen.findByText(/Audit terminé avec avertissements/);
    expect(toast.textContent).toContain('12/16');
    expect(toast.textContent).not.toContain('?');
  });

  it('interrupted with warned steps → warning toast lists them', async () => {
    await wrap(<Dashboard onReset={vi.fn()} />);
    await fireWs({
      type: 'audit_finished', project_id: 'p-x', status: 'interrupted',
      last_completed_step: 16, total_steps: 16, warned_steps: [6, 8], discussion_id: null,
    });
    const toast = await screen.findByText(/Audit terminé avec avertissements/);
    expect(toast.textContent).toContain('6, 8');
  });

  it('interrupted run that still created its validation discussion → says the other steps are validated (KT-931)', async () => {
    await wrap(<Dashboard onReset={vi.fn()} />);
    await fireWs({
      type: 'audit_finished', project_id: 'p-x', status: 'interrupted',
      last_completed_step: 15, total_steps: 16, warned_steps: [5], discussion_id: 'disc-partial',
    });
    const toast = await screen.findByText(/Audit terminé avec des étapes en échec/);
    expect(toast.textContent).toContain('5');
    expect(toast.textContent).toContain('validation');
    expect(screen.queryByText(/validation non lancée/)).toBeNull();
  });
});
