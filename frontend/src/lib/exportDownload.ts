// Settings → Export: download the archive and say what it lacks (KT-1007):
// encrypted secrets exported without recovery data cannot be read elsewhere.
import type { ToastFn } from '../hooks/useToast';
import { isStrongDeclined } from './strongConfirm';

type T = (key: string, ...args: (string | number)[]) => string;

const WARNINGS: Record<string, string> = {
  'no-recovery-passphrase': 'config.exportNoRecoveryWarning',
  'key-locked': 'config.exportKeyLockedWarning',
  'recovery-not-bundled': 'config.exportRecoveryWarning',
  'locked-secrets-not-exported': 'config.exportLockedSecretsWarning',
  'library-files-missing': 'config.exportLibraryWarning',
  'artifact-files-missing': 'config.exportArtifactsWarning',
};

export async function exportAndDownload(
  exportData: () => Promise<{ blob: Blob; warning: string | null }>,
  toast: ToastFn,
  t: T,
): Promise<void> {
  try {
    const { blob, warning } = await exportData();
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `kronn-export-${new Date().toISOString().slice(0, 10)}.zip`;
    a.click();
    URL.revokeObjectURL(url);
    for (const w of (warning ?? '').split(',').map(s => s.trim()).filter(Boolean)) {
      toast(t(WARNINGS[w] ?? 'config.exportRecoveryWarning'), 'error');
    }
  } catch (err) {
    // The owner closed the code dialog: nothing was exported, nothing to report.
    if (isStrongDeclined(err)) return;
    toast(err instanceof Error ? err.message : String(err), 'error');
  }
}
