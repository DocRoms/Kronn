import { useEffect } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { LivePageRefreshConfirm } from '../../components/LivePageRefreshConfirm';
import { I18nProvider } from '../../lib/I18nContext';
import type * as Api from '../../lib/api';
import { pages } from '../../lib/api';
import { ApiRequestError } from '../../lib/apiRequestError';
import type { LivePageDetail } from '../../types/generated';
import { CONFIRM_ARM_MS } from '../useArmedConfirm';
import { useLivePageRefresh } from '../useLivePageRefresh';

vi.mock('../../lib/api', async original => ({
  ...await original<typeof Api>(),
  pages: { refreshDataset: vi.fn() },
}));
const ask = vi.mocked(pages.refreshDataset);
const postMessage = vi.fn();
const frame = { current: { contentWindow: { postMessage } } as unknown as HTMLIFrameElement };
const shown = (revision: string) => ({ id: 'page-1', revision: { id: revision } }) as LivePageDetail;
const card = { state: 'confirm' as const, workflow_name: 'Collect', seen: 'print-1', also_runs: [], can_remember: true };
let refresh: (dataset: string, requestId?: string) => void;
let forget: () => void;

function Host({ revision }: { revision: string }) {
  const { refreshData, refreshConfirm, forgetRefresh } = useLivePageRefresh(frame, 'chan', shown(revision));
  useEffect(() => { refresh = (dataset, requestId = 'r1') => refreshData({ requestId, dataset }); }, [refreshData]);
  useEffect(() => { forget = forgetRefresh; }, [forgetRefresh]);
  return <LivePageRefreshConfirm {...refreshConfirm} />;
}
const draw = (revision = 'rev-1') => <I18nProvider><Host revision={revision} /></I18nProvider>;
const answers = () => postMessage.mock.calls.map(([message]) => message as Record<string, unknown>);
const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(0); });

describe('a page that asks for fresh data', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    ask.mockReset();
    postMessage.mockReset();
  });
  afterEach(() => vi.useRealTimers());

  it('gets its run when an approval already covers it, without a card', async () => {
    ask.mockResolvedValue({ state: 'launched', run_id: 'run-1' });
    render(draw());
    act(() => refresh('score'));
    await settle();
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(answers()).toEqual([{ type: 'kronn:page-refresh-result', version: 1, channel_id: 'chan', request_id: 'r1', ok: true, run_id: 'run-1' }]);
  });

  it('runs what the card named, once, when the person agrees', async () => {
    ask.mockResolvedValueOnce(card).mockResolvedValueOnce({ state: 'launched', run_id: 'run-2' });
    render(draw());
    act(() => refresh('score'));
    act(() => refresh('other', 'r2'));
    await settle();
    expect(answers()).toEqual([expect.objectContaining({ request_id: 'r2', code: 'busy' })]);
    expect(screen.getByRole('alertdialog')).toHaveTextContent('Collect');
    expect(screen.getByRole('alertdialog')).toHaveTextContent('score');
    const button = screen.getByRole('button', { name: 'Lancer le workflow' });
    fireEvent.click(button);
    expect(ask).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(CONFIRM_ARM_MS);
    fireEvent.click(button);
    await settle();
    expect(ask.mock.calls).toEqual([['page-1', 'score', undefined, false], ['page-1', 'score', 'print-1', false]]);
    expect(answers()[1]).toMatchObject({ request_id: 'r1', ok: true, run_id: 'run-2' });
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('says no for the person, and lets the page ask again', async () => {
    ask.mockResolvedValue(card);
    render(draw());
    act(() => refresh('score'));
    await settle();
    fireEvent.click(screen.getByRole('button', { name: 'Annuler' }));
    expect(answers()).toEqual([expect.objectContaining({ ok: false, code: 'not_delegated' })]);
    act(() => refresh('score', 'r2'));
    await settle();
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
  });

  it('repeats a refusal, and does not call a lost answer one', async () => {
    ask.mockResolvedValueOnce({ state: 'refused', reason: 'missing_variables', message: 'branch' })
      .mockRejectedValueOnce(new TypeError('offline'))
      .mockRejectedValueOnce(new ApiRequestError('Only a person', 'forbidden'));
    render(draw());
    for (const id of ['r1', 'r2', 'r3']) {
      act(() => refresh('score', id));
      await settle();
    }
    expect(answers().map(answer => answer['code'])).toEqual(['missing_variables', 'outcome_unknown', 'failed']);
  });

  it('shows no card and answers nobody once the page is another revision', async () => {
    ask.mockResolvedValue(card);
    const view = render(draw());
    act(() => refresh('score'));
    await settle();
    view.rerender(draw('rev-2'));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    act(() => refresh('score', 'r2'));
    await settle();
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
    expect(answers()).toEqual([]);
  });

  it('closes the card when the frame loads another document', async () => {
    ask.mockResolvedValueOnce(card);
    render(draw());
    act(() => refresh('score', 'refresh-a-1'));
    await settle();
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
    act(() => forget());
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(answers()).toEqual([]);
  });

  it('forgets the card and the wait of a page left and opened again', async () => {
    let late: (answer: { state: 'launched'; run_id: string }) => void = () => {};
    ask.mockResolvedValueOnce(card)
      .mockImplementationOnce(() => new Promise(resolve => { late = resolve; }))
      .mockResolvedValueOnce({ state: 'launched', run_id: 'run-new' });
    const view = render(draw());
    act(() => refresh('score', 'refresh-a-1'));
    await settle();
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
    view.rerender(draw('rev-2'));
    view.rerender(draw());
    expect(screen.queryByRole('alertdialog')).toBeNull();
    act(() => refresh('score', 'refresh-b-1'));
    // The frame reloads by itself: another document asks.
    act(() => refresh('score', 'refresh-c-1'));
    await settle();
    await act(async () => { late({ state: 'launched', run_id: 'run-old' }); await vi.advanceTimersByTimeAsync(0); });
    expect(answers()).toEqual([expect.objectContaining({ request_id: 'refresh-c-1', run_id: 'run-new' })]);
  });

  it('agrees for good on the card, and says why when it cannot', async () => {
    ask.mockResolvedValueOnce(card).mockResolvedValueOnce({ state: 'launched', run_id: 'run-3' })
      .mockResolvedValueOnce({ ...card, can_remember: false, always_asks: 'agent_step' });
    render(draw());
    act(() => refresh('score'));
    await settle();
    fireEvent.click(screen.getByRole('checkbox', { name: /Ne plus demander/ }));
    vi.advanceTimersByTime(CONFIRM_ARM_MS);
    fireEvent.click(screen.getByRole('button', { name: 'Lancer le workflow' }));
    await settle();
    expect(ask).toHaveBeenLastCalledWith('page-1', 'score', 'print-1', true);
    act(() => refresh('score', 'r2'));
    await settle();
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(screen.getByRole('alertdialog')).toHaveTextContent('fait appel à un agent');
  });
});
