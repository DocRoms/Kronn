import { describe, it, expect, vi, beforeEach } from 'vitest';
import { exportAndDownload } from '../exportDownload';

describe('exportAndDownload', () => {
  const t = (k: string) => k;
  beforeEach(() => {
    URL.createObjectURL = vi.fn(() => 'blob:x');
    URL.revokeObjectURL = vi.fn();
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  });

  it('shows a toast for the export warning header', async () => {
    const toast = vi.fn();
    await exportAndDownload(async () => ({ blob: new Blob(['z']), warning: 'no-recovery-passphrase' }), toast, t);
    expect(toast).toHaveBeenCalledWith('config.exportNoRecoveryWarning', 'error');
  });

  it('shows no toast without a warning', async () => {
    const toast = vi.fn();
    await exportAndDownload(async () => ({ blob: new Blob(['z']), warning: null }), toast, t);
    expect(toast).not.toHaveBeenCalled();
  });

  it('shows one toast per warning, locked-secrets files included (CF-09)', async () => {
    const toast = vi.fn();
    await exportAndDownload(async () => ({ blob: new Blob(['z']), warning: 'no-recovery-passphrase,locked-secrets-not-exported' }), toast, t);
    expect(toast).toHaveBeenCalledWith('config.exportNoRecoveryWarning', 'error');
    expect(toast).toHaveBeenCalledWith('config.exportLockedSecretsWarning', 'error');
  });

  it('says when files of the library are not in the archive', async () => {
    const toast = vi.fn();
    await exportAndDownload(async () => ({ blob: new Blob(['z']), warning: 'library-files-missing' }), toast, t);
    expect(toast).toHaveBeenCalledWith('config.exportLibraryWarning', 'error');
  });
});
