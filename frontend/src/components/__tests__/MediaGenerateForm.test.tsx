import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ExternalApiConnectionView } from '../../lib/api';

const { mediaApi } = vi.hoisted(() => ({
  mediaApi: { generate: vi.fn(), estimate: vi.fn(), capabilities: vi.fn(), usableModels: vi.fn() },
}));

const contextFileBlob = vi.fn();
const uploadContextFile = vi.fn();
vi.mock('../../lib/api', () => ({
  media: mediaApi,
  discussions: {
    contextFileBlob: (...a: unknown[]) => contextFileBlob(...a),
    uploadContextFile: (...a: unknown[]) => uploadContextFile(...a),
  },
}));

import { ApiRequestError } from '../../lib/apiRequestError';
import { MediaGenerateForm } from '../MediaGenerateForm';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}:${args.join(',')}` : key;

/** Pick a picture through the searchable list: focus opens it, the row carries
 *  the asset id. */
function pickPicture(assetId: string) {
  fireEvent.focus(screen.getByTestId('media-reference-select'));
  const option = document.querySelector(`.searchable-select-option[data-value="${assetId}"]`);
  if (!option) throw new Error(`no option for ${assetId}`);
  fireEvent.click(option);
}

/** The rows currently on screen, by asset id. Does not touch focus — focusing
 *  the field clears its query, which would erase what a search test just typed. */
function visiblePictures(): string[] {
  return Array.from(
    document.querySelectorAll('.searchable-select-option[data-value]'),
    node => node.getAttribute('data-value') ?? '',
  ).filter(Boolean);
}

/** Open the ratio list and return the option node for one ratio. */
function ratioOption(ratio: string): HTMLElement | null {
  const trigger = screen.getByTestId('media-ratio-select');
  if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
  return screen.queryByTestId(`media-ratio-select-option-${ratio}`);
}

function connection(over: Partial<ExternalApiConnectionView> = {}): ExternalApiConnectionView {
  return {
    id: 'conn-1',
    display_name: 'OpenRouter',
    mention_alias: '@openrouter',
    endpoint: 'https://openrouter.ai/api/v1',
    origin_preset: 'open_router',
    has_credential: true,
    economy_model: null,
    default_model: null,
    reasoning_model: null,
    image_model: 'google/gemini-2.5-flash-image',
    video_model: 'bytedance/seedance-2.0-mini',
    media_endpoint: null,
    created_at: '2026-08-31T10:00:00Z',
    updated_at: '2026-08-31T10:00:00Z',
    ...over,
  } as ExternalApiConnectionView;
}

describe('MediaGenerateForm', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mediaApi.estimate.mockResolvedValue({ model: 'x', estimated_usd: 0.0709, samples: 3 });
    // Default: a provider that advertises nothing, so the form keeps its
    // fallback lists. Tests that care about the catalogue override this.
    mediaApi.capabilities.mockResolvedValue({ model: 'x', capabilities: null });
    mediaApi.usableModels.mockResolvedValue({ configured: null, models: [] });
    contextFileBlob.mockResolvedValue(new Blob(['x']));
    // jsdom decodes nothing; the width is what the test says the picture has.
    globalThis.createImageBitmap = vi.fn(async () => ({ width: 512, height: 512, close: vi.fn() })) as never;
    URL.createObjectURL = vi.fn(() => 'blob:thumb');
    URL.revokeObjectURL = vi.fn();
    mediaApi.generate.mockResolvedValue({
      job_id: 'job-1',
      status: 'pending',
      model: 'bytedance/seedance-2.0-mini',
      discussion_id: 'd-1',
      message_id: 'msg-anchor-1',
    });
  });

  // KT-1381 — the local ComfyUI is offered like a connection, prices nothing
  // and is reached by its reserved id.
  it('offers the local ComfyUI as a source that costs nothing', async () => {
    const local = connection({
      id: 'local:comfyui',
      display_name: 'ComfyUI (local)',
      mention_alias: 'comfyui',
      endpoint: 'http://127.0.0.1:8188',
      origin_preset: 'other',
      has_credential: false,
      image_model: 'RealVisXL_V5.0_fp16.safetensors',
      video_model: null,
    });
    render(<MediaGenerateForm discussionId="d-1" connections={[local]} t={t} />);

    fireEvent.click(screen.getByTestId('media-slot-local:comfyui:image'));
    expect(await screen.findByText('disc.media.localNoCost')).toBeInTheDocument();
    expect(mediaApi.estimate).not.toHaveBeenCalled();

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un lapin samouraï' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0][0]).toMatchObject({
      connection_id: 'local:comfyui',
      modality: 'image',
      prompt: 'un lapin samouraï',
    });
  });

  it('sends the prompt and the shape, never a model', async () => {
    const onLaunched = vi.fn();
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        t={t}
        onLaunched={onLaunched}
      />,
    );

    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    fireEvent.change(screen.getByRole('textbox'), {
      target: { value: 'un chat en origami' },
    });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));

    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    const body = mediaApi.generate.mock.calls[0][0];
    expect(body).toMatchObject({
      connection_id: 'conn-1',
      modality: 'video',
      prompt: 'un chat en origami',
      discussion_id: 'd-1',
      duration_secs: 5,
      // Sent explicitly even at its default value: an absent field leaves the
      // provider free to add a soundtrack nobody asked for.
      generate_audio: true,
    });
    // The slot decides the model: a caller-supplied one would let the UI bill
    // something the operator never configured.
    expect(body).not.toHaveProperty('model');
    expect(onLaunched).toHaveBeenCalledWith('job-1', 'msg-anchor-1');
    expect(
      await screen.findByText('disc.media.launched:bytedance/seedance-2.0-mini'),
    ).toBeInTheDocument();
  });

  it('waits for the video catalogue before replaying a silent portrait clip', async () => {
    const model = 'bytedance/seedance-2.0-mini';
    const requested = { duration_secs: 2, resolution: '480p', aspect_ratio: '9:16', generate_audio: false };
    mediaApi.capabilities.mockResolvedValue({
      model,
      capabilities: {
        durations_secs: [2, 5], resolutions: ['480p', '720p'], aspect_ratios: ['16:9', '9:16'], generate_audio: true,
      },
    });
    mediaApi.generate.mockResolvedValue({ job_id: 'job-retry', model });
    render(
      <MediaGenerateForm
        discussionId="d-1" connections={[connection()]} t={t}
        retry={{ slotKey: 'conn-1:video', prompt: 'origami', modality: 'video', model, requested }}
      />,
    );
    const submit = screen.getByRole('button', { name: /disc\.media\.generate/ });
    expect(submit).toBeDisabled();
    fireEvent.submit(screen.getByTestId('media-generate-form'));
    expect(mediaApi.generate).not.toHaveBeenCalled();
    await waitFor(() => expect(submit).toBeEnabled());
    fireEvent.click(submit);
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0][0]).toMatchObject({
      connection_id: 'conn-1', modality: 'video', prompt: 'origami', ...requested,
    });
  });

  describe('transparent background', () => {
    const answer = (transparent?: boolean) => mediaApi.capabilities.mockResolvedValue({
      model: 'm',
      capabilities: {
        durations_secs: [], resolutions: [], aspect_ratios: ['1:1'], generate_audio: null,
        ...(transparent === undefined ? {} : { transparent_background: transparent }),
      },
    });
    const show = (requested?: { transparent_background: boolean }) => {
      const only = { ...connection(), video_model: null };
      render(
        <MediaGenerateForm
          discussionId="d-1" connections={[only]} t={t}
          retry={{ slotKey: 'conn-1:image', prompt: 'a fox', modality: 'image', ...(requested ? { requested } : {}) }}
        />,
      );
    };
    const generate = async () => {
      mediaApi.generate.mockResolvedValue({ job_id: 'j', model: 'm' });
      const submit = screen.getByRole('button', { name: /disc\.media\.generate/ });
      await waitFor(() => expect(submit).toBeEnabled());
      fireEvent.click(submit);
      await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
      return mediaApi.generate.mock.calls[0]?.[0];
    };

    it('is offered, off, to a model that announces it and sent once checked', async () => {
      answer(true);
      show();
      const box = await screen.findByTestId('media-generate-transparent');
      expect(box).not.toBeChecked();
      fireEvent.click(box);
      expect(await generate()).toMatchObject({ transparent_background: true });
    });

    it.each([false, undefined])('is not offered when the catalogue answers %s', async announced => {
      answer(announced);
      show();
      expect(await generate()).not.toHaveProperty('transparent_background');
      expect(screen.queryByTestId('media-generate-transparent')).not.toBeInTheDocument();
    });

    it('is kept by a retry, never dropped in silence', async () => {
      answer(false);
      show({ transparent_background: true });
      expect(await screen.findByTestId('media-generate-transparent')).toBeChecked();
      expect(await generate()).toMatchObject({ transparent_background: true });
    });
  });

  it('retries with the model the caller had named, not the slot one', async () => {
    mediaApi.usableModels.mockResolvedValue({ configured: 'slot-model', models: ['slot-model', 'other'] });
    mediaApi.generate.mockResolvedValue({ job_id: 'j', model: 'other' });
    render(
      <MediaGenerateForm
        discussionId="d-1" connections={[{ ...connection(), image_model: 'slot-model', video_model: null }]} t={t}
        retry={{ slotKey: 'conn-1:image', prompt: 'a tile', modality: 'image', model: 'other', requested: { model: 'other' } }}
      />,
    );
    expect(await screen.findByTestId('media-generate-model')).toBeInTheDocument();
    await waitFor(() => expect(mediaApi.capabilities).toHaveBeenCalledWith('conn-1', 'image', 'other'));
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0]?.[0]).toMatchObject({ model: 'other' });
    expect(mediaApi.generate.mock.calls[0]?.[0]).not.toHaveProperty('expected_model');
  });

  describe('what it opens on', () => {
    const local = connection({ id: 'local:comfyui', display_name: 'ComfyUI', image_model: 'photo.safetensors', video_model: null });
    const active = () => document.querySelector('[data-active="true"].media-generate-slot')?.getAttribute('data-testid');
    const last = { connectionId: 'conn-1', modality: 'image' as const, model: 'other' };

    it('takes a source that costs nothing over a billed one', async () => {
      render(<MediaGenerateForm discussionId="d-1" connections={[connection(), local]} t={t} />);
      await waitFor(() => expect(active()).toBe('media-slot-local:comfyui:image'));
    });

    it('keeps the source and the model of the last generation', async () => {
      mediaApi.usableModels.mockResolvedValue({ configured: 'slot', models: ['slot', 'other'], seamless: [] });
      render(<MediaGenerateForm discussionId="d-1" connections={[local, connection()]} lastGeneration={last} t={t} />);
      expect(active()).toBe('media-slot-conn-1:image');
      fireEvent.change(screen.getByPlaceholderText('disc.media.promptPlaceholder'), { target: { value: 'a wall' } });
      await screen.findByTestId('media-generate-model');
      fireEvent.click(screen.getByRole('button', { name: 'disc.media.generate' }));
      await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledWith(expect.objectContaining({ connection_id: 'conn-1', model: 'other' })));
    });

    it('does not name again a model that was removed', async () => {
      mediaApi.usableModels.mockResolvedValue({ configured: 'slot', models: ['slot', 'third'], seamless: [] });
      render(<MediaGenerateForm discussionId="d-1" connections={[connection({ image_model: 'slot' })]} lastGeneration={last} t={t} />);
      await waitFor(() => expect(mediaApi.capabilities).toHaveBeenLastCalledWith('conn-1', 'image', undefined));
    });

    it('stays where someone works when another generation ends', async () => {
      const { rerender } = render(<MediaGenerateForm discussionId="d-1" connections={[local, connection()]} t={t} />);
      fireEvent.focus(screen.getByPlaceholderText('disc.media.promptPlaceholder'));
      rerender(<MediaGenerateForm discussionId="d-1" connections={[local, connection()]} lastGeneration={last} t={t} />);
      expect(active()).toBe('media-slot-local:comfyui:image');
    });

    it('shows the seamless option a model lacks, and switches to one that has it', async () => {
      mediaApi.usableModels.mockResolvedValue({ configured: 'photo.safetensors', models: ['photo.safetensors', 'flux'], seamless: ['flux'] });
      mediaApi.capabilities.mockImplementation(async (_id: string, _kind: string, model?: string) => ({
        model: model ?? 'x', capabilities: { seamless: model === 'flux' },
      }));
      render(<MediaGenerateForm discussionId="d-1" connections={[connection(), local]} t={t} />);
      fireEvent.click(await screen.findByRole('button', { name: 'disc.media.seamlessSwitch:flux' }));
      expect(await screen.findByTestId('media-generate-seamless')).toBeChecked();
      expect(screen.queryByTestId('media-generate-seamless-unavailable')).toBeNull();
    });

    it('never sends a switch to seamless without it while the new model is being read', async () => {
      mediaApi.usableModels.mockResolvedValue({ configured: 'photo.safetensors', models: ['photo.safetensors', 'flux'], seamless: ['flux'] });
      let answer: () => void = () => {};
      mediaApi.capabilities.mockImplementation((_id: string, _kind: string, model?: string) => (model === 'flux'
        ? new Promise(resolve => { answer = () => resolve({ model, capabilities: { seamless: true } }); })
        : Promise.resolve({ model: 'x', capabilities: { seamless: false } })));
      render(<MediaGenerateForm discussionId="d-1" connections={[local]} t={t} />);
      fireEvent.change(screen.getByPlaceholderText('disc.media.promptPlaceholder'), { target: { value: 'a wall' } });
      fireEvent.click(await screen.findByRole('button', { name: 'disc.media.seamlessSwitch:flux' }));
      const send = () => screen.getByRole('button', { name: 'disc.media.generate' });
      expect(await screen.findByText('disc.media.seamlessPending')).toBeInTheDocument();
      expect(send()).toBeDisabled();
      // Giving it up is a choice of its own.
      fireEvent.click(screen.getByTestId('media-generate-seamless'));
      expect(send()).toBeEnabled();
      fireEvent.click(screen.queryByTestId('media-generate-seamless') ?? send());
      await act(async () => answer());
    });

    it.each([{ seamless: false }, null])('still asks for a choice when the new model answers %j', async capabilities => {
      mediaApi.usableModels.mockResolvedValue({ configured: 'photo.safetensors', models: ['photo.safetensors', 'flux'], seamless: ['flux'] });
      mediaApi.capabilities.mockImplementation(async (_id: string, _kind: string, model?: string) => ({ model: 'x', capabilities: model === 'flux' ? capabilities : { seamless: false } }));
      render(<MediaGenerateForm discussionId="d-1" connections={[local]} t={t} />);
      fireEvent.change(screen.getByPlaceholderText('disc.media.promptPlaceholder'), { target: { value: 'a wall' } });
      fireEvent.click(await screen.findByRole('button', { name: 'disc.media.seamlessSwitch:flux' }));
      expect(await screen.findByText('disc.media.seamlessUncheck')).toBeInTheDocument();
      expect(screen.getByTestId('media-generate-seamless')).toBeChecked();
      expect(screen.getByRole('button', { name: 'disc.media.generate' })).toBeDisabled();
      fireEvent.click(screen.getByTestId('media-generate-seamless'));
      expect(screen.getByRole('button', { name: 'disc.media.generate' })).toBeEnabled();
    });

    it('sends it once the model is known to make it', async () => {
      mediaApi.usableModels.mockResolvedValue({ configured: 'photo.safetensors', models: ['photo.safetensors', 'flux'], seamless: ['flux'] });
      mediaApi.capabilities.mockImplementation(async (_id: string, _kind: string, model?: string) => ({ model: 'x', capabilities: { seamless: model === 'flux' } }));
      render(<MediaGenerateForm discussionId="d-1" connections={[local]} t={t} />);
      fireEvent.change(screen.getByPlaceholderText('disc.media.promptPlaceholder'), { target: { value: 'a wall' } });
      fireEvent.click(await screen.findByRole('button', { name: 'disc.media.seamlessSwitch:flux' }));
      await waitFor(() => expect(screen.getByRole('button', { name: 'disc.media.generate' })).toBeEnabled());
      fireEvent.click(screen.getByRole('button', { name: 'disc.media.generate' }));
      await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledWith(expect.objectContaining({ model: 'flux', seamless: true })));
    });

    it('keeps the option in sight with a reason when no local model can', async () => {
      mediaApi.capabilities.mockResolvedValue({ model: 'x', capabilities: null });
      render(<MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />);
      expect(await screen.findByText('disc.media.seamlessNowhere')).toBeInTheDocument();
      fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
      await waitFor(() => expect(screen.queryByText('disc.media.seamlessNowhere')).toBeNull());
    });

    it('drops a removed model even when someone enters the form before the list arrives', async () => {
      let answer: () => void = () => {};
      mediaApi.usableModels.mockReturnValue(new Promise(resolve => { answer = () => resolve({ configured: 'slot', models: ['slot'], seamless: [] }); }));
      render(<MediaGenerateForm discussionId="d-1" connections={[connection({ image_model: 'slot' })]} lastGeneration={last} t={t} />);
      fireEvent.focus(screen.getByPlaceholderText('disc.media.promptPlaceholder'));
      await act(async () => answer());
      await waitFor(() => expect(mediaApi.capabilities).toHaveBeenLastCalledWith('conn-1', 'image', undefined));
    });
  });

  it('sends the text to avoid only where it works, and only when written', async () => {
    mediaApi.capabilities.mockResolvedValue({
      model: 'm',
      capabilities: { durations_secs: [], resolutions: [], aspect_ratios: ['1:1'], generate_audio: null, negative_prompt: true, seamless: true },
    });
    mediaApi.generate.mockResolvedValue({ job_id: 'j', model: 'm' });
    render(
      <MediaGenerateForm
        discussionId="d-1" connections={[{ ...connection(), video_model: null }]} t={t}
        retry={{ slotKey: 'conn-1:image', prompt: 'a tile', modality: 'image' }}
      />,
    );
    const field = await screen.findByTestId('media-generate-negative');
    const submit = screen.getByRole('button', { name: /disc\.media\.generate/ });
    fireEvent.click(submit);
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0]?.[0]).not.toHaveProperty('negative_prompt');
    expect(mediaApi.generate.mock.calls[0]?.[0]).not.toHaveProperty('seamless');
    fireEvent.click(screen.getByTestId('media-generate-seamless'));
    fireEvent.change(screen.getByPlaceholderText('disc.media.promptPlaceholder'), { target: { value: 'a tile' } });
    fireEvent.change(field, { target: { value: ' seams ' } });
    fireEvent.click(submit);
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(2));
    expect(mediaApi.generate.mock.calls[1]?.[0]).toMatchObject({ negative_prompt: 'seams', seamless: true });
  });

  describe('seed', () => {
    const show = (seed: boolean, requested?: { seed: number }) => {
      mediaApi.capabilities.mockResolvedValue({
        model: 'm',
        capabilities: { durations_secs: [], resolutions: [], aspect_ratios: ['1:1'], generate_audio: null, seed },
      });
      mediaApi.generate.mockResolvedValue({ job_id: 'j', model: 'm' });
      render(
        <MediaGenerateForm
          discussionId="d-1" connections={[{ ...connection(), video_model: null }]} t={t}
          retry={{ slotKey: 'conn-1:image', prompt: 'a tile', modality: 'image', ...(requested ? { requested } : {}) }}
        />,
      );
      return screen.getByRole('button', { name: /disc\.media\.generate/ });
    };

    it('sends what is typed, zero included, and nothing when left empty', async () => {
      const submit = show(true);
      const field = await screen.findByTestId('media-generate-seed');
      fireEvent.click(submit);
      await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
      expect(mediaApi.generate.mock.calls[0]?.[0]).not.toHaveProperty('seed');
      fireEvent.change(screen.getByPlaceholderText('disc.media.promptPlaceholder'), { target: { value: 'a tile' } });
      fireEvent.change(field, { target: { value: '0' } });
      fireEvent.click(submit);
      await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(2));
      expect(mediaApi.generate.mock.calls[1]?.[0]).toMatchObject({ seed: 0 });
    });

    it.each(['-1', '1.5', 'fox', String(2 ** 48)])('refuses %s before sending', async typed => {
      const submit = show(true);
      fireEvent.change(await screen.findByTestId('media-generate-seed'), { target: { value: typed } });
      expect(screen.getByRole('alert')).toHaveTextContent('disc.media.seedInvalid');
      expect(submit).toBeDisabled();
    });

    it('is offered only by a model that takes one', async () => {
      const submit = show(false);
      await waitFor(() => expect(submit).toBeEnabled());
      expect(screen.queryByTestId('media-generate-seed')).not.toBeInTheDocument();
    });

    it('is kept by a retry, for the server to refuse', async () => {
      show(false, { seed: 42 });
      expect(await screen.findByTestId('media-generate-seed')).toHaveValue('42');
    });
  });

  it('requires a new choice if the same connection now uses a different model', () => {
    render(
      <MediaGenerateForm
        discussionId="d-1" connections={[connection()]} t={t}
        retry={{ slotKey: 'conn-1:image', prompt: 'origami', modality: 'image', model: 'retired' }}
      />,
    );
    expect(screen.getByRole('button', { name: /disc\.media\.generate/ })).toBeDisabled();
    expect(screen.getByTestId('media-slot-conn-1:image')).toHaveAttribute('aria-checked', 'false');
    expect(mediaApi.generate).not.toHaveBeenCalled();
  });

  it('does not launch on mount or submit twice from synchronous clicks', async () => {
    let resolveGeneration!: (value: { job_id: string; status: string; model: string; discussion_id: string; message_id: string }) => void;
    mediaApi.generate.mockReturnValue(new Promise(resolve => { resolveGeneration = resolve; }));
    render(<MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />);

    expect(mediaApi.generate).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'a lighthouse' } });
    const submit = screen.getByRole('button', { name: /disc\.media\.generate/ });
    act(() => {
      submit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      submit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(mediaApi.generate).toHaveBeenCalledTimes(1);

    resolveGeneration({
      job_id: 'job-1', status: 'pending', model: 'image-model', discussion_id: 'd-1', message_id: 'msg-1',
    });
    await waitFor(() => expect(screen.getByText('disc.media.launched:image-model')).toBeInTheDocument());
  });

  it('keeps the prompt and the provider limit on a coded refusal without resubmitting', async () => {
    const raw = 'The model accepts at most one reference image.';
    mediaApi.generate.mockRejectedValueOnce(new ApiRequestError(raw, 'media_references', { error: raw }));
    render(<MediaGenerateForm connections={[connection({ video_model: null })]} t={t} discussionId="d-1" />);
    const prompt = screen.getByRole('textbox');
    fireEvent.change(prompt, { target: { value: 'A lighthouse' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('refusal.mediaReferences');
    expect(alert).toHaveTextContent(raw);
    expect(prompt).toHaveValue('A lighthouse');
    expect(mediaApi.generate).toHaveBeenCalledTimes(1);
  });

  it('creates at most one room for synchronous Generate clicks', async () => {
    let resolveCreation!: (discussionId: string) => void;
    const createDiscussion = vi.fn().mockReturnValue(new Promise<string>(resolve => {
      resolveCreation = resolve;
    }));
    render(<MediaGenerateForm connections={[connection({ video_model: null })]} t={t} onCreateDiscussion={createDiscussion} />);

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'a lighthouse' } });
    const submit = screen.getByRole('button', { name: /disc\.media\.generate/ });
    act(() => {
      submit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      submit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(createDiscussion).toHaveBeenCalledTimes(1);
    expect(mediaApi.generate).not.toHaveBeenCalled();

    await act(async () => { resolveCreation('d-new'); });
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate).toHaveBeenCalledWith(expect.objectContaining({ discussion_id: 'd-new' }));
  });

  it('creates a no-agent room only on Generate and reuses it after a generation error', async () => {
    const createDiscussion = vi.fn().mockResolvedValue('d-new');
    mediaApi.generate
      .mockRejectedValueOnce(new Error('generation response lost'))
      .mockResolvedValueOnce({
        job_id: 'job-2', status: 'pending', model: 'image-model', discussion_id: 'd-new', message_id: 'msg-2',
      });
    render(<MediaGenerateForm connections={[connection({ video_model: null })]} t={t} onCreateDiscussion={createDiscussion} />);

    expect(createDiscussion).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'a lighthouse' } });
    const submit = screen.getByRole('button', { name: /disc\.media\.generate/ });
    await act(async () => { fireEvent.click(submit); });

    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(createDiscussion).toHaveBeenCalledTimes(1);
    expect(mediaApi.generate).toHaveBeenLastCalledWith(expect.objectContaining({ discussion_id: 'd-new' }));
    expect(await screen.findByText('generation response lost')).toBeInTheDocument();

    await act(async () => { fireEvent.click(submit); });
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(2));
    expect(createDiscussion).toHaveBeenCalledTimes(1);
    expect(mediaApi.generate.mock.calls[1][0].idempotency_key)
      .toBe(mediaApi.generate.mock.calls[0][0].idempotency_key);
  });

  it('uses a new request identity when the configured model changes after an error', async () => {
    mediaApi.generate.mockRejectedValueOnce(new Error('configured model changed'));
    const { rerender } = render(<MediaGenerateForm discussionId="d-1" connections={[connection({ video_model: null, image_model: 'model-a' })]} t={t} />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'a lighthouse' } });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ })); });
    expect(await screen.findByText('configured model changed')).toBeInTheDocument();
    rerender(<MediaGenerateForm discussionId="d-1" connections={[connection({ video_model: null, image_model: 'model-b' })]} t={t} />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ })); });
    expect(mediaApi.generate).toHaveBeenCalledTimes(2);
    const [first, second] = mediaApi.generate.mock.calls.map(call => call[0]);
    expect(first.expected_model).toBe('model-a');
    expect(second.expected_model).toBe('model-b');
    expect(second.idempotency_key).not.toBe(first.idempotency_key);
  });

  it('does not send a billable request when room creation fails', async () => {
    const createDiscussion = vi.fn()
      .mockRejectedValueOnce(new Error('room creation failed'))
      .mockResolvedValueOnce('d-retry');
    render(<MediaGenerateForm connections={[connection({ video_model: null })]} t={t} onCreateDiscussion={createDiscussion} />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'a lighthouse' } });
    const submit = screen.getByRole('button', { name: /disc\.media\.generate/ });

    await act(async () => { fireEvent.click(submit); });
    expect(await screen.findByText('room creation failed')).toBeInTheDocument();
    expect(mediaApi.generate).not.toHaveBeenCalled();

    await act(async () => { fireEvent.click(submit); });
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(createDiscussion).toHaveBeenCalledTimes(2);
  });

  it('shows the price of the click, and says so when there is none', async () => {
    const { unmount } = render(
      <MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />,
    );
    expect(await screen.findByText('disc.media.estimate.other:3,0.0709')).toBeInTheDocument();
    unmount();

    // A model billed nothing yet must read as unknown, not as free.
    mediaApi.estimate.mockResolvedValue({ model: 'x', estimated_usd: null, samples: 0 });
    render(<MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />);
    expect(await screen.findByText('disc.media.estimateUnknown')).toBeInTheDocument();
  });

  it('offers one entry per configured model, with no modality question', async () => {
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[
          connection({ id: 'img-only', display_name: 'Images only', video_model: null }),
          connection({ id: 'vid-only', display_name: 'Videos only', image_model: null }),
        ]}
        t={t}
      />,
    );

    // One card per configured slot; the modality is a property of the choice,
    // never a separate question.
    expect(screen.getByTestId('media-slot-img-only:image')).toBeInTheDocument();
    expect(screen.getByTestId('media-slot-vid-only:video')).toBeInTheDocument();
    expect(screen.queryByTestId('media-slot-img-only:video')).toBeNull();
    expect(screen.queryByTestId('media-slot-vid-only:image')).toBeNull();
    // The first slot is preselected, so a prompt is enough to launch.
    expect(screen.getByTestId('media-slot-img-only:image')).toHaveAttribute(
      'aria-checked',
      'true',
    );

    // Duration only exists for a clip, and the image slot is the active one.
    expect(screen.queryByText('disc.media.duration')).toBeNull();
    fireEvent.click(screen.getByTestId('media-slot-vid-only:video'));
    await waitFor(() => expect(screen.getByText('disc.media.duration')).toBeInTheDocument());
  });

  it('keeps a viewer-selected image attached and blocks billing until capabilities arrive', async () => {
    let resolveCapabilities!: (value: { model: string; capabilities: { max_input_references: number } }) => void;
    mediaApi.capabilities.mockReturnValue(new Promise(resolve => { resolveCapabilities = resolve; }));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[{ id: 'asset-1', filename: 'source.png' } as never]}
        initialSlotKey="conn-1:image"
        initialReference={{ assetId: 'asset-1', mode: 'reference' }}
        t={t}
      />,
    );

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'turn this into art' } });
    expect(screen.getByTestId('media-reference-pending')).toHaveTextContent('source.png');
    expect(screen.getByRole('button', { name: /disc\.media\.generate/ })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    expect(mediaApi.generate).not.toHaveBeenCalled();
    resolveCapabilities({ model: 'image-model', capabilities: { max_input_references: 1 } });
    expect(await screen.findByTestId('media-reference-picker')).toHaveTextContent('source.png');
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledWith(expect.objectContaining({
      reference_asset_ids: ['asset-1'], reference_mode: 'reference',
    })));
  });

  it.each([
    ['fails', () => mediaApi.capabilities.mockRejectedValue(new Error('catalogue unavailable'))],
    ['rejects the source', () => mediaApi.capabilities.mockResolvedValue({ model: 'image-model', capabilities: { max_input_references: 0 } })],
  ])('does not bill when the selected model %s', async (_case, arrange) => {
    arrange();
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[{ id: 'asset-1', filename: 'source.png' } as never]}
        initialSlotKey="conn-1:image"
        initialReference={{ assetId: 'asset-1', mode: 'reference' }}
        t={t}
      />,
    );

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'turn this into art' } });
    expect(await screen.findByTestId('media-reference-pending')).toHaveTextContent('source.png');
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    expect(mediaApi.generate).not.toHaveBeenCalled();
  });

  it('shows each aspect ratio as a shape, not just as arithmetic', async () => {
    render(
      <MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />,
    );
    // A proportional box per ratio: `4:3` is unreadable to most people until
    // they see it.
    for (const ratio of ['16:9', '4:3', '1:1', '9:16']) {
      const choice = ratioOption(ratio);
      expect(choice?.querySelector('.media-generate-ratio-shape')).toHaveAttribute(
        'data-ratio',
        ratio,
      );
    }
    expect(ratioOption('16:9')).toHaveAttribute('aria-selected', 'true');
    // Let the asynchronous estimate settle inside the test so React does not
    // report a state update after the assertion phase has already ended.
    expect(await screen.findByText('disc.media.estimate.other:3,0.0709')).toBeInTheDocument();
  });

  it('offers the soundtrack as a visible, checked-by-default choice', async () => {
    render(
      <MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />,
    );

    // Sound is a video question only; an image slot must not ask it.
    expect(screen.queryByTestId('media-generate-audio')).toBeNull();
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    const audio = await screen.findByTestId('media-generate-audio');
    // Checked by default: the box makes the current provider behaviour
    // visible, it does not change it.
    expect(audio).toBeChecked();

    fireEvent.click(audio);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un plan muet' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));

    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0][0]).toMatchObject({ generate_audio: false });
  });

  it('never asks for a soundtrack on an image', async () => {
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection({ video_model: null })]}
        t={t}
      />,
    );
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un chat en origami' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));

    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    // A picture has no soundtrack: sending the field would be noise the
    // backend has to ignore.
    expect(mediaApi.generate.mock.calls[0][0]).not.toHaveProperty('generate_audio');
  });

  it('offers what the provider accepts, not a hard-coded list', async () => {
    // Measured on `bytedance/seedance-2.0-mini`: it refuses 3 s and 1080p,
    // and accepts seven ratios. The form used to offer the first two and hide
    // three of the seven — a billable click that could only fail.
    mediaApi.capabilities.mockResolvedValue({
      model: 'bytedance/seedance-2.0-mini',
      capabilities: {
        model: 'bytedance/seedance-2.0-mini',
        modality: 'video',
        durations_secs: [4, 5, 6, 7, 8],
        resolutions: ['480p', '720p'],
        aspect_ratios: ['1:1', '3:4', '9:16', '4:3', '16:9', '21:9', '9:21'],
        frame_positions: ['first_frame', 'last_frame'],
        max_input_references: null,
        generate_audio: true,
      },
    });
    render(<MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />);
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));

    await waitFor(() => expect(ratioOption('21:9')).toBeInTheDocument());
    const durations = screen.getByLabelText('disc.media.duration') as HTMLSelectElement;
    expect([...durations.options].map(option => option.value)).toEqual(['4', '5', '6', '7', '8']);
    const resolutions = screen.getByLabelText('disc.media.resolution') as HTMLSelectElement;
    expect([...resolutions.options].map(option => option.value)).toEqual(['480p', '720p']);
    expect(screen.queryByTestId('media-ratio-2:3')).toBeNull();
  });

  it('never submits a choice the newly selected model rejects', async () => {
    // 5 s and 480p are the form's own defaults. A model that accepts neither
    // must not receive them just because nobody touched the controls.
    mediaApi.capabilities.mockResolvedValue({
      model: 'strict/model',
      capabilities: {
        model: 'strict/model',
        modality: 'video',
        durations_secs: [10, 12],
        resolutions: ['1080p'],
        aspect_ratios: ['9:16'],
        frame_positions: [],
        max_input_references: null,
        generate_audio: false,
      },
    });
    render(<MediaGenerateForm discussionId="d-1" connections={[connection()]} t={t} />);
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(ratioOption('9:16')).toBeInTheDocument());

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un plan strict' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0][0]).toMatchObject({
      duration_secs: 10,
      resolution: '1080p',
      aspect_ratio: '9:16',
    });
    // This model names no soundtrack switch, so the box is not shown — and
    // nothing is asserted about audio it never offered.
    expect(screen.queryByTestId('media-generate-audio')).toBeNull();
  });

  const videoCapabilities = (frames: string[]) => ({
    model: 'bytedance/seedance-2.0-mini',
    capabilities: {
      model: 'bytedance/seedance-2.0-mini',
      modality: 'video',
      durations_secs: [4, 5],
      resolutions: ['480p'],
      aspect_ratios: ['16:9'],
      frame_positions: frames,
      max_input_references: null,
      generate_audio: true,
    },
  });

  /** What an IMAGE model advertises: a ceiling on reference images, and no
   *  frames at all — a picture has no first or last one. */
  const imageCapabilities = (maxReferences: number | null) => ({
    model: 'google/gemini-3-pro-image',
    capabilities: {
      model: 'google/gemini-3-pro-image',
      modality: 'image',
      durations_secs: [],
      resolutions: ['1K'],
      aspect_ratios: ['1:1'],
      frame_positions: [],
      max_input_references: maxReferences,
      generate_audio: null,
    },
  });

  const image = (id: string, filename: string) => ({
    id,
    discussion_id: 'd-1',
    filename,
    mime_type: 'image/png',
    original_size: 2048,
    extracted_size: 0,
    disk_path: `/tmp/${id}.png`,
    message_id: null,
    ai_generation: null,
    created_at: '2026-09-01T10:00:00Z',
  });

  it('starts a clip from an image of this room, by id and never by path', async () => {
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame', 'last_frame']));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());

    pickPicture('asset-1');
    fireEvent.click(await screen.findByTestId('media-reference-mode-last_frame'));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un renard' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));

    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    const body = mediaApi.generate.mock.calls[0][0];
    expect(body).toMatchObject({ reference_asset_ids: ['asset-1'], reference_mode: 'last_frame' });
    // The browser sends an id. A path would tell it where the file lives and
    // let it point a generation outside this room.
    expect(JSON.stringify(body)).not.toContain('/tmp/');
  });

  it('refuses a starting picture the provider is too narrow to accept', async () => {
    // Measured on 02/09: an 8x8 source came back `400 InvalidParameter —
    // expected the width to be at least 300px`. The refusal is unbilled, but
    // it costs a launch that could only fail, so it is caught here instead.
    globalThis.createImageBitmap = vi.fn(async () => ({ width: 128, height: 128, close: vi.fn() })) as never;
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame', 'last_frame']));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'tiny.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());
    pickPicture('asset-1');

    expect(await screen.findByTestId('media-reference-too-narrow'))
      .toHaveTextContent('disc.media.referenceTooNarrow:128,300');
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un renard' } });
    const generate = screen.getByRole('button', { name: /disc\.media\.generate/ });
    expect(generate).toBeDisabled();
    fireEvent.click(generate);
    expect(mediaApi.generate).not.toHaveBeenCalled();
  });

  it('launches on a picture that cannot be measured rather than blocking it', async () => {
    // An unmeasurable picture is not a small one: refusing it would hide a
    // source the provider would have accepted.
    globalThis.createImageBitmap = vi.fn(async () => { throw new Error('no decoder'); }) as never;
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame']));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());
    pickPicture('asset-1');
    await screen.findByTestId('media-reference-mode-first_frame');
    expect(screen.queryByTestId('media-reference-too-narrow')).toBeNull();

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un renard' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
  });

  it('sends several reference images for an image, in the order they were picked', async () => {
    // Measured on the public catalogue: `google/gemini-3-pro-image` advertises
    // up to 14. Providers weigh references by position, so the order the
    // operator chose is the order that must leave.
    mediaApi.capabilities.mockResolvedValue(imageCapabilities(3));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png'), image('asset-2', 'renard.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:image'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());

    pickPicture('asset-2');
    pickPicture('asset-1');
    // A frame is a video notion: nothing about one may appear here.
    expect(screen.queryByTestId('media-reference-mode-first_frame')).toBeNull();

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'un renard origami' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));

    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0][0]).toMatchObject({
      reference_asset_ids: ['asset-2', 'asset-1'],
      reference_mode: 'reference',
    });
  });

  it.each(['image', 'video'] as const)('sends three ordered references for %s and lets the user reorder and remove them', async modality => {
    const envelope = imageCapabilities(3);
    mediaApi.capabilities.mockResolvedValue({ ...envelope, capabilities: { ...envelope.capabilities, modality } });
    render(<MediaGenerateForm discussionId="d-1" connections={[connection()]}
      images={[image('a', 'a.png'), image('b', 'b.png'), image('c', 'c.png')] as never} t={t} />);
    fireEvent.click(screen.getByTestId(`media-slot-conn-1:${modality}`));
    await screen.findByTestId('media-reference-picker');
    pickPicture('a'); pickPicture('b'); pickPicture('c');
    expect(screen.queryByTestId('media-reference-select')).toBeNull();
    fireEvent.click(screen.getAllByRole('button', { name: 'disc.media.moveReferenceUp' })[2]);
    fireEvent.click(screen.getByTestId('media-reference-drop-a'));
    pickPicture('a');
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'compose' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    await waitFor(() => expect(mediaApi.generate).toHaveBeenCalledTimes(1));
    expect(mediaApi.generate.mock.calls[0][0]).toMatchObject({ modality, reference_asset_ids: ['c', 'b', 'a'], reference_mode: 'reference' });
  });

  it('stops at the ceiling the model advertises, and says so', async () => {
    // `microsoft/mai-image-2.5-pro` and the krea models advertise exactly one.
    // A picker that simply stopped responding would read as broken.
    mediaApi.capabilities.mockResolvedValue(imageCapabilities(1));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png'), image('asset-2', 'renard.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:image'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());
    pickPicture('asset-1');

    expect(await screen.findByTestId('media-reference-limit'))
      .toHaveTextContent('disc.media.referenceLimitReached.one:1');
    // The list is gone with it: nothing more can be added.
    expect(screen.queryByTestId('media-reference-select')).toBeNull();
  });

  it('offers no reference at all when the image model advertises none', async () => {
    mediaApi.capabilities.mockResolvedValue(imageCapabilities(null));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:image'));
    await waitFor(() => expect(screen.getByTestId('media-generate-form')).toBeInTheDocument());
    expect(screen.queryByTestId('media-reference-picker')).toBeNull();
  });

  it('retains sources and blocks generation when a newly selected model takes fewer', async () => {
    // Changing models must never silently discard part of the request.
    mediaApi.capabilities.mockImplementation(async (connectionId: string) =>
      connectionId === 'conn-1' ? imageCapabilities(3) : imageCapabilities(1));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[
          connection({ video_model: null }),
          connection({ id: 'conn-2', display_name: 'Krea', video_model: null, image_model: 'krea/krea-2-large' }),
        ]}
        images={[image('asset-1', 'a.png'), image('asset-2', 'b.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:image'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());
    pickPicture('asset-1');
    pickPicture('asset-2');
    expect(await screen.findByTestId('media-reference-drop-asset-2')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('media-slot-conn-2:image'));

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'compose' } });
    await screen.findByText('disc.media.referenceLimitExceeded.one:1');
    expect(screen.getByTestId('media-reference-drop-asset-2')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /disc\.media\.generate/ })).toBeDisabled();
    fireEvent.click(screen.getByTestId('media-reference-drop-asset-2'));
    await waitFor(() => expect(screen.getByRole('button', { name: /disc\.media\.generate/ })).toBeEnabled());
    expect(screen.getByTestId('media-reference-drop-asset-1')).toBeInTheDocument();
  });

  it('narrows a long list of pictures instead of asking to scroll it', async () => {
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame']));
    const many = ['renard.png', 'origami.png', 'chat.png', 'ville.png', 'foret.png', 'mer.png']
      .map((filename, index) => image(`asset-${index}`, filename));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={many as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());

    const search = screen.getByTestId('media-reference-select');
    fireEvent.focus(search);
    fireEvent.change(search, { target: { value: 'ori' } });
    expect(visiblePictures()).toEqual(['asset-1']);

    // A search that matches nothing says so: an empty row reads as a broken
    // picker.
    fireEvent.change(search, { target: { value: 'zzz' } });
    expect(screen.getByText('disc.media.noSourceImageMatch')).toBeInTheDocument();
  });

  it('attaches a new picture and picks it without a second step', async () => {
    const attached = { ...image('asset-new', 'nouvelle.png'), mime_type: 'image/png' };
    uploadContextFile.mockResolvedValue({ file: attached });
    const onImageAttached = vi.fn();
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame']));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
        onImageAttached={onImageAttached}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());

    const input = screen.getByTestId('media-reference-attach').querySelector('input')!;
    const file = new File(['png'], 'nouvelle.png', { type: 'image/png' });
    fireEvent.change(input, { target: { files: [file] } });

    await waitFor(() => expect(uploadContextFile).toHaveBeenCalledWith('d-1', file));
    expect(onImageAttached).toHaveBeenCalledWith(attached);
    // Attaching one here IS asking to use it; finding it again in the list
    // would be the extra step this control removes.
    expect(await screen.findByTestId('media-reference-mode-first_frame')).toBeInTheDocument();
  });

  it('still offers to attach the first picture in a room that holds none', async () => {
    // Hiding the picker on an empty room made attaching the FIRST picture
    // impossible — which is exactly the state a fresh discussion is in.
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame']));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[] as never}
        t={t}
        onImageAttached={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    expect(await screen.findByTestId('media-reference-attach')).toBeInTheDocument();
  });

  it('offers no attachment on a surface that cannot show the new file', async () => {
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame']));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());
    expect(screen.queryByTestId('media-reference-attach')).toBeNull();
  });

  it('offers no source image when the model takes none', async () => {
    // Four of the 28 video models advertise no frame at all; offering the
    // picker there would promise a mode the provider refuses.
    mediaApi.capabilities.mockResolvedValue(videoCapabilities([]));
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-ratio-select')).toBeInTheDocument());
    expect(screen.queryByTestId('media-reference-picker')).toBeNull();
  });

  it('keeps a picked image visible and blocks launch when the newly selected model cannot take it', async () => {
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame', 'last_frame']));
    const { rerender } = render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection()]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
      />,
    );
    fireEvent.click(screen.getByTestId('media-slot-conn-1:video'));
    await waitFor(() => expect(screen.getByTestId('media-reference-picker')).toBeInTheDocument());
    pickPicture('asset-1');
    fireEvent.click(await screen.findByTestId('media-reference-mode-last_frame'));

    // The operator switches to a model that only takes a first frame: the
    // stored choice would be submitted as-is and refused after billing.
    mediaApi.capabilities.mockResolvedValue(videoCapabilities(['first_frame']));
    rerender(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection({ video_model: 'alibaba/wan-3.0' })]}
        images={[image('asset-1', 'origami.png')] as never}
        t={t}
      />,
    );
    // The source remains visible and blocks launch rather than being silently
    // downgraded to a text-only request when the new model rejects its mode.
    expect(await screen.findByTestId('media-reference-pending')).toHaveTextContent('origami.png');
    expect(screen.queryByTestId('media-reference-mode-last_frame')).toBeNull();
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'keep the source' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.media\.generate/ }));
    expect(mediaApi.generate).not.toHaveBeenCalled();
  });

  it('explains itself when no connection has a media model', () => {
    render(
      <MediaGenerateForm
        discussionId="d-1"
        connections={[connection({ image_model: null, video_model: null })]}
        t={t}
      />,
    );
    expect(screen.getByText('disc.media.noSlot')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /disc\.media\.generate/ })).toBeNull();
  });
});
