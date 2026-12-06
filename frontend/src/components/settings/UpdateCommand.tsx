// KT-1956 — the update pill and popup of a CLI Kronn uses (RTK, ccusage).
// The command comes from the backend, read from where the executable
// resolves; without one, the popup says so instead of guessing.
import { ArrowUpCircle, Copy } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { Button } from '../ui/Button';
import { Dialog } from '../ui/Dialog';

export interface UpdateRelease {
  /** The CLI's name as written in the sentences, e.g. "RTK". */
  tool: string;
  installed: string;
  latest: string | null;
  /** The last release check failed: `latest` is only the last one known. */
  checkError: string | null;
  command: string | null;
}

export function UpdatePill({ release, onOpen, testId }: { release: UpdateRelease; onOpen: () => void; testId: string }) {
  const { t } = useT();
  const latest = release.latest ?? '?';
  return (
    <button
      type="button"
      className="set-compression-update-pill"
      data-unconfirmed={release.checkError ? 'true' : undefined}
      data-testid={testId}
      onClick={onOpen}
      aria-label={t('config.update.aria', release.tool, release.installed, latest)}
      title={t('config.update.tooltip', release.tool, release.installed, latest)}
    >
      <ArrowUpCircle size={10} />
      <span>{t(release.checkError ? 'config.update.pillUnconfirmed' : 'config.update.pill', latest)}</span>
    </button>
  );
}

export function UpdateCommandModal({ release, onClose }: { release: UpdateRelease; onClose: () => void }) {
  const { t } = useT();
  const { command } = release;
  return (
    <Dialog open onClose={onClose} size="sm" title={t('config.update.modalTitle', release.tool)} data-testid="update-command-dialog">
      <div className="set-update-body">
        <p>{t('config.update.modalBody', release.installed, release.latest ?? '?')}</p>
        {release.checkError && (
          <p role="status" className="set-compression-update-unconfirmed">
            {t('config.update.unconfirmed', release.checkError)}
          </p>
        )}
        {command ? (
          <>
            <div className="set-compression-install-label">{t('config.update.command')}</div>
            <pre className="set-compression-install-cmd">{command}</pre>
            <Button
              variant="ghost"
              size="sm"
              icon={<Copy size={12} />}
              onClick={() => navigator.clipboard.writeText(command).catch(() => {})}
            >
              {t('common.copy')}
            </Button>
          </>
        ) : (
          <p>{t('config.update.noCommand', release.tool)}</p>
        )}
      </div>
    </Dialog>
  );
}
