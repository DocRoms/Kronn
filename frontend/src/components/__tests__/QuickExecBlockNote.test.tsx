/**
 * KT-2212 (round 8) — lifting a block on a command is the human's, explicit,
 * and asks the authenticator code when the server says one is enrolled: the
 * code goes in the body (the trust routes read it there), never as a grant.
 */
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiRequestError } from '../../lib/apiRequestError';
import { getUILocale, t as translate } from '../../lib/i18n';

const mocks = vi.hoisted(() => ({ lift: vi.fn(), ask: vi.fn(), overview: vi.fn() }));

vi.mock('../../lib/api', () => ({
  trust: { liftQuickExecBlock: mocks.lift, overview: mocks.overview },
}));
vi.mock('../../lib/strongConfirm', async importOriginal => ({
  ...(await importOriginal<Record<string, unknown>>()),
  askStrongCode: mocks.ask,
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join('/')}` : key,
    locale: 'fr',
  }),
}));

import { QuickExecBlockNote } from '../QuickExecBlockNote';

const block = {
  project_id: 'p1', binary: 'curl', quick_exec_id: 'qe-9',
  quick_exec_name: 'Fetch', refused_at: '2026-12-01T10:00:00Z',
};

beforeEach(() => {
  mocks.lift.mockReset();
  mocks.ask.mockReset();
  mocks.overview.mockReset();
  mocks.overview.mockResolvedValue({ proof: { enrolled: false } });
});

describe('the block note', () => {
  // Round 8 review: a request without the code would cost a failed attempt
  // toward the lockout, so an enrolled authenticator's code is asked first.
  it('asks the code before the first request when an authenticator is enrolled', async () => {
    mocks.overview.mockResolvedValue({ proof: { enrolled: true } });
    mocks.ask.mockResolvedValue('654321');
    mocks.lift.mockResolvedValue(true);
    const onLifted = vi.fn();
    render(<QuickExecBlockNote block={block} onLifted={onLifted} />);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.confirm:curl'));
    await waitFor(() => expect(onLifted).toHaveBeenCalledTimes(1));
    expect(mocks.ask).toHaveBeenCalledTimes(1);
    expect(mocks.ask.mock.invocationCallOrder[0]).toBeLessThan(mocks.lift.mock.invocationCallOrder[0]);
    expect(mocks.lift).toHaveBeenCalledTimes(1);
    expect(mocks.lift).toHaveBeenCalledWith({
      project_id: 'p1', binary: 'curl', confirmed: true, proof: '654321',
    });
  });

  it('asks the code when the server needs one, then lifts with it in the body', async () => {
    mocks.lift
      .mockRejectedValueOnce(new ApiRequestError('a code is needed', 'strong_confirmation_required'))
      .mockResolvedValueOnce(true);
    mocks.ask.mockResolvedValue('123456');
    const onLifted = vi.fn();
    render(<QuickExecBlockNote block={block} onLifted={onLifted} />);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.confirm:curl'));
    await waitFor(() => expect(onLifted).toHaveBeenCalledTimes(1));
    // No code was sent yet: the dialog has no refusal to word.
    expect(mocks.ask).toHaveBeenCalledWith('POST', '/api/trust/quick-exec-blocks/lift', null, {});
    expect(mocks.lift).toHaveBeenLastCalledWith({
      project_id: 'p1', binary: 'curl', confirmed: true, proof: '123456',
    });
    expect(screen.getByTestId('qe-block-lifted').textContent).toBe('qeBlock.lifted:curl');
  });

  // KT-2332 — what the server sends: four wrong codes refused (403), then the lock (429)
  // from the fifth on. Each dialog words the refusal of the code just sent, the lock
  // included, and the tries that run out end in the interface's language.
  it('words each refusal, the lock included, and says the tries ran out in the interface language', async () => {
    const wrong = () => new ApiRequestError('the confirmation code is missing, wrong or already used', 'strong_confirmation_required');
    const locked = () => new ApiRequestError('too many wrong codes: the confirmation is locked for 300 more seconds', 'confirmation_locked');
    mocks.overview.mockResolvedValue({ proof: { enrolled: true } });
    mocks.lift
      .mockRejectedValueOnce(wrong()).mockRejectedValueOnce(wrong())
      .mockRejectedValueOnce(wrong()).mockRejectedValueOnce(wrong())
      .mockRejectedValue(locked());
    mocks.ask.mockResolvedValue('000000');
    render(<QuickExecBlockNote block={block} />);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.confirm:curl'));

    expect(await screen.findByText(translate(getUILocale(), 'strongConfirm.exhausted'))).toBeInTheDocument();
    expect(screen.queryByText(/too many wrong codes|already used/)).toBeNull();
    const codes = mocks.ask.mock.calls.map(call => call[3]?.messageCode);
    expect(codes).toEqual([undefined, 'strong_confirmation_required', 'strong_confirmation_required',
      'strong_confirmation_required', 'strong_confirmation_required', 'confirmation_locked']);
  });

  it('asks again when a lock is already in place: a backup code lifts it', async () => {
    mocks.overview.mockResolvedValue({ proof: { enrolled: true } });
    mocks.lift
      .mockRejectedValueOnce(new ApiRequestError('the confirmation is locked for 120 more seconds', 'confirmation_locked'))
      .mockResolvedValueOnce(true);
    mocks.ask.mockResolvedValueOnce('000000').mockResolvedValueOnce('backup-code-1');
    const onLifted = vi.fn();
    render(<QuickExecBlockNote block={block} onLifted={onLifted} />);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.confirm:curl'));
    await waitFor(() => expect(onLifted).toHaveBeenCalledTimes(1));
    expect(mocks.ask.mock.calls[1][3]).toEqual({ messageCode: 'confirmation_locked' });
    expect(mocks.lift).toHaveBeenLastCalledWith({ project_id: 'p1', binary: 'curl', confirmed: true, proof: 'backup-code-1' });
  });

  it('asks a backup code at once when the lift meets a lock before any code was sent', async () => {
    mocks.lift
      .mockRejectedValueOnce(new ApiRequestError('the confirmation is locked for 120 more seconds', 'confirmation_locked'))
      .mockResolvedValueOnce(true);
    mocks.ask.mockResolvedValueOnce('backup-code-1');
    const onLifted = vi.fn();
    render(<QuickExecBlockNote block={block} onLifted={onLifted} />);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.confirm:curl'));
    await waitFor(() => expect(onLifted).toHaveBeenCalledTimes(1));
    expect(mocks.ask).toHaveBeenCalledTimes(1);
    expect(mocks.ask.mock.calls[0][3]).toEqual({ messageCode: 'confirmation_locked' });
  });

  // A refusal that is not about the code (a block lifted from another tab, the network down).
  it.each([
    ['a block lifted already', () => new ApiRequestError('No such block: it was lifted already', 'quick_exec_block_already_lifted', {
      success: false, error: 'No such block: it was lifted already', error_code: 'quick_exec_block_already_lifted',
    }), () => 'refusal.quickExecBlockAlreadyLifted'],
    ['the network down', () => new TypeError('Failed to fetch'), () => translate(getUILocale(), 'userError.network')],
  ])('words %s in the interface language, never the English it got', async (_, failure, text) => {
    mocks.lift.mockRejectedValueOnce(failure());
    render(<QuickExecBlockNote block={block} />);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.confirm:curl'));
    expect((await screen.findByRole('alert')).textContent).toBe(text());
    expect(screen.queryByText(/No such block|Failed to fetch/)).toBeNull();
  });

  it('lifts nothing when the human cancels, or declines the code', async () => {
    const onLifted = vi.fn();
    render(<QuickExecBlockNote block={block} onLifted={onLifted} />);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.cancel'));
    expect(mocks.lift).not.toHaveBeenCalled();

    mocks.lift.mockRejectedValue(new ApiRequestError('a code is needed', 'strong_confirmation_required'));
    mocks.ask.mockResolvedValue(null);
    fireEvent.click(screen.getByText('qeBlock.lift'));
    fireEvent.click(screen.getByText('qeBlock.confirm:curl'));
    await waitFor(() => expect(mocks.ask).toHaveBeenCalledTimes(1));
    expect(onLifted).not.toHaveBeenCalled();
    expect(screen.queryByTestId('qe-block-lifted')).toBeNull();
  });
});
