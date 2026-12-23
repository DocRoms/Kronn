/** KT-2152 — Settings › Authenticator: how long a confirmation code stays valid. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { configMock } = vi.hoisted(() => ({ configMock: { getServerConfig: vi.fn(), setServerConfig: vi.fn() } }));
vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return { ...buildApiMock({ config: configMock }) };
});

import { I18nProvider } from '../../../lib/I18nContext';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../../lib/strongConfirm';
import { CodeValiditySetting } from '../CodeValiditySetting';

const open = async (secs: number) => {
  configMock.getServerConfig.mockResolvedValue({ strong_code_valid_secs: secs });
  render(<I18nProvider><CodeValiditySetting /></I18nProvider>);
  await screen.findByTestId('code-validity');
};
const amount = (value: string) => fireEvent.change(screen.getByTestId('code-validity-amount'), { target: { value } });
const save = () => screen.getByTestId('code-validity-save');

beforeEach(() => Object.values(configMock).forEach(mock => mock.mockReset()));
afterEach(cleanup);

describe('CodeValiditySetting', () => {
  it('is single use by default and saves a duration, naming the risk', async () => {
    await open(0);
    expect(screen.getByTestId('code-validity-single')).toBeChecked();
    expect(save()).toBeDisabled();
    expect(screen.queryByText(/un agent qui piloterait/)).toBeNull();

    fireEvent.click(screen.getByTestId('code-validity-lasting'));
    expect(screen.getByText(/un agent qui piloterait/)).toBeTruthy();
    fireEvent.click(save());
    await waitFor(() => expect(configMock.setServerConfig).toHaveBeenCalledWith({ strong_code_valid_secs: 120 }));
    expect(await screen.findByText('Durée enregistrée.')).toBeTruthy();
    expect(save()).toBeDisabled();
  });

  it('refuses more than fifteen minutes, nothing, or a part of a second', async () => {
    await open(120);
    for (const value of ['16', '0', '', '1.5']) {
      amount(value);
      expect(save(), value).toBeDisabled();
    }
    amount('15');
    expect(save()).toBeEnabled();
    fireEvent.change(screen.getByTestId('code-validity-unit'), { target: { value: 'seconds' } });
    amount('901');
    expect(save()).toBeDisabled();
  });

  it('shows a duration in seconds, and goes back to single use', async () => {
    await open(45);
    expect(screen.getByTestId('code-validity-amount')).toHaveValue(45);
    expect(screen.getByTestId('code-validity-unit')).toHaveValue('seconds');
    fireEvent.click(screen.getByTestId('code-validity-single'));
    fireEvent.click(save());
    await waitFor(() => expect(configMock.setServerConfig).toHaveBeenCalledWith({ strong_code_valid_secs: 0 }));
  });

  it('says nothing when the owner closes the dialog, and words a refusal', async () => {
    await open(0);
    fireEvent.click(screen.getByTestId('code-validity-lasting'));
    const refused = new ApiRequestError('no', 'strong_confirmation_required');
    configMock.setServerConfig.mockRejectedValueOnce(new StrongConfirmDeclined(refused));
    fireEvent.click(save());
    await waitFor(() => expect(save()).toBeEnabled());
    expect(screen.queryByRole('alert')).toBeNull();
    configMock.setServerConfig.mockRejectedValueOnce(new ApiRequestError('x', 'not_enrolled'));
    fireEvent.click(save());
    expect(await screen.findByRole('alert')).toBeTruthy();
  });
});
