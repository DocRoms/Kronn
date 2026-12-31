import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { assets as api } from '../../../lib/api';
import type { Asset, AssetDetails } from '../../../types/generated';
import { AssetLibrary } from '../AssetLibrary';

vi.mock('../../../lib/api', () => ({
  assets: {
    list: vi.fn(), details: vi.fn(), usage: vi.fn(), update: vi.fn(), copy: vi.fn(), remove: vi.fn(),
    older: vi.fn(), importOlder: vi.fn(), content: vi.fn(), upload: vi.fn(),
  },
}));
vi.mock('../../../lib/I18nContext', () => {
  const say = (key: string, ...args: (string | number)[]) => (args.length ? `${key} ${args.join(' ')}` : key);
  const value = { t: say, tp: say, locale: 'en' };
  return { useT: () => value };
});

const asset = (over: Partial<Asset> = {}): Asset => ({
  id: 'a1', project_id: 'p1', name: 'wall.png', description: '', media_type: 'application/pdf', size: 2_000,
  sha256: 'x', tags: ['stone'], sources: [], seamless: false, creator: 'media',
  created_at: '2026-12-31T09:00:00Z', updated_at: '2026-12-31T09:00:00Z', ...over,
});
const details = (over: Partial<AssetDetails['origins'][0]> = {}): AssetDetails => ({
  asset: asset(),
  origins: [{
    source: {
      kind: 'media_job', discussion_id: 'd1', prompt: 'a stone wall', recipe_json: '{"seed":42}',
      cli_session: 524, creator: 'media', created_at: '2026-12-31T09:00:00Z',
    },
    discussion_title: 'Textures', session_agent: 'ClaudeCode', ...over,
  }],
});
const projects = [{ id: 'p1', name: 'Site' }, { id: 'p2', name: 'Game' }];
const toast = vi.fn();
const show = (projectId?: string) => render(
  <MemoryRouter><AssetLibrary projects={projects} toast={toast} {...(projectId ? { projectId } : {})} /></MemoryRouter>,
);
const openFirst = async () => {
  fireEvent.click(await screen.findByRole('button', { name: /wall\.png/ }));
  return screen.findByRole('dialog');
};

describe('AssetLibrary', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(api.list).mockResolvedValue({ assets: [asset()] });
    vi.mocked(api.usage).mockResolvedValue({
      project_id: 'p1', files: 1, bytes: 2_000, limits: { file_mb: 1, scope_mb: 5, min_free_mb: 1 },
    });
    vi.mocked(api.older).mockResolvedValue({ files: 0, bytes: 0, missing: 0 });
    vi.mocked(api.details).mockResolvedValue(details());
  });

  it('shows every space and says which one a file is in', async () => {
    show();
    const tile = await screen.findByRole('button', { name: /wall\.png/ });
    expect(tile).toHaveTextContent('Site');
    fireEvent.change(screen.getByLabelText('assets.space'), { target: { value: 'general' } });
    await waitFor(() => expect(api.list).toHaveBeenLastCalledWith(expect.objectContaining({ space: 'general' })));
  });

  it('stays in the project it is opened from', async () => {
    show('p1');
    await screen.findByRole('button', { name: /wall\.png/ });
    expect(screen.queryByLabelText('assets.space')).toBeNull();
    expect(api.list).toHaveBeenCalledWith(expect.objectContaining({ space: 'p1' }));
    expect(api.usage).toHaveBeenCalledWith('p1');
  });

  it('says when, how, in which discussion and by which session a file was made', async () => {
    show('p1');
    const panel = await openFirst();
    expect(await within(panel).findByRole('link', { name: 'Textures' })).toHaveAttribute('href', '/discussions/d1');
    expect(panel).toHaveTextContent('assets.cliSession ClaudeCode 524');
    expect(panel).toHaveTextContent('a stone wall');
    expect(panel).toHaveTextContent('disc.media.recipe.seed 42');
  });

  it('says that a discussion was deleted instead of linking to nothing', async () => {
    const gone = details();
    delete gone.origins[0]!.discussion_title;
    vi.mocked(api.details).mockResolvedValue(gone);
    show('p1');
    const panel = await openFirst();
    expect(await within(panel).findByText('assets.discussionGone')).toBeInTheDocument();
    expect(within(panel).queryByRole('link')).toBeNull();
  });

  it('saves a description, and asks before it loses one', async () => {
    vi.mocked(api.update).mockResolvedValue(asset({ description: 'North wall' }));
    show('p1');
    const panel = await openFirst();
    fireEvent.change(await within(panel).findByLabelText('assets.description'), { target: { value: 'North wall' } });
    fireEvent.keyDown(panel, { key: 'Escape' });
    expect(await screen.findByText('assets.unsavedTitle')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'assets.cancel' }).closest('button')!);
    fireEvent.change(within(panel).getByLabelText('assets.description'), { target: { value: 'North wall' } });
    fireEvent.click(within(panel).getByRole('button', { name: 'assets.save' }));
    await waitFor(() => expect(api.update).toHaveBeenCalledWith('a1', { name: 'wall.png', description: 'North wall', tags: ['stone'] }));
  });

  it('deletes only after a confirmation', async () => {
    show('p1');
    const panel = await openFirst();
    fireEvent.click(await within(panel).findByRole('button', { name: 'assets.delete' }));
    await screen.findByText('assets.deleteTitle wall.png');
    expect(api.remove).not.toHaveBeenCalled();
    const buttons = screen.getAllByRole('button', { name: 'assets.delete', hidden: true });
    fireEvent.click(buttons[buttons.length - 1]!);
    await waitFor(() => expect(api.remove).toHaveBeenCalledWith('a1'));
  });

  it('brings older generations in on a click only, and says what was refused', async () => {
    vi.mocked(api.older).mockResolvedValue({ files: 3, bytes: 9_000, missing: 1 });
    vi.mocked(api.importOlder).mockResolvedValue({ added: 2, refused: 1 });
    show('p1');
    fireEvent.click(await screen.findByRole('button', { name: 'assets.older.action 3' }));
    await screen.findByText('assets.older.confirmTitle 3');
    expect(api.importOlder).not.toHaveBeenCalled();
    const buttons = screen.getAllByRole('button', { name: 'assets.older.action 3', hidden: true });
    fireEvent.click(buttons[buttons.length - 1]!);
    await waitFor(() => expect(toast).toHaveBeenCalledWith('assets.older.partial 2 1', 'warning'));
    expect(api.importOlder).toHaveBeenCalledWith('p1');
  });

  it('says that the list could not be read rather than showing it empty', async () => {
    vi.mocked(api.list).mockRejectedValue(new Error('no'));
    show('p1');
    expect(await screen.findByRole('alert')).toHaveTextContent('assets.loadFailed');
    expect(screen.queryByText('assets.empty')).toBeNull();
  });
});
