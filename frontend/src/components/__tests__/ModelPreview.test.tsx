import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type * as Glb from '../../lib/glb';
import { drawStill, GlbError, readGlb, trianglesOf } from '../../lib/glb';
import { openModel } from '../../lib/modelScene';
import { ModelPreview } from '../ModelPreview';

vi.mock('../../lib/modelScene', () => ({ openModel: vi.fn() }));
vi.mock('../../lib/glb', async original => ({
  ...(await original<typeof Glb>()), readGlb: vi.fn(), trianglesOf: vi.fn(), drawStill: vi.fn(),
}));
vi.mock('../../lib/I18nContext', () => {
  const say = (key: string, ...args: (string | number)[]) => (args.length ? `${key} ${args.join(' ')}` : key);
  const value = { t: say, tp: say, locale: 'en' };
  return { useT: () => value };
});

const scene = () => ({
  size: [1, 2, 0.5] as [number, number, number],
  setBackground: vi.fn(), setEdges: vi.fn(), move: vi.fn(), reset: vi.fn(), close: vi.fn(),
});
const open = async () => fireEvent.click(await screen.findByRole('button', { name: 'model.open' }));

describe('ModelPreview', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.stubGlobal('fetch', vi.fn(async () => new Response(new ArrayBuffer(8))));
    vi.mocked(trianglesOf).mockReturnValue(5_000);
    vi.mocked(drawStill).mockResolvedValue();
  });

  it('shows the triangles at once and the 3D engine only on a click', async () => {
    render(<ModelPreview url="blob:a" name="rock.glb" />);
    expect(await screen.findByText('model.triangles 5000 5,000')).toBeInTheDocument();
    expect(openModel).not.toHaveBeenCalled();
    vi.mocked(openModel).mockResolvedValue(scene());
    await open();
    expect(await screen.findByText('model.dimensions 1 2 0.5')).toBeInTheDocument();
    expect(openModel).toHaveBeenCalledTimes(1);
  });

  it('turns and zooms with the keyboard without moving the gallery behind', async () => {
    const made = scene();
    vi.mocked(openModel).mockResolvedValue(made);
    const behind = vi.fn();
    document.addEventListener('keydown', behind);
    render(<ModelPreview url="blob:a" name="rock.glb" />);
    await open();
    await screen.findByText(/model\.dimensions/);
    const stage = screen.getByRole('application', { name: 'model.viewOf rock.glb' });
    fireEvent.keyDown(stage, { key: 'ArrowLeft' });
    fireEvent.keyDown(stage, { key: '+' });
    fireEvent.keyDown(stage, { key: '0' });
    expect(made.move.mock.calls[0]![0]).toBeLessThan(0);
    expect(made.move.mock.calls[1]![2]).toBeLessThan(1);
    expect(made.reset).toHaveBeenCalled();
    expect(behind.mock.calls.every(([event]) => (event as Event).defaultPrevented)).toBe(true);
    document.removeEventListener('keydown', behind);
  });

  it('frees a view when it closes, and when another opens', async () => {
    const [first, second] = [scene(), scene()];
    vi.mocked(openModel).mockResolvedValueOnce(first).mockResolvedValueOnce(second);
    render(<><ModelPreview url="blob:a" name="a.glb" /><ModelPreview url="blob:b" name="b.glb" /></>);
    fireEvent.click((await screen.findAllByRole('button', { name: 'model.open' }))[0]!);
    await screen.findByText(/model\.dimensions/);
    await open();
    await waitFor(() => expect(first.close).toHaveBeenCalledTimes(1));
    await screen.findByText(/model\.dimensions/);
    fireEvent.click(screen.getByRole('button', { name: 'model.close' }));
    expect(second.close).toHaveBeenCalledTimes(1);
  });

  it('says why a model is not shown and still gives the file', async () => {
    vi.mocked(readGlb).mockImplementation(() => { throw new GlbError('external'); });
    const { unmount } = render(<ModelPreview url="blob:a" name="a.glb" />);
    expect(await screen.findByRole('alert')).toHaveTextContent('model.problem.external');
    expect(screen.getByRole('link', { name: 'model.download' })).toHaveAttribute('download', 'a.glb');
    expect(screen.queryByRole('button', { name: 'model.open' })).toBeNull();
    unmount();
    vi.mocked(readGlb).mockReset();
    vi.mocked(openModel).mockRejectedValue(new GlbError('noWebgl'));
    render(<ModelPreview url="blob:b" name="b.glb" />);
    await open();
    expect(await screen.findByRole('alert')).toHaveTextContent('model.problem.noWebgl');
  });

  it('never reads a file over the limit', async () => {
    const read = vi.fn();
    vi.stubGlobal('fetch', vi.fn(async () => ({ blob: async () => ({ size: 200_000_001, arrayBuffer: read }) })));
    render(<ModelPreview url="blob:a" name="a.glb" />);
    expect(await screen.findByRole('alert')).toHaveTextContent('model.problem.tooLarge');
    expect(read).not.toHaveBeenCalled();
  });
});
