import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { buildApiMock } from '../../test/apiMock';
import type { CatalogModelEntry, ModelCatalogView } from '../../types/generated';

const { list } = vi.hoisted(() => ({ list: vi.fn() }));
vi.mock('../../lib/api', () => buildApiMock({ modelCatalogApi: { list: list as never } }));
vi.mock('../../lib/I18nContext', () => ({ useT: () => ({ t: (key: string) => key }) }));
import { ModelCatalogPicker } from '../ModelCatalogPicker';

function view(runtime: string, label: string): ModelCatalogView {
  const model: CatalogModelEntry = {
    id: `${runtime}:model`, model_id: 'same-id', display_name: label, runtime_target_id: runtime,
    agent_type: 'Custom', provenance: 'live', availability: 'available', capabilities: ['chat'],
    reasoning_modes: ['minimal', 'xhigh'], default_reasoning_mode: 'minimal', tier_assignment: 'default',
    manual_origin: false, first_seen_at: '2026-09-09T00:00:00Z', last_checked_at: '2026-09-09T00:00:00Z',
    created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z',
  };
  return { runtime_target_id: runtime, agent_type: 'Custom', stale: false, live_refresh_ok: true, models: [model] };
}
beforeEach(() => { list.mockReset().mockResolvedValue({ targets: [view('http:one', 'One'), view('http:two', 'Two')] }); });
afterEach(cleanup);

describe('ModelCatalogPicker', () => {
  it('switches namespaces without reusing a same-ID alias from the previous connection', async () => {
    const change = vi.fn();
    const rendered = render(<ModelCatalogPicker agent="Custom" connectionId="one" value="same-id" onChange={change} />);
    await act(async () => {});
    expect(screen.getByRole('combobox', { name: 'wiz.model' })).toHaveValue('One');
    rendered.rerender(<ModelCatalogPicker agent="Custom" connectionId="two" value="same-id" onChange={change} />);
    expect(screen.getByRole('combobox', { name: 'wiz.model' })).toHaveValue('Two');
    expect(change).not.toHaveBeenCalled();
    expect(list).toHaveBeenCalledTimes(2); // One read when switching runtime, never on typing.
    await act(async () => {});
  });

  it('keeps an unadvertised saved reasoning mode visibly unavailable without rewriting it', async () => {
    const change = vi.fn();
    const modeChange = vi.fn();
    render(<ModelCatalogPicker agent="Custom" connectionId="one" value="same-id" onChange={change}
      reasoningEffort="operator-mode" onReasoningChange={modeChange} />);
    await act(async () => {});
    const effort = screen.getByRole('combobox', { name: 'wiz.reasoningEffort' });
    // The field keeps the value and a short marker; the explanation shows under it.
    expect(effort).toHaveValue('⚠ operator-mode');
    expect(effort).toHaveAccessibleDescription('modelCatalog.notInCatalogHint');
    expect(screen.getAllByText('modelCatalog.notInCatalogHint')).toHaveLength(1);
    fireEvent.focus(effort);
    expect(screen.getByRole('option', { name: /operator-mode/ })).toBeDisabled();
    expect(screen.getByRole('option', { name: 'xhigh' })).toBeEnabled();
    expect(modeChange).not.toHaveBeenCalled();
    expect(change).not.toHaveBeenCalled();
  });

  it('resolves an unset HTTP tier through its own configured default for reasoning metadata', async () => {
    render(<ModelCatalogPicker agent="Custom" connectionId="one" value="" onChange={vi.fn()} tier="reasoning"
      targetModelTiers={{ default: 'same-id' }} reasoningEffort="" onReasoningChange={vi.fn()} />);
    await act(async () => {});
    expect(screen.getByRole('combobox', { name: 'wiz.model' })).toHaveAttribute('placeholder', 'same-id');
    expect(screen.getByRole('combobox', { name: 'wiz.reasoningEffort' })).toHaveAttribute('placeholder', 'minimal');
  });

  // KT-2325 — « xhigh — Absent du catalogue chargé » was cut in a 213 px field and
  // readable only on hover.
  it('marks a saved model absent from the catalog and explains it under the field', async () => {
    render(<ModelCatalogPicker agent="Custom" connectionId="one" value="legacy-model" onChange={vi.fn()}
      reasoningEffort="xhigh" onReasoningChange={vi.fn()} />);
    await act(async () => {});
    const model = screen.getByRole('combobox', { name: 'wiz.model' });
    expect(model).toHaveValue('⚠ legacy-model');
    expect(model).toHaveAccessibleDescription('modelCatalog.notInCatalogHint');
    fireEvent.focus(model);
    expect(screen.getByRole('option', { name: /legacy-model/ })).toBeDisabled();
  });

  it('shows no catalog hint while both values are listed', async () => {
    render(<ModelCatalogPicker agent="Custom" connectionId="one" value="same-id" onChange={vi.fn()}
      reasoningEffort="xhigh" onReasoningChange={vi.fn()} />);
    await act(async () => {});
    expect(screen.getByRole('combobox', { name: 'wiz.reasoningEffort' })).toHaveValue('xhigh');
    expect(screen.queryByText('modelCatalog.notInCatalogHint')).toBeNull();
  });

  it('disables editing both values while the caller saves', async () => {
    render(<ModelCatalogPicker agent="Custom" connectionId="one" value="same-id" onChange={vi.fn()}
      reasoningEffort="xhigh" onReasoningChange={vi.fn()} disabled />);
    await act(async () => {});
    expect(screen.getByRole('combobox', { name: 'wiz.model' })).toBeDisabled();
    expect(screen.getByRole('combobox', { name: 'wiz.reasoningEffort' })).toBeDisabled();
  });
});

