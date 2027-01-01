import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { ArtifactImportPreview, ArtifactImportResult, ConnectionImportNeed, ConnectionImportNote } from '../../types/generated';
import { ArtifactImportDialog } from '../ArtifactImportDialog';
import { expectOnePrimary } from '../../test/onePrimary';
import { resetEmbedAllowedOriginsForTests, useEmbedAllowedOrigins } from '../../hooks/useEmbedAllowedOrigins';

/** What an open Page would draw from: the shared allowed-sites store. */
function StoreProbe() {
  const origins = useEmbedAllowedOrigins();
  return <output data-testid="store-probe">{origins ? [...origins].join(',') : 'unknown'}</output>;
}

const mocks = vi.hoisted(() => ({ removeExec: vi.fn(), preview: vi.fn(), commit: vi.fn(), projects: vi.fn(), origins: vi.fn(), changeOrigins: vi.fn() }));
vi.mock('../../lib/api', () => ({
  pages: { previewImport: mocks.preview, importArtifact: mocks.commit },
  quickExecs: { delete: mocks.removeExec },
  projects: { list: mocks.projects },
  config: { getEmbedOrigins: mocks.origins, changeEmbedOrigins: mocks.changeOrigins },
}));
vi.mock('../../hooks/useWebSocket', () => ({ useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })) }));
vi.mock('../../lib/I18nContext', () => ({ useT: () => ({
  locale: 'en',
  t: (key: string, ...args: unknown[]) => args.length ? `${key}:${args.join(',')}` : key,
  tp: (key: string, count: number) => `${key}:${count}`,
}) }));

const preview: ArtifactImportPreview = {
  title: 'Équipe 🦀', entries: [
    { kind: 'artifact', source_id: 'a', name: 'Équipe 🦀', disposition: 'create', existing_id: 'a', reason: 'root' },
    { kind: 'quick_api', source_id: 'qa', name: 'Metrics', disposition: 'reuse', existing_id: 'qa', reason: 'identical' },
  ], issues: [], warnings: [], digest: 'digest-1', can_import: true, embed_origins: [], skills: [], bindings: [],
  connections: [],
  pasted_ids_replaced: 0, data: [], empty_data: [],
};
const result: ArtifactImportResult = { artifact: {
  id: 'new-a', title: 'Équipe 🦀', slug: 'new-a', project_id: null, current_revision_id: 'new-r', data_revision: 0,
  created_at: '2026-09-23T00:00:00Z', updated_at: '2026-09-23T00:00:00Z', last_published_at: null, pinned: false, archived: false, html_size_bytes: 0,
}, entries: preview.entries, skills: [], bindings: [], allowed_embed_origins: [], not_allowed_embed_origins: [], embed_origins_error: null, connection_notes: [], warnings: [], disabled: [], dropped: [] };
const content = JSON.stringify({ kind: 'kronn.artifact', version: 1 });
const chooseFile = async (text = content, size?: number) => {
  const file = new File([text], 'team.kronn-artifact.json', { type: 'application/json' });
  if (size !== undefined) Object.defineProperty(file, 'size', { value: size });
  fireEvent.change(screen.getByLabelText('pages.import.file'), { target: { files: [file] } });
  await waitFor(() => expect(screen.getByLabelText('pages.import.file')).not.toBeDisabled());
};
const inspect = async () => {
  await chooseFile();
  fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
  await screen.findByRole('button', { name: 'pages.import.confirm' });
};

beforeEach(() => {
  vi.clearAllMocks(); mocks.projects.mockResolvedValue([]); mocks.preview.mockResolvedValue(preview); mocks.commit.mockResolvedValue(result);
  mocks.origins.mockResolvedValue([]);
});
afterEach(cleanup);

