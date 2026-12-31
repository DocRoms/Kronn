/**
 * KT-549 — the media placeholder anchored to its own message.
 *
 * Pending/running/failed states reuse the shared RunStatusCard (self-hydrating
 * scoping is already covered by RunStatusCard.test.tsx); what's specific here
 * is the "hide once succeeded" rule — the generated asset already renders as
 * that same message's attachment, so showing this card too would duplicate
 * the result in the same spot.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { act, fireEvent, render, screen, cleanup, waitFor } from '@testing-library/react';

const runsGet = vi.fn();
const jobGet = vi.fn();
const offerGet = vi.fn();
const contextFileBlob = vi.fn();

vi.mock('../../lib/api', () => ({
  media: { job: (...a: unknown[]) => jobGet(...a), offer: (...a: unknown[]) => offerGet(...a) },
  runsApi: { get: (...a: unknown[]) => runsGet(...a), list: vi.fn() },
  discussions: { contextFileBlob: (...a: unknown[]) => contextFileBlob(...a) },
  getApiBase: () => 'http://localhost',
  getAuthToken: () => null,
}));

// Kept not-intersecting for the whole suite: the card must not self-hydrate
// (no fetch, no WebSocket) while off-screen — only the given SharedRun feeds
// the render.
class MockIntersectionObserver {
  callback: (entries: Array<{ isIntersecting: boolean }>) => void;
  constructor(callback: (entries: Array<{ isIntersecting: boolean }>) => void) {
    this.callback = callback;
  }
  observe() {}
  disconnect() {}
}

const { InlineMediaJob } = await import('../InlineMediaJob');
import { ApiRequestError } from '../../lib/apiRequestError';
import type { ContextFile, SharedRun } from '../../types/generated';

function mediaRun(overrides: Partial<SharedRun> = {}): SharedRun {
  return {
    id: 'job-1',
    kind: 'media',
    source_id: 'conn-1',
    project_id: null,
    discussion_id: 'disc-1',
    status: 'queued',
    started_at: null,
    finished_at: null,
    duration_ms: null,
    result: { schema_version: 1, modality: 'image', phase: 'submitting' },
    diagnostic: null,
    created_at: '2026-09-01T00:00:00Z',
    updated_at: '2026-09-01T00:00:00Z',
    ...overrides,
  } as SharedRun;
}

let originalObserver: typeof IntersectionObserver | undefined;

beforeEach(() => {
  offerGet.mockResolvedValue(null);
  originalObserver = globalThis.IntersectionObserver;
  (globalThis as unknown as { IntersectionObserver: unknown }).IntersectionObserver =
    MockIntersectionObserver;
  runsGet.mockReset();
  contextFileBlob.mockReset();
  contextFileBlob.mockRejectedValue(new Error('no bytes in this test'));
  // jsdom implements neither, and the preview creates one per asset.
  URL.createObjectURL = vi.fn(() => 'blob:preview');
  URL.revokeObjectURL = vi.fn();
});

afterEach(() => {
  cleanup();
  if (originalObserver) globalThis.IntersectionObserver = originalObserver;
});

describe('InlineMediaJob', () => {
  const renderJob = (run: SharedRun, onOpenAsset = vi.fn()) => render(
    <InlineMediaJob
      discussionId="disc-1"
      messageId="message-1"
      prompt="A small generated landscape"
      run={run}
      onOpenAsset={onOpenAsset}
    />,
  );

  const made = (file: Partial<ContextFile>) => {
    jobGet.mockResolvedValue({ outputs: [] });
    contextFileBlob.mockResolvedValue(new Blob(['x']));
    let arrive = () => {};
    (globalThis as unknown as { IntersectionObserver: unknown }).IntersectionObserver = class {
      constructor(callback: (entries: { isIntersecting: boolean }[]) => void) { arrive = () => callback([{ isIntersecting: true }]); }
      observe() {}
      disconnect() {}
    };
    render(
      <InlineMediaJob
        discussionId="disc-1" messageId="message-1" prompt="A can" onOpenAsset={vi.fn()}
        run={mediaRun({ status: 'success', result: { schema_version: 1, modality: 'file', model: 'workflow:any', asset_id: 'asset-1' } })}
        file={{ id: 'asset-1', disk_path: '/x', filename: 'can', mime_type: 'model/gltf-binary', original_size: 10, ...file } as ContextFile}
      />,
    );
    return () => act(() => arrive());
  };

  it('shows the 3D model a saved workflow made, read once it comes near the screen', async () => {
    const arrive = made({});
    await screen.findByTestId('media-bubble-open-asset');
    expect(contextFileBlob).not.toHaveBeenCalled();
    arrive();
    expect(await screen.findByTestId('media-bubble-preview')).toBeInTheDocument();
    expect(document.querySelector('.model-still')).not.toBeNull();
    expect(contextFileBlob).toHaveBeenCalledTimes(1);
  });

  it.each([{ mime_type: 'audio/flac' }, { original_size: 900_000_000 }])('never reads a file it would not show: %j', async file => {
    const arrive = made(file);
    expect(await screen.findByTestId('media-bubble-open-asset')).toBeInTheDocument();
    arrive();
    expect(contextFileBlob).not.toHaveBeenCalled();
    expect(screen.queryByTestId('media-bubble-preview')).toBeNull();
  });

  it('renders a queued job without any fabricated progress', () => {
    renderJob(mediaRun({ status: 'queued' }));
    const card = screen.getByTestId('run-status-card');
    expect(card.getAttribute('data-status')).toBe('queued');
    expect(card.getAttribute('data-kind')).toBe('media');
    expect(screen.queryByRole('progressbar')).toBeNull();
    expect(screen.getByText('A small generated landscape')).toBeInTheDocument();
    expect(screen.getByText('A small generated landscape').closest('[data-message-id]'))
      .toHaveAttribute('data-message-id', 'message-1');
  });

  it('renders a running job', () => {
    renderJob(mediaRun({ status: 'running' }));
    expect(screen.getByTestId('run-status-card').getAttribute('data-status')).toBe('running');
  });

  it('renders a clear terminal failure with its diagnostic', () => {
    renderJob(mediaRun({ status: 'failed', diagnostic: 'connection refused' }));
    const card = screen.getByTestId('run-status-card');
    expect(card.getAttribute('data-status')).toBe('failed');
    expect(card.textContent).toContain('connection refused');
  });

  // KT-2758 — the question is under the failure it is about; a result made elsewhere says so.
  it('asks whether another source is paid, and says which one made a moved result', async () => {
    offerGet.mockResolvedValue({ id: 'o', count: 1, options: [{ connection_id: 'b', connection_name: 'Beta', model: 'm-b' }] });
    renderJob(mediaRun({ status: 'failed', diagnostic: 'ComfyUI does not answer' }));
    expect(await screen.findByRole('button', { name: /offer.accept/ })).toBeInTheDocument();
    cleanup();
    offerGet.mockClear();
    renderJob(mediaRun({ status: 'success', result: {
      schema_version: 1, modality: 'image', phase: 'persisting', model: 'm-b', moved_from: ['local:comfyui'],
    } }));
    expect(screen.getByText(/disc.media.moved/)).toBeInTheDocument();
    expect(offerGet).not.toHaveBeenCalled();
  });

  // KT-1214 — a failure says which model failed and offers the way out.
  it('identifies a missing request and never opens a retry with a different prompt', async () => {
    const onRetry = vi.fn();
    jobGet.mockRejectedValueOnce(new ApiRequestError('unknown media job', 'media_job_missing', { error: 'unknown media job' }));
    render(<InlineMediaJob discussionId="disc-1" messageId="message-1" prompt="A lighthouse"
      run={mediaRun({ status: 'failed', result: { schema_version: 1, modality: 'image', phase: 'persisting' } })}
      onOpenAsset={vi.fn()} onRetry={onRetry} />);
    fireEvent.click(screen.getByTestId('media-bubble-retry'));
    expect(await screen.findByText('refusal.mediaJobMissing')).toBeInTheDocument();
    expect(onRetry).not.toHaveBeenCalled();
  });

  it('reopens a failed job with the original slot, parameters and references', async () => {
    jobGet.mockResolvedValueOnce({
      discussion_id: 'disc-1', modality: 'image', model: 'vertex_ai/gemini-3-pro-image',
      requested: { aspect_ratio: '1:1' },
    });
    const onRetry = vi.fn();
    render(
      <InlineMediaJob
        discussionId="disc-1"
        messageId="message-1"
        prompt="A small generated landscape"
        run={mediaRun({
          status: 'failed',
          diagnostic: 'image response carries no image',
          result: { schema_version: 1, modality: 'image', phase: 'persisting', model: 'vertex_ai/gemini-3-pro-image', reference_asset_ids: ['a', 'b'], reference_mode: 'reference' },
        })}
        onOpenAsset={vi.fn()}
        onRetry={onRetry}
      />,
    );
    expect(screen.getByTestId('media-bubble-failure').textContent).toContain('vertex_ai/gemini-3-pro-image');
    fireEvent.click(screen.getByTestId('media-bubble-retry'));
    fireEvent.click(screen.getByTestId('media-bubble-retry'));
    expect(jobGet).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(onRetry).toHaveBeenCalledWith({
      prompt: 'A small generated landscape', modality: 'image',
      slotKey: 'conn-1:image', model: 'vertex_ai/gemini-3-pro-image',
      requested: { aspect_ratio: '1:1' },
      reference: { assetIds: ['a', 'b'], mode: 'reference' },
    }));
  });

  it('offers no relaunch while a generation is still running', () => {
    render(
      <InlineMediaJob
        discussionId="disc-1"
        messageId="message-1"
        prompt="A small generated landscape"
        run={mediaRun({ status: 'running' })}
        onOpenAsset={vi.fn()}
        onRetry={vi.fn()}
      />,
    );
    expect(screen.queryByTestId('media-bubble-retry')).toBeNull();
  });

  it('stays in the same media bubble on success and opens the exact asset', () => {
    const onOpenAsset = vi.fn();
    renderJob(mediaRun({
      status: 'success',
      result: {
        schema_version: 1,
        modality: 'video',
        phase: 'completed',
        asset_id: 'asset-video-7',
      },
    }), onOpenAsset);
    expect(screen.getByTestId('run-status-card')).toHaveAttribute('data-status', 'success');
    fireEvent.click(screen.getByTestId('media-bubble-open-asset'));
    expect(onOpenAsset).toHaveBeenCalledWith('asset-video-7');
  });

  it('offers one destination only, and it is the media', async () => {
    // The card recomputes an href of its own on every rehydration, so the
    // bubble has to suppress the run link for good — otherwise a second,
    // useless button reappears next to the status a moment after mount.
    const run = mediaRun({
      status: 'success',
      result: { schema_version: 1, modality: 'image', phase: 'completed', asset_id: 'asset-1' },
    });
    runsGet.mockResolvedValue(run);
    renderJob(run);
    expect(screen.queryByRole('link')).toBeNull();
    const open = await screen.findByTestId('media-bubble-open-asset');
    expect(open.textContent).toContain('run.media.open');
  });

  it('shows the produced media inside the bubble', async () => {
    contextFileBlob.mockResolvedValue(new Blob(['x']));
    renderJob(mediaRun({
      status: 'success',
      result: { schema_version: 1, modality: 'image', phase: 'completed', asset_id: 'asset-1' },
    }));

    const preview = await screen.findByTestId('media-bubble-preview');
    expect(contextFileBlob).toHaveBeenCalledWith('disc-1', 'asset-1');
    const image = preview.querySelector('img');
    expect(image).toHaveAttribute('src', 'blob:preview');
    expect(image).toHaveAttribute('alt', 'A small generated landscape');
    expect(preview.querySelector('video')).toBeNull();
  });

  it('plays a generated clip rather than showing it as a still', async () => {
    contextFileBlob.mockResolvedValue(new Blob(['x']));
    renderJob(mediaRun({
      status: 'success',
      result: { schema_version: 1, modality: 'video', phase: 'completed', asset_id: 'asset-2' },
    }));

    const preview = await screen.findByTestId('media-bubble-preview');
    expect(preview.querySelector('video')).toHaveAttribute('controls');
    expect(preview.querySelector('img')).toBeNull();
  });

  it('keeps the result reachable when the preview bytes cannot be fetched', async () => {
    contextFileBlob.mockRejectedValue(new Error('offline'));
    renderJob(mediaRun({
      status: 'success',
      result: { schema_version: 1, modality: 'image', phase: 'completed', asset_id: 'asset-3' },
    }));

    // A preview is a convenience; losing it must not cost the only way to
    // reach the asset.
    expect(await screen.findByTestId('media-bubble-open-asset')).toBeInTheDocument();
    expect(screen.queryByTestId('media-bubble-preview')).toBeNull();
  });

  it('says what the clip was built on, and opens that picture too', async () => {
    const onOpenAsset = vi.fn();
    renderJob(mediaRun({
      status: 'success',
      result: {
        schema_version: 1,
        modality: 'video',
        phase: 'completed',
        asset_id: 'asset-clip',
        reference_asset_id: 'asset-frame',
        reference_mode: 'first_frame',
      },
    }), onOpenAsset);

    const source = await screen.findByTestId('media-bubble-source');
    expect(source.textContent).toContain('disc.media.startedFrom.first_frame');
    fireEvent.click(screen.getByTestId('media-bubble-source-open'));
    // The source picture, not the clip: two different assets, two destinations.
    expect(onOpenAsset).toHaveBeenCalledWith('asset-frame');
  });

  it('says nothing about a source image a run does not name', () => {
    // A mode we cannot name would describe the generation wrongly, so an
    // unknown value is dropped rather than labelled.
    renderJob(mediaRun({
      status: 'success',
      result: {
        schema_version: 1, modality: 'video', phase: 'completed',
        asset_id: 'asset-clip', reference_asset_id: 'asset-frame',
        reference_mode: 'middle_frame',
      },
    }));
    expect(screen.queryByTestId('media-bubble-source')).toBeNull();
  });

  it('keeps a completed bubble visible while the asset link is still finalising', () => {
    renderJob(mediaRun({ status: 'success' }));
    expect(screen.getByTestId('run-status-card')).toHaveAttribute('data-status', 'success');
    expect(screen.queryByTestId('media-bubble-open-asset')).toBeNull();
  });

  it('gives each file of a saved workflow, without a broken picture nor the Creator (KT-2729)', async () => {
    const outputs = [{ name: 'light', kind: 'file', context_file_id: 'f1' }, { name: 'full', kind: 'file', context_file_id: 'f2' }];
    jobGet.mockResolvedValue({ id: 'job-1', outputs });
    const onOpenAsset = vi.fn();
    contextFileBlob.mockClear();
    const result = { schema_version: 1, modality: 'file', phase: 'persisting', asset_id: 'f1', model: 'workflow:mesh' };
    const { container } = render(
      <InlineMediaJob
        discussionId="disc-1" messageId="msg-1" prompt="A well"
        run={mediaRun({ status: 'success', result })} onOpenAsset={onOpenAsset} onRetry={vi.fn()}
      />,
    );
    fireEvent.click(await screen.findByRole('button', { name: 'full' }));
    expect(onOpenAsset).toHaveBeenCalledWith('f2');
    expect(container.querySelector('img')).toBeNull();
    expect(contextFileBlob).not.toHaveBeenCalled();
    expect(screen.queryByTestId('media-bubble-open-asset')).toBeNull();
  });
});
