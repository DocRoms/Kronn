/**
 * P2 (2026-07) — recovery passphrase UI (RecoverySection).
 *
 * This section is the user-facing half of the anti-secret-loss hardening: it
 * wraps the encryption key under a passphrase and reveals the recovery code
 * ONCE. A regression here (code not shown, set not called, nudge missing)
 * silently leaves users without any total-loss recovery. Pins:
 *  - unconfigured → nudge shown; configured → badge shown
 *  - too-short / mismatched passphrases keep the save button disabled
 *  - save calls configApi.setRecovery and reveals the returned code exactly once
 *  - API failure surfaces the backend message via toast, no code block
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import { acceptConfirm, dismissConfirm } from '../../../test/confirmDialog';

const { config } = vi.hoisted(() => ({
  config: {
    getRecoveryStatus: vi.fn(),
    deleteSetAsideFile: vi.fn(),
    setRecovery: vi.fn(),
    restoreRecovery: vi.fn(),
  },
}));

vi.mock('../../../lib/api', () => ({ config }));

import { RecoverySection } from '../RecoverySection';
import { getNotifications, resetNotifications, setNotices } from '../../../lib/notifications';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}:${args.join(',')}` : key;

describe('RecoverySection', () => {
  const toast = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    config.getRecoveryStatus.mockResolvedValue({ configured: false });
  });

  afterEach(() => cleanup());

  it('shows the nudge when no passphrase is configured', async () => {
    render(<RecoverySection toast={toast} t={t} />);
    await waitFor(() => expect(screen.getByTestId('recovery-nudge')).toBeTruthy());
    expect(screen.queryByTestId('recovery-configured-badge')).toBeNull();
  });

  it('shows the configured badge (and no nudge) when already set', async () => {
    config.getRecoveryStatus.mockResolvedValue({ configured: true });
    render(<RecoverySection toast={toast} t={t} />);
    await waitFor(() => expect(screen.getByTestId('recovery-configured-badge')).toBeTruthy());
    expect(screen.queryByTestId('recovery-nudge')).toBeNull();
  });

  it('keeps save disabled for a too-short or mismatched passphrase', async () => {
    render(<RecoverySection toast={toast} t={t} />);
    const save = await screen.findByTestId('recovery-save') as HTMLButtonElement;
    expect(save.disabled).toBe(true);

    fireEvent.change(screen.getByTestId('recovery-passphrase'), { target: { value: 'short' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'short' } });
    expect(save.disabled).toBe(true); // < 8 chars

    fireEvent.change(screen.getByTestId('recovery-passphrase'), { target: { value: 'long-enough-pass' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'different-pass' } });
    expect(save.disabled).toBe(true); // mismatch
  });

  it('saves and reveals the recovery code once', async () => {
    config.setRecovery.mockResolvedValue({ recovery_code: 'KRECOV1.abc.def' });
    render(<RecoverySection toast={toast} t={t} />);

    fireEvent.change(await screen.findByTestId('recovery-passphrase'), { target: { value: 'long-enough-pass' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'long-enough-pass' } });
    fireEvent.click(screen.getByTestId('recovery-save'));

    await waitFor(() => expect(screen.getByTestId('recovery-code')).toBeTruthy());
    expect(config.setRecovery).toHaveBeenCalledWith('long-enough-pass');
    expect(screen.getByTestId('recovery-code').textContent).toBe('KRECOV1.abc.def');
    expect(toast).toHaveBeenCalledWith('settings.recovery.saved', 'success');
  });

  it('replacing an existing passphrase requires and sends the current one', async () => {
    config.getRecoveryStatus.mockResolvedValue({ configured: true });
    config.setRecovery.mockResolvedValue({ recovery_code: 'KRECOV1.new.code' });
    render(<RecoverySection toast={toast} t={t} />);

    const current = await screen.findByTestId('recovery-current');
    fireEvent.change(screen.getByTestId('recovery-passphrase'), { target: { value: 'second-long-pass' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'second-long-pass' } });
    const save = screen.getByTestId('recovery-save') as HTMLButtonElement;
    expect(save.disabled).toBe(true); // current passphrase missing

    fireEvent.change(current, { target: { value: 'first-long-pass' } });
    expect(save.disabled).toBe(false);
    fireEvent.click(save);

    await waitFor(() => expect(screen.getByTestId('recovery-code')).toBeTruthy());
    expect(config.setRecovery).toHaveBeenCalledWith('second-long-pass', 'first-long-pass');
  });

  it('does not ask for a current passphrase on first set', async () => {
    render(<RecoverySection toast={toast} t={t} />);
    await screen.findByTestId('recovery-passphrase');
    expect(screen.queryByTestId('recovery-current')).toBeNull();
  });

  it('surfaces a backend error via toast and shows no code', async () => {
    config.setRecovery.mockRejectedValue(new Error('no active encryption key'));
    render(<RecoverySection toast={toast} t={t} />);

    fireEvent.change(await screen.findByTestId('recovery-passphrase'), { target: { value: 'long-enough-pass' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'long-enough-pass' } });
    fireEvent.click(screen.getByTestId('recovery-save'));

    await waitFor(() => expect(toast).toHaveBeenCalledWith('no active encryption key', 'error'));
    expect(screen.queryByTestId('recovery-code-block')).toBeNull();
  });

  const fullStatus = (over: Record<string, unknown>) => ({
    configured: true, matches_key: true, key_locked: false, key_copies_kept: false,
    config_holds_key: false, copies: 2, stale_sources: [], invalid_sources: [],
    locked_credentials: 0, kept_recovery_blobs: 0, recovery_other_key: false, config_set_aside: null,
    rows_moved_from_files: [], file_key_moves_pending: [], file_key_rows_pending: 0, locked_file_rows: 0, undecryptable_rows: 0, recovery_unverified: false, recovery_damaged: false, credentials_unavailable: null, ...over,
  });

  it('replaces a recovery.key for another key without asking its passphrase', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ matches_key: false, recovery_other_key: true }));
    config.setRecovery.mockResolvedValue({ recovery_code: 'KRECOV1.new' });
    render(<RecoverySection toast={toast} t={t} />);
    fireEvent.change(await screen.findByTestId('recovery-passphrase'), { target: { value: 'long-enough-pass' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'long-enough-pass' } });
    expect(screen.queryByTestId('recovery-current')).toBeNull();
    fireEvent.click(screen.getByTestId('recovery-save'));
    await waitFor(() => expect(config.setRecovery).toHaveBeenCalledWith('long-enough-pass'));
  });

  it('still asks the current passphrase for a recovery.key it cannot verify', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ matches_key: false, recovery_other_key: false }));
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-current')).toBeTruthy();
  });

  it('names the cause when the stored credentials could not be loaded (C5-05)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ credentials_unavailable: 'disk full' }));
    render(<RecoverySection toast={toast} t={t} />);
    expect((await screen.findByTestId('recovery-credentials-unavailable')).textContent).toContain('disk full');
  });

  it('offers no re-encryption when kept blobs have nothing left to read (C5-05)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ kept_recovery_blobs: 1, undecryptable_rows: 0, locked_credentials: 0 }));
    render(<RecoverySection toast={toast} t={t} />);
    await screen.findByTestId('recovery-passphrase');
    expect(screen.queryByTestId('recovery-restore-cta')).toBeNull();
  });

  it('offers re-encryption when rows remain undecryptable', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ kept_recovery_blobs: 1, undecryptable_rows: 2 }));
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-restore-cta')).toBeTruthy();
  });

  it('shows a config.toml set aside at start (C5-02)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ config_set_aside: 'kept as config.toml.corrupt.1' }));
    render(<RecoverySection toast={toast} t={t} />);
    expect((await screen.findByTestId('recovery-config-set-aside')).textContent).toContain('config.toml.corrupt.1');
  });

  it('replaces a recovery.key from before 0.14.3 once confirmed (C5-07)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ matches_key: false, recovery_unverified: true }));
    config.setRecovery.mockResolvedValue({ recovery_code: 'KRECOV1.new' });
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-current')).toBeTruthy();
    fireEvent.click(screen.getByTestId('recovery-replace-unverified'));
    expect(screen.queryByTestId('recovery-current')).toBeNull();
    fireEvent.change(screen.getByTestId('recovery-passphrase'), { target: { value: 'long-enough-pass' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'long-enough-pass' } });
    fireEvent.click(screen.getByTestId('recovery-save'));
    await waitFor(() => expect(config.setRecovery).toHaveBeenCalledWith('long-enough-pass', undefined, true));
  });

  it('replaces a damaged recovery.key without its passphrase (C5-07)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ matches_key: false, recovery_damaged: true }));
    render(<RecoverySection toast={toast} t={t} />);
    await screen.findByTestId('recovery-passphrase');
    expect(screen.queryByTestId('recovery-current')).toBeNull();
  });

  it('offers re-encryption without any kept blob when rows remain undecryptable (C6-08)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ kept_recovery_blobs: 0, undecryptable_rows: 2 }));
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-restore-cta')).toBeTruthy();
  });

  it('lets a forgotten matching passphrase be replaced once confirmed (C6-09)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ matches_key: true }));
    config.setRecovery.mockResolvedValue({ recovery_code: 'KRECOV1.new' });
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-current')).toBeTruthy();
    fireEvent.click(screen.getByTestId('recovery-replace-unverified'));
    expect(screen.queryByTestId('recovery-current')).toBeNull();
    fireEvent.change(screen.getByTestId('recovery-passphrase'), { target: { value: 'long-enough-pass' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'long-enough-pass' } });
    fireEvent.click(screen.getByTestId('recovery-save'));
    await waitFor(() => expect(config.setRecovery).toHaveBeenCalledWith('long-enough-pass', undefined, true));
  });

  it('says pending file-key moves need nothing and offers no passphrase form (C7-07)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({
      file_key_moves_pending: ['3 row(s) under the key kept in config.toml.backup.1'],
      file_key_rows_pending: 3, undecryptable_rows: 3,
    }));
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-moves-pending')).toBeTruthy();
    expect(screen.queryByTestId('recovery-restore-cta')).toBeNull();
  });

  it('offers re-encryption for rows kept in a locked-secrets file (C7-02)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ locked_file_rows: 4 }));
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-restore-cta')).toBeTruthy();
  });

  it('offers the restore form, not the set form, when the key is locked', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ key_locked: true }));
    render(<RecoverySection toast={toast} t={t} />);
    await waitFor(() => expect(screen.getByTestId('recovery-locked')).toBeTruthy());
    expect(screen.getByTestId('recovery-restore-panel')).toBeTruthy();
    expect(screen.queryByTestId('recovery-save')).toBeNull();
  });

  it('warns when recovery.key does not protect the key in use, without the configured badge', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ matches_key: false }));
    render(<RecoverySection toast={toast} t={t} />);
    await waitFor(() => expect(screen.getByTestId('recovery-mismatch')).toBeTruthy());
    expect(screen.queryByTestId('recovery-configured-badge')).toBeNull();
  });

  it('names a key store holding another key', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({ stale_sources: ['keychain'] }));
    render(<RecoverySection toast={toast} t={t} />);
    await waitFor(() => expect(screen.getByTestId('recovery-stale').textContent).toContain('keychain'));
  });

  it('shows the computed warnings: invalid store, single copy, locked credentials (C3-11)', async () => {
    config.getRecoveryStatus.mockResolvedValue(fullStatus({
      matches_key: false, copies: 1, invalid_sources: ['sidecar'], locked_credentials: 2,
    }));
    render(<RecoverySection toast={toast} t={t} />);
    await waitFor(() => expect(screen.getByTestId('recovery-invalid').textContent).toContain('sidecar'));
    expect(screen.getByTestId('recovery-single-copy')).toBeTruthy();
    expect(screen.getByTestId('recovery-locked-credentials').textContent).toContain('2');
  });
  // KT-2334 — a fresh install's unprotected key: one warning, the one that acts.
  it('gives one warning for a key no passphrase protects, not three', async () => {
    config.getRecoveryStatus.mockResolvedValue({
      configured: false, key_locked: false, matches_key: false, copies: 1, config_holds_key: true,
    });
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-key-beside-data')).toBeTruthy();
    expect(screen.getByTestId('recovery-generate')).toBeTruthy();
    expect(screen.queryByTestId('recovery-single-copy')).toBeNull();
    expect(screen.queryByTestId('recovery-nudge')).toBeNull();
    cleanup();

    // Without the copy in config.toml, the copy count says it, and the nudge stays quiet.
    config.getRecoveryStatus.mockResolvedValue({
      configured: false, key_locked: false, matches_key: false, copies: 1, config_holds_key: false,
    });
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-single-copy')).toBeTruthy();
    expect(screen.queryByTestId('recovery-nudge')).toBeNull();
  });

  // KT-1594
  it('flags a key stored beside its data', async () => {
    config.getRecoveryStatus.mockResolvedValue({ configured: false, key_locked: false, config_holds_key: true });
    render(<RecoverySection toast={toast} t={t} />);
    expect(await screen.findByTestId('recovery-key-beside-data')).toBeTruthy();
  });

  // KT-1686
  it('says a key beside its data in plain words, the technical detail collapsed', async () => {
    config.getRecoveryStatus.mockResolvedValue({ configured: false, key_locked: false, config_holds_key: true });
    render(<RecoverySection toast={toast} t={t} />);
    const block = await screen.findByTestId('recovery-key-beside-data');
    expect(block.textContent).toContain('notif.protect.title');
    const details = screen.getByTestId('recovery-key-beside-data-details') as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(details.textContent).toContain('keyLocked.keyBesideData');
  });

  it('writes a phrase, and stores it only once the owner says it is kept', async () => {
    resetNotifications();
    setNotices('key', [{ id: 'beside-data', kind: 'key_beside_data', category: 'kronn' }]);
    config.getRecoveryStatus.mockResolvedValue({ configured: false, key_locked: false, config_holds_key: true });
    config.setRecovery.mockResolvedValue({ recovery_code: 'CODE-1234' });
    render(<RecoverySection toast={toast} t={t} />);
    fireEvent.click(await screen.findByTestId('recovery-generate'));
    const phrase = screen.getByTestId('recovery-generated-phrase').textContent!;
    expect(phrase).toMatch(/^([a-z2-9]{5}-){4}[a-z2-9]{5}$/);
    expect(config.setRecovery).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('recovery-generated-stored'));
    await waitFor(() => expect(config.setRecovery).toHaveBeenCalledWith(phrase));
    await waitFor(() => expect(screen.queryByTestId('recovery-generated')).toBeNull());
    expect(document.body.textContent).toContain('CODE-1234');
    expect(document.body.textContent).not.toContain(phrase);
    expect(screen.queryByTestId('recovery-generate')).toBeNull();
    expect(getNotifications().notices).toHaveLength(0);
  });

  it('keeps the phrase on screen and the notice in place when the backend refuses', async () => {
    resetNotifications();
    setNotices('key', [{ id: 'beside-data', kind: 'key_beside_data', category: 'kronn' }]);
    config.getRecoveryStatus.mockResolvedValue({ configured: false, key_locked: false, config_holds_key: true });
    config.setRecovery.mockRejectedValue(new Error('disk full'));
    render(<RecoverySection toast={toast} t={t} />);
    fireEvent.click(await screen.findByTestId('recovery-generate'));
    fireEvent.click(screen.getByTestId('recovery-generated-stored'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('disk full', 'error'));
    expect(screen.getByTestId('recovery-generated-phrase')).toBeTruthy();
    expect(getNotifications().notices).toHaveLength(1);
  });

  it('says the phrase is active, not to create one, once it protects the key in use', async () => {
    config.getRecoveryStatus.mockResolvedValue({ configured: true, matches_key: true, key_locked: false, config_holds_key: true });
    render(<RecoverySection toast={toast} t={t} />);
    expect((await screen.findByTestId('recovery-key-beside-data-body')).textContent).toBe('settings.recovery.phraseActive');
  });

  it('drops the advice of the bell and a phrase Kronn wrote when a typed passphrase is saved', async () => {
    resetNotifications();
    setNotices('key', [{ id: 'beside-data', kind: 'key_beside_data', category: 'kronn' }]);
    config.getRecoveryStatus.mockResolvedValue({ configured: false, key_locked: false, config_holds_key: true });
    config.setRecovery.mockResolvedValue({ recovery_code: 'CODE-1234' });
    render(<RecoverySection toast={toast} t={t} />);
    fireEvent.click(await screen.findByTestId('recovery-generate'));
    fireEvent.change(screen.getByTestId('recovery-passphrase'), { target: { value: 'a long passphrase' } });
    fireEvent.change(screen.getByTestId('recovery-confirm'), { target: { value: 'a long passphrase' } });
    fireEvent.click(screen.getByTestId('recovery-save'));
    await waitFor(() => expect(config.setRecovery).toHaveBeenCalledWith('a long passphrase'));
    await waitFor(() => expect(getNotifications().notices).toHaveLength(0));
    expect(screen.queryByTestId('recovery-generated')).toBeNull();
  });

  it('says the phrase is active when the answer was lost after the backend stored it', async () => {
    resetNotifications();
    setNotices('key', [{ id: 'beside-data', kind: 'key_beside_data', category: 'kronn' }]);
    config.getRecoveryStatus
      .mockResolvedValueOnce({ configured: false, key_locked: false, config_holds_key: true })
      .mockResolvedValue({ configured: true, matches_key: true, key_locked: false, config_holds_key: true });
    config.setRecovery.mockRejectedValue(new Error('Failed to fetch'));
    render(<RecoverySection toast={toast} t={t} />);
    fireEvent.click(await screen.findByTestId('recovery-generate'));
    fireEvent.click(screen.getByTestId('recovery-generated-stored'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('settings.recovery.codeNotShown', 'error'));
    expect(screen.queryByTestId('recovery-generated')).toBeNull();
    expect(getNotifications().notices).toHaveLength(0);
  });

  it('forgets a phrase Kronn wrote on Cancel, without storing it', async () => {
    config.getRecoveryStatus.mockResolvedValue({ configured: false, key_locked: false, config_holds_key: true });
    render(<RecoverySection toast={toast} t={t} />);
    fireEvent.click(await screen.findByTestId('recovery-generate'));
    fireEvent.click(screen.getByTestId('recovery-generated-cancel'));
    expect(screen.queryByTestId('recovery-generated')).toBeNull();
    expect(config.setRecovery).not.toHaveBeenCalled();
  });

  it('offers no generated phrase when one is already configured', async () => {
    config.getRecoveryStatus.mockResolvedValue({ configured: true, matches_key: true, key_locked: false, config_holds_key: true });
    render(<RecoverySection toast={toast} t={t} />);
    await screen.findByTestId('recovery-key-beside-data');
    expect(screen.queryByTestId('recovery-generate')).toBeNull();
  });

  it('lists the credentials still in clear, by name', async () => {
    config.getRecoveryStatus.mockResolvedValue({
      configured: false,
      clear_credentials: [
        { kind: 'provider_key', name: 'Anthropic', provider: 'anthropic', verified: false },
        { kind: 'auth_token', name: '', provider: '', verified: true },
      ],
    });
    render(<RecoverySection toast={toast} t={t} />);
    const list = await screen.findByTestId('recovery-clear-credentials');
    expect(list.textContent).toContain('Anthropic');
    expect(list.textContent).toContain('settings.recovery.authToken');
    expect(list.textContent).toContain('settings.recovery.clearUnverified');
  });

  const setAside = (deletable: boolean, blocker: string | null) => ({
    configured: false,
    set_aside_files: [{
      name: 'config.toml.corrupt.1',
      credentials: [{ kind: 'auth_token', name: '', provider: '', verified: deletable }],
      holds_key: false,
      deletable,
      blocker,
    }],
  });

  it('keeps the delete button disabled until every credential is verified', async () => {
    config.getRecoveryStatus.mockResolvedValue(setAside(false, 'unverified'));
    render(<RecoverySection toast={toast} t={t} />);
    const button = await screen.findByTestId('recovery-set-aside-delete-config.toml.corrupt.1') as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(screen.getByTestId('recovery-set-aside-blocker-config.toml.corrupt.1').textContent)
      .toBe('settings.recovery.blocker.unverified');
    fireEvent.click(button);
    expect(config.deleteSetAsideFile).not.toHaveBeenCalled();
  });

  it('deletes a verified set-aside file after a confirmation, then refreshes', async () => {
    config.getRecoveryStatus.mockResolvedValueOnce(setAside(true, null)).mockResolvedValue({ configured: false, set_aside_files: [] });
    config.deleteSetAsideFile.mockResolvedValue(undefined);
    render(<RecoverySection toast={toast} t={t} />);
    const button = await screen.findByTestId('recovery-set-aside-delete-config.toml.corrupt.1') as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    // KT-1925 — red, and asked in a ConfirmDialog.
    expect(button).toHaveAttribute('data-variant', 'danger');
    fireEvent.click(button);
    await acceptConfirm();
    await waitFor(() => expect(config.deleteSetAsideFile).toHaveBeenCalledWith('config.toml.corrupt.1'));
    await waitFor(() => expect(screen.queryByTestId('recovery-set-aside-files')).toBeNull());
  });

  it('does nothing when the confirmation is declined, and shows a refusal from the backend', async () => {
    config.getRecoveryStatus.mockResolvedValue(setAside(true, null));
    render(<RecoverySection toast={toast} t={t} />);
    const button = await screen.findByTestId('recovery-set-aside-delete-config.toml.corrupt.1');
    fireEvent.click(button);
    await dismissConfirm();
    expect(config.deleteSetAsideFile).not.toHaveBeenCalled();

    config.deleteSetAsideFile.mockRejectedValue(new Error('1 credential(s) in the file are not in the encrypted store'));
    fireEvent.click(button);
    await acceptConfirm();
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('not in the encrypted store'), 'error'));
  });
});
