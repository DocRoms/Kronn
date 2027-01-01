import { act, fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type * as Api from '../../lib/api';
import type { LivePageAction, LivePageActionTrustState } from '../../types/generated';

vi.mock('../../lib/api', async original => ({
  ...await original<typeof Api>(),
  pages: { trustAction: vi.fn(), launchAction: vi.fn() },
}));
vi.mock('../../hooks/usePendingActivations', () => ({
  usePendingActivations: () => ({ items: [], steps: [], reload: vi.fn() }),
}));
vi.mock('../RunStatusCard', () => ({ RunStatusCard: () => null }));

import { pages } from '../../lib/api';
import { I18nProvider } from '../../lib/I18nContext';
import { LivePageActionCard } from '../LivePageActionCard';

const action = {
  id: 'act-1', live_page_id: 'page-1', action_ref: 'go', kind: 'workflow', target_id: 'wf-1', target_name: 'Deploy',
  state: 'proposed', values: [], stale_source: false,
} as unknown as LivePageAction;
const trust = (over: Partial<LivePageActionTrustState> = {}): LivePageActionTrustState => ({
  action_id: 'act-1', action_ref: 'go', target_name: 'Deploy', also_runs: [], fingerprint: 'fp-1', refusal: null, trust: null, active: false, ...over,
});
const onTrusted = vi.fn();
const card = (state: LivePageActionTrustState | null, shown = action) => <I18nProvider>
  <LivePageActionCard action={shown} trust={state} onTrusted={onTrusted} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />
</I18nProvider>;
const draw = (state: LivePageActionTrustState | null) => render(card(state));
const launch = () => act(async () => { fireEvent.click(screen.getByTestId('action-card-launch')); });
const box = () => screen.queryByRole('checkbox', { name: /Ne plus demander/ });

describe('« do not ask again » on the card of a button', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(pages.launchAction).mockResolvedValue({ ...action, state: 'cancelled' });
  });

  it('approves what the card showed, then launches', async () => {
    vi.mocked(pages.trustAction).mockResolvedValue({ approval_id: 'given-1' } as never);
    draw(trust());
    fireEvent.click(box()!);
    await launch();
    expect(pages.trustAction).toHaveBeenCalledWith('act-1', 'fp-1');
    expect(pages.launchAction).toHaveBeenCalledWith('act-1', { variables: {}, bindings: {}, trusted: true, approval_id: 'given-1' });
    expect(onTrusted).toHaveBeenCalledTimes(1);
  });

  it('launches nothing when what it approves has changed', async () => {
    vi.mocked(pages.trustAction).mockRejectedValue(new Error('changed'));
    draw(trust());
    fireEvent.click(box()!);
    await launch();
    expect(pages.launchAction).not.toHaveBeenCalled();
    expect(screen.getAllByRole('alert').length).toBeGreaterThan(0);
  });

  it('launches alone when the box is left empty', async () => {
    draw(trust());
    await launch();
    expect(pages.trustAction).not.toHaveBeenCalled();
    expect(pages.launchAction).toHaveBeenCalledTimes(1);
  });

  it('says why when its workflow always asks', () => {
    draw(trust({ fingerprint: null, refusal: 'agent_step' }));
    expect(box()).toBeNull();
    expect(screen.getByText(/fait appel à un agent/)).toBeInTheDocument();
  });

  it('names the other workflows one click runs', () => {
    draw(trust({ also_runs: ['Publish', 'Notify'] }));
    expect(screen.getByText(/Publish, Notify/)).toBeInTheDocument();
  });

  it('asks to tick again when the offer changes under the card', async () => {
    const { rerender } = draw(trust());
    fireEvent.click(box()!);
    rerender(card(trust({ fingerprint: 'fp-2' })));
    expect(box()).not.toBeChecked();
    await launch();
    expect(pages.trustAction).not.toHaveBeenCalled();
  });

  it('does not remember a launch whose value the person changed', async () => {
    const value = { name: 'city', label: 'City', provenance: 'agent_suggestion', suggested_value: 'A', placeholder: '', required: true };
    render(card(trust(), { ...action, values: [value] } as unknown as LivePageAction));
    fireEvent.click(box()!);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'B' } });
    expect(box()).toBeNull();
    await launch();
    expect(pages.trustAction).not.toHaveBeenCalled();
    expect(pages.launchAction).toHaveBeenCalledWith('act-1', expect.objectContaining({ variables: { city: 'B' } }));
  });

  it('does not take the value the page gives for one the person changed', () => {
    const value = { name: 'env', label: 'Env', provenance: 'agent_suggestion', value: 'A', placeholder: '', required: true };
    render(card(trust(), { ...action, values: [value] } as unknown as LivePageAction));
    expect(box()).toBeInTheDocument();
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '' } });
    expect(box()).toBeNull();
  });

  it('never falls back to a plain launch, and says why', async () => {
    vi.mocked(pages.trustAction).mockResolvedValue({ approval_id: 'given-1' } as never);
    vi.mocked(pages.launchAction).mockRejectedValue(new Error('trusted launch refused: changed'));
    draw(trust());
    fireEvent.click(box()!);
    await launch();
    expect(pages.launchAction).toHaveBeenCalledTimes(1);
    expect(screen.getByText(/demande votre confirmation/)).toBeInTheDocument();
  });
});
