import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { acceptConfirm } from '../../../test/confirmDialog';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { buildApiMock } from '../../../test/apiMock';

const { listMock, createMock, updateMock, deleteMock, refreshMock } = vi.hoisted(() => ({
  listMock: vi.fn(),
  createMock: vi.fn(),
  updateMock: vi.fn(),
  deleteMock: vi.fn(),
  refreshMock: vi.fn(),
}));

vi.mock('../../../lib/api', () => buildApiMock({
  modelCatalogApi: {
    list: listMock as never,
    createManual: createMock as never,
    updateManual: updateMock as never,
    deleteManual: deleteMock as never,
    refresh: refreshMock as never,
  },
}));

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) => (
      args.length > 0 ? `${key}:${args.join(',')}` : key
    ),
  }),
}));

import { ModelCatalogSection } from '../ModelCatalogSection';

const snapshot = {
  targets: [
    {
      runtime_target_id: 'http:one',
      target_label: 'Router one',
      agent_type: 'Custom',
      models: [{
        id: 'http:one:shared', runtime_target_id: 'http:one', agent_type: 'Custom',
        model_id: 'shared', display_name: 'Shared one', provenance: 'live', availability: 'available',
        capabilities: ['chat'], reasoning_modes: [], manual_origin: false,
        first_seen_at: '2026-09-01T00:00:00Z', last_seen_at: '2026-09-01T00:00:00Z',
        last_checked_at: '2026-09-01T00:00:00Z', created_at: '2026-09-01T00:00:00Z', updated_at: '2026-09-01T00:00:00Z',
      }],
      live_refresh_ok: true, stale: false,
    },
    {
      runtime_target_id: 'http:two',
      target_label: 'Router two',
      agent_type: 'Custom',
      models: [{
        id: 'http:two:shared', runtime_target_id: 'http:two', agent_type: 'Custom',
        model_id: 'shared', display_name: 'Shared two', provenance: 'manual', availability: 'available',
        capabilities: ['chat', 'image'], reasoning_modes: ['high'], tier_assignment: 'reasoning', manual_origin: true,
        first_seen_at: '2026-09-01T00:00:00Z', last_seen_at: '2026-09-01T00:00:00Z',
        last_checked_at: '2026-09-01T00:00:00Z', created_at: '2026-09-01T00:00:00Z', updated_at: '2026-09-01T00:00:00Z',
      }],
      live_refresh_ok: false, stale: true,
    },
    {
      runtime_target_id: 'agent:opencode',
      target_label: 'OpenCode',
      agent_type: 'OpenCode',
      models: [{
        id: 'agent:opencode:zen', runtime_target_id: 'agent:opencode', agent_type: 'OpenCode',
        model_id: 'opencode/big-pickle', display_name: 'Big Pickle', provenance: 'live', availability: 'available',
        capabilities: ['chat'], reasoning_modes: [], manual_origin: false,
        cost_hint: 'unknown', privacy_note: 'Routed through OpenCode Zen, a third-party gateway.',
        first_seen_at: '2026-09-01T00:00:00Z', last_seen_at: '2026-09-01T00:00:00Z',
        last_checked_at: '2026-09-01T00:00:00Z', created_at: '2026-09-01T00:00:00Z', updated_at: '2026-09-01T00:00:00Z',
      }],
      live_refresh_ok: true, stale: false,
    },
  ],
};

/// One catalogue entry, with only what the test cares about spelled out.
function model(over: { id: string; model_id: string; display_name: string }) {
  return {
    runtime_target_id: 'http:one', agent_type: 'Custom' as const,
    provenance: 'live' as const, availability: 'available' as const,
    capabilities: ['chat'], reasoning_modes: [], manual_origin: false,
    first_seen_at: '2026-09-01T00:00:00Z', last_seen_at: '2026-09-01T00:00:00Z',
    last_checked_at: '2026-09-01T00:00:00Z', created_at: '2026-09-01T00:00:00Z',
    updated_at: '2026-09-01T00:00:00Z',
    ...over,
  };
}

/// The source strip names each target once; the table's "belongs to" column
/// names it again on every row. Tests that only need "the catalogue loaded"
/// wait on the chip.
async function findSourceChip(label: string) {
  return within(
    document.querySelector('.set-model-catalog-sources') as HTMLElement,
  ).findByText(new RegExp(`^${label}`));
}

