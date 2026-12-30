// KT-2758 — a person answers once; refusing costs nothing.
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';

const answerOffer = vi.hoisted(() => vi.fn());
vi.mock('../../lib/api', () => ({ media: { answerOffer } }));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string, ...args: (string | number)[]) => (args.length ? `${key} (${args.join('/')})` : key) }),
}));
import { MediaPaidOffer } from '../MediaPaidOffer';

const offer = { id: 'offer', count: 5, options: [
  { connection_id: 'a', connection_name: 'Alpha', model: 'm-a', estimated_usd: 0.2 },
  { connection_id: 'b', connection_name: 'Beta', model: 'm-b' },
] };
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it('names each source, its model and its price, and sends the one chosen', async () => {
  answerOffer.mockResolvedValue(true);
  const done = vi.fn();
  render(<MediaPaidOffer offer={offer} onAnswered={done} />);
  expect(screen.getByText('disc.media.offer.explain (5)')).toBeInTheDocument();
  expect(screen.getByText('disc.media.offer.price ($0.20)')).toBeInTheDocument();
  expect(screen.getByText('disc.media.offer.noPrice')).toBeInTheDocument();
  expect(answerOffer).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: /Beta/ }));
  await waitFor(() => expect(done).toHaveBeenCalled());
  expect(answerOffer.mock.calls).toEqual([['offer', 'b']]);
});

it('declines without a source, and keeps the question when the answer fails', async () => {
  answerOffer.mockRejectedValue(new Error('offline'));
  const done = vi.fn();
  render(<MediaPaidOffer offer={offer} onAnswered={done} />);
  fireEvent.click(screen.getByRole('button', { name: 'disc.media.offer.decline' }));
  expect(await screen.findByRole('alert')).toBeInTheDocument();
  expect(answerOffer.mock.calls).toEqual([['offer', undefined]]);
  expect(done).not.toHaveBeenCalled();
});