describe('ArtifactImportDialog', () => {
  describe('an Artifact already here (#953)', () => {
    const copy = { id: 'a', name: 'Team', status: 'conflict' as const, to_confirm: true, seen: 'as-shown', other_identity: false,
      changed_children: ['Refresh'], dropped: [{ kind: 'quick_exec' as const, id: 'qe', name: 'Disk' }] };
    const here: ArtifactImportPreview = { ...preview, existing_copy: copy };
    const checked = async () => {
      mocks.preview.mockResolvedValue(here);
      await chooseFile();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
      return screen.findByTestId('import-existing-copy');
    };

    it('is updated in place once what it replaces is confirmed, then says what the file dropped', async () => {
      mocks.commit.mockResolvedValue({ ...result, disabled: ['Refresh'], dropped: copy.dropped });
      mocks.removeExec.mockResolvedValue(undefined);
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      const block = await checked();
      expect(block).toHaveTextContent('imp.copy.changedBeside:Refresh');
      expect(block).toHaveTextContent('imp.copy.dropped:Disk');
      const update = await screen.findByRole('button', { name: 'imp.updateCopy' });
      expect(update).toBeDisabled();
      fireEvent.click(within(block).getByRole('checkbox'));
      fireEvent.click(update);
      await waitFor(() => expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({ update_copy: 'overwrite', update_seen: 'as-shown' })));
      expect(await screen.findByTestId('import-disabled-workflows')).toHaveTextContent('Refresh');
      fireEvent.click(screen.getByRole('button', { name: 'imp.dropped.delete:Disk' }));
      fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'imp.dropped.delete:Disk' }));
      await waitFor(() => expect(mocks.removeExec).toHaveBeenCalledWith('qe'));
      expect(await screen.findByText('imp.dropped.deleted')).toBeInTheDocument();
    });

    it('can be added as another copy', async () => {
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      const block = await checked();
      fireEvent.click(within(block).getByRole('radio', { name: 'imp.copy.add' }));
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
      const add = await screen.findByRole('button', { name: 'pages.import.confirm' });
      await waitFor(() => expect(add).toBeEnabled());
      fireEvent.click(add);
      await waitFor(() => expect(mocks.commit).toHaveBeenCalled());
      expect(mocks.commit.mock.calls[0]?.[0]).not.toHaveProperty('update_copy');
    });
  });

  describe('file picker (KT-1914)', () => {
    it('shows a labelled button over a hidden input, not the browser\'s English file control', () => {
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      const input = screen.getByLabelText('pages.import.file') as HTMLInputElement;
      expect(input.type).toBe('file');
      expect(input.hidden).toBe(true);
      expect(screen.getByText('pages.import.noFile')).toBeInTheDocument();
      const click = vi.spyOn(input, 'click');
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.chooseFile' }));
      expect(click).toHaveBeenCalledTimes(1);
    });

    it('names the chosen file in place of the empty-state text', async () => {
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await chooseFile();
      expect(screen.getByText('team.kronn-artifact.json')).toBeInTheDocument();
      expect(screen.queryByText('pages.import.noFile')).toBeNull();
    });
  });

  // KT-2452 (review) — the file input is hidden; the focus opens on a visible control.
  it('opens with the focus on its visible file button, inside the dialog', () => {
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    const focused = document.activeElement as HTMLElement;
    expect(focused).toBe(screen.getByRole('button', { name: 'pages.import.chooseFile' }));
    expect(focused.hidden).toBe(false);
    expect(screen.getByRole('dialog')).toContainElement(focused);
  });

  it('wraps Tab and Shift+Tab between its first and last enabled controls', () => {
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    const first = screen.getByRole('button', { name: 'common.close' });
    const last = screen.getByRole('button', { name: 'common.cancel' });
    act(() => last.focus());
    fireEvent.keyDown(window, { key: 'Tab' });
    expect(document.activeElement).toBe(first);
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(last);
  });

  // KT-2452 — the callers pass their callbacks inline and re-render while it is open.
  it('keeps the focus where it is when the parent re-renders, and closes with the latest callback', () => {
    const first = vi.fn();
    const view = render(<ArtifactImportDialog onClose={first} onImported={vi.fn()} />);
    const project = screen.getByLabelText('pages.import.project');
    act(() => project.focus());

    const latest = vi.fn();
    view.rerender(<ArtifactImportDialog onClose={latest} onImported={vi.fn()} />);
    expect(document.activeElement).toBe(project);

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(latest).toHaveBeenCalledTimes(1);
    expect(first).not.toHaveBeenCalled();
  });

  describe('external content', () => {
    const withSites: ArtifactImportPreview = {
      ...preview,
      embed_origins: [
        { origin: 'https://player.example.com', already_allowed: false },
        { origin: 'https://suno.com', already_allowed: true },
        { origin: 'https://tracker.example', already_allowed: false },
      ],
    };
    const row = (origin: string) => document.querySelector<HTMLElement>(`[data-origin="${origin}"]`)!;
    const button = (origin: string, name: string) =>
      Array.from(row(origin).querySelectorAll('button')).find(item => item.textContent === name)!;

    it('lists each site once, and says when it is already allowed', async () => {
      mocks.preview.mockResolvedValue(withSites);
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await inspect();
      const block = screen.getByTestId('import-embed-origins');
      expect(block).toHaveTextContent('pages.import.embeds.hint');
      expect(block.querySelectorAll('[data-origin]')).toHaveLength(3);
      expect(row('https://suno.com')).toHaveTextContent('pages.import.embeds.alreadyAllowed');
      expect(row('https://suno.com').querySelector('button')).toBeNull();
      expect(button('https://player.example.com', 'pages.import.embeds.add')).toHaveAttribute('aria-pressed', 'false');
    });

    it('sends only the added sites, and a refused site does not block the import', async () => {
      mocks.preview.mockResolvedValue(withSites);
      mocks.commit.mockResolvedValue({ ...result, allowed_embed_origins: ['https://player.example.com'] });
      const onImported = vi.fn();
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={onImported} />);
      await inspect();
      fireEvent.click(button('https://player.example.com', 'pages.import.embeds.add'));
      fireEvent.click(button('https://tracker.example', 'pages.import.embeds.refuse'));
      expect(button('https://player.example.com', 'pages.import.embeds.add')).toHaveAttribute('aria-pressed', 'true');
      // Changing a site's answer needs no new preview: it changes no imported resource.
      const confirm = screen.getByRole('button', { name: 'pages.import.confirm' });
      expect(confirm).toBeEnabled();
      fireEvent.click(confirm);
      await waitFor(() => expect(onImported).toHaveBeenCalled());
      expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({
        allow_embed_origins: ['https://player.example.com'], preview_digest: 'digest-1',
      }));
      // The shared list is re-read so open Pages draw the new site at once.
      await waitFor(() => expect(mocks.origins).toHaveBeenCalled());
    });

    it('changes no permission when the import is cancelled', async () => {
      mocks.preview.mockResolvedValue(withSites);
      const onClose = vi.fn();
      render(<ArtifactImportDialog onClose={onClose} onImported={vi.fn()} />);
      await inspect();
      fireEvent.click(button('https://player.example.com', 'pages.import.embeds.add'));
      fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }));
      expect(onClose).toHaveBeenCalled();
      expect(mocks.commit).not.toHaveBeenCalled();
      expect(mocks.changeOrigins).not.toHaveBeenCalled();
    });

    it('says which chosen sites were not allowed before opening the imported Artifact', async () => {
      mocks.preview.mockResolvedValue(withSites);
      mocks.commit.mockResolvedValue({
        ...result, allowed_embed_origins: [], not_allowed_embed_origins: ['https://player.example.com'],
        embed_origins_error: 'The configuration could not be saved: disk full',
      });
      const onImported = vi.fn();
      const onClose = vi.fn();
      render(<ArtifactImportDialog onClose={onClose} onImported={onImported} />);
      await inspect();
      fireEvent.click(button('https://player.example.com', 'pages.import.embeds.add'));
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      const notice = await screen.findByTestId('import-embed-not-allowed');
      expect(notice).toHaveTextContent('https://player.example.com');
      expect(notice).toHaveTextContent('disk full');
      expect(onImported).not.toHaveBeenCalled();
      // Any way out opens the Artifact that was imported.
      fireEvent.keyDown(window, { key: 'Escape' });
      expect(onImported).toHaveBeenCalledWith(result.artifact);
      expect(onClose).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.embeds.continue' }));
      expect(onImported).toHaveBeenCalledTimes(2);
    });

    it('shows a site allowed by the import at once, even with an older read still in flight', async () => {
      resetEmbedAllowedOriginsForTests();
      let answerFirstRead: (origins: string[]) => void = () => {};
      mocks.origins.mockReset();
      mocks.origins
        .mockReturnValueOnce(new Promise<string[]>(resolve => { answerFirstRead = resolve; }))
        .mockResolvedValue(['https://player.example.com']);
      mocks.preview.mockResolvedValue(withSites);
      mocks.commit.mockResolvedValue({ ...result, allowed_embed_origins: ['https://player.example.com'] });
      render(<><StoreProbe /><ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} /></>);
      await inspect();
      fireEvent.click(button('https://player.example.com', 'pages.import.embeds.add'));
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      await waitFor(() => expect(screen.getByTestId('store-probe')).toHaveTextContent('https://player.example.com'));
      // The read that started before the import lands last: it changes nothing.
      await act(async () => { answerFirstRead([]); });
      expect(screen.getByTestId('store-probe')).toHaveTextContent('https://player.example.com');
      resetEmbedAllowedOriginsForTests();
    });

    it('treats an unanswered site as refused', async () => {
      mocks.preview.mockResolvedValue(withSites);
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await inspect();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      await waitFor(() => expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({ allow_embed_origins: [] })));
    });
  });

  it('lists the secrets the export masked before the import is confirmed', async () => {
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await chooseFile(JSON.stringify({ kind: 'kronn.artifact', version: 1, redacted_fields: [
      { kind: 'quick_exec', resource_id: 'qe', name: 'Collector', field: 'args.1' },
    ] }));
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    const note = await screen.findByTestId('import-redacted-fields');
    expect(note).toHaveTextContent('imp.redactedTitle');
    expect(note).toHaveTextContent('imp.redactedKind.quick_exec « Collector » : imp.redactedField.arg');
    expect(within(note).getByTitle('args.1')).toBeInTheDocument();
    expect(mocks.commit).not.toHaveBeenCalled();
  });

  it('counts the pasted ids the import replaces, and says nothing when there is none (KT-2206)', async () => {
    mocks.preview.mockResolvedValue({ ...preview, pasted_ids_replaced: 22 });
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await chooseFile();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    expect(await screen.findByTestId('import-pasted-ids')).toHaveTextContent('imp.pastedIds:22');
    cleanup();

    mocks.preview.mockResolvedValue(preview);
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await chooseFile();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await screen.findAllByText('Équipe 🦀');
    expect(screen.queryByTestId('import-pasted-ids')).toBeNull();
  });

  it('shows exact commands and requests approval for every new Quick Exec before importing', async () => {
    const entries: ArtifactImportPreview['entries'] = [
      preview.entries[0],
      { kind: 'quick_exec', source_id: 'qe', name: 'Collector', disposition: 'create', existing_id: null, reason: 'missing',
        quick_exec: { command: 'bash', args: ['-c', 'printf "%s" "Équipe 🦀"'], approved: false } },
      { kind: 'quick_api', source_id: 'qa', name: 'Metrics', disposition: 'create', existing_id: null, reason: 'missing',
        quick_api: { method: 'POST', endpoint: '/tickets', plugin: 'jira' } },
    ];
    mocks.preview.mockImplementation(async request => ({
      ...preview, digest: request.approved_quick_exec_ids.length ? 'approved-digest' : 'unapproved-digest',
      can_import: request.approved_quick_exec_ids.includes('qe'),
      entries: entries.map(entry => entry.quick_exec ? { ...entry, quick_exec: { ...entry.quick_exec, approved: request.approved_quick_exec_ids.includes('qe') } } : entry),
    }));
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await inspect();
    expect(document.querySelector('pre')?.textContent).toBe(JSON.stringify({
      command: 'bash', args: ['-c', 'printf "%s" "Équipe 🦀"'],
    }, null, 2));
    expect(screen.getByText('POST /tickets')).toBeInTheDocument();
    expect(screen.getByText('jira')).toBeInTheDocument();
    const approve = screen.getByRole('checkbox', { name: 'pages.import.approveExec:Collector' });
    expect(approve).not.toBeChecked();
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    fireEvent.click(approve);
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeEnabled());
    expect(mocks.preview).toHaveBeenLastCalledWith(expect.objectContaining({ approved_quick_exec_ids: ['qe'] }));
    fireEvent.click(approve);
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    expect(mocks.commit).not.toHaveBeenCalled();
    fireEvent.click(approve);
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
    await waitFor(() => expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({
      approved_quick_exec_ids: ['qe'], preview_digest: 'approved-digest',
    })));
    // A new file requires fresh approvals, including one with the same source IDs.
    await chooseFile();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    expect(await screen.findByRole('checkbox', { name: 'pages.import.approveExec:Collector' })).not.toBeChecked();
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
  });

  it('previews without importing, then commits once with the reviewed digest despite synchronous clicks', async () => {
    const imported = vi.fn();
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={imported} />);
    await inspect();
    expect(mocks.commit).not.toHaveBeenCalled();
    expect(screen.getByText('pages.import.reason.identical')).toBeInTheDocument();
    const button = screen.getByRole('button', { name: 'pages.import.confirm' });
    act(() => { button.click(); button.click(); });
    await waitFor(() => expect(imported).toHaveBeenCalledWith(result.artifact));
    expect(mocks.commit).toHaveBeenCalledTimes(1);
    expect(mocks.commit).toHaveBeenCalledWith({ content, project_id: null, choices: [], approved_quick_exec_ids: [], preview_digest: 'digest-1', allow_embed_origins: [], skill_choices: [], data_choices: [], connection_choices: [], names: [] });
  });

  it('requires a new preview after changing a dependency choice', async () => {
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await inspect();
    fireEvent.change(screen.getByRole('combobox', { name: 'pages.import.choice:Metrics' }), { target: { value: 'create' } });
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await waitFor(() => expect(mocks.preview).toHaveBeenCalledTimes(2));
    expect(mocks.preview).toHaveBeenLastCalledWith(expect.objectContaining({ choices: [{ kind: 'quick_api', source_id: 'qa', action: 'create', target_id: null }] }));
  });

  it('shows missing local configuration before allowing import and setup later', async () => {
    mocks.preview.mockResolvedValue({ ...preview, warnings: [{ kind: 'plugin_connection', id: 'jira' }] });
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await chooseFile();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    expect(await screen.findByText('pages.import.warning.plugin_connection:jira')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' })).toBeEnabled();
    expect(mocks.commit).not.toHaveBeenCalled();
  });

  it.each([
    ['wrong kind', JSON.stringify({ kind: 'kronn.workflow', version: 1 }), undefined, 'pages.import.invalidFile'],
    ['future version', JSON.stringify({ kind: 'kronn.artifact', version: 4 }), undefined, 'pages.import.invalidFile'],
    ['oversized file', content, 64 * 1024 * 1024 + 1, 'pages.import.tooLarge'],
  ])('rejects %s before a backend preview', async (_case, text, size, error) => {
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await chooseFile(text, size);
    expect(await screen.findByRole('alert')).toHaveTextContent(error);
    expect(mocks.preview).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: 'pages.import.preview' })).toBeDisabled();
  });

  it('requires a new review after a stale import error and never reports success', async () => {
    mocks.commit.mockRejectedValue(new Error('stale preview'));
    const imported = vi.fn();
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={imported} />);
    await inspect();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('stale preview');
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    expect(imported).not.toHaveBeenCalled();
  });

  it('says which bundled directives and profiles are reused and which are created (KT-1843)', async () => {
    mocks.preview.mockResolvedValue({ ...preview, bindings: [
      { kind: 'directive', source_id: 'custom-style', name: 'House style', action: 'reuse', existing_id: 'custom-our-style' },
      { kind: 'profile', source_id: 'custom-cap', name: 'Release captain', action: 'create', existing_id: null },
    ] });
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await chooseFile(JSON.stringify({ kind: 'kronn.artifact', version: 2 }));
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    const rows = within(await screen.findByTestId('import-bindings')).getAllByRole('listitem');
    expect(rows.map(row => row.textContent)).toEqual([
      'imp.bindings.kind.directive House style imp.bindings.action.reuse',
      'imp.bindings.kind.profile Release captain imp.bindings.action.create',
    ]);
  });

  it('shows what happens to each bundled skill and sends the conflict choice for review', async () => {
    mocks.preview.mockResolvedValue({ ...preview, skills: [
      { source_id: 'custom-a', name: 'Review', action: 'reuse', existing_id: 'custom-a' },
      { source_id: 'custom-b', name: 'Style', action: 'create', existing_id: null },
      { source_id: 'custom-c', name: 'Docs', action: 'conflict', existing_id: 'custom-docs', resolution: 'create_copy' },
    ] });
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await chooseFile(JSON.stringify({ kind: 'kronn.artifact', version: 2 }));
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await screen.findByRole('button', { name: 'pages.import.confirm' });
    for (const status of ['reuse', 'create', 'conflict']) {
      expect(screen.getByText(`imp.skills.action.${status}`)).toBeInTheDocument();
    }
    const choice = screen.getByRole('combobox', { name: 'imp.skills.choice:Docs' });
    expect(choice).toHaveValue('create_copy');
    fireEvent.change(choice, { target: { value: 'use_existing' } });
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await waitFor(() => expect(mocks.preview).toHaveBeenCalledTimes(2));
    expect(mocks.preview).toHaveBeenLastCalledWith(expect.objectContaining({
      skill_choices: [{ source_id: 'custom-c', resolution: 'use_existing' }],
    }));
  });

  it('keeps conflicting definitions blocked until an explicit choice is reviewed', async () => {
    mocks.preview.mockResolvedValue({ ...preview, can_import: false,
      entries: [preview.entries[0], { ...preview.entries[1], disposition: 'conflict', reason: 'changed' }] });
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
    await inspect();
    expect(screen.getByText('pages.import.reason.changed')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    fireEvent.change(screen.getByRole('combobox', { name: 'pages.import.choice:Metrics' }), { target: { value: 'reuse' } });
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await waitFor(() => expect(mocks.preview).toHaveBeenCalledTimes(2));
    expect(mocks.preview).toHaveBeenLastCalledWith(expect.objectContaining({ choices: [{ kind: 'quick_api', source_id: 'qa', action: 'reuse', target_id: 'qa' }] }));
  });

  // KT-2203 — « Connexions à relier ».
  describe('connections to link', () => {
    const github: ConnectionImportNeed = {
      kind: 'plugin_connection', id: 'd37e78d6-github', plugin: 'mcp-github', plugin_name: 'GitHub',
      usages: [{ owner_kind: 'workflow', owner_id: 'wf-1', owner: 'Reviews', steps: ['List PRs', 'Comment'], trigger: false, prompt_agent: null }],
      candidates: [{ id: 'cfg-gh', label: 'GitHub perso' }], preselected: 'cfg-gh', local_label: null, local_misfit: [], for_agents: [], for_decision_models: [],
    };
    const atlassian: ConnectionImportNeed = {
      kind: 'plugin_connection', id: 'e5bfefc5-jira', plugin: 'mcp-atlassian', plugin_name: 'Atlassian',
      usages: [{ owner_kind: 'workflow', owner_id: 'wf-1', owner: 'Reviews', steps: ['Open ticket'], trigger: false, prompt_agent: null }], candidates: [], preselected: null, local_label: null, local_misfit: [], for_agents: [], for_decision_models: [],
    };
    const slack: ConnectionImportNeed = {
      kind: 'plugin_connection', id: 'slack-foreign', plugin: 'mcp-slack', plugin_name: 'Slack',
      usages: [{ owner_kind: 'quick_api', owner_id: 'qa-1', owner: 'Ping', steps: [], trigger: false, prompt_agent: null }],
      candidates: [{ id: 'cfg-s1', label: 'Team' }, { id: 'cfg-s2', label: 'Ops' }], preselected: null, local_label: null, local_misfit: [], for_agents: [], for_decision_models: [],
    };
    const model: ConnectionImportNeed = {
      kind: 'model_connection', id: 'model-foreign', plugin: null, plugin_name: null,
      usages: [{ owner_kind: 'workflow', owner_id: 'wf-1', owner: 'Reviews', steps: ['Summarise'], trigger: false, prompt_agent: null }], candidates: [], preselected: null, local_label: null, local_misfit: [], for_agents: [], for_decision_models: [],
    };
    const row = (id: string) => document.querySelector<HTMLElement>(`[data-connection="${id}"]`)!;
    // What the server says an import left to configure.
    const note = (over: Partial<ConnectionImportNote>): ConnectionImportNote => ({
      reason: 'missing', kind: 'model_connection', owner_kind: 'workflow', owner_id: 'wf-new', owner: 'Reviews',
      step: null, part: null, shadow_id: null, connection_id: 'x', connection_label: null, plugin_name: null,
      agent: null, expected_agent: null, decision_model: null, message: 'English sentence', ...over,
    });
    const open = async (connections: ConnectionImportNeed[]) => {
      mocks.preview.mockResolvedValue({ ...preview, connections });
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await chooseFile();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
      return screen.findByTestId('import-connections');
    };

    it('names the plugin, its id and the steps of each workflow that use it', async () => {
      const block = await open([github, atlassian]);
      expect(within(block).getByText('imp.connections.title')).toBeInTheDocument();
      expect(within(block).getByText('imp.connections.count.one:1,2')).toBeInTheDocument();
      const item = row('d37e78d6-github');
      expect(within(item).getByText('GitHub')).toBeInTheDocument();
      expect(within(item).getByText('d37e78d6-github').tagName).toBe('CODE');
      const steps = within(item).getByText('imp.connections.steps.other:2,Reviews');
      expect(steps.tagName).toBe('SUMMARY');
      expect(within(item).getByText('List PRs')).toBeInTheDocument();
      expect(within(item).getByText('Comment')).toBeInTheDocument();
      expect(within(row('e5bfefc5-jira')).getByText('imp.connections.steps.one:1,Reviews')).toBeInTheDocument();
      expect(screen.queryByText(/pages\.import\.warning\.plugin_connection/)).toBeNull();
    });

    it('preselects the only connection of the plugin and imports with it', async () => {
      await open([github]);
      const select = within(row('d37e78d6-github')).getByRole('combobox', { name: 'imp.connections.choice:GitHub' });
      expect(select).toHaveValue('cfg-gh');
      expect(within(select).getAllByRole('option').map(option => option.textContent)).toEqual(['GitHub perso', 'imp.connections.later']);
      expect(row('d37e78d6-github')).toHaveTextContent('imp.connections.only:GitHub');
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      await waitFor(() => expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({
        connection_choices: [{ kind: 'plugin_connection', source_id: 'd37e78d6-github', target_id: 'cfg-gh' }],
      })));
    });

    it('shows the connection an earlier import chose, under its name in the file, and lets it change', async () => {
      const candidates = [{ id: 'cfg-gh', label: 'GitHub perso' }, { id: 'cfg-gh2', label: 'GitHub équipe' }];
      await open([{ ...github, id: 'mcp-github/main', kept: true, candidates, preselected: 'cfg-gh' }]);
      const item = row('mcp-github/main');
      expect(within(item).getByText('mcp-github/main').tagName).toBe('CODE');
      expect(within(item).getByTestId('import-connection-kept')).toHaveTextContent('imp.connections.kept');
      const select = within(item).getByRole('combobox');
      expect(within(select).getAllByRole('option').map(option => option.textContent)).toEqual(['GitHub perso', 'GitHub équipe', 'imp.connections.later']);
      fireEvent.change(select, { target: { value: 'cfg-gh2' } });
      expect(within(item).queryByTestId('import-connection-kept')).toBeNull();
    });

    it('asks which connection to keep when one was changed here since the last import', async () => {
      const candidates = [{ id: 'cfg-gh', label: 'GitHub perso' }, { id: 'cfg-gh2', label: 'GitHub équipe' }];
      await open([{
        ...github, id: 'mcp-github/main', candidates, preselected: null,
        changed: { id: 'cfg-gh', label: 'GitHub perso', now: 'GitHub équipe' },
      }]);
      const item = row('mcp-github/main');
      expect(within(item).getByTestId('import-connection-changed'))
        .toHaveTextContent('imp.connections.changed:GitHub perso,GitHub équipe');
      expect(within(item).getByRole('combobox')).toHaveDisplayValue('imp.connections.choose');
    });

    it('leaves the steps on the file id when the row says configure later', async () => {
      await open([github]);
      fireEvent.change(within(row('d37e78d6-github')).getByRole('combobox'), { target: { value: '__later' } });
      expect(screen.getByText('imp.connections.count.other:0,1')).toBeInTheDocument();
      expect(row('d37e78d6-github')).not.toHaveTextContent('imp.connections.only');
      // A connection choice is checked on commit: no new preview needed.
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' }));
      await waitFor(() => expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({
        connection_choices: [{ kind: 'plugin_connection', source_id: 'd37e78d6-github', target_id: null }],
      })));
    });

    it('asks to choose among several connections, then reads « Importer »', async () => {
      await open([slack]);
      const item = row('slack-foreign');
      const select = within(item).getByRole('combobox', { name: 'imp.connections.choice:Slack' });
      expect(select).toHaveValue('__choose');
      expect(within(item).getByText('imp.connections.usedBy.quick_api:Ping')).toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' })).toBeEnabled();
      fireEvent.change(select, { target: { value: 'cfg-s2' } });
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      await waitFor(() => expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({
        connection_choices: [{ kind: 'plugin_connection', source_id: 'slack-foreign', target_id: 'cfg-s2' }],
      })));
    });

    it('links to the plugin configuration when none exists, and refreshes the preview on return', async () => {
      await open([atlassian]);
      const item = row('e5bfefc5-jira');
      const select = within(item).getByRole('combobox');
      expect(within(select).getAllByRole('option').map(option => option.textContent)).toEqual(['imp.connections.later']);
      expect(within(item).getByTestId('import-connection-none')).toHaveTextContent('imp.connections.none:Atlassian');
      const link = within(item).getByRole('link', { name: 'imp.connections.configure:Atlassian' });
      expect(link).toHaveAttribute('href', '/plugins');
      expect(link).toHaveAttribute('target', '_blank');
      mocks.preview.mockResolvedValue({ ...preview, connections: [{ ...atlassian, candidates: [{ id: 'cfg-j', label: 'Jira' }], preselected: 'cfg-j' }] });
      // KT-2364 — the dialog listens from an effect that can run after the block
      // is found; a focus before it is not a return, so come back until it reads.
      await waitFor(() => {
        window.dispatchEvent(new Event('focus'));
        expect(mocks.preview).toHaveBeenCalledTimes(2);
      });
      await waitFor(() => expect(within(row('e5bfefc5-jira')).getByRole('combobox')).toHaveValue('cfg-j'));
      expect(mocks.preview).toHaveBeenCalledTimes(2);
      expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeEnabled();
    });

    it('stops refreshing the preview once a partial import is done', async () => {
      mocks.commit.mockResolvedValue({ ...result, allowed_embed_origins: [], not_allowed_embed_origins: ['https://player.example.com'] });
      await open([atlassian]);
      const unlisten = vi.spyOn(window, 'removeEventListener');
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' }));
      await screen.findByTestId('import-embed-not-allowed');
      // The listener goes in an effect that can run after the notice is found.
      await waitFor(() => expect(unlisten).toHaveBeenCalledWith('focus', expect.any(Function)));
      unlisten.mockRestore();
      act(() => { window.dispatchEvent(new Event('focus')); });
      expect(mocks.preview).toHaveBeenCalledTimes(1);
    });

    it('keeps two workflows of the same name apart, and names a Watch trigger', async () => {
      await open([{
        ...github,
        usages: [
          { owner_kind: 'workflow', owner_id: 'wf-1', owner: 'Reviews', steps: ['List PRs'], trigger: true, prompt_agent: null },
          { owner_kind: 'workflow', owner_id: 'wf-2', owner: 'Reviews', steps: [], trigger: true, prompt_agent: null },
        ],
      }]);
      const item = row('d37e78d6-github');
      // The summary counts the trigger the list shows with the step.
      expect(within(item).getByText('imp.connections.stepsAndTrigger.one:1,Reviews')).toBeInTheDocument();
      // One in the first workflow's step list, one on its own for the second.
      const triggers = within(item).getAllByText('imp.connections.trigger:Reviews');
      expect(triggers.map(node => node.tagName)).toEqual(['LI', 'SMALL']);
    });

    it('offers model connections in the same row, with a link to their settings', async () => {
      await open([model]);
      const item = row('model-foreign');
      expect(item).toHaveAttribute('data-kind', 'model_connection');
      expect(within(item).getByText('imp.connections.model')).toBeInTheDocument();
      expect(within(item).getByTestId('import-connection-none')).toHaveTextContent('imp.connections.noneModel');
      expect(within(item).getByRole('link', { name: 'imp.connections.configureModel:imp.connections.model' }))
        .toHaveAttribute('href', '/config/agents#settings-agent-config');
    });

    // Round 2 — the candidates are the connections the use runs on.
    it('says « compatible » when the candidates are narrowed to what the use runs on', async () => {
      await open([
        { ...model, id: 'src-litellm', for_agents: ['LiteLlm'] },
        { ...model, id: 'src-decide', for_decision_models: ['m-decide'], candidates: [{ id: 'dst-or', label: 'OpenRouter' }], preselected: 'dst-or' },
      ]);
      expect(within(row('src-litellm')).getByTestId('import-connection-none'))
        .toHaveTextContent('imp.connections.noneCompatible:imp.connections.forAgent:LiteLLM');
      expect(row('src-litellm')).not.toHaveTextContent('imp.connections.noneModel');
      expect(within(row('src-decide')).getByRole('combobox')).toHaveValue('dst-or');
      expect(row('src-decide')).toHaveTextContent('imp.connections.onlyCompatible:imp.connections.forDecision:m-decide');
      expect(row('src-decide')).not.toHaveTextContent('imp.connections.onlyModel');
    });

    it('names a local connection that goes with another agent, and offers the ones that fit', async () => {
      await open([{
        ...model, id: 'dst-or', local_label: 'OpenRouter', for_agents: ['LiteLlm'],
        candidates: [{ id: 'dst-litellm', label: 'LiteLLM' }], preselected: 'dst-litellm',
      }]);
      const item = row('dst-or');
      expect(within(item).getByTestId('import-connection-mismatch')).toHaveTextContent('imp.connections.mismatch:OpenRouter');
      expect(within(item).getByRole('combobox')).toHaveValue('dst-litellm');
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      await waitFor(() => expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({
        connection_choices: [{ kind: 'model_connection', source_id: 'dst-or', target_id: 'dst-litellm' }],
      })));
    });

    it('says a Quick Prompt left without its connection runs on the default endpoint, then lists it once imported', async () => {
      const onImported = vi.fn();
      const prompt: ConnectionImportNeed = {
        ...model, id: 'src-litellm', for_agents: ['LiteLlm'],
        usages: [{ owner_kind: 'quick_prompt', owner_id: 'qp-1', owner: 'Summarise', steps: [], trigger: false, prompt_agent: 'LiteLlm' }],
        candidates: [{ id: 'dst-litellm', label: 'LiteLLM' }], preselected: 'dst-litellm',
      };
      mocks.preview.mockResolvedValue({ ...preview, connections: [prompt] });
      mocks.commit.mockResolvedValue({ ...result, connection_notes: [note({
        reason: 'prompt_default_endpoint', owner_kind: 'quick_prompt', owner_id: 'qp-new', owner: 'Summarise',
        connection_id: 'src-litellm', agent: 'LiteLlm',
      })] });
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={onImported} />);
      await chooseFile();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
      await screen.findByTestId('import-connections');
      expect(screen.queryByTestId('import-connection-prompt-default')).toBeNull();
      fireEvent.change(within(row('src-litellm')).getByRole('combobox'), { target: { value: '__later' } });
      expect(screen.getByTestId('import-connection-prompt-default'))
        .toHaveTextContent('imp.connections.promptDefault:Summarise,LiteLLM');
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' }));
      const left = await screen.findByTestId('import-connection-followups');
      expect(left).toHaveTextContent('imp.connections.leftTitle');
      expect(left).toHaveTextContent('imp.connections.promptDefault:Summarise,LiteLLM');
      expect(screen.queryByTestId('import-embed-not-allowed')).toBeNull();
      expect(onImported).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.embeds.continue' }));
      expect(onImported).toHaveBeenCalledWith(result.artifact);
    });

    // KT-1843 — an id a text names that a directive and a profile received
    // apart is confirmed after the import: the dialog stays open and lists it.
    it('lists the ids the import confirmed as taken apart before opening the Artifact', async () => {
      const onImported = vi.fn();
      mocks.commit.mockResolvedValue({ ...result, warnings: [{ kind: 'ambiguous_binding_id', id: 'custom-tone' }] });
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={onImported} />);
      await inspect();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      const listed = await screen.findByTestId('import-result-warnings');
      expect(listed.querySelector('strong')).toHaveTextContent('pages.import.result.warningsTitle');
      expect(listed).toHaveTextContent('pages.import.warning.ambiguous_binding_id');
      expect(onImported).not.toHaveBeenCalled();
    });

    // Round 3 — the list after import is the server's, read from what it
    // stored: every row left for later, not only the Quick Prompts.
    it('lists every connection the server says the import left to configure', async () => {
      mocks.commit.mockResolvedValue({ ...result, connection_notes: [
        note({ reason: 'prompt_default_endpoint', owner_kind: 'quick_prompt', owner: 'Summarise', connection_id: 'src-litellm', agent: 'LiteLlm' }),
        note({ reason: 'other_agent', step: 'Vérifier les tests', connection_id: 'or-perso', connection_label: 'or-perso', agent: 'LiteLlm', expected_agent: 'Custom' }),
        note({ reason: 'missing', step: 'Résumer le diff', connection_id: 'src-litellm-2' }),
      ] });
      await open([{ ...model, id: 'src-litellm', for_agents: ['LiteLlm'] }]);
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' }));
      const left = await screen.findByTestId('import-connection-followups');
      const items = within(left).getAllByRole('listitem').map(item => item.textContent);
      expect(items).toEqual([
        'imp.connections.promptDefault:Summarise,LiteLLM',
        'imp.connections.note.otherAgent:imp.connections.note.step:Reviews,Vérifier les tests,or-perso,Custom,LiteLLM',
        'imp.connections.note.missingModel:imp.connections.note.step:Reviews,Résumer le diff,src-litellm-2',
      ]);
    });

    it('names a Decide step, a shadow, a merge, the trigger and a plugin in the list', async () => {
      mocks.commit.mockResolvedValue({ ...result, connection_notes: [
        note({ reason: 'decision_model', step: 'Route', part: 'decision', connection_id: 'dst-or', connection_label: 'OpenRouter', decision_model: 'm-decide' }),
        note({ reason: 'missing', step: 'Review', part: 'shadow', shadow_id: 'sh-1', connection_id: 'src-sh' }),
        note({ reason: 'missing', step: 'Review', part: 'merge', connection_id: 'src-merge' }),
        note({ reason: 'missing', kind: 'plugin_connection', part: 'trigger', connection_id: 'src-gh', plugin_name: 'GitHub' }),
        note({ reason: 'missing', kind: 'plugin_connection', owner_kind: 'quick_api', owner: 'Ping', connection_id: 'src-slack' }),
      ] });
      await open([atlassian]);
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' }));
      const left = await screen.findByTestId('import-connection-followups');
      expect(within(left).getAllByRole('listitem').map(item => item.textContent)).toEqual([
        'imp.connections.note.decisionModel:imp.connections.note.decision:imp.connections.note.step:Reviews,Route,OpenRouter,m-decide',
        'imp.connections.note.missingModel:imp.connections.note.shadow:imp.connections.note.step:Reviews,Review,sh-1,src-sh',
        'imp.connections.note.missingModel:imp.connections.note.merge:imp.connections.note.step:Reviews,Review,src-merge',
        'imp.connections.note.missingPlugin:imp.connections.trigger:Reviews,GitHub,src-gh',
        'imp.connections.note.missingPluginUnknown:imp.connections.note.quick_api:Ping,src-slack',
      ]);
    });

    // Round 4 — two workflows of the same name give the same sentence: both
    // rows stay (no duplicate key), and a Decide step that names no model of
    // its own says so rather than « decision model — ».
    it('keeps two identical notes and words a Decide step with no model of its own', async () => {
      const twin = note({ reason: 'missing', step: 'Résumer le diff', connection_id: 'src-litellm' });
      mocks.commit.mockResolvedValue({ ...result, connection_notes: [
        twin, { ...twin, owner_id: 'wf-other' },
        note({ reason: 'decision_model', step: 'Route', part: 'decision', connection_id: 'dst-or', connection_label: 'OpenRouter', decision_model: null }),
      ] });
      const errors = vi.spyOn(console, 'error').mockImplementation(() => {});
      await open([atlassian]);
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirmWithSetup' }));
      const left = await screen.findByTestId('import-connection-followups');
      expect(within(left).getAllByRole('listitem').map(item => item.textContent)).toEqual([
        'imp.connections.note.missingModel:imp.connections.note.step:Reviews,Résumer le diff,src-litellm',
        'imp.connections.note.missingModel:imp.connections.note.step:Reviews,Résumer le diff,src-litellm',
        'imp.connections.note.decisionNoModel:imp.connections.note.decision:imp.connections.note.step:Reviews,Route,OpenRouter',
      ]);
      expect(errors.mock.calls.flat().join(' ')).not.toMatch(/same key/);
      errors.mockRestore();
    });

    it('says a local Decide connection does not serve the step’s decision model', async () => {
      await open([{
        ...model, id: 'dst-or', local_label: 'OpenRouter', local_misfit: ['decision'], for_decision_models: ['m-decide'],
      }]);
      const hints = within(row('dst-or')).getAllByTestId('import-connection-mismatch');
      expect(hints.map(hint => hint.textContent)).toEqual(['imp.connections.mismatchDecision:OpenRouter']);
    });

    it('says a Custom Quick Prompt cannot run without its connection', async () => {
      await open([{
        ...model, id: 'src-or', for_agents: ['Custom'],
        usages: [{ owner_kind: 'quick_prompt', owner_id: 'qp-1', owner: 'Translate', steps: [], trigger: false, prompt_agent: 'Custom' }],
      }]);
      expect(screen.getByTestId('import-connection-prompt-default')).toHaveTextContent('imp.connections.promptCustom:Translate');
    });
  });
});

