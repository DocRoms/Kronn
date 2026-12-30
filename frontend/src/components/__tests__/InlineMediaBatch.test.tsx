// KT-2757 — a batch is one message: its count, its sheet, and its missing results.
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { MediaBatchView } from '../../types/generated';

const api = vi.hoisted(() => ({ batch: vi.fn(), resumeBatch: vi.fn(), cancel: vi.fn(), blob: vi.fn() }));
vi.mock('../../lib/api', () => ({
  media: { batch: api.batch, resumeBatch: api.resumeBatch, cancel: api.cancel },
  discussions: { contextFileBlob: api.blob },
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string, ...args: (string | number)[]) => (args.length ? `${key} (${args.join('/')})` : key) }),
}));
import { InlineMediaBatch } from '../InlineMediaBatch';
import { mediaBatchOf } from '../../lib/mediaRunResult';

const item = (index: number, patch: object) => ({
  index, job_id: `mbatch-a-${index}`, prompt: `bone ${index}`, status: 'completed' as const,
  connection_id: 'local:comfyui', model: 'm', ...patch,
});
const view = (patch: Partial<MediaBatchView> = {}): MediaBatchView => ({
  batch_id: 'mbatch-a', discussion_id: 'd', message_id: 'm', modality: 'image', status: 'incomplete',
  total: 3, done: 1, failed: 1, not_sent: 1, resumable: 2, contact_sheet_file_id: 'sheet',
  items: [
    item(1, { seed: 7, took_ms: 3000, context_file_id: 'f1' }),
    item(2, { status: 'failed', last_error: 'out of memory' }),
    item(3, { status: 'failed', last_error: 'not sent: the source stopped working' }),
  ],
  ...patch,
});
const open = vi.fn();
const show = () => render(<InlineMediaBatch batchId="mbatch-a" messageId="m" onOpenAsset={open} />);

beforeEach(() => {
  vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: () => 'blob:x', revokeObjectURL: () => undefined }));
  api.batch.mockResolvedValue(view());
  api.blob.mockResolvedValue(new Blob());
});
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it('knows a batch from a single generation', () => {
  expect(mediaBatchOf('kronn-media-anchor:mbatch-a')).toBe('mbatch-a');
  expect(mediaBatchOf('kronn-media-anchor:job-1')).toBeNull();
  expect(mediaBatchOf(null)).toBeNull();
});

it('counts exactly, opens each result and redoes only what is missing', async () => {
  show();
  await screen.findAllByRole('listitem');
  expect(screen.getByRole('status')).toHaveTextContent(
    'batch.count (1/3) · disc.media.batch.failed (1) · disc.media.batch.notSent (1)');
  const rows = screen.getAllByRole('listitem');
  expect(rows.map(row => row.dataset['status'])).toEqual(['completed', 'failed', 'not_sent']);
  fireEvent.click(rows[0]!.querySelector('button')!);
  expect(open).toHaveBeenLastCalledWith('f1');
  fireEvent.click((await screen.findByRole('img')).closest('button')!);
  expect(open).toHaveBeenLastCalledWith('sheet');

  api.resumeBatch.mockResolvedValue(view({ status: 'running' }));
  api.batch.mockResolvedValue(view({ status: 'running', resumable: 0 }));
  fireEvent.click(screen.getByRole('button', { name: /batch.resume \(2\)/ }));
  await waitFor(() => expect(screen.getByRole('progressbar')).toHaveAttribute('value', '1'));
  expect(api.resumeBatch).toHaveBeenCalledTimes(1);
});

it('offers no resume when what is missing may already be billed', async () => {
  api.batch.mockResolvedValue(view({ resumable: 0 }));
  show();
  await screen.findAllByRole('listitem');
  expect(screen.queryByRole('button', { name: /batch.resume/ })).toBeNull();
});

it('asks about the missing results, and says once which source took over', async () => {
  api.batch.mockResolvedValue(view({
    paid_offer: { id: 'o', count: 2, options: [{ connection_id: 'b', connection_name: 'Beta', model: 'm-b' }] },
    items: [
      item(1, { moved_from: ['local:comfyui'] }),
      item(2, { moved_from: ['local:comfyui'] }),
      item(3, { status: 'failed', moved_from: ['x'] }),
    ],
  }));
  show();
  expect(await screen.findByText('disc.media.offer.explain (2)')).toBeInTheDocument();
  expect(screen.getAllByText(/disc.media.moved/).map(line => line.textContent))
    .toEqual(['disc.media.moved (ComfyUI/m)']);
});
