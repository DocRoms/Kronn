import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, useLocation, useNavigate } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { assets as api } from '../../../lib/api';
import type { Asset, AssetDetails } from '../../../types/generated';
import { AssetLibrary } from '../AssetLibrary';

vi.mock('../../../lib/api', () => ({
  assets: {
    list: vi.fn(), details: vi.fn(), usage: vi.fn(), update: vi.fn(), copy: vi.fn(), remove: vi.fn(),
    older: vi.fn(), tags: vi.fn(), selection: vi.fn(), removeAll: vi.fn(), importOlder: vi.fn(), content: vi.fn(), upload: vi.fn(),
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
  discussions: [], checking: false, spaces: [], exports: [],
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
    vi.mocked(api.list).mockResolvedValue({ assets: [asset()], total: 1, page: 1 });
    vi.mocked(api.tags).mockResolvedValue([{ tag: 'stone', files: 4 }]);
    sessionStorage.clear();
    vi.mocked(api.usage).mockResolvedValue({
      project_id: 'p1', files: 1, bytes: 2_000, limits: { file_mb: 1, scope_mb: 5, min_free_mb: 1, page_file_mb: 50, page_mb: 200, page_state_mb: 1 },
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

  it('names every place of a file, and what remains when it is deleted', async () => {
    const first = { ...details(), checking: true, discussions: [{ discussion_id: 'd2', title: 'Level 1' }] };
    vi.mocked(api.details).mockResolvedValueOnce(first).mockResolvedValue({
      ...first,
      checking: false,
      discussions: [...first.discussions, { discussion_id: 'd3', title: 'Level 2' }],
      spaces: [null],
      exports: [{
        project_name: 'Site', folder: '/code/site', path: 'public/wall.webp', media_type: 'image/webp', size: 900,
        width: 512, height: 256, creator: 'ClaudeCode', cli_session: 524, times: 2, exported_at: '2026-12-31T10:00:00Z',
      }],
    });
    show('p1');
    const panel = await openFirst();
    expect(await within(panel).findByText('assets.checking')).toBeInTheDocument();
    expect(await within(panel).findByRole('link', { name: 'Level 2' })).toHaveAttribute('href', '/discussions/d3');
    expect(within(panel).queryByText('assets.checking')).toBeNull();
    expect(panel).toHaveTextContent('assets.alsoIn assets.general');
    expect(within(panel).getByText('public/wall.webp')).toHaveAttribute('title', '/code/site/public/wall.webp');
    expect(panel).toHaveTextContent('assets.times 2');
    fireEvent.click(within(panel).getByRole('button', { name: 'assets.delete' }));
    expect(await screen.findByText(/assets\.deleteKeeps 2 1 1/)).toBeInTheDocument();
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

  it('acts on nothing of the space it left until the new one answers', async () => {
    vi.mocked(api.older).mockResolvedValue({ files: 3, bytes: 9_000, missing: 0 });
    vi.mocked(api.list).mockResolvedValue({ assets: [asset()], total: 90, page: 1 });
    show();
    await screen.findByRole('button', { name: 'assets.older.action 3' });
    expect(screen.getByRole('navigation', { name: 'assets.pages' })).toBeInTheDocument();
    let answer: (value: { files: number; bytes: number; missing: number }) => void = () => {};
    vi.mocked(api.older).mockReturnValue(new Promise(resolve => { answer = resolve; }));
    vi.mocked(api.list).mockReturnValue(new Promise(() => {}));
    fireEvent.change(screen.getByLabelText('assets.space'), { target: { value: 'p2' } });
    await waitFor(() => expect(screen.queryByRole('button', { name: /assets\.older\.action/ })).toBeNull());
    expect(screen.queryByRole('navigation', { name: 'assets.pages' })).toBeNull();
    expect(screen.queryByRole('button', { name: /wall\.png/ })).toBeNull();
    answer({ files: 1, bytes: 10, missing: 0 });
    expect(await screen.findByRole('button', { name: 'assets.older.action 1' })).toBeInTheDocument();
  });

  it('says that the places are not all known when the search stops, before a deletion too', async () => {
    vi.mocked(api.details).mockResolvedValueOnce({ ...details(), checking: true }).mockRejectedValueOnce(new Error('off'));
    show('p1');
    const panel = await openFirst();
    expect(await within(panel).findByRole('alert', undefined, { timeout: 2_000 })).toHaveTextContent('assets.placesUnfinished');
    fireEvent.click(within(panel).getByRole('button', { name: 'assets.delete' }));
    expect(await screen.findByText(/assets\.deleteKeeps.*assets\.placesUnfinished/)).toBeInTheDocument();
    vi.mocked(api.details).mockResolvedValue(details());
    fireEvent.click(within(panel).getByRole('button', { name: 'assets.retry', hidden: true }));
    await waitFor(() => expect(within(panel).queryByText(/assets\.placesUnfinished/)).toBeNull(), { timeout: 2_000 });
  });

  const Address = () => <output data-testid="address">{useLocation().search}</output>;
  const showPage = (address = '/library') => render(
    <MemoryRouter initialEntries={[address]}><AssetLibrary projects={projects} toast={toast} /><Address /></MemoryRouter>,
  );
  const two = () => vi.mocked(api.list).mockResolvedValue({ assets: [asset(), asset({ id: 'a2', name: 'door.png' })], total: 100, page: 2 });

  it('reads its filters and its page in the address, and writes them there', async () => {
    two();
    showPage('/library?type=image&page=2');
    await screen.findByRole('button', { name: /wall\.png/ });
    expect(api.list).toHaveBeenLastCalledWith(expect.objectContaining({ type: 'image', page: '2', limit: '48' }));
    expect(screen.getByRole('button', { name: 'ui.pagination.page 2' })).toHaveAttribute('aria-current', 'page');
    fireEvent.click(screen.getByRole('button', { name: 'ui.pagination.next' }));
    await waitFor(() => expect(screen.getByTestId('address')).toHaveTextContent('?type=image&page=3'));
    fireEvent.change(screen.getByLabelText('assets.tag'), { target: { value: 'stone' } });
    await waitFor(() => expect(screen.getByTestId('address')).toHaveTextContent('?type=image&tag=stone'));
    fireEvent.click(screen.getByRole('button', { name: 'assets.clearFilters' }));
    await waitFor(() => expect(screen.getByTestId('address')).toBeEmptyDOMElement());
  });

  it('comes back to the page it was left on when the address is bare', async () => {
    two();
    const first = showPage('/library?page=2&sort=name');
    await screen.findByRole('button', { name: /wall\.png/ });
    first.unmount();
    showPage();
    await waitFor(() => expect(screen.getByTestId('address')).toHaveTextContent('?page=2&sort=name'));
  });

  it('keeps the page of a project out of the address of the project', async () => {
    two();
    render(<MemoryRouter><AssetLibrary projectId="p1" projects={projects} toast={toast} /><Address /></MemoryRouter>);
    fireEvent.click(await screen.findByRole('button', { name: 'ui.pagination.next' }));
    await waitFor(() => expect(api.list).toHaveBeenLastCalledWith(expect.objectContaining({ space: 'p1', page: '3' })));
    expect(screen.getByTestId('address')).toBeEmptyDOMElement();
  });

  it('deletes several files at once, says where they still are, and names the one that stays', async () => {
    two();
    vi.mocked(api.selection).mockResolvedValue({ ids: ['a1', 'a2'], bytes: 4_000, in_discussions: 1, exported: 0, other_spaces: 0 });
    vi.mocked(api.removeAll).mockResolvedValue({ deleted: ['a1'], gone: [], failed: [{ id: 'a2', name: 'door.png', reason: 'locked' }] });
    showPage();
    fireEvent.click(await screen.findByRole('checkbox', { name: 'assets.many.select wall.png' }));
    expect(screen.getByRole('checkbox', { name: 'assets.many.selected 1' })).toBePartiallyChecked();
    fireEvent.click(screen.getByRole('checkbox', { name: 'assets.many.selected 1' }));
    fireEvent.click(screen.getByRole('button', { name: 'assets.many.delete 2' }));
    expect(await screen.findByText(/assets\.many\.inDiscussions 1/)).toBeInTheDocument();
    expect(api.removeAll).not.toHaveBeenCalled();
    const buttons = screen.getAllByRole('button', { name: 'assets.many.delete 2', hidden: true });
    fireEvent.click(buttons[buttons.length - 1]!);
    await waitFor(() => expect(api.removeAll).toHaveBeenCalledWith(['a1', 'a2']));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('assets.many.failed door.png (locked)', 'error'));
    expect(screen.getByRole('checkbox', { name: 'assets.many.select door.png' })).toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'assets.many.select wall.png' })).not.toBeChecked();
  });

  it('forgets the selection when the question changes, not when the page does', async () => {
    two();
    showPage();
    fireEvent.click(await screen.findByRole('checkbox', { name: 'assets.many.select wall.png' }));
    fireEvent.click(screen.getByRole('button', { name: 'ui.pagination.next' }));
    expect(screen.getByRole('button', { name: 'assets.many.delete 1' })).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('assets.used'), { target: { value: 'none' } });
    await waitFor(() => expect(screen.queryByRole('button', { name: 'assets.many.delete 1' })).toBeNull());
  });

  it('forgets the selection when the browser goes back to another space', async () => {
    two();
    const Back = () => { const go = useNavigate(); return <button type="button" onClick={() => void go(-1)}>back</button>; };
    render(
      <MemoryRouter initialEntries={['/library?space=p1', '/library?space=p2']} initialIndex={1}>
        <AssetLibrary projects={projects} toast={toast} /><Back />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByRole('checkbox', { name: 'assets.many.select wall.png' }));
    expect(screen.getByRole('button', { name: 'assets.many.delete 1' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'back' }));
    await waitFor(() => expect(api.list).toHaveBeenLastCalledWith(expect.objectContaining({ space: 'p1' })));
    expect(await screen.findByRole('checkbox', { name: 'assets.many.select wall.png' })).not.toBeChecked();
    expect(screen.queryByRole('button', { name: /assets\.many\.delete/ })).toBeNull();
  });

  it.each(['before the question', 'during the deletion'])('leaves another space alone when the answer comes late, %s', async moment => {
    two();
    const early = moment === 'before the question';
    let answer: () => void = () => {};
    const facts = { ids: ['a1'], bytes: 2_000, in_discussions: 0, exported: 0, other_spaces: 0 };
    if (early) {
      vi.mocked(api.selection).mockReturnValueOnce(new Promise(done => { answer = () => done(facts); }));
    } else {
      vi.mocked(api.selection).mockResolvedValueOnce({ ...facts, ids: ['a1', 'a2'] });
      vi.mocked(api.removeAll).mockReturnValueOnce(new Promise(done => {
        answer = () => done({ deleted: ['a1'], gone: [], failed: [{ id: 'a2', name: 'x', reason: 'busy' }] });
      }));
    }
    vi.mocked(api.removeAll).mockClear();
    const Back = () => { const go = useNavigate(); return <button type="button" onClick={() => void go(-1)}>back</button>; };
    render(
      <MemoryRouter initialEntries={['/library?space=p1', '/library?space=p2']} initialIndex={1}>
        <AssetLibrary projects={projects} toast={toast} /><Back />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByRole('checkbox', { name: 'assets.many.selectPage' }));
    fireEvent.click(screen.getByRole('button', { name: 'assets.many.delete 2' }));
    if (!early) {
      await screen.findByText('assets.many.title 2');
      const buttons = screen.getAllByRole('button', { name: 'assets.many.delete 2', hidden: true });
      fireEvent.click(buttons[buttons.length - 1]!);
      await waitFor(() => expect(api.removeAll).toHaveBeenCalledTimes(1));
    }
    fireEvent.click(screen.getByRole('button', { name: 'back', hidden: true }));
    await waitFor(() => expect(api.list).toHaveBeenLastCalledWith(expect.objectContaining({ space: 'p1' })));
    await act(async () => { answer(); });
    await waitFor(() => expect(screen.getByRole('checkbox', { name: 'assets.many.selectPage' })).toBeEnabled());
    expect(screen.queryByText(/assets\.many\.title/)).toBeNull();
    expect(screen.queryByRole('button', { name: /assets\.many\.delete/ })).toBeNull();
    expect(api.removeAll).toHaveBeenCalledTimes(early ? 0 : 1);
  });

  it('selects nothing in the answer to an earlier question', async () => {
    two();
    showPage('/library?space=p1');
    await screen.findByRole('checkbox', { name: 'assets.many.select wall.png' });
    vi.mocked(api.list).mockRejectedValue(new Error('off'));
    fireEvent.change(screen.getByLabelText('assets.type'), { target: { value: 'image' } });
    await screen.findByRole('alert');
    expect(screen.getByRole('checkbox', { name: 'assets.many.select wall.png' })).toBeDisabled();
    expect(screen.getByRole('checkbox', { name: 'assets.many.selectPage' })).toBeDisabled();
  });

  it('asks only about the files that are still there', async () => {
    two();
    vi.mocked(api.selection).mockResolvedValueOnce({ ids: ['a2'], bytes: 2_000, in_discussions: 0, exported: 0, other_spaces: 0 });
    showPage();
    fireEvent.click(await screen.findByRole('checkbox', { name: 'assets.many.selectPage' }));
    fireEvent.click(screen.getByRole('button', { name: 'assets.many.delete 2' }));
    expect(await screen.findByText('assets.many.title 1')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'assets.many.delete 1' })).toBeEnabled());
    vi.mocked(api.selection).mockResolvedValue({ ids: [], bytes: 0, in_discussions: 0, exported: 0, other_spaces: 0 });
    fireEvent.click(screen.getByRole('button', { name: 'assets.many.delete 1' }));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('assets.many.allGone', 'info'));
    expect(api.removeAll).not.toHaveBeenCalled();
  });

  it('takes a file deleted on its own out of the selection', async () => {
    two();
    showPage();
    fireEvent.click(await screen.findByRole('checkbox', { name: 'assets.many.selectPage' }));
    const panel = await openFirst();
    fireEvent.click(await within(panel).findByRole('button', { name: 'assets.delete' }));
    await screen.findByText('assets.deleteTitle wall.png');
    const buttons = screen.getAllByRole('button', { name: 'assets.delete', hidden: true });
    fireEvent.click(buttons[buttons.length - 1]!);
    expect(await screen.findByRole('button', { name: 'assets.many.delete 1' })).toBeInTheDocument();
  });

  it('searches once the typing pauses', async () => {
    showPage();
    fireEvent.change(await screen.findByRole('searchbox'), { target: { value: 'wall ' } });
    await waitFor(() => expect(screen.getByTestId('address')).toHaveTextContent('?q=wall'));
    expect(screen.getByRole('searchbox')).toHaveValue('wall');
  });
});
