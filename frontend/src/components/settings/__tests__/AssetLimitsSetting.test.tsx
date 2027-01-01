import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { assets } = vi.hoisted(() => ({ assets: { limits: vi.fn(), setLimits: vi.fn() } }));
vi.mock('../../../lib/api', () => ({ assets }));

import { AssetLimitsSetting } from '../AssetLimitsSetting';

const t = (key: string) => key;
const toast = vi.fn();
const field = (name: string) => screen.getByLabelText<HTMLInputElement>(`settings.library.${name}`);

describe('AssetLimitsSetting', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    assets.limits.mockResolvedValue({ file_mb: 250, scope_mb: 5000, min_free_mb: 2000, page_file_mb: 50, page_mb: 200, page_state_mb: 1 });
    assets.setLimits.mockImplementation(limits => Promise.resolve(limits));
  });
  afterEach(cleanup);

  it('saves all the limits together', async () => {
    render(<AssetLimitsSetting toast={toast} t={t} />);
    await waitFor(() => expect(field('file').value).toBe('250'));
    fireEvent.change(field('space'), { target: { value: '9000' } });
    fireEvent.click(screen.getByRole('button'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('settings.library.saved', 'success'));
    expect(assets.setLimits).toHaveBeenCalledWith({ file_mb: 250, scope_mb: 9000, min_free_mb: 2000, page_file_mb: 50, page_mb: 200, page_state_mb: 1 });
  });

  it.each([['file', '0'], ['file', '6000'], ['free', '-1'], ['free', ''], ['space', '1.5'], ['pageFile', '300'], ['page', '0'], ['pageState', '0'], ['pageState', '33']])(
    'refuses %s = « %s » without asking the server', async (name, value) => {
      render(<AssetLimitsSetting toast={toast} t={t} />);
      await waitFor(() => expect(field('file').value).toBe('250'));
      fireEvent.change(field(name), { target: { value } });
      fireEvent.click(screen.getByRole('button'));
      expect(toast).toHaveBeenCalledWith('settings.library.invalid', 'error');
      expect(assets.setLimits).not.toHaveBeenCalled();
    },
  );

  it('shows no value it could not read', async () => {
    assets.limits.mockRejectedValue(new Error('down'));
    render(<AssetLimitsSetting toast={toast} t={t} />);
    await waitFor(() => expect(assets.limits).toHaveBeenCalled());
    expect(field('file')).toBeDisabled();
    expect(screen.getByRole('button')).toBeDisabled();
  });
});
