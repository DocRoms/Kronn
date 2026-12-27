// KT-1591 — the bootstrap form silently ran the first audit-capable agent.
// It now offers the shared agent + tier picker and sends the user's choice.
import { act, cleanup, createEvent, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../lib/I18nContext';
import { withDashboardRoutes } from '../../test/routerWrapper';
import type { AgentDetection, AgentType } from '../../types/generated';
import { expectPopoverAboveOverlay } from '../../test/zIndexLayers';

const { detect, bootstrap, clone, addFolder, browse, newFolder } = vi.hoisted(() => ({
  detect: vi.fn(),
  bootstrap: vi.fn(),
  clone: vi.fn(),
  addFolder: vi.fn(),
  browse: vi.fn(),
  newFolder: vi.fn(),
}));

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })),
}));
vi.mock('../DiscussionsPage', () => ({ DiscussionsPage: () => <div data-testid="discussion-page" /> }));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock({
    agents: { detect },
    projects: { bootstrap, clone, addFolder, newFolder },
    setup: { browse },
    modelCatalogApi: { list: vi.fn().mockResolvedValue({ targets: [] }) },
  });
});

import { Dashboard } from '../Dashboard';

const agent = (agent_type: AgentType, overrides: Partial<AgentDetection> = {}): AgentDetection => ({
  name: agent_type,
  agent_type,
  installed: true,
  enabled: true,
  runtime_available: true,
  path: `/usr/bin/${agent_type}`,
  version: '1.0.0',
  latest_version: null,
  ...overrides,
} as AgentDetection);

async function openBootstrap(agents: AgentDetection[]) {
  detect.mockResolvedValue(agents);
  await act(async () => {
    render(<I18nProvider>{withDashboardRoutes(<Dashboard onReset={vi.fn()} />)}</I18nProvider>);
  });
  await act(async () => {
    fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="new-project-btn"]')!);
  });
}

function fillForm() {
  fireEvent.change(screen.getByPlaceholderText('my-awesome-project'), { target: { value: 'News Site' } });
  fireEvent.change(document.querySelector('.dash-field-textarea')!, { target: { value: 'A news site' } });
}

const submitButton = () => document.querySelector<HTMLButtonElement>('.dash-submit-btn')!;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
});

