import { render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { quickPrompts } from '../../lib/api';
import { ApiRequestError } from '../../lib/apiRequestError';
import { QPVersionHistory } from '../QPVersionHistory';

afterEach(() => vi.restoreAllMocks());

it('shows the localized refusal instead of reporting an empty history when loading fails', async () => {
  vi.spyOn(quickPrompts, 'history').mockRejectedValue(new ApiRequestError('DB error: fixture', 'quick_read_failed'));
  vi.spyOn(quickPrompts, 'metrics').mockResolvedValue([]);
  render(<QPVersionHistory qpId="review" />);
  // Without a provider, useT returns the selected translation key.
  await screen.findByText('refusal.quickReadFailed');
  expect(screen.queryByText('qp.history.empty')).toBeNull();
  expect(screen.queryByText(/DB error/)).toBeNull();
});
