// ExternalApiSection — unified "External API" settings zone (KT-339).
//
// Pins the three behaviours the task's Definition of Done cares about:
//   1. one zone with a preset selector that pre-fills the endpoint;
//   2. several connections coexist, each with its own endpoint + tiers;
//   3. compatible services share the same generic form, including the
//      first-class OpenRouter preset and arbitrary OpenAI-compatible endpoints.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react';
import { acceptConfirm, dismissConfirm } from '../../../test/confirmDialog';
import { buildApiMock } from '../../../test/apiMock';
import type { ExternalApiConnectionView } from '../../../lib/api';

const { listMock, createMock, updateMock, revealMock, removeMock, testMock, testProgressMock } = vi.hoisted(() => ({
  listMock: vi.fn(),
  createMock: vi.fn(),
  updateMock: vi.fn(),
  revealMock: vi.fn(),
  removeMock: vi.fn(),
  testMock: vi.fn(),
  testProgressMock: vi.fn(),
}));

vi.mock('../../../lib/api', () =>
  buildApiMock({
    externalApi: {
      list: listMock as never,
      create: createMock as never,
      update: updateMock as never,
      reveal: revealMock as never,
      remove: removeMock as never,
      test: testMock as never,
      testProgress: testProgressMock as never,
    },
  }),
);

import { ExternalApiSection } from '../ExternalApiSection';
import { chooseCardMenuItem } from '../../../test/cardMenu';

// Echo translator: returns `key` (or `key:arg,arg` with args) so assertions
// stay locale-independent.
const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

function conn(over: Partial<ExternalApiConnectionView>): ExternalApiConnectionView {
  return {
    id: 'id',
    display_name: 'Name',
    mention_alias: 'alias',
    endpoint: null,
    credential_slug: 'conn-slug',
    origin_preset: 'other',
    economy_model: null,
    default_model: null,
    reasoning_model: null,
    created_at: '2026-08-28T00:00:00Z',
    updated_at: '2026-08-28T00:00:00Z',
    has_credential: false,
    ...over,
  };
}

function renderSection(onModelTiersChanged?: () => void) {
  const toast = vi.fn();
  render(
    <ExternalApiSection
      t={t}
      toast={toast}
      {...(onModelTiersChanged === undefined ? {} : { onModelTiersChanged })}
    />,
  );
  return { toast };
}

/** An option's name, whether or not a call verdict (✅ / ❌) marks it. */
const optionNamed = (model: string) => (name: string) => name.replace(/^(✅|❌) /, '') === model;

function chooseTier(testId: string, model: string) {
  const input = screen.getByTestId(testId);
  fireEvent.focus(input);
  fireEvent.change(input, { target: { value: model } });
  fireEvent.click(screen.getByRole('option', { name: optionNamed(model) }));
}

function expectTierOption(testId: string, model: string) {
  const input = screen.getByTestId(testId);
  fireEvent.focus(input);
  expect(screen.getByRole('option', { name: model })).toBeInTheDocument();
  fireEvent.keyDown(input, { key: 'Escape' });
}

beforeEach(() => {
  listMock.mockResolvedValue([]);
  createMock.mockResolvedValue(conn({}));
  updateMock.mockResolvedValue(conn({}));
  revealMock.mockResolvedValue('sk-stored-secret');
  removeMock.mockResolvedValue(null);
  testProgressMock.mockResolvedValue({ done: 0, total: 0 });
  testMock.mockResolvedValue({
    ok: true,
    status: 'success',
    models: ['model-a', 'model-b'],
    catalog: [
      { id: 'model-a', display_name: 'Model A', capabilities: ['chat'] },
      { id: 'model-b', display_name: 'Model B', capabilities: ['chat'] },
      { id: 'image-a', display_name: 'Image A', capabilities: ['image'] },
      { id: 'video-a', display_name: 'Video A', capabilities: ['video'] },
      { id: 'clef-flash', display_name: 'Clef Flash', capabilities: ['decision'] },
    ],
    hint: null,
  });
});