describe('KT-2202 — a bundle read from a repository', () => {
  const origin = { project_id: 'p-1', path: 'docs/board/board.kronn-artifact.json' };
  const bundle = { content, filename: 'board.kronn-artifact.json', origin };

  it('opens on the bundle and imports it with the bundle it came from', async () => {
    const onImported = vi.fn();
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={onImported} initialProjectId="p-1" initialBundle={bundle} />);
    expect(screen.getByText('board.kronn-artifact.json')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    fireEvent.click(await screen.findByRole('button', { name: 'pages.import.confirm' }));
    await waitFor(() => expect(onImported).toHaveBeenCalled());
    expect(mocks.preview.mock.calls[0][0]).toMatchObject({ content, bundle_origin: origin });
    expect(mocks.commit.mock.calls[0][0]).toMatchObject({ content, bundle_origin: origin });
  });

  it('forgets the bundle once another file replaces it', async () => {
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} initialBundle={bundle} />);
    await inspect();
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
    await waitFor(() => expect(mocks.commit).toHaveBeenCalled());
    expect(mocks.commit.mock.calls[0][0].bundle_origin).toBeUndefined();
  });

  it('tracks the bundle only when it is imported into its own project', async () => {
    mocks.projects.mockResolvedValue([{ id: 'p-1', name: 'One' }, { id: 'p-2', name: 'Two' }]);
    render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} initialProjectId="p-1" initialBundle={bundle} />);
    const project = await screen.findByRole('combobox');
    await screen.findByRole('option', { name: 'Two' });
    fireEvent.change(project, { target: { value: 'p-2' } });
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await waitFor(() => expect(mocks.preview).toHaveBeenCalledTimes(1));
    expect(mocks.preview.mock.calls[0][0].bundle_origin).toBeUndefined();
    fireEvent.change(project, { target: { value: 'p-1' } });
    fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
    await waitFor(() => expect(mocks.preview).toHaveBeenCalledTimes(2));
    expect(mocks.preview.mock.calls[1][0].bundle_origin).toEqual(origin);
  });

  describe('same-name resources (KT-2324)', () => {
    const beside: ArtifactImportPreview = {
      ...preview,
      title: 'Ma Todo',
      entries: [
        { kind: 'artifact', source_id: 'a', name: 'Ma Todo', disposition: 'create', existing_id: null, reason: 'root', suggested_name: 'Ma Todo (2)' },
        { kind: 'workflow', source_id: 'wf-add', name: 'Ma Todo — ajouter', disposition: 'create', existing_id: 'wf-add', reason: 'retargeted', suggested_name: 'Ma Todo — ajouter (2)' },
        { kind: 'quick_api', source_id: 'qa', name: 'Metrics', disposition: 'reuse', existing_id: 'qa', reason: 'identical' },
      ],
    };

    it('warns before the import and imports under the offered name, or the one typed', async () => {
      mocks.preview.mockResolvedValue(beside);
      const onImported = vi.fn();
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={onImported} />);
      await inspect();
      expect(screen.getByTestId('import-names-taken')).toHaveTextContent('pages.import.namesTaken:2');
      const rows = screen.getAllByTestId('import-rename');
      expect(rows).toHaveLength(2);
      expect(rows[0]).toHaveTextContent('pages.import.nameTaken.artifact');
      expect(rows[1]).toHaveTextContent('pages.import.nameTaken.workflow');
      const pageName = within(rows[0]).getByRole('textbox', { name: 'pages.import.importAs' });
      expect(pageName).toHaveValue('Ma Todo (2)');
      fireEvent.change(pageName, { target: { value: '  Ma Todo perso  ' } });
      // A name changes no reviewed decision: no new preview is needed.
      const confirm = screen.getByRole('button', { name: 'pages.import.confirm' });
      expect(confirm).toBeEnabled();
      fireEvent.click(confirm);
      await waitFor(() => expect(onImported).toHaveBeenCalled());
      expect(mocks.commit).toHaveBeenCalledWith(expect.objectContaining({
        names: [
          { kind: 'artifact', source_id: 'a', name: 'Ma Todo perso' },
          { kind: 'workflow', source_id: 'wf-add', name: 'Ma Todo — ajouter (2)' },
        ],
      }));
    });

    it('a cleared name falls back to the free name offered, never the taken one', async () => {
      mocks.preview.mockResolvedValue(beside);
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await inspect();
      fireEvent.change(within(screen.getAllByTestId('import-rename')[1]).getByRole('textbox'), { target: { value: '   ' } });
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      await waitFor(() => expect(mocks.commit).toHaveBeenCalled());
      expect(mocks.commit.mock.calls[0][0].names).toContainEqual({ kind: 'workflow', source_id: 'wf-add', name: 'Ma Todo — ajouter (2)' });
    });

    it('sends no name when nothing local bears the file\'s names', async () => {
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await inspect();
      expect(screen.queryByTestId('import-names-taken')).toBeNull();
      expect(screen.queryByTestId('import-rename')).toBeNull();
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.confirm' }));
      await waitFor(() => expect(mocks.commit).toHaveBeenCalled());
      expect(mocks.commit.mock.calls[0][0].names).toEqual([]);
    });
  });

  describe('wording and layout (KT-2324)', () => {
    it('explains the per-row choice with the labels of its options', async () => {
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await inspect();
      expect(screen.getByTestId('import-choice-hint')).toHaveTextContent(
        'pages.import.choiceHint:pages.import.automatic,pages.import.createCopy,pages.import.reuseLocal',
      );
    });

    it('makes the import the one primary action once a fresh preview allows it', async () => {
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await chooseFile();
      expectOnePrimary('pages.import.preview');
      fireEvent.click(screen.getByRole('button', { name: 'pages.import.preview' }));
      await screen.findByRole('button', { name: 'pages.import.confirm' });
      expect(expectOnePrimary('pages.import.confirm')).toBeEnabled();
      // A changed choice needs a new check first: the check is the main action again.
      fireEvent.change(screen.getByRole('combobox', { name: 'pages.import.choice:Metrics' }), { target: { value: 'create' } });
      expectOnePrimary('pages.import.preview');
      expect(screen.getByRole('button', { name: 'pages.import.confirm' })).toBeDisabled();
    });

    it('keeps the confirm button in the dialog footer, which the stylesheet pins in view', async () => {
      render(<ArtifactImportDialog onClose={vi.fn()} onImported={vi.fn()} />);
      await inspect();
      const confirm = screen.getByRole('button', { name: 'pages.import.confirm' });
      expect(confirm.closest('footer')?.parentElement).toBe(screen.getByRole('dialog'));
      const css = readFileSync(resolve(__dirname, '../ArtifactImportDialog.css'), 'utf8');
      expect(css).toMatch(/\.artifact-import-dialog footer \{[^}]*position: sticky;[^}]*bottom: -24px/);
    });
  });
});