describe('Dashboard — bootstrap agent picker', () => {
  it('defaults to the first bootstrap-capable agent and sends the chosen agent and tier', async () => {
    bootstrap.mockResolvedValue({ project_id: 'p1', discussion_id: 'd1' });
    // Vibe cannot bootstrap (API-only) and stays out of the list.
    await openBootstrap([agent('Vibe'), agent('Codex'), agent('ClaudeCode')]);

    const picker = await screen.findByTestId('bootstrap-agent-picker');
    const trigger = picker.querySelector<HTMLButtonElement>('.kr-agent-switch-btn')!;
    expect(trigger.textContent).toContain('Claude Code');

    await act(async () => { fireEvent.click(trigger); });
    expect(screen.queryByRole('group', { name: /Vibe/ })).toBeNull();
    const codexEconomy = document.querySelector<HTMLButtonElement>(
      '[role="group"][aria-label="Codex"] [data-tier="economy"]',
    )!;
    await act(async () => { fireEvent.click(codexEconomy); });
    await waitFor(() => expect(trigger.textContent).toContain('Codex'));

    fillForm();
    await act(async () => { submitButton().click(); submitButton().click(); });

    expect(bootstrap).toHaveBeenCalledTimes(1);
    expect(bootstrap.mock.calls[0][0]).toMatchObject({
      name: 'News Site',
      agent: 'Codex',
      tier: 'economy',
      skill_ids: ['bootstrap-architect'],
    });
  });

  // KT-1701 — the popover (portaled to <body>) opened under the dialog overlay,
  // so no other agent or tier could be picked.
  it('opens the agent picker above the dialog overlay and lets another agent be chosen', async () => {
    bootstrap.mockResolvedValue({ project_id: 'p1', discussion_id: 'd1' });
    await openBootstrap([agent('Codex'), agent('ClaudeCode')]);

    const trigger = (await screen.findByTestId('bootstrap-agent-picker'))
      .querySelector<HTMLButtonElement>('.kr-agent-switch-btn')!;
    await act(async () => { fireEvent.click(trigger); });

    const popover = document.querySelector<HTMLElement>('.kr-agent-switch-popover')!;
    expect(popover).not.toBeNull();
    expectPopoverAboveOverlay(trigger, popover, 'dash-modal-overlay');

    await act(async () => {
      fireEvent.click(document.querySelector<HTMLButtonElement>(
        '[role="group"][aria-label="Codex"] [data-tier="reasoning"]',
      )!);
    });
    fillForm();
    await act(async () => { fireEvent.click(submitButton()); });
    expect(bootstrap.mock.calls[0][0]).toMatchObject({ agent: 'Codex', tier: 'reasoning' });
  });

  it('keeps the Reasoning tier by default for the bootstrap discussion', async () => {
    bootstrap.mockResolvedValue({ project_id: 'p1', discussion_id: 'd1' });
    await openBootstrap([agent('ClaudeCode')]);
    await screen.findByTestId('bootstrap-agent-picker');

    fillForm();
    await act(async () => { fireEvent.click(submitButton()); });

    expect(bootstrap.mock.calls[0][0]).toMatchObject({ agent: 'ClaudeCode', tier: 'reasoning' });
  });

  it('disables the submit and explains why when no agent can bootstrap', async () => {
    await openBootstrap([agent('Vibe'), agent('Codex', { enabled: false })]);
    await act(async () => { fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="tab-bootstrap"]')!); });

    expect(await screen.findByTestId('bootstrap-no-agent')).toBeTruthy();
    expect(screen.queryByTestId('bootstrap-agent-picker')).toBeNull();
    fillForm();
    expect(submitButton().disabled).toBe(true);
    await act(async () => { fireEvent.click(submitButton()); });
    expect(bootstrap).not.toHaveBeenCalled();
  });
});

describe('Dashboard — where a new project goes (KT-2385)', () => {
  it('names the folder a created or cloned project goes in, and none for a local folder', async () => {
    newFolder.mockResolvedValue('/home/me/Repos');
    await openBootstrap([agent('ClaudeCode')]);

    const shown = await screen.findByTestId('new-project-folder');
    expect(shown.textContent).toBe('Le projet sera créé dans /home/me/Repos');
    await act(async () => {
      fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="tab-clone"]')!);
    });
    expect(screen.getByTestId('new-project-folder').textContent).toBe('Le dépôt sera cloné dans /home/me/Repos');
    await act(async () => {
      fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="tab-folder"]')!);
    });
    expect(screen.queryByTestId('new-project-folder')).toBeNull();
  });

  // Round 4 (NIT) — once a name is typed, the hint names the project's own folder; the parent until then.
  it('names the project’s own folder once a name is typed', async () => {
    newFolder.mockImplementation(async (typed?: { name?: string; url?: string }) => {
      const raw = typed?.url ? typed.url.split('/').pop()!.replace(/\.git$/, '') : typed?.name ?? '';
      const dir = raw.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
      return dir ? `/home/me/Repos/${dir}` : '/home/me/Repos';
    });
    await openBootstrap([agent('ClaudeCode')]);

    expect((await screen.findByTestId('new-project-folder')).textContent).toBe('Le projet sera créé dans /home/me/Repos');
    fireEvent.change(screen.getByPlaceholderText('my-awesome-project'), { target: { value: 'News Site' } });
    await waitFor(() => expect(screen.getByTestId('new-project-folder').textContent)
      .toBe('Le projet sera créé dans /home/me/Repos/news-site'));
    expect(newFolder).toHaveBeenLastCalledWith({ name: 'News Site' });
    // The end of a long path stays whole, with its separator: « …/news-site ».
    expect(screen.getByTestId('new-project-folder').querySelector('.dash-new-folder-tail')?.textContent).toBe('/news-site');
    expect(screen.getByTestId('new-project-folder').querySelector('.dash-new-folder-head')?.textContent).toBe('/home/me/Repos');

    await act(async () => {
      fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="tab-clone"]')!);
    });
    fireEvent.change(screen.getByPlaceholderText('https://github.com/... ou git@github.com:...'), { target: { value: 'https://github.com/me/Site.git' } });
    await waitFor(() => expect(screen.getByTestId('new-project-folder').textContent)
      .toBe('Le dépôt sera cloné dans /home/me/Repos/site'));
  });
});

