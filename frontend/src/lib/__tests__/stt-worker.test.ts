import { afterEach, describe, expect, it, vi } from 'vitest';

const pipeline = vi.hoisted(() => vi.fn());
vi.mock('@huggingface/transformers', () => ({ pipeline }));

describe('stt-worker', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('keeps graph optimization at the level that transcribes correctly, and returns the text', async () => {
    pipeline.mockResolvedValue(async () => ({ text: ' bonjour ' }));
    const worker = { postMessage: vi.fn(), onmessage: null as null | ((event: unknown) => Promise<void>) };
    vi.stubGlobal('self', worker);
    await import('../stt-worker');

    await worker.onmessage?.({ data: { audio: new Float32Array(4), language: 'french', model: 'whisper' } });

    expect(pipeline).toHaveBeenCalledWith('automatic-speech-recognition', 'whisper', {
      dtype: 'q8',
      session_options: { graphOptimizationLevel: 'basic' },
    });
    expect(worker.postMessage).toHaveBeenLastCalledWith({ text: 'bonjour' });
  });
});
