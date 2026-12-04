import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

const { getMock, setMock } = vi.hoisted(() => ({ getMock: vi.fn(), setMock: vi.fn() }));

vi.mock('../../lib/api', () => buildApiMock({
  projects: { workspace: getMock as never, setWorkspace: setMock as never },
}));

import { ProjectUserConfigSetting } from '../ProjectUserConfigSetting';

const t = (key: string) => key;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('ProjectUserConfigSetting', () => {
  it('follows Settings > Workers until the project says otherwise', async () => {
    getMock.mockResolvedValue(null);
    render(<ProjectUserConfigSetting projectId="p1" t={t} />);
    const select = await screen.findByTestId('project-user-config-select');
    await waitFor(() => expect(select).not.toBeDisabled());
    expect(select).toHaveValue('inherit');
  });

  it('stores the choice with the rest of the workspace, untouched', async () => {
    getMock.mockResolvedValue({ hooks: { before: 'x' }, lane_warm: { rust_roots: ['backend'] } });
    setMock.mockResolvedValue(true);
    render(<ProjectUserConfigSetting projectId="p1" t={t} />);
    const select = await screen.findByTestId('project-user-config-select');
    await waitFor(() => expect(select).not.toBeDisabled());

    fireEvent.change(select, { target: { value: 'ignore' } });
    await waitFor(() => expect(setMock).toHaveBeenCalledWith('p1', {
      hooks: { before: 'x' },
      lane_warm: { rust_roots: ['backend'] },
      agents_read_user_config: false,
    }));
  });

  it('removes the project value when it goes back to following the global one', async () => {
    getMock.mockResolvedValue({ hooks: {}, lane_warm: {}, agents_read_user_config: true });
    setMock.mockResolvedValue(true);
    render(<ProjectUserConfigSetting projectId="p1" t={t} />);
    const select = await screen.findByTestId('project-user-config-select');
    await waitFor(() => expect(select).toHaveValue('read'));

    fireEvent.change(select, { target: { value: 'inherit' } });
    await waitFor(() => expect(setMock).toHaveBeenCalledWith('p1', { hooks: {}, lane_warm: {} }));
  });

  it('puts the choice back and says so when the save fails', async () => {
    getMock.mockResolvedValue(null);
    setMock.mockRejectedValue(new Error('boom'));
    render(<ProjectUserConfigSetting projectId="p1" t={t} />);
    const select = await screen.findByTestId('project-user-config-select');
    await waitFor(() => expect(select).not.toBeDisabled());

    fireEvent.change(select, { target: { value: 'read' } });
    expect(await screen.findByRole('alert')).toBeInTheDocument();
    expect(select).toHaveValue('inherit');
  });
});