function entry(id: string, patch: Partial<CatalogModelEntry> = {}): CatalogModelEntry {
  return { id, model_id: id, runtime_target_id: 'agent:codex', agent_type: 'Codex', display_name: id,
    provenance: 'live', availability: 'available', capabilities: ['chat'], reasoning_modes: ['minimal', 'xhigh'],
    tier_assignment: 'default', manual_origin: false, first_seen_at: '2026-09-09T00:00:00Z',
    last_checked_at: '2026-09-09T00:00:00Z', created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z', ...patch };
}

async function showCli() {
  const change = vi.fn();
  await act(async () => {
    render(<ModelCatalogPicker agent="Codex" value="configured-model" onChange={change} />);
  });
  return change;
}

describe('CLI catalogue entries', () => {
  beforeEach(() => {
    list.mockReset().mockResolvedValue({ targets: [{ runtime_target_id: 'agent:codex', agent_type: 'Codex',
      stale: false, live_refresh_ok: true, models: [entry('configured-model'), entry('live-new-model', { tier_assignment: null })] }] });
  });

  it('offers searchable dynamic IDs for a CLI', async () => {
    const change = await showCli();
    const picker = screen.getByRole('combobox', { name: 'wiz.model' });
    fireEvent.focus(picker);
    fireEvent.change(picker, { target: { value: 'live-new' } });
    fireEvent.click(screen.getByRole('option', { name: 'live-new-model' }));
    expect(change).toHaveBeenCalledWith('live-new-model');
  });

  it('shows unavailable and stale entries without enabling a silent replacement', async () => {
    list.mockResolvedValue({ targets: [{ runtime_target_id: 'agent:codex', agent_type: 'Codex',
      stale: true, live_refresh_ok: false, models: [entry('configured-model', { availability: 'unavailable' })] }] });
    await showCli();
    fireEvent.focus(screen.getByRole('combobox', { name: 'wiz.model' }));
    expect(screen.getByRole('option', { name: /configured-model/ })).toBeDisabled();
    expect(screen.getByText(/modelCatalog.provenance.cached/)).toBeInTheDocument();
  });

  it('allows an explicit unknown ID without claiming it is discovered', async () => {
    const change = await showCli();
    const picker = screen.getByRole('combobox', { name: 'wiz.model' });
    fireEvent.focus(picker);
    fireEvent.change(picker, { target: { value: 'operator/model-β' } });
    const custom = screen.getByRole('option', { name: 'operator/model-β — modelCatalog.notInCatalog' });
    expect(custom).toBeEnabled();
    fireEvent.click(custom);
    expect(change).toHaveBeenCalledWith('operator/model-β');
  });

  it('reports a snapshot failure and reloads without changing the saved identity', async () => {
    list.mockRejectedValueOnce(new Error('offline'));
    const change = await showCli();
    expect(screen.getByRole('alert')).toHaveTextContent('modelCatalog.loadError');
    // KT-2325 — drawn as the catalogue's other reload buttons, never as bare text.
    const reload = screen.getByRole('button', { name: 'modelCatalog.reload' });
    expect(reload).toHaveClass('ui-button');
    expect(reload).toHaveAttribute('data-size', 'sm');
    await act(async () => { fireEvent.click(reload); });
    expect(screen.getByRole('combobox', { name: 'wiz.model' })).toHaveValue('configured-model');
    expect(change).not.toHaveBeenCalled();
  });
});