describe('Dashboard — add a local folder (KT-2335)', () => {
  const folderTab = () => document.querySelector<HTMLElement>('[data-tour-id="tab-folder"]')!;

  it('opens on the local folder when no agent can bootstrap', async () => {
    await openBootstrap([agent('Vibe'), agent('Codex', { auth_ready: false })]);
    expect(folderTab().dataset['active']).toBe('true');
    expect(screen.getByTestId('add-folder-form')).toBeTruthy();
    expect(screen.queryByTestId('bootstrap-no-agent')).toBeNull();
  });

  it('still opens on Bootstrap when an agent can run it', async () => {
    await openBootstrap([agent('ClaudeCode')]);
    expect(document.querySelector<HTMLElement>('[data-tour-id="tab-bootstrap"]')!.dataset['active']).toBe('true');
  });

  it('keeps the typed folder after a refusal and names it in French', async () => {
    const { ApiRequestError } = await import('../../lib/apiRequestError');
    addFolder.mockRejectedValueOnce(new ApiRequestError(
      'Directory does not exist', 'project_path_missing', { error_params: { folder: '/home/me/notes' } },
    ));
    await openBootstrap([]);
    const path = screen.getByTestId('add-folder-path');
    fireEvent.change(path, { target: { value: '/home/me/notes' } });
    await act(async () => { fireEvent.submit(path.closest('form')!); });
    expect(await screen.findByText(/Kronn ne trouve pas le dossier « \/home\/me\/notes »/)).toBeTruthy();
    expect(path).toHaveValue('/home/me/notes');
    expect(screen.queryByText(/Directory does not exist/)).toBeNull();
  });

  it('adds the folder on Enter', async () => {
    addFolder.mockResolvedValue({});
    await openBootstrap([]);
    const path = screen.getByTestId('add-folder-path');
    fireEvent.change(path, { target: { value: '/home/me/notes' } });
    expect(screen.getByTestId('add-folder-submit').getAttribute('type')).toBe('submit');
    await act(async () => { fireEvent.submit(path.closest('form')!); });
    expect(addFolder).toHaveBeenCalledWith({ path: '/home/me/notes', name: undefined });
  });

  // KT-1070 — two events before React renders again: `disabled` is still stale.
  it('adds the folder once when submitted twice at once', async () => {
    addFolder.mockResolvedValue({});
    await openBootstrap([]);
    const path = screen.getByTestId('add-folder-path');
    fireEvent.change(path, { target: { value: '/home/me/notes' } });
    addFolder.mockClear();
    await act(async () => {
      const form = path.closest('form')!;
      fireEvent.submit(form);
      fireEvent.submit(form);
    });
    expect(addFolder).toHaveBeenCalledTimes(1);
  });

  it('warns when the folder was added without the Docker bridge', async () => {
    addFolder.mockResolvedValue({ mcp_sync_report: { status: 'MissingBridge' } });
    await openBootstrap([]);
    const path = screen.getByTestId('add-folder-path');
    fireEvent.change(path, { target: { value: '/home/me/notes' } });
    await act(async () => { fireEvent.submit(path.closest('form')!); });
    expect(screen.getByText(/KRONN_INTROSPECTION_PUBLIC_PATH/)).toBeInTheDocument();
  });

  it('fills the path from the folder picker, and its Escape leaves the modal open', async () => {
    browse.mockResolvedValue({
      path: '/home/me', parent: '/home', roots: [],
      entries: [{ name: 'notes', path: '/home/me/notes', is_repository: false }], truncated: false,
    });
    await openBootstrap([]);
    await act(async () => { fireEvent.click(screen.getByTestId('add-folder-browse')); });
    const picker = await screen.findByRole('dialog', { name: 'Choisissez le dossier du projet' });
    await act(async () => { fireEvent.click(await screen.findByRole('radio', { name: 'Sélectionner notes' })); });
    await act(async () => { fireEvent.click(screen.getByText('Utiliser ce dossier')); });
    expect(picker.isConnected).toBe(false);
    expect((screen.getByTestId('add-folder-path') as HTMLInputElement).value).toBe('/home/me/notes');

    await act(async () => { fireEvent.click(screen.getByTestId('add-folder-browse')); });
    const again = await screen.findByRole('dialog', { name: 'Choisissez le dossier du projet' });
    await act(async () => { fireEvent.keyDown(document.activeElement ?? again, { key: 'Escape' }); });
    expect(again.isConnected).toBe(false);
    expect(screen.getByTestId('add-folder-form')).toBeTruthy();
  });

  it('marks its Escape as handled, so the phone project list stays open behind it', async () => {
    await openBootstrap([]);
    const dialog = screen.getByRole('dialog', { name: 'Ajouter un projet' });
    const escape = createEvent.keyDown(dialog, { key: 'Escape' });
    await act(async () => { fireEvent(dialog, escape); });
    expect(escape.defaultPrevented).toBe(true);
    expect(dialog.isConnected).toBe(false);
  });
});

