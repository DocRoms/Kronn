import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';
import { ApiRequestError } from '../../lib/apiRequestError';

const { getMock, saveMock } = vi.hoisted(() => ({ getMock: vi.fn(), saveMock: vi.fn() }));

vi.mock('../../lib/api', () => buildApiMock({
  config: { getDefaultDocsDir: getMock as never, saveDefaultDocsDir: saveMock as never },
}));

import { DefaultDocsDirSetting } from '../DefaultDocsDirSetting';

const t = (key: string) => key;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('DefaultDocsDirSetting (KT-263)', () => {
  it('loads, saves the normalized value, and clears with an empty field', async () => {
    getMock.mockResolvedValue(null);
    saveMock.mockResolvedValueOnce('handbook').mockResolvedValueOnce(null);
    render(<DefaultDocsDirSetting t={t} />);
    const input = await screen.findByTestId('default-docs-dir-input');
    await waitFor(() => expect(input).not.toBeDisabled());

    fireEvent.change(input, { target: { value: './handbook/' } });
    fireEvent.click(screen.getByTestId('default-docs-dir-save'));
    await waitFor(() => expect(input).toHaveValue('handbook'));
    expect(saveMock).toHaveBeenCalledWith('./handbook/');

    fireEvent.change(input, { target: { value: '  ' } });
    fireEvent.click(screen.getByTestId('default-docs-dir-save'));
    await waitFor(() => expect(saveMock).toHaveBeenLastCalledWith(null));
  });

  it('shows the 400 message and keeps the field editable', async () => {
    getMock.mockResolvedValue('docs');
    saveMock.mockRejectedValue(new ApiRequestError('`/abs` is absolute', 'validation'));
    render(<DefaultDocsDirSetting t={t} />);
    const input = await screen.findByTestId('default-docs-dir-input');
    await waitFor(() => expect(input).toHaveValue('docs'));
    fireEvent.change(input, { target: { value: '/abs' } });
    fireEvent.click(screen.getByTestId('default-docs-dir-save'));
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('absolute'));
    expect(input).not.toBeDisabled();
  });

  // KT-2335 — a coded refusal is worded by the interface, never the English sentence.
  it('words a coded folder refusal in the interface language, naming the folder', async () => {
    getMock.mockResolvedValue('docs');
    saveMock.mockRejectedValue(new ApiRequestError(
      '`../x` contains `..` — the AI doc folder must stay inside the project',
      'docs_dir_parent',
      { error_params: { folder: '../x', max: '255' } },
    ));
    const tWithArgs = (key: string, ...args: (string | number)[]) => (args.length ? `${key}(${args.join(',')})` : key);
    render(<DefaultDocsDirSetting t={tWithArgs} />);
    const input = await screen.findByTestId('default-docs-dir-input');
    await waitFor(() => expect(input).toHaveValue('docs'));
    fireEvent.change(input, { target: { value: '../x' } });
    fireEvent.click(screen.getByTestId('default-docs-dir-save'));
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('refusal.docsDirParent(../x)'));
    expect(screen.getByRole('alert')).not.toHaveTextContent('must stay inside');
  });
});
