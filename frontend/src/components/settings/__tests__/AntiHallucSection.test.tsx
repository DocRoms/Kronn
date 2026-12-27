import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const { configApi } = vi.hoisted(() => ({
  configApi: {
    getServerConfig: vi.fn(),
    setServerConfig: vi.fn(),
    getAntiHallucinationMode: vi.fn(),
    saveAntiHallucinationMode: vi.fn(),
  },
}));

vi.mock('../../../lib/api', () => ({ config: configApi }));

import { AntiHallucSection } from '../AntiHallucSection';

const t = (key: string) => key;

describe('AntiHallucSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    configApi.getServerConfig.mockResolvedValue({});
    configApi.setServerConfig.mockResolvedValue(undefined);
    configApi.getAntiHallucinationMode.mockResolvedValue('warn');
    configApi.saveAntiHallucinationMode.mockResolvedValue(undefined);
  });

  it('requests line numbers only when selected and leaves the mode alone', async () => {
    render(<AntiHallucSection toast={vi.fn()} t={t} />);
    const toggle = screen.getByRole('checkbox', { name: /settings.citationLines/ });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(configApi.setServerConfig).toHaveBeenCalledWith({ citation_line_numbers: true });
    expect(configApi.saveAntiHallucinationMode).not.toHaveBeenCalled();
  });

  it('keeps the previous saved value if disabling line numbers fails', async () => {
    configApi.getServerConfig.mockResolvedValueOnce({ citation_line_numbers: true });
    configApi.setServerConfig.mockRejectedValueOnce(new Error('offline'));
    const toast = vi.fn();
    render(<AntiHallucSection toast={toast} t={t} />);
    const toggle = screen.getByTestId('settings-citation-lines');
    await waitFor(() => expect(toggle).toBeChecked());
    fireEvent.click(toggle);
    await waitFor(() => expect(toast).toHaveBeenCalledWith('settings.antiHallucSaveError', 'error'));
    expect(toggle).toBeChecked();
    expect(toggle).toBeEnabled();
  });

  it('explains the difference between Kronn-launched, MCP and full CLI agents', async () => {
    render(<AntiHallucSection toast={vi.fn()} t={t} />);
    await waitFor(() => expect(configApi.getAntiHallucinationMode).toHaveBeenCalled());

    expect(document.querySelectorAll('#settings-sourcing .set-beta-feature-panel')).toHaveLength(2);

    fireEvent.click(screen.getByRole('button', { name: 'settings.sourcingScopeTitle' }));

    expect(screen.getByText('settings.sourcingScopeLaunched')).toBeInTheDocument();
    expect(screen.getByText('settings.sourcingScopeExternal')).toBeInTheDocument();
  });
});