// KT-2335 — the new-project toasts speak the UI language and never print a raw error.
describe('Dashboard — new project toasts (KT-2335)', () => {
  it('names the bootstrapped project in the success toast', async () => {
    bootstrap.mockResolvedValue({ project_id: 'p1', discussion_id: 'd1' });
    await openBootstrap([agent('ClaudeCode')]);
    fillForm();
    await act(async () => { fireEvent.click(submitButton()); });
    expect(await screen.findByText('Projet « News Site » créé')).toBeTruthy();
  });

  it('shows the readable reason of a failed bootstrap, without a raw prefix', async () => {
    bootstrap.mockRejectedValue(new Error('Un projet porte déjà ce nom'));
    await openBootstrap([agent('ClaudeCode')]);
    fillForm();
    await act(async () => { fireEvent.click(submitButton()); });
    expect(await screen.findByText('Un projet porte déjà ce nom')).toBeTruthy();
    expect(screen.queryByText(/Erreur:|Error:/)).toBeNull();
  });

  // KT-2340 — a refusal the server codes is worded here, with the folder it names.
  it('words a coded refusal of the create in the interface language', async () => {
    const { ApiRequestError } = await import('../../lib/apiRequestError');
    bootstrap.mockRejectedValue(new ApiRequestError(
      'Directory already exists: /repos/news-site', 'project_folder_exists',
      { error_params: { folder: '/repos/news-site' } },
    ));
    await openBootstrap([agent('ClaudeCode')]);
    fillForm();
    await act(async () => { fireEvent.click(submitButton()); });
    expect(await screen.findByText(/Le dossier « \/repos\/news-site » existe déjà/)).toBeTruthy();
    expect(screen.queryByText(/Directory already exists/)).toBeNull();
  });

  // A clone runs no agent: it goes through with none usable, and sends none.
  it('clones with no usable agent', async () => {
    clone.mockResolvedValue({ project_id: 'p2', discussion_id: null });
    await openBootstrap([agent('Vibe'), agent('Codex', { auth_ready: false })]);
    await act(async () => { fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="tab-clone"]')!); });
    fireEvent.change(screen.getByPlaceholderText('https://github.com/... ou git@github.com:...'), { target: { value: 'https://github.com/acme/site.git' } });
    expect(submitButton().disabled).toBe(false);
    await act(async () => { submitButton().click(); submitButton().click(); });
    expect(clone).toHaveBeenCalledExactlyOnceWith({ url: 'https://github.com/acme/site.git', name: null });
    expect(await screen.findByText('Dépôt cloné avec succès')).toBeTruthy();
  });
});