it('explains a connection list failure without showing database details', async () => {
  const { ApiRequestError } = await import('../../../lib/apiRequestError');
  listMock.mockRejectedValueOnce(new ApiRequestError('database unavailable', 'connection_list'));
  const { toast } = renderSection();
  await waitFor(() => expect(toast).toHaveBeenCalledWith('common.actionFailed:refusal.connectionList', 'error'));
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('ExternalApiSection', () => {
  it.each(['draft', 'saved'] as const)('shows a localized billing error for a %s connection and allows a new test', async mode => {
    listMock.mockResolvedValue(mode === 'saved'
      ? [conn({ id: 'mimo', endpoint: 'https://api.xiaomimimo.com', has_credential: true })]
      : []);
    testMock.mockResolvedValueOnce({
      ok: false,
      status: 'billing_error',
      models: [],
      catalog: [],
      hint: 'The provider requires payment (HTTP 402).',
    });
    renderSection();
    if (mode === 'draft') {
      fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
      fireEvent.click(screen.getByTestId('ext-api-preset-other'));
      fireEvent.change(screen.getByTestId('ext-api-endpoint'), { target: { value: 'https://api.xiaomimimo.com/v1' } });
      fireEvent.change(screen.getByTestId('ext-api-key'), { target: { value: 'sk-test-key' } });
    }
    const testId = mode === 'draft' ? 'ext-api-test' : 'ext-api-test-saved-mimo';
    const resultId = mode === 'draft' ? 'ext-api-test-result' : 'ext-api-saved-test-result-mimo';
    fireEvent.click(await screen.findByTestId(testId));
    await waitFor(() => expect(screen.getByTestId(resultId)).toHaveAttribute('data-status', 'billing_error'));
    expect(screen.getByTestId(resultId)).toHaveTextContent('config.extApi.billingError');
    expect(screen.getByTestId(resultId)).not.toHaveTextContent('config.extApi.noModels');
    expect(screen.getByTestId(resultId)).not.toHaveTextContent('The provider requires payment');
    if (mode === 'draft') {
      expect(screen.getByTestId('ext-api-tier-default')).toBeDisabled();
    } else {
      expect(screen.queryByTestId('ext-api-saved-models-mimo')).not.toBeInTheDocument();
    }
    fireEvent.click(screen.getByTestId(testId));
    await waitFor(() => expect(screen.getByTestId(resultId)).toHaveAttribute('data-status', 'success'));
    expect(screen.getByTestId(resultId)).not.toHaveTextContent('config.extApi.billingError');
    if (mode === 'draft') {
      expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled();
    } else {
      expect(screen.getByTestId('ext-api-saved-models-mimo')).toHaveTextContent('model-a');
    }
  });

  // KT-2031 — a keyless NVIDIA connection read as "No key", which the owner took
  // for "configured": the hosted endpoint refuses an anonymous call, so the card
  // says a key is required. A LiteLLM proxy may run keyless and keeps "No key".
  it('says a key is required on a keyless connection whose preset refuses anonymous calls', async () => {
    listMock.mockResolvedValue([
      conn({ id: 'external-api-nvidia', origin_preset: 'nvidia', endpoint: 'https://integrate.api.nvidia.com' }),
      conn({ id: 'nvidia-keyed', origin_preset: 'nvidia', endpoint: 'https://integrate.api.nvidia.com', has_credential: true }),
      conn({ id: 'external-api-litellm', origin_preset: 'lite_llm', endpoint: 'http://localhost:4000' }),
    ]);
    renderSection();

    const nvidia = await screen.findByTestId('ext-api-cred-external-api-nvidia');
    expect(nvidia).toHaveTextContent('config.extApi.keyRequired');
    expect(nvidia).toHaveAttribute('data-key-required', 'true');

    const keyed = screen.getByTestId('ext-api-cred-nvidia-keyed');
    expect(keyed).toHaveTextContent('config.extApi.keyConfigured');
    expect(keyed).toHaveAttribute('data-key-required', 'false');

    const litellm = screen.getByTestId('ext-api-cred-external-api-litellm');
    expect(litellm).toHaveTextContent('config.extApi.keyOptionalStatus');
    expect(litellm).toHaveAttribute('data-key-required', 'false');
  });

  it('keeps an absent saved text tier visible but unavailable after a successful test', async () => {
    listMock.mockResolvedValue([conn({ endpoint: 'https://saved.example.test', default_model: 'retired/model' })]);
    renderSection();
    await chooseCardMenuItem('ext-api-edit-id');
    fireEvent.click(screen.getByTestId('ext-api-test'));
    const input = screen.getByTestId('ext-api-tier-default');
    await waitFor(() => expect(input).not.toBeDisabled());
    expect(input).toHaveValue('retired/model');
    fireEvent.focus(input);
    const retired = screen.getByRole('option', { name: /retired\/model/ });
    expect(retired).toHaveAttribute('aria-disabled', 'true');
    expect(retired).toHaveTextContent('modelCatalog.unavailable');
    fireEvent.click(retired);
    fireEvent.keyDown(input, { key: 'Escape' });
    expect(input).toHaveValue('retired/model');
    fireEvent.click(screen.getByTestId('ext-api-save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledWith('id', expect.objectContaining({ default_model: 'retired/model' })));
  });

  it.each([
    { status: 'success', ok: true, expected: 'config.extApi.modelAbsent' },
    { status: 'auth_error', ok: false, expected: 'config.extApi.modelUnverified' },
  ])('keeps the saved identity and states its provenance when the probe returns $status without models', async ({ status, ok, expected }) => {
    listMock.mockResolvedValue([conn({ endpoint: 'https://saved.example.test', default_model: 'saved/模型' })]);
    testMock.mockResolvedValue({ ok, status, models: [], catalog: [], hint: null });
    renderSection();
    await chooseCardMenuItem('ext-api-edit-id');
    expect(screen.getByTestId('ext-api-tier-status-default')).toHaveTextContent('config.extApi.modelUnverified');
    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-test-result')).toHaveAttribute('data-status', status));
    expect(screen.getByTestId('ext-api-tier-default')).toHaveValue('saved/模型');
    expect(screen.getByTestId('ext-api-tier-default')).toBeDisabled();
    expect(screen.getByTestId('ext-api-tier-status-default')).toHaveTextContent(expected);
    fireEvent.click(screen.getByTestId('ext-api-save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledWith('id', expect.objectContaining({ default_model: 'saved/模型' })));
  });

  it('re-enables a reappearing text model and invalidates its provenance when switching the endpoint', async () => {
    listMock.mockResolvedValue([conn({ endpoint: 'https://saved.example.test', default_model: 'retired/model' })]);
    renderSection();
    await chooseCardMenuItem('ext-api-edit-id');
    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-status-default')).toHaveTextContent('config.extApi.modelAbsent'));
    testMock.mockResolvedValue({ ok: true, status: 'success', models: ['retired/model'], hint: null });
    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-status-default')).toHaveTextContent('config.extApi.testedCatalog'));
    const input = screen.getByTestId('ext-api-tier-default');
    fireEvent.focus(input);
    expect(screen.getByRole('option', { name: 'retired/model' })).not.toHaveAttribute('aria-disabled');
    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(input).toHaveValue('retired/model');
    fireEvent.change(screen.getByTestId('ext-api-endpoint'), { target: { value: 'https://different.example.test' } });
    expect(input).toBeDisabled();
    expect(input).toHaveValue('retired/model');
    expect(screen.getByTestId('ext-api-tier-status-default')).toHaveTextContent('config.extApi.modelUnverified');
    expect(screen.queryByText('config.extApi.testedCatalog')).not.toBeInTheDocument();
  });

  it('renders several connections at once, each with its own endpoint (DoD 2)', async () => {
    listMock.mockResolvedValue([
      conn({
        id: 'nvidia-1',
        display_name: 'NVIDIA',
        mention_alias: 'nvidia',
        origin_preset: 'nvidia',
        endpoint: 'https://integrate.api.nvidia.com',
        has_credential: true,
        economy_model: 'nvidia/nano',
        default_model: 'nvidia/super',
        reasoning_model: 'nvidia/ultra',
      }),
      conn({
        id: 'groq-1',
        display_name: 'Groq',
        mention_alias: 'groq',
        origin_preset: 'other',
        endpoint: 'https://api.groq.com/openai/v1',
      }),
    ]);

    renderSection();

    const cards = await screen.findAllByTestId('ext-api-connection');
    expect(cards).toHaveLength(2);
    const endpoints = cards.map(c => c.querySelector('.set-ext-api-conn-endpoint')?.textContent);
    expect(endpoints).toContain('https://integrate.api.nvidia.com');
    expect(endpoints).toContain('https://api.groq.com/openai/v1');

    const nvidiaCard = screen.getByRole('group', { name: 'NVIDIA' });
    expect(within(nvidiaCard).getByText('@nvidia')).toBeInTheDocument();
    expect(within(nvidiaCard).getByText('config.extApi.keyConfigured')).toBeInTheDocument();
    const tierGroup = within(nvidiaCard).getByRole('group', { name: 'disc.modelTier' });
    expect(within(tierGroup).getByText('nvidia/nano')).toBeInTheDocument();
    expect(within(tierGroup).getByText('nvidia/super')).toBeInTheDocument();
    expect(within(tierGroup).getByText('nvidia/ultra')).toBeInTheDocument();
    expect(within(nvidiaCard).getByText('https://integrate.api.nvidia.com').closest('.set-ext-api-conn-endpoint-row'))
      .toBeInTheDocument();
    const add = screen.getByRole('tab', { name: 'common.add' });
    expect(screen.getAllByRole('tab').at(-1)).toBe(add);
    fireEvent.click(screen.getByRole('tab', { name: 'Groq' }));
    expect(nvidiaCard).not.toBeVisible();
    expect(screen.getByRole('group', { name: 'Groq' })).toBeVisible();
    fireEvent.click(add);
    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'New provider' } });
    fireEvent.click(screen.getByRole('tab', { name: 'NVIDIA' }));
    expect(screen.getByTestId('ext-api-display-name')).not.toBeVisible();
    fireEvent.click(add);
    expect(screen.getByTestId('ext-api-display-name')).toHaveValue('New provider');
  });

  it('keeps an unsaved connection in its own draft until the user agrees to discard it', async () => {
    listMock.mockResolvedValue([conn({ id: 'existing', display_name: 'Existing' })]);
    renderSection();
    const add = await screen.findByRole('tab', { name: 'common.add' });
    fireEvent.click(add);
    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'New connection' } });
    fireEvent.click(screen.getByRole('tab', { name: 'Existing' }));
    await chooseCardMenuItem('ext-api-edit-existing');
    await dismissConfirm();
    fireEvent.click(add);
    expect(screen.getByTestId('ext-api-display-name')).toHaveValue('New connection');
    fireEvent.click(screen.getByRole('tab', { name: 'Existing' }));
    await chooseCardMenuItem('ext-api-edit-existing');
    await acceptConfirm();
    await waitFor(() => expect(screen.getByTestId('ext-api-display-name')).toHaveValue('Existing'));
  });

  it('pre-fills the endpoint from the chosen preset (DoD 1)', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));

    const endpoint = () => screen.getByTestId('ext-api-endpoint') as HTMLInputElement;
    // The default preset already seeds an endpoint on open.
    expect(endpoint().value).toBe('http://localhost:4000');

    fireEvent.click(screen.getByTestId('ext-api-preset-nvidia'));
    expect(endpoint().value).toBe('https://integrate.api.nvidia.com');

    fireEvent.click(screen.getByTestId('ext-api-preset-open_router'));
    expect(endpoint().value).toBe('https://openrouter.ai/api/v1');
    expect(screen.getByTestId('ext-api-display-name')).toHaveValue('OpenRouter');
    expect(screen.getByTestId('ext-api-mention-alias')).toHaveValue('openrouter');

    fireEvent.click(screen.getByTestId('ext-api-preset-lite_llm'));
    expect(endpoint().value).toBe('http://localhost:4000');

    // "Other" clears it so a brand-new service starts from a blank endpoint.
    fireEvent.click(screen.getByTestId('ext-api-preset-other'));
    expect(endpoint().value).toBe('');
  });

  it('serializes the LiteLLM preset with the backend wire value', async () => {
    const onModelTiersChanged = vi.fn();
    renderSection(onModelTiersChanged);
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'LiteLLM local' } });
    fireEvent.change(screen.getByTestId('ext-api-mention-alias'), { target: { value: 'litellm' } });
    fireEvent.click(screen.getByTestId('ext-api-save'));

    await waitFor(() => expect(createMock).toHaveBeenCalledTimes(1));
    expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      endpoint: 'http://localhost:4000',
      origin_preset: 'lite_llm',
    }));
    expect(onModelTiersChanged).toHaveBeenCalledTimes(1);
  });

  it('loads GLM 5.3 from OpenRouter, assigns it to standard/reasoning, and saves the preset', async () => {
    testMock.mockResolvedValue({
      ok: true,
      status: 'success',
      models: ['openai/gpt-4o', 'z-ai/glm-5.3'],
      hint: null,
    });
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-preset-open_router'));
    expect(screen.getByTestId('ext-api-save')).toBeDisabled();

    fireEvent.change(screen.getByTestId('ext-api-key'), { target: { value: 'sk-or-v1-openrouter-test' } });
    fireEvent.click(screen.getByTestId('ext-api-test'));

    await waitFor(() => expect(testMock).toHaveBeenCalledWith({
      endpoint: 'https://openrouter.ai/api/v1',
      api_key: 'sk-or-v1-openrouter-test',
      origin_preset: 'open_router',
    }));
    await waitFor(() => {
      expect(screen.getByTestId('ext-api-tier-default')).toHaveValue('z-ai/glm-5.3');
      expect(screen.getByTestId('ext-api-tier-reasoning')).toHaveValue('z-ai/glm-5.3');
    });

    fireEvent.click(screen.getByTestId('ext-api-save'));
    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      display_name: 'OpenRouter',
      mention_alias: 'openrouter',
      endpoint: 'https://openrouter.ai/api/v1',
      origin_preset: 'open_router',
      default_model: 'z-ai/glm-5.3',
      reasoning_model: 'z-ai/glm-5.3',
      api_key: 'sk-or-v1-openrouter-test',
    })));
  });

  it('explains and blocks an OpenRouter key pasted without its prefix', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-preset-open_router'));
    fireEvent.change(screen.getByTestId('ext-api-key'), {
      target: { value: 'a'.repeat(64) },
    });

    expect(screen.getByTestId('ext-api-openrouter-key-format'))
      .toHaveTextContent('config.extApi.openRouterKeyFormat');
    expect(screen.getByTestId('ext-api-save')).toBeDisabled();
  });

  it('restores the hosted NVIDIA endpoint for a legacy connection that stored none', async () => {
    listMock.mockResolvedValue([
      conn({
        id: 'external-api-nvidia',
        display_name: 'NVIDIA',
        mention_alias: 'nvidia',
        origin_preset: 'nvidia',
        endpoint: null,
      }),
    ]);
    renderSection();

    const card = await screen.findByRole('group', { name: 'NVIDIA' });
    expect(within(card).getByText('https://integrate.api.nvidia.com')).toBeInTheDocument();
    const testButton = within(card).getByTestId('ext-api-test-saved-external-api-nvidia');
    expect(testButton).not.toBeDisabled();
    expect(testButton.querySelector('.lucide-plug-zap')).not.toBeNull();
    fireEvent.click(testButton);
    await waitFor(() => expect(testMock).toHaveBeenCalledWith({
      endpoint: 'https://integrate.api.nvidia.com',
      api_key: null,
      connection_id: 'external-api-nvidia',
      origin_preset: 'nvidia',
    }));

    await chooseCardMenuItem('ext-api-edit-external-api-nvidia');
    expect(screen.getByTestId('ext-api-endpoint')).toHaveValue('https://integrate.api.nvidia.com');
  });

  it('adds a third compatible service from the UI via the generic Other preset (DoD 3)', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));

    // The same three presets and the same generic form — no per-service card.
    expect(screen.getByTestId('ext-api-preset-lite_llm')).toBeTruthy();
    expect(screen.getByTestId('ext-api-preset-nvidia')).toBeTruthy();
    fireEvent.click(screen.getByTestId('ext-api-preset-other'));

    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'Together' } });
    fireEvent.change(screen.getByTestId('ext-api-mention-alias'), { target: { value: 'together' } });
    // The user pastes the base URL documented by Together — which ends in `/v1`.
    // The UI forwards it verbatim; the backend normalizes the trailing `/v1`
    // away so the shared OpenAiCodec appends exactly one `/v1/chat/completions`
    // (proven backend-side in normalized_endpoint_yields_the_correct_final_chat_url).
    fireEvent.change(screen.getByTestId('ext-api-endpoint'), {
      target: { value: 'https://api.together.xyz/v1' },
    });
    fireEvent.change(screen.getByTestId('ext-api-key'), { target: { value: 'sk-together' } });
    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
    chooseTier('ext-api-tier-default', 'model-a');

    fireEvent.click(screen.getByTestId('ext-api-save'));

    await waitFor(() => expect(createMock).toHaveBeenCalledTimes(1));
    expect(createMock).toHaveBeenCalledWith({
      display_name: 'Together',
      mention_alias: 'together',
      endpoint: 'https://api.together.xyz/v1',
      origin_preset: 'other',
      economy_model: null,
      default_model: 'model-a',
      reasoning_model: null,
      // Media slots travel with every save, empty or not. `media_endpoint` is
      // an advanced override the form does not expose, so it is not sent.
      image_model: null,
      video_model: null,
      decision_model: null,
      // Kronn tools are on unless the operator turns them off (KT-1600).
      tools_enabled: true,
      api_key: 'sk-together',
    });
    // The list is reloaded after a successful create.
    expect(listMock).toHaveBeenCalledTimes(2);
  });

  it('blocks Save until a non-empty endpoint is provided (Other preset clears it)', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));

    // "Other" clears the endpoint: a connection with no endpoint is not
    // executable, so Save must stay disabled even with a name and alias.
    fireEvent.click(screen.getByTestId('ext-api-preset-other'));
    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'Groq' } });
    fireEvent.change(screen.getByTestId('ext-api-mention-alias'), { target: { value: 'groq' } });
    expect((screen.getByTestId('ext-api-endpoint') as HTMLInputElement).value).toBe('');
    expect((screen.getByTestId('ext-api-save') as HTMLButtonElement).disabled).toBe(true);

    // Typing an endpoint unlocks it.
    fireEvent.change(screen.getByTestId('ext-api-endpoint'), {
      target: { value: 'https://api.groq.com/openai/v1' },
    });
    expect((screen.getByTestId('ext-api-save') as HTMLButtonElement).disabled).toBe(false);
  });

  it('keeps the stored key when editing without retyping it', async () => {
    listMock.mockResolvedValue([
      conn({
        id: 'groq-1',
        display_name: 'Groq',
        mention_alias: 'groq',
        endpoint: 'https://api.groq.com/openai/v1',
        has_credential: true,
      }),
    ]);
    renderSection();

    await chooseCardMenuItem('ext-api-edit-groq-1');
    const keyInput = screen.getByTestId('ext-api-key') as HTMLInputElement;
    expect(keyInput).toHaveValue('••••••••');
    expect(keyInput.readOnly).toBe(true);
    expect(screen.getByTestId('ext-api-key-stored')).toHaveTextContent('config.extApi.keyStoredHint');

    const keyControls = keyInput.parentElement;
    expect(keyControls).not.toBeNull();
    fireEvent.click(within(keyControls as HTMLElement).getByLabelText('mcp.show'));
    await waitFor(() => expect(revealMock).toHaveBeenCalledTimes(1));
    expect(screen.getByTestId('ext-api-key')).toHaveValue('sk-stored-secret');

    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'Groq Prod' } });
    fireEvent.click(screen.getByTestId('ext-api-save'));

    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    // api_key null = "keep the stored credential" (the field was never touched).
    expect(updateMock).toHaveBeenCalledWith('groq-1', expect.objectContaining({
      display_name: 'Groq Prod',
      api_key: null,
    }));
  });

  it('replaces a stored key explicitly and can reveal the newly typed value', async () => {
    listMock.mockResolvedValue([conn({
      id: 'groq-1',
      display_name: 'Groq',
      mention_alias: 'groq',
      endpoint: 'https://api.groq.com/openai/v1',
      has_credential: true,
    })]);
    renderSection();

    await chooseCardMenuItem('ext-api-edit-groq-1');
    fireEvent.click(screen.getByText('mcp.custom.replaceValue'));
    const keyInput = screen.getByTestId('ext-api-key') as HTMLInputElement;
    expect(keyInput.readOnly).toBe(false);
    expect(screen.getByTestId('ext-api-save')).toBeDisabled();
    fireEvent.change(keyInput, { target: { value: 'sk-replacement' } });
    fireEvent.click(within(keyInput.parentElement as HTMLElement).getByLabelText('mcp.show'));
    expect((screen.getByTestId('ext-api-key') as HTMLInputElement).type).toBe('text');
    fireEvent.click(screen.getByTestId('ext-api-save'));

    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock).toHaveBeenCalledWith('groq-1', expect.objectContaining({
      api_key: 'sk-replacement',
    }));
  });

  it('loads tested models into every tier selector without saving the draft', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    expect(screen.getByTestId('ext-api-test-required')).toBeTruthy();
    expect((screen.getByTestId('ext-api-tier-default') as HTMLSelectElement).disabled).toBe(true);

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(testMock).toHaveBeenCalledWith({
      endpoint: 'http://localhost:4000',
      api_key: null,
      origin_preset: 'lite_llm',
      progress_id: expect.any(String),
    }));
    expect(createMock).not.toHaveBeenCalled();
    expect((screen.getByTestId('ext-api-tier-default') as HTMLSelectElement).disabled).toBe(false);
    for (const tier of ['economy', 'default', 'reasoning']) {
      expectTierOption(`ext-api-tier-${tier}`, 'model-a');
    }
  });

  it('keeps model selectors locked when a failed test still returns catalogue entries', async () => {
    testMock.mockResolvedValue({
      ok: false,
      status: 'http_error',
      models: ['model-a'],
      hint: 'Connection failed',
    });
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-test'));

    await screen.findByText('Connection failed');
    expect(screen.getByTestId('ext-api-tier-default')).toBeDisabled();
    expect(screen.getByText('config.extApi.modelsLocked')).toBeInTheDocument();
  });

  it('tests every unique NVIDIA tier model instead of the first catalogue entry', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-preset-nvidia'));
    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'NVIDIA' } });
    fireEvent.change(screen.getByTestId('ext-api-mention-alias'), { target: { value: 'nvidia' } });
    expect(screen.getByTestId('ext-api-save')).toBeDisabled();
    fireEvent.change(screen.getByTestId('ext-api-key'), { target: { value: 'nvapi-test' } });

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(testMock).toHaveBeenCalledWith({
      endpoint: 'https://integrate.api.nvidia.com',
      api_key: 'nvapi-test',
      origin_preset: 'nvidia',
    }));
    await waitFor(() => expect(screen.getByTestId('ext-api-test')).not.toBeDisabled());
    chooseTier('ext-api-tier-economy', 'model-a');
    chooseTier('ext-api-tier-default', 'model-b');
    chooseTier('ext-api-tier-reasoning', 'model-a');
    fireEvent.click(screen.getByTestId('ext-api-test'));

    await waitFor(() => expect(testMock).toHaveBeenLastCalledWith({
      endpoint: 'https://integrate.api.nvidia.com',
      api_key: 'nvapi-test',
      origin_preset: 'nvidia',
      models: ['model-a', 'model-b'],
    }));
  });

  it('tests a saved connection with its server-side credential and renders the returned models', async () => {
    listMock.mockResolvedValue([conn({
      id: 'groq-1',
      display_name: 'Groq',
      mention_alias: 'groq',
      endpoint: 'https://api.groq.com/openai',
      origin_preset: 'other',
      has_credential: true,
    })]);
    renderSection();

    fireEvent.click(await screen.findByTestId('ext-api-test-saved-groq-1'));
    await waitFor(() => expect(testMock).toHaveBeenCalledWith({
      endpoint: 'https://api.groq.com/openai',
      api_key: null,
      connection_id: 'groq-1',
      origin_preset: 'other',
    }));
    expect(await screen.findByTestId('ext-api-saved-test-result-groq-1')).toHaveAttribute('data-status', 'success');
    expect(screen.getByTestId('ext-api-saved-models-groq-1')).toHaveTextContent('model-a');
    expect(screen.getByTestId('ext-api-saved-models-groq-1')).toHaveTextContent('model-b');
  });

  it('shows a loading state while a saved connection test is in progress', async () => {
    listMock.mockResolvedValue([conn({ id: 'saved-1', endpoint: 'https://saved.example.test' })]);
    testMock.mockImplementationOnce(() => new Promise(() => undefined));
    renderSection();

    const button = await screen.findByTestId('ext-api-test-saved-saved-1');
    fireEvent.click(button);
    expect(button).toBeDisabled();
    expect(button.querySelector('.spin')).not.toBeNull();
  });

  it('renders a saved connection test error without stale models', async () => {
    listMock.mockResolvedValue([conn({ id: 'nvidia-1', endpoint: 'https://integrate.api.nvidia.com', origin_preset: 'nvidia' })]);
    testMock.mockResolvedValue({ ok: false, status: 'auth_error', models: [], hint: 'Credentials rejected' });
    renderSection();

    fireEvent.click(await screen.findByTestId('ext-api-test-saved-nvidia-1'));
    const result = await screen.findByTestId('ext-api-saved-test-result-nvidia-1');
    expect(result).toHaveAttribute('data-status', 'auth_error');
    expect(result).toHaveTextContent('Credentials rejected');
    expect(screen.queryByTestId('ext-api-saved-models-nvidia-1')).toBeNull();
  });

  it('invalidates tested models when endpoint, key, or preset changes', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
    expectTierOption('ext-api-tier-default', 'model-a');

    fireEvent.change(screen.getByTestId('ext-api-endpoint'), { target: { value: 'https://new.example.test' } });
    expect(screen.getByTestId('ext-api-test-required')).toBeTruthy();
    expect((screen.getByTestId('ext-api-tier-default') as HTMLSelectElement).disabled).toBe(true);

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
    expectTierOption('ext-api-tier-default', 'model-a');
    fireEvent.change(screen.getByTestId('ext-api-key'), { target: { value: 'new-key' } });
    expect(screen.getByTestId('ext-api-test-required')).toBeTruthy();

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
    expectTierOption('ext-api-tier-default', 'model-a');
    fireEvent.click(screen.getByTestId('ext-api-preset-nvidia'));
    expect(screen.getByTestId('ext-api-test-required')).toBeTruthy();
  });

  it('preserves previous tiers as locked values until the changed connection passes a new test', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.change(screen.getByTestId('ext-api-display-name'), { target: { value: 'Catalogue' } });
    fireEvent.change(screen.getByTestId('ext-api-mention-alias'), { target: { value: 'catalogue' } });
    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
    chooseTier('ext-api-tier-economy', 'model-a');
    chooseTier('ext-api-tier-default', 'model-b');
    chooseTier('ext-api-tier-reasoning', 'model-a');

    fireEvent.change(screen.getByTestId('ext-api-endpoint'), { target: { value: 'https://changed.example.test' } });
    expect(screen.getByTestId('ext-api-tier-economy')).toHaveValue('model-a');
    expect(screen.getByTestId('ext-api-tier-default')).toHaveValue('model-b');
    expect(screen.getByTestId('ext-api-tier-reasoning')).toHaveValue('model-a');
    expect(screen.getByTestId('ext-api-tier-default')).toBeDisabled();

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(testMock).toHaveBeenLastCalledWith({
      endpoint: 'https://changed.example.test',
      api_key: null,
      origin_preset: 'lite_llm',
      progress_id: expect.any(String),
    }));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
    fireEvent.click(screen.getByTestId('ext-api-save'));

    await waitFor(() => expect(createMock).toHaveBeenCalledTimes(1));
    expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      economy_model: 'model-a',
      default_model: 'model-b',
      reasoning_model: 'model-a',
    }));
  });

  it('immediately starts a replacement draft test after invalidation and ignores the old response', async () => {
    let resolveProbe!: (result: { ok: boolean; status: 'success'; models: string[]; hint: null }) => void;
    testMock.mockImplementationOnce(() => new Promise(resolve => { resolveProbe = resolve; }));
    testMock.mockResolvedValueOnce({ ok: true, status: 'success', models: ['new-model'], hint: null });
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-test'));
    fireEvent.change(screen.getByTestId('ext-api-endpoint'), { target: { value: 'https://changed.example.test' } });

    // The original request is still pending, but invalidation releases the
    // visual and imperative guards so testing the changed endpoint is possible.
    await waitFor(() => expect(screen.getByTestId('ext-api-test')).not.toBeDisabled());
    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(testMock).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
    for (const tier of ['economy', 'default', 'reasoning']) {
      expectTierOption(`ext-api-tier-${tier}`, 'new-model');
    }

    resolveProbe({ ok: true, status: 'success', models: ['stale-model'], hint: null });
    expect(screen.queryByRole('option', { name: 'stale-model' })).toBeNull();
    expect((screen.getByTestId('ext-api-tier-default') as HTMLSelectElement).disabled).toBe(false);
  });

  it('uses one synchronous guard for draft and saved test clicks', async () => {
    listMock.mockResolvedValue([
      conn({ id: 'saved-1', endpoint: 'https://saved.example.test' }),
      conn({ id: 'saved-2', endpoint: 'https://saved-two.example.test' }),
    ]);
    testMock.mockImplementationOnce(() => new Promise(() => undefined));
    renderSection();
    const first = await screen.findByTestId('ext-api-test-saved-saved-1');
    const second = screen.getByTestId('ext-api-test-saved-saved-2');
    fireEvent.click(first);
    fireEvent.click(first);
    fireEvent.click(second);
    expect(testMock).toHaveBeenCalledTimes(1);
  });

  it('ignores a saved result after editing that connection', async () => {
    let resolveProbe!: (result: { ok: boolean; status: 'success'; models: string[]; hint: null }) => void;
    listMock.mockResolvedValue([conn({ id: 'saved-1', endpoint: 'https://saved.example.test' })]);
    testMock.mockImplementationOnce(() => new Promise(resolve => { resolveProbe = resolve; }));
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-test-saved-saved-1'));
    await chooseCardMenuItem('ext-api-edit-saved-1');
    resolveProbe({ ok: true, status: 'success', models: ['stale-model'], hint: null });

    await waitFor(() => expect(screen.getByTestId('ext-api-form')).toBeTruthy());
    fireEvent.click(screen.getByTestId('ext-api-cancel'));
    expect(screen.queryByTestId('ext-api-saved-test-result-saved-1')).toBeNull();
  });

  it('uses the tested searchable catalogue for image and video models', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    await waitFor(() => expect(screen.getByTestId('ext-api-media-panel')).toBeTruthy());

    const video = screen.getByTestId('ext-api-media-video') as HTMLInputElement;
    const image = screen.getByTestId('ext-api-media-image') as HTMLInputElement;
    // Exactly like the text tiers: no unverified catalogue can be selected.
    expect(video.value).toBe('');
    expect(image.value).toBe('');
    expect(video).toBeDisabled();
    expect(image).toBeDisabled();

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(video).not.toBeDisabled());
    expectTierOption('ext-api-media-image', 'Image A');
    const videoPicker = screen.getByTestId('ext-api-media-video');
    fireEvent.focus(videoPicker);
    fireEvent.change(videoPicker, { target: { value: 'Video A' } });
    fireEvent.click(screen.getByRole('option', { name: 'Video A' }));

    expect((screen.getByTestId('ext-api-media-video') as HTMLInputElement).value).toBe('Video A');
    fireEvent.focus(screen.getByTestId('ext-api-media-image'));
    expect(screen.queryByRole('option', { name: 'model-a' })).toBeNull();
  });

  // KT-1366 — the Decision slot is picked like image and video: only models
  // the catalogue tags `decision`, and never a chat model.
  it('offers only decision models in the Decision slot', async () => {
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-test'));
    const decision = screen.getByTestId('ext-api-media-decision') as HTMLInputElement;
    await waitFor(() => expect(decision).not.toBeDisabled());
    fireEvent.focus(decision);
    fireEvent.change(decision, { target: { value: 'Clef' } });
    fireEvent.click(screen.getByRole('option', { name: 'Clef Flash' }));
    expect((screen.getByTestId('ext-api-media-decision') as HTMLInputElement).value).toBe('Clef Flash');
    fireEvent.focus(screen.getByTestId('ext-api-media-decision'));
    fireEvent.change(screen.getByTestId('ext-api-media-decision'), { target: { value: '' } });
    expect(screen.queryByRole('option', { name: 'model-a' })).toBeNull();
    expect(screen.queryByRole('option', { name: 'Image A' })).toBeNull();
  });

  it('keeps a saved but undetected media model visible as unavailable', async () => {
    listMock.mockResolvedValue([conn({
      id: 'saved-media',
      endpoint: 'https://openrouter.ai/api',
      origin_preset: 'open_router',
      has_credential: true,
      video_model: 'retired/video-model',
    })]);
    renderSection();
    await chooseCardMenuItem('ext-api-edit-saved-media');
    const video = screen.getByTestId('ext-api-media-video');
    expect(video).toHaveValue('retired/video-model');

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(video).not.toBeDisabled());
    fireEvent.focus(video);
    expect(screen.getByRole('option', { name: 'retired/video-model' })).toHaveAttribute('aria-disabled', 'true');
    expect(screen.getByRole('option', { name: 'Video A' })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: 'Image A' })).toBeNull();
  });

  it('shows every model behind a warning when the catalogue cannot prove media compatibility (NVIDIA unknown fallback)', async () => {
    testMock.mockResolvedValue({
      ok: true,
      status: 'success',
      models: ['meta/llama-3.1-70b-instruct', 'black-forest-labs/flux.1-dev'],
      catalog: [
        { id: 'meta/llama-3.1-70b-instruct', display_name: 'meta/llama-3.1-70b-instruct', capabilities: ['chat'] },
        { id: 'black-forest-labs/flux.1-dev', display_name: 'black-forest-labs/flux.1-dev', capabilities: ['chat'] },
      ],
      image_capability_known: false,
      video_capability_known: false,
      hint: null,
    });
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-preset-nvidia'));
    fireEvent.click(screen.getByTestId('ext-api-test'));

    const warning = await screen.findByTestId('ext-api-media-image-unknown');
    expect(warning).toHaveAttribute('role', 'status');
    expect(screen.queryByTestId('ext-api-media-image-unsupported')).toBeNull();

    // The full, unfiltered catalogue is offered — including a model NVIDIA
    // never tagged as image-capable, because nothing in its response could.
    const image = screen.getByTestId('ext-api-media-image');
    fireEvent.focus(image);
    expect(screen.getByRole('option', { name: 'black-forest-labs/flux.1-dev' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'meta/llama-3.1-70b-instruct' })).toBeInTheDocument();

    // Free-text entry: an id the catalogue never listed is still selectable.
    fireEvent.change(image, { target: { value: 'nvidia/unlisted-cosmos-model' } });
    fireEvent.keyDown(image, { key: 'Enter' });
    expect(screen.getByTestId('ext-api-media-image')).toHaveValue('nvidia/unlisted-cosmos-model');
  });

  it('keeps a saved model selected and not flagged unavailable when its connection cannot prove media compatibility', async () => {
    listMock.mockResolvedValue([conn({
      id: 'nvidia-saved',
      display_name: 'NVIDIA',
      mention_alias: 'nvidia',
      origin_preset: 'nvidia',
      endpoint: 'https://integrate.api.nvidia.com',
      has_credential: true,
      image_model: 'black-forest-labs/flux.1-dev',
    })]);
    testMock.mockResolvedValue({
      ok: true,
      status: 'success',
      models: ['meta/llama-3.1-70b-instruct', 'black-forest-labs/flux.1-dev'],
      catalog: [
        { id: 'meta/llama-3.1-70b-instruct', display_name: 'meta/llama-3.1-70b-instruct', capabilities: ['chat'] },
        { id: 'black-forest-labs/flux.1-dev', display_name: 'black-forest-labs/flux.1-dev', capabilities: ['chat'] },
      ],
      image_capability_known: false,
      video_capability_known: false,
      hint: null,
    });
    renderSection();
    await chooseCardMenuItem('ext-api-edit-nvidia-saved');
    // Retained across edit/reload before any new test runs.
    expect(screen.getByTestId('ext-api-media-image')).toHaveValue('black-forest-labs/flux.1-dev');

    fireEvent.click(screen.getByTestId('ext-api-test'));
    await waitFor(() => expect(screen.getByTestId('ext-api-media-image')).not.toBeDisabled());
    // Retained across refresh/test-connection too — never silently cleared.
    expect(screen.getByTestId('ext-api-media-image')).toHaveValue('black-forest-labs/flux.1-dev');
    fireEvent.focus(screen.getByTestId('ext-api-media-image'));
    expect(screen.getByRole('option', { name: 'black-forest-labs/flux.1-dev' }))
      .not.toHaveAttribute('aria-disabled', 'true');
  });

  it('shows the slot unavailable when the catalogue explicitly proves no compatible media models', async () => {
    testMock.mockResolvedValue({
      ok: true,
      status: 'success',
      models: ['model-a', 'model-b'],
      catalog: [
        { id: 'model-a', display_name: 'Model A', capabilities: ['chat'] },
        { id: 'model-b', display_name: 'Model B', capabilities: ['chat'] },
      ],
      image_capability_known: true,
      video_capability_known: true,
      hint: null,
    });
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-test'));

    expect(await screen.findByTestId('ext-api-media-image-unsupported'))
      .toHaveTextContent('config.extApi.mediaUnsupported.image');
    expect(await screen.findByTestId('ext-api-media-video-unsupported'))
      .toHaveTextContent('config.extApi.mediaUnsupported.video');
    expect(screen.queryByTestId('ext-api-media-image')).toBeNull();
    expect(screen.queryByTestId('ext-api-media-image-unknown')).toBeNull();
  });

  it('filters to declared image/video models when the catalogue proves capability explicitly (OpenRouter)', async () => {
    testMock.mockResolvedValue({
      ok: true,
      status: 'success',
      models: ['model-a'],
      catalog: [
        { id: 'model-a', display_name: 'Model A', capabilities: ['chat'] },
        { id: 'image-a', display_name: 'Image A', capabilities: ['image'] },
        { id: 'video-a', display_name: 'Video A', capabilities: ['video'] },
      ],
      image_capability_known: true,
      video_capability_known: true,
      hint: null,
    });
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    fireEvent.click(screen.getByTestId('ext-api-preset-open_router'));
    fireEvent.click(screen.getByTestId('ext-api-test'));

    await waitFor(() => expect(screen.getByTestId('ext-api-media-image')).not.toBeDisabled());
    expect(screen.queryByTestId('ext-api-media-image-unknown')).toBeNull();
    fireEvent.focus(screen.getByTestId('ext-api-media-image'));
    expect(screen.getByRole('option', { name: 'Image A' })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: 'Model A' })).toBeNull();
  });

  it('keeps the media block separate from the three text tiers', async () => {
    // Modalities are not quality levels: mixing them into the tier list would
    // suggest a text step could pick "tier Image".
    renderSection();
    fireEvent.click(await screen.findByTestId('ext-api-add-connection'));
    await waitFor(() => expect(screen.getByTestId('ext-api-media-panel')).toBeTruthy());

    const mediaPanel = screen.getByTestId('ext-api-media-panel');
    expect(mediaPanel.querySelector('[data-testid="ext-api-tier-economy"]')).toBeNull();
    expect(mediaPanel.querySelector('[data-testid="ext-api-tier-reasoning"]')).toBeNull();
    expect(mediaPanel.querySelector('[data-testid="ext-api-media-video"]')).toBeTruthy();
  });

  /// KT-589 — the media slot is part of what a connection is, so it reads on
  /// the card next to the three tiers instead of only inside the form.
  it('shows the configured media models on the connection card', async () => {
    listMock.mockResolvedValue([
      conn({
        id: 'c-media',
        display_name: 'NVIDIA',
        economy_model: 'model-a',
        image_model: 'flux-1-dev',
        video_model: 'wan-2-2',
      }),
    ]);
    renderSection();

    const image = await screen.findByTestId('ext-api-conn-media-image-c-media');
    expect(image).toHaveTextContent('flux-1-dev');
    expect(screen.getByTestId('ext-api-conn-media-video-c-media')).toHaveTextContent('wan-2-2');
    // Still labelled as a modality, never as a fourth quality tier.
    expect(image.getAttribute('data-tier')).toBe('image');
  });

  /// An absent row says there is no media model; an empty one would say
  /// nothing at all while still taking the space.
  it('draws no media row when nothing is configured, and only the one that is', async () => {
    listMock.mockResolvedValue([
      conn({ id: 'c-none', display_name: 'Text only', default_model: 'model-a' }),
      conn({ id: 'c-img', display_name: 'Images', image_model: 'flux-1-dev', video_model: '  ' }),
    ]);
    renderSection();

    await screen.findByTestId('ext-api-conn-media-image-c-img');
    expect(screen.queryByTestId('ext-api-conn-media-c-none')).toBeNull();
    // A blank string is not a configured model.
    expect(screen.queryByTestId('ext-api-conn-media-video-c-img')).toBeNull();
  });

  // ── KT-941 — "Test" verifies the models chosen for each tier ──────────
  describe('LiteLLM tier verification', () => {
    const verified = {
      ok: true,
      status: 'model_error',
      models: ['gemini-3.6-flash', 'vertex_ai/claude-sonnet-5', 'vertex_ai/claude-fable-5'],
      catalog: ['gemini-3.6-flash', 'vertex_ai/claude-sonnet-5', 'vertex_ai/claude-fable-5']
        .map(id => ({ id, display_name: id, capabilities: ['chat'] })),
      hint: 'The default model vertex_ai/claude-sonnet-5 does not answer.',
      tier_checks: [
        { tier: 'economy', model: 'gemini-3.6-flash', ok: true, status: 'ok', http_status: null },
        { tier: 'default', model: 'vertex_ai/claude-sonnet-5', ok: false, status: 'not_found', http_status: 404 },
        { tier: 'reasoning', model: 'vertex_ai/claude-fable-5', ok: false, status: 'access_denied', http_status: 401 },
      ],
    };
    const saved = conn({
      id: 'acme',
      display_name: 'Acme proxy',
      endpoint: 'http://litellm.example.test',
      origin_preset: 'lite_llm',
      has_credential: true,
      economy_model: 'gemini-3.6-flash',
      default_model: 'vertex_ai/claude-sonnet-5',
      reasoning_model: 'vertex_ai/claude-fable-5',
    });

    it('sends the model of each tier and shows, per tier, whether it answers', async () => {
      listMock.mockResolvedValue([saved]);
      testMock.mockResolvedValue(verified);
      renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');

      // First test: the catalogue only — the saved choices must not be called
      // against a connection that has not been validated yet.
      testMock.mockResolvedValueOnce({ ...verified, status: 'success', tier_checks: [], hint: null });
      fireEvent.click(screen.getByTestId('ext-api-test'));
      await waitFor(() => expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled());
      expect(testMock.mock.calls[0][0]).not.toHaveProperty('tier_models');

      // Second test: each tier's model is verified.
      fireEvent.click(screen.getByTestId('ext-api-test'));
      await waitFor(() => expect(testMock).toHaveBeenCalledTimes(2));
      expect(testMock).toHaveBeenLastCalledWith(expect.objectContaining({
        origin_preset: 'lite_llm',
        connection_id: 'acme',
        tier_models: [
          { tier: 'economy', model: 'gemini-3.6-flash' },
          { tier: 'default', model: 'vertex_ai/claude-sonnet-5' },
          { tier: 'reasoning', model: 'vertex_ai/claude-fable-5' },
        ],
      }));

      await waitFor(() => expect(screen.getByTestId('ext-api-tier-status-default')).toHaveAttribute('data-tier-check', 'not_found'));
      expect(screen.getByTestId('ext-api-tier-status-economy')).toHaveAttribute('data-tier-check', 'ok');
      expect(screen.getByTestId('ext-api-tier-status-economy')).toHaveTextContent('config.extApi.tierCheck.ok');
      expect(screen.getByTestId('ext-api-tier-status-default')).toHaveTextContent('config.extApi.tierCheck.not_found:404');
      expect(screen.getByTestId('ext-api-tier-status-reasoning')).toHaveTextContent('config.extApi.tierCheck.access_denied:401');
      expect(screen.getByTestId('ext-api-tier-status-default')).toHaveClass('set-ext-api-tier-check-failed');
      expect(screen.getByTestId('ext-api-tier-status-economy')).not.toHaveClass('set-ext-api-tier-check-failed');
      // The connection itself works: the pickers stay open so another model
      // can be chosen — a failed tier must not lock the operator out.
      expect(screen.getByTestId('ext-api-tier-default')).not.toBeDisabled();
    });

    it('drops a tier verdict as soon as that tier is given another model', async () => {
      listMock.mockResolvedValue([saved]);
      testMock.mockResolvedValue(verified);
      renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');
      fireEvent.click(screen.getByTestId('ext-api-test'));
      await waitFor(() => expect(screen.getByTestId('ext-api-tier-status-default')).toHaveAttribute('data-tier-check', 'not_found'));

      chooseTier('ext-api-tier-default', 'gemini-3.6-flash');
      // The verdict belonged to the previous model; the new one is unverified.
      expect(screen.getByTestId('ext-api-tier-status-default')).not.toHaveAttribute('data-tier-check');
      expect(screen.getByTestId('ext-api-tier-status-default')).toHaveTextContent('config.extApi.testedCatalog');
      expect(screen.getByTestId('ext-api-tier-status-reasoning')).toHaveAttribute('data-tier-check', 'access_denied');
    });

    it('shows the same per-tier verdicts on the saved connection card', async () => {
      listMock.mockResolvedValue([saved]);
      testMock.mockResolvedValue(verified);
      renderSection();

      fireEvent.click(await screen.findByTestId('ext-api-test-saved-acme'));
      await waitFor(() => expect(testMock).toHaveBeenCalledWith(expect.objectContaining({
        connection_id: 'acme',
        tier_models: [
          { tier: 'economy', model: 'gemini-3.6-flash' },
          { tier: 'default', model: 'vertex_ai/claude-sonnet-5' },
          { tier: 'reasoning', model: 'vertex_ai/claude-fable-5' },
        ],
      })));
      expect(await screen.findByTestId('ext-api-saved-tier-status-default-acme')).toHaveAttribute('data-tier-check', 'not_found');
      expect(screen.getByTestId('ext-api-saved-tier-status-economy-acme')).toHaveAttribute('data-tier-check', 'ok');
      expect(screen.getByTestId('ext-api-saved-tier-status-reasoning-acme')).toHaveTextContent('config.extApi.tierCheck.access_denied:401');
      expect(screen.getByTestId('ext-api-saved-test-result-acme')).toHaveAttribute('data-status', 'model_error');
    });

    it('keeps the earlier payload for every other preset', async () => {
      listMock.mockResolvedValue([conn({
        id: 'nv', endpoint: 'https://integrate.api.nvidia.com', origin_preset: 'nvidia',
        has_credential: true, default_model: 'nvidia/model',
      })]);
      renderSection();
      fireEvent.click(await screen.findByTestId('ext-api-test-saved-nv'));
      await waitFor(() => expect(testMock).toHaveBeenCalledWith({
        endpoint: 'https://integrate.api.nvidia.com',
        api_key: null,
        connection_id: 'nv',
        origin_preset: 'nvidia',
        models: ['nvidia/model'],
      }));
    });

    // ── KT-957 — a model the proxy refuses is marked, and kept only on confirmation ──
    it('marks in the tier list which models answered a call and which were refused', async () => {
      listMock.mockResolvedValue([saved]);
      testMock.mockResolvedValue(verified);
      renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');
      fireEvent.click(screen.getByTestId('ext-api-test'));
      await waitFor(() => expect(screen.getByTestId('ext-api-tier-status-default')).toHaveAttribute('data-tier-check', 'not_found'));

      const input = screen.getByTestId('ext-api-tier-default');
      fireEvent.focus(input);
      expect(screen.getByRole('option', { name: /✅ gemini-3\.6-flash/ })).toBeInTheDocument();
      expect(screen.getByRole('option', { name: /❌ vertex_ai\/claude-sonnet-5/ })).toBeInTheDocument();
      expect(screen.getByRole('option', { name: /❌ vertex_ai\/claude-fable-5/ })).toBeInTheDocument();
      fireEvent.keyDown(input, { key: 'Escape' });
    });

    it('marks every model the test called, not only the tier ones, and refuses to pick a refused one', async () => {
      listMock.mockResolvedValue([saved]);
      testMock.mockResolvedValue({
        ...verified,
        models: [...verified.models, 'vertex_ai/claude-opus-5', 'claude-sonnet-4-6'],
        catalog: [...verified.catalog,
          { id: 'vertex_ai/claude-opus-5', display_name: 'vertex_ai/claude-opus-5', capabilities: ['chat'] },
          { id: 'claude-sonnet-4-6', display_name: 'claude-sonnet-4-6', capabilities: ['chat'] }],
        model_checks: [
          { model: 'gemini-3.6-flash', ok: true, status: 'ok', http_status: null },
          { model: 'vertex_ai/claude-sonnet-5', ok: false, status: 'not_found', http_status: 404 },
          { model: 'vertex_ai/claude-fable-5', ok: false, status: 'access_denied', http_status: 401 },
          { model: 'vertex_ai/claude-opus-5', ok: false, status: 'not_found', http_status: 404 },
          { model: 'claude-sonnet-4-6', ok: true, status: 'ok', http_status: null },
        ],
      });
      renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');
      fireEvent.click(screen.getByTestId('ext-api-test'));

      await waitFor(() => expect(screen.getByTestId('ext-api-model-sweep')).toHaveAttribute('data-refused', '3'));
      expect(screen.getByTestId('ext-api-model-sweep')).toHaveTextContent('config.extApi.modelSweep:config.extApi.modelSweep.n0,config.extApi.modelSweep.n1,config.extApi.modelSweep.n2');
      const input = screen.getByTestId('ext-api-tier-economy');
      fireEvent.focus(input);
      // Never put on a tier, yet called by the test: marked and not selectable.
      expect(screen.getByRole('option', { name: /❌ vertex_ai\/claude-opus-5/ })).toHaveAttribute('aria-disabled', 'true');
      expect(screen.getByRole('option', { name: /✅ claude-sonnet-4-6/ })).not.toHaveAttribute('aria-disabled', 'true');
      fireEvent.keyDown(input, { key: 'Escape' });
    });

    it('shows how far the call to every model has got while the test runs', async () => {
      listMock.mockResolvedValue([saved]);
      let finish: (value: unknown) => void = () => {};
      testMock.mockReturnValue(new Promise(resolve => { finish = resolve; }));
      testProgressMock.mockResolvedValue({ done: 3, total: 96 });
      renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');
      fireEvent.click(screen.getByTestId('ext-api-test'));

      expect(screen.getByTestId('ext-api-testing-all-models')).toHaveTextContent('config.extApi.testingAllModels');
      await waitFor(
        () => expect(screen.getByTestId('ext-api-testing-all-models')).toHaveTextContent('config.extApi.testingProgress:3,96'),
        { timeout: 3000 },
      );
      const progressId = testMock.mock.calls[0][0].progress_id;
      expect(progressId).toEqual(expect.any(String));
      expect(testProgressMock).toHaveBeenCalledWith(progressId);

      finish(verified);
      await waitFor(() => expect(screen.queryByTestId('ext-api-testing-all-models')).toBeNull());
    });

    it('marks a refused media model in the image list and keeps it from being picked', async () => {
      listMock.mockResolvedValue([saved]);
      testMock.mockResolvedValue({
        ...verified,
        catalog: [...verified.catalog,
          { id: 'vertex_ai/imagen-ok', display_name: 'vertex_ai/imagen-ok', capabilities: ['image'] },
          { id: 'vertex_ai/imagen-refused', display_name: 'vertex_ai/imagen-refused', capabilities: ['image'] }],
        image_capability_known: true,
        model_checks: [
          { model: 'vertex_ai/imagen-ok', ok: true, status: 'ok', http_status: null },
          { model: 'vertex_ai/imagen-refused', ok: false, status: 'access_denied', http_status: 401 },
        ],
      });
      renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');
      fireEvent.click(screen.getByTestId('ext-api-test'));
      await waitFor(() => expect(screen.getByTestId('ext-api-media-image')).not.toBeDisabled());

      fireEvent.focus(screen.getByTestId('ext-api-media-image'));
      expect(screen.getByRole('option', { name: /✅ vertex_ai\/imagen-ok/ })).not.toHaveAttribute('aria-disabled', 'true');
      expect(screen.getByRole('option', { name: /❌ vertex_ai\/imagen-refused/ })).toHaveAttribute('aria-disabled', 'true');
    });

    it.each([
      [true, 2],
      [false, 1],
    ] as const)('asks before keeping a refused tier model (confirmed: %s)', async (confirmed, calls) => {
      const { ApiRequestError } = await import('../../../lib/apiRequestError');
      listMock.mockResolvedValue([saved]);
      updateMock.mockRejectedValueOnce(new ApiRequestError(
        'The proxy lists but refuses to serve vertex_ai/claude-sonnet-5 (default tier, HTTP 404)',
        'unreachable_model',
      ));
      const { toast } = renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');
      fireEvent.click(screen.getByTestId('ext-api-save'));

      // KT-1925 — asked in a ConfirmDialog rather than window.confirm.
      const dialog = await screen.findByRole('alertdialog');
      expect(dialog.textContent).toContain('config.extApi.unreachableConfirm');
      expect(dialog.textContent).toContain('vertex_ai/claude-sonnet-5');
      if (confirmed) await acceptConfirm();
      else await dismissConfirm();
      await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(calls));
      expect(updateMock.mock.calls[0][1]).not.toHaveProperty('confirm_unreachable_models');
      if (confirmed) {
        expect(updateMock.mock.calls[1][1]).toEqual(expect.objectContaining({ confirm_unreachable_models: true }));
        await waitFor(() => expect(toast).toHaveBeenCalledWith('config.saved', 'success'));
      } else {
        // Declined: nothing saved, the form stays open for another choice.
        expect(toast).not.toHaveBeenCalledWith('config.saved', 'success');
        expect(screen.getByTestId('ext-api-save')).toBeInTheDocument();
      }
      vi.unstubAllGlobals();
    });

    it('turns any other save failure into an error toast without asking', async () => {
      listMock.mockResolvedValue([saved]);
      updateMock.mockRejectedValueOnce(new Error('Alias already used'));
      const { toast } = renderSection();
      await chooseCardMenuItem('ext-api-edit-acme');
      fireEvent.click(screen.getByTestId('ext-api-save'));
      await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('common.actionFailed'), 'error'));
      expect(screen.queryByRole('alertdialog')).toBeNull();
    });
  });
});
