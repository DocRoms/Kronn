import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

const { setContextOverride } = vi.hoisted(() => ({ setContextOverride: vi.fn() }));

vi.mock('../../lib/api', () => buildApiMock({ ollama: { setContextOverride } }));

import { ApiRequestError } from '../../lib/apiRequestError';
import { ContextRaiseControl } from '../ContextRaiseControl';
import type { AgentErrorContext } from '../../lib/modelErrorEvent';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join('|')})` : key;

const context = (overrides: Partial<AgentErrorContext> = {}): AgentErrorContext => ({
  model: 'qwen3.8:27b-mlx',
  window_tokens: 12_272,
  model_limit: 1_048_576,
  origin: 'model_estimate',
  ...overrides,
});

function mount(ctx: AgentErrorContext) {
  return render(<ContextRaiseControl context={ctx} t={t} />);
}

beforeEach(() => {
  setContextOverride.mockReset();
  setContextOverride.mockImplementation(async (model: string, numCtx: number | null) => ({
    model,
    num_ctx: numCtx,
    warnings: [],
  }));
});

describe('ContextRaiseControl', () => {
  it('renders the current window between the two buttons', () => {
    mount(context());
    expect(screen.getByTestId('disc-context-raise')).toBeInTheDocument();
    expect(screen.getByText('disc.contextTokens(12272)')).toBeInTheDocument();
    const value = screen.getByText('disc.contextTokens(12272)');
    expect(value.previousElementSibling).toHaveAccessibleName('disc.lowerContext');
    expect(value.nextElementSibling).toHaveAccessibleName('disc.raiseContext');
  });

  it('keeps the current window when Ollama reports a lower maximum', async () => {
    setContextOverride.mockRejectedValueOnce(new ApiRequestError('too high', 'ollama_context_max', {
      error_params: { max: '16384' },
    }));
    mount(context());
    fireEvent.click(screen.getByRole('button', { name: 'disc.raiseContext' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('refusal.ollamaContextMax(16384)');
    expect(screen.getByText('disc.contextTokens(12272)')).toBeInTheDocument();
    expect(setContextOverride).toHaveBeenCalledTimes(1);
  });

  it('+ raises the override by ×2 for the card model', async () => {
    mount(context());
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'disc.raiseContext' }));
    });
    expect(setContextOverride).toHaveBeenCalledWith('qwen3.8:27b-mlx', 24_544);
    await waitFor(() => expect(screen.getByText('disc.contextTokens(24544)')).toBeInTheDocument());
  });

  it('− lowers the override by ÷2', async () => {
    mount(context());
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'disc.lowerContext' }));
    });
    expect(setContextOverride).toHaveBeenCalledWith('qwen3.8:27b-mlx', 6_136);
  });

  it('clamps + to the model limit and disables it there', async () => {
    mount(context({ window_tokens: 12_272, model_limit: 16_384 }));
    const raise = screen.getByRole('button', { name: 'disc.raiseContext' });
    await act(async () => {
      fireEvent.click(raise);
    });
    expect(setContextOverride).toHaveBeenCalledWith('qwen3.8:27b-mlx', 16_384);
    await waitFor(() => expect(screen.getByRole('button', { name: 'disc.raiseContext' })).toBeDisabled());
  });

  it('respects the override maximum when the model limit is unknown', async () => {
    mount(context({ window_tokens: 800_000, model_limit: null, origin: 'model_override' }));
    const raise = screen.getByRole('button', { name: 'disc.raiseContext' });
    fireEvent.click(raise);
    await waitFor(() => expect(raise).toBeDisabled());
    expect(setContextOverride).toHaveBeenCalledWith('qwen3.8:27b-mlx', 1_048_576);
  });

  it('clamps − to the backend floor and disables it there', () => {
    mount(context({ window_tokens: 2_048 }));
    expect(screen.getByRole('button', { name: 'disc.lowerContext' })).toBeDisabled();
  });

  it('shows the saved value together with backend warnings', async () => {
    setContextOverride.mockResolvedValue({
      model: 'qwen3.8:27b-mlx',
      num_ctx: 24_544,
      warnings: ['Above the model\'s advertised window'],
    });
    mount(context());
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'disc.raiseContext' }));
    });
    expect(screen.getByText('disc.contextTokens(24544)')).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent("Above the model's advertised window");
  });

  it('shows a save failure and keeps the previous value', async () => {
    setContextOverride.mockRejectedValue(new Error('save failed'));
    mount(context());
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'disc.raiseContext' }));
    });
    expect(screen.getByRole('alert')).toHaveTextContent('save failed');
    expect(screen.getByText('disc.contextTokens(12272)')).toBeInTheDocument();
  });

  it('ignores a second synchronous click while a step is in flight', async () => {
    let resolveSave!: (value: { model: string; num_ctx: number | null; warnings: string[] }) => void;
    setContextOverride.mockImplementation(() => new Promise(resolve => {
      resolveSave = resolve;
    }));
    mount(context());
    const raise = screen.getByRole('button', { name: 'disc.raiseContext' });
    fireEvent.click(raise);
    fireEvent.click(raise);
    expect(setContextOverride).toHaveBeenCalledTimes(1);
    await act(async () => {
      resolveSave({ model: 'qwen3.8:27b-mlx', num_ctx: 24_544, warnings: [] });
    });
  });
});
