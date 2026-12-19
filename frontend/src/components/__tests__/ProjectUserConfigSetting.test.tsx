import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

const { getMock, setMock } = vi.hoisted(() => ({ getMock: vi.fn(), setMock: vi.fn() }));

vi.mock('../../lib/api', () => buildApiMock({
  projects: { workspace: getMock as never, setWorkspace: setMock as never },
}));

import { ProjectUserConfigSetting } from '../ProjectUserConfigSetting';
import { dictionaries } from '../../lib/i18n/testing';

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

  // KT-2335 — the help showed literal backticks and a raw variable, and the
  // option named « Réglages > Workers », a path with no Travail sub-page.
  it('names the real settings path and reads as prose in every locale', async () => {
    getMock.mockResolvedValue(null);
    const translate = (key: string, ...args: (string | number)[]) => {
      let text = dictionaries.fr[key as keyof typeof dictionaries.fr] as string;
      args.forEach((arg, index) => { text = text.split(`{${index}}`).join(String(arg)); });
      return text;
    };
    render(<ProjectUserConfigSetting projectId="p1" t={translate} />);
    expect(await screen.findByRole('option', { name: 'Suivre Réglages › Travail › Workers' })).toBeInTheDocument();
    for (const dictionary of Object.values(dictionaries)) {
      expect(dictionary['projects.userConfig.help']).not.toMatch(/`|KRONN_/);
    }
  });
});