describe('ModelCatalogSection', () => {
  beforeEach(() => {
    listMock.mockReset().mockResolvedValue(snapshot);
    createMock.mockReset().mockResolvedValue(snapshot.targets[1].models[0]);
    updateMock.mockReset().mockResolvedValue(snapshot.targets[1].models[0]);
    deleteMock.mockReset().mockResolvedValue(undefined);
    refreshMock.mockReset().mockResolvedValue(snapshot.targets[2]);
  });
  afterEach(cleanup);

  it('labels the changing Claude default alias without relabelling other runtimes or model ids', async () => {
    listMock.mockResolvedValue({ targets: ['agent:claude-code', 'agent:codex'].map(target => ({
      runtime_target_id: target, target_label: target, agent_type: target === 'agent:claude-code' ? 'ClaudeCode' : 'Codex',
      stale: false, live_refresh_ok: true,
      models: ['default', 'fable'].map(id => ({ ...model({ id: `${target}:${id}`, model_id: id, display_name: id }), runtime_target_id: target })),
    })) });
    render(<ModelCatalogSection />);
    const row = await screen.findByTestId('model-catalog-row-agent:claude-code:default');
    expect(row).toHaveTextContent('modelCatalog.cliDefault');
    expect(screen.getByTestId('model-catalog-row-agent:codex:default')).not.toHaveTextContent('modelCatalog.cliDefault');
    expect(screen.getByTestId('model-catalog-row-agent:claude-code:fable')).not.toHaveTextContent('modelCatalog.cliDefault');
  });

  it('alerts before launch with every named reference and the resolved replacement', async () => {
    listMock.mockResolvedValue({ targets: [{
      runtime_target_id: 'agent:claude-code', target_label: 'ClaudeCode', agent_type: 'ClaudeCode',
      stale: false, live_refresh_ok: true,
      models: [{
        ...model({ id: 'opus-old', model_id: 'opus[1m]', display_name: 'Opus 1M' }),
        runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode',
        provenance: 'cached', availability: 'unavailable', unavailable_reason: 'disappeared',
        resolved_model: 'claude-opus-5-5',
      }],
      alerts: [{
        model_id: 'opus[1m]', replacement: 'opus', references: [
          { kind: 'workflow_step', resource_id: 'wf-1', label: 'Release workflow · orchestrator' },
          { kind: 'model_tier', label: 'ClaudeCode · Reasoning' },
          { kind: 'quick_prompt', resource_id: 'qp-1', label: 'Framing analysis' },
        ],
      }],
    }] });

    render(<ModelCatalogSection />);

    const alert = await screen.findByTestId('model-catalog-alert-opus[1m]');
    expect(alert).toHaveAttribute('role', 'alert');
    expect(alert).toHaveTextContent('modelCatalog.disappearedAlert:opus[1m]');
    expect(alert).toHaveTextContent('modelCatalog.replacement:opus');
    expect(alert).toHaveTextContent('Release workflow · orchestrator');
    expect(alert).toHaveTextContent('ClaudeCode · Reasoning');
    expect(alert).toHaveTextContent('Framing analysis');
  });

  it.each(['create', 'update', 'delete', 'refresh'] as const)('serializes synchronous %s clicks until reload finishes and permits retry', async (operation) => {
    render(<ModelCatalogSection />);
    await findSourceChip('Router one');
    let button: HTMLElement;
    const mutation = { create: createMock, update: updateMock, delete: deleteMock, refresh: refreshMock }[operation];
    if (operation === 'create') {
      fireEvent.click(screen.getByText('modelCatalog.add'));
      fireEvent.change(screen.getByLabelText('modelCatalog.modelId'), { target: { value: 'new-model' } });
      fireEvent.change(screen.getByLabelText('modelCatalog.displayName'), { target: { value: 'New model' } });
      button = screen.getByRole('button', { name: 'common.save' });
    } else if (operation === 'update') {
      fireEvent.click(screen.getByText('Shared two'));
      button = screen.getByRole('button', { name: 'common.save' });
    } else if (operation === 'delete') {
      button = within(screen.getByTestId('model-catalog-row-http:two:shared')).getByRole('button', { name: 'common.delete' });
    } else {
      button = screen.getByRole('button', { name: 'modelCatalog.recheck' });
    }
    let rejectReload!: (reason: Error) => void;
    listMock.mockImplementationOnce(() => new Promise((_, reject) => { rejectReload = reject; }));
    act(() => {
      button.click();
      button.click();
    });
    // KT-1925 — a delete asks first: both clicks lead to one confirmation.
    if (operation === 'delete') await acceptConfirm('common.delete');
    await waitFor(() => expect(mutation).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(listMock).toHaveBeenCalledTimes(2));
    expect(button).toBeDisabled();
    await act(async () => { rejectReload(new Error('Reload unavailable')); });
    expect(await screen.findByText('Error: Reload unavailable')).toBeInTheDocument();
    expect(button).toBeEnabled();
    fireEvent.click(button);
    if (operation === 'delete') await acceptConfirm('common.delete');
    await waitFor(() => expect(mutation).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.queryByText('Error: Reload unavailable')).not.toBeInTheDocument());
  });

  it.each([
    { stale: true, live_refresh_ok: true },
    { stale: false, live_refresh_ok: false },
  ])('shows cached provenance rather than live for target state %j', async (state) => {
    listMock.mockResolvedValue({ targets: [{ ...snapshot.targets[0], ...state }, snapshot.targets[1]] });
    render(<ModelCatalogSection />);
    const chip = await findSourceChip('Router one');
    expect(chip).toHaveAttribute('title', 'modelCatalog.stale');
    const row = screen.getByTestId('model-catalog-row-http:one:shared');
    expect(row).toHaveTextContent('modelCatalog.provenance.cached');
    expect(row).not.toHaveTextContent('modelCatalog.provenance.live');
    expect(row).toHaveAttribute('data-availability', 'available');
    expect(screen.getByTestId('model-catalog-row-http:two:shared')).toHaveTextContent('modelCatalog.provenance.manual');
    expect(snapshot.targets[0].models[0].provenance).toBe('live');
  });

  it.each(['refresh', 'snapshot'])('marks the retained catalogue unverified on %s failure and recovers on recheck', async (failure) => {
    render(<ModelCatalogSection />);
    const chip = await findSourceChip('OpenCode');
    const source = chip.closest('.set-model-catalog-source') as HTMLElement;
    const button = within(source).getByRole('button', { name: 'modelCatalog.recheck' });
    if (failure === 'refresh') refreshMock.mockRejectedValueOnce(new Error('Probe failed'));
    else listMock.mockRejectedValueOnce(new Error('Snapshot failed'));
    fireEvent.click(button);
    await screen.findByText(failure === 'refresh' ? 'Error: Probe failed' : 'Error: Snapshot failed');
    const row = screen.getByTestId('model-catalog-row-agent:opencode:zen');
    expect(row).toHaveTextContent('modelCatalog.provenance.cached');
    expect(row).toHaveTextContent('opencode/big-pickle');
    expect(row).toHaveAttribute('data-availability', 'available');
    expect(chip).toHaveAttribute('title', 'modelCatalog.stale');
    fireEvent.click(button);
    await waitFor(() => expect(row).toHaveTextContent('modelCatalog.provenance.live'));
    expect(chip).toHaveAttribute('title', 'modelCatalog.current');
    expect(screen.queryByText(/^Error: (Probe|Snapshot) failed$/)).not.toBeInTheDocument();
  });

  it('keeps identical model ids separated by their named HTTP target', async () => {
    render(<ModelCatalogSection />);
    expect(await findSourceChip('Router one')).toBeInTheDocument();
    expect(await findSourceChip('Router two')).toBeInTheDocument();
    expect(screen.getByText('Shared one')).toBeInTheDocument();
    expect(screen.getByText('Shared two')).toBeInTheDocument();
  });

  it('creates a manual model with the selected stable target identity', async () => {
    render(<ModelCatalogSection />);
    await findSourceChip('Router one');
    fireEvent.click(screen.getByText('modelCatalog.add'));
    const target = screen.getByRole('combobox', { name: 'modelCatalog.target' });
    fireEvent.focus(target);
    fireEvent.change(target, { target: { value: 'Router two' } });
    fireEvent.click(screen.getByRole('option', { name: 'Router two' }));
    fireEvent.change(screen.getByLabelText('modelCatalog.modelId'), { target: { value: 'new-model' } });
    fireEvent.change(screen.getByLabelText('modelCatalog.displayName'), { target: { value: 'New model' } });
    fireEvent.click(screen.getByRole('checkbox', { name: 'modelCatalog.visionCapability' }));
    fireEvent.click(screen.getByText('common.save'));

    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      runtime_target_id: 'http:two',
      agent_type: 'Custom',
      model_id: 'new-model',
      capabilities: ['chat', 'vision'],
    })));
  });

  // KT-1366 — an HTTP decision model is marked `decision` without `chat`.
  it('marks a manual HTTP model as a decision model instead of a chat model', async () => {
    render(<ModelCatalogSection />);
    await findSourceChip('Router one');
    fireEvent.click(screen.getByText('modelCatalog.add'));
    const target = screen.getByRole('combobox', { name: 'modelCatalog.target' });
    fireEvent.focus(target);
    fireEvent.change(target, { target: { value: 'Router two' } });
    fireEvent.click(screen.getByRole('option', { name: 'Router two' }));
    fireEvent.change(screen.getByLabelText('modelCatalog.modelId'), { target: { value: 'clef-flash' } });
    fireEvent.change(screen.getByLabelText('modelCatalog.displayName'), { target: { value: 'Clef Flash' } });
    fireEvent.click(screen.getByRole('checkbox', { name: 'chat' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'modelCatalog.decisionCapability' }));
    fireEvent.click(screen.getByText('common.save'));

    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      runtime_target_id: 'http:two',
      model_id: 'clef-flash',
      capabilities: ['decision'],
    })));
  });

  it('keeps an edited model on its saved target without a replacement selection', async () => {
    render(<ModelCatalogSection />);
    await findSourceChip('Router one');
    fireEvent.click(screen.getByText('Shared two'));

    const target = screen.getByRole('combobox', { name: 'modelCatalog.target' });
    expect(target).toBeDisabled();
    expect(target).toHaveValue('Router two');
  });

  it('does not describe a failed live refresh as a verified catalog and keeps same-label targets distinct', async () => {
    listMock.mockResolvedValue({ targets: [
      { ...snapshot.targets[0], runtime_target_id: 'http:one', target_label: 'Shared router', live_refresh_ok: false, stale: false },
      { ...snapshot.targets[1], runtime_target_id: 'http:two', target_label: 'Shared router', live_refresh_ok: true, stale: false },
    ] });
    render(<ModelCatalogSection />);
    await screen.findByTestId('model-catalog-table');
    fireEvent.click(screen.getByText('modelCatalog.add'));
    const target = screen.getByRole('combobox', { name: 'modelCatalog.target' });
    fireEvent.focus(target);
    const options = screen.getAllByRole('option', { name: 'Shared router' });
    expect(options).toHaveLength(2);
    expect(options[0]).toHaveTextContent('modelCatalog.stale');
    expect(options[1]).toHaveTextContent('modelCatalog.current');
    fireEvent.click(options[1]);
    fireEvent.change(screen.getByLabelText('modelCatalog.modelId'), { target: { value: 'shared' } });
    fireEvent.change(screen.getByLabelText('modelCatalog.displayName'), { target: { value: 'Shared' } });
    fireEvent.click(screen.getByText('common.save'));
    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      runtime_target_id: 'http:two', agent_type: 'Custom',
    })));
  });

  it('shows the catalog-driven cost hint and privacy note for an OpenCode Zen model, never a hardcoded name (KT-543)', async () => {
    render(<ModelCatalogSection />);
    const badge = await screen.findByText('modelCatalog.costHint.unknown');
    expect(badge.getAttribute('data-cost-hint')).toBe('unknown');
    expect(badge.getAttribute('title')).toBe('Routed through OpenCode Zen, a third-party gateway.');
    expect(screen.getByText('opencode/big-pickle', { exact: false })).toBeInTheDocument();
  });

  it('does not render a cost badge for a model with no cost_hint', async () => {
    render(<ModelCatalogSection />);
    await findSourceChip('Router one');
    expect(screen.queryByText('modelCatalog.costHint.free')).toBeNull();
    expect(screen.queryByText('modelCatalog.costHint.paid')).toBeNull();
  });

  it('sends the operator-chosen cost hint and privacy note when creating a manual model', async () => {
    render(<ModelCatalogSection />);
    await findSourceChip('Router one');
    fireEvent.click(screen.getByText('modelCatalog.add'));
    fireEvent.change(screen.getByLabelText('modelCatalog.modelId'), { target: { value: 'new-model' } });
    fireEvent.change(screen.getByLabelText('modelCatalog.displayName'), { target: { value: 'New model' } });
    fireEvent.change(screen.getByLabelText('modelCatalog.costHintField'), { target: { value: 'paid' } });
    fireEvent.change(screen.getByLabelText('modelCatalog.privacyNoteField'), { target: { value: 'Billed per token.' } });
    fireEvent.click(screen.getByText('common.save'));

    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      cost_hint: 'paid',
      privacy_note: 'Billed per token.',
    })));
  });
});

/// KT-588 — 637 models across ten sources were ten stacked lists. Finding one
/// meant scrolling past the other 636.
describe('ModelCatalogSection — the table', () => {
  const names = () => [...document.querySelectorAll(
    '[data-testid="model-catalog-table"] tbody tr td:first-child span',
  )].map(cell => cell.textContent);

  const targets = () => [...document.querySelectorAll(
    '[data-testid="model-catalog-table"] tbody tr td:nth-child(2)',
  )].map(cell => cell.textContent);

  beforeEach(() => {
    listMock.mockResolvedValue({
      targets: [
        {
          runtime_target_id: 'http:one', agent_type: 'Custom', target_label: 'Router one',
          stale: false, models: [
            model({ id: 'z', model_id: 'zeta', display_name: 'Zeta' }),
            model({ id: 'a', model_id: 'alpha', display_name: 'Alpha' }),
          ],
        },
        {
          runtime_target_id: 'agent:codex', agent_type: 'Codex', target_label: 'Codex',
          stale: false, models: [model({ id: 'm', model_id: 'mid', display_name: 'Mid' })],
        },
      ],
    });
  });

  it('lists every source in one alphabetical table', async () => {
    render(<ModelCatalogSection />);
    await screen.findByTestId('model-catalog-table');
    // Across sources, not grouped by them: Mid comes from Codex and still sits
    // between Alpha and Zeta.
    expect(names()).toEqual(['Alpha', 'Mid', 'Zeta']);
  });

  it('inverts the order on a second click of the same column', async () => {
    render(<ModelCatalogSection />);
    await screen.findByTestId('model-catalog-table');

    fireEvent.click(screen.getByTestId('model-catalog-sort-model'));
    expect(names()).toEqual(['Zeta', 'Mid', 'Alpha']);

    fireEvent.click(screen.getByTestId('model-catalog-sort-model'));
    expect(names()).toEqual(['Alpha', 'Mid', 'Zeta']);
  });

  /// Ties fall back to the model name, so sorting by source is alphabetical
  /// inside each source rather than in whatever order the fetch returned.
  it('sorts by source, and alphabetically within one', async () => {
    render(<ModelCatalogSection />);
    await screen.findByTestId('model-catalog-table');

    fireEvent.click(screen.getByTestId('model-catalog-sort-target'));
    expect(targets()).toEqual(['Codex', 'Router one', 'Router one']);
    expect(names()).toEqual(['Mid', 'Alpha', 'Zeta']);
  });

  it('searches the exact id as well as the displayed name', async () => {
    render(<ModelCatalogSection />);
    await screen.findByTestId('model-catalog-table');

    // The id is often the only thing the reader remembers: it is what gets
    // pasted into a tier.
    fireEvent.change(screen.getByTestId('model-catalog-search'), { target: { value: 'alpha' } });
    expect(names()).toEqual(['Alpha']);

    fireEvent.change(screen.getByTestId('model-catalog-search'), { target: { value: 'zeta' } });
    expect(names()).toEqual(['Zeta']);
  });

  it('narrows to one source, and back', async () => {
    render(<ModelCatalogSection />);
    await screen.findByTestId('model-catalog-table');

    fireEvent.click(await findSourceChip('Codex'));
    expect(names()).toEqual(['Mid']);

    fireEvent.click(screen.getByTestId('model-catalog-clear-filter'));
    expect(names()).toEqual(['Alpha', 'Mid', 'Zeta']);
  });

  it('says so when nothing matches, rather than showing an empty table', async () => {
    render(<ModelCatalogSection />);
    await screen.findByTestId('model-catalog-table');

    fireEvent.change(screen.getByTestId('model-catalog-search'), { target: { value: 'nothing' } });
    expect(screen.queryByTestId('model-catalog-table')).toBeNull();
    expect(screen.getByText('modelCatalog.noMatch')).toBeInTheDocument();
  });
});
