// KT-1900 — the history of a Quick Prompt opened from another object (an
// Artifact's resources): its button and the shared Drawer. The Quick Prompt's
// own detail shows the same history in its Versions panel.
import { useEffect, useState } from 'react';
import { History } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { quickPrompts as quickPromptsApi } from '../lib/api';
import { Button } from './ui/Button';
import { Drawer } from './ui/Drawer';
import { QPVersionHistory } from './QPVersionHistory';

interface Props {
  qpId: string;
  qpName: string;
  /** Bumped by the parent when the QP is updated; triggers a refetch. */
  refreshTrigger?: number;
}

export default function QPHistoryDrawer({ qpId, qpName, refreshTrigger }: Props) {
  const { t, tp } = useT();
  const [open, setOpen] = useState(false);
  // The count on the button: every QP has at least v1, so the button always shows.
  const [versionCount, setVersionCount] = useState<number | null>(null);
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const hist = await quickPromptsApi.history(qpId);
        if (!cancelled) setVersionCount((hist ?? []).length);
      } catch {
        if (!cancelled) setVersionCount(0);
      }
    })();
    return () => { cancelled = true; };
  }, [qpId, refreshTrigger]);

  return (
    <>
      <Button
        size="sm"
        icon={<History />}
        data-testid="qp-history-toggle"
        onClick={() => setOpen(true)}
        title={t('qp.history.openTitle', qpName)}
      >
        {versionCount == null ? '…' : tp('qp.history.openLabel', versionCount)}
      </Button>
      <Drawer
        open={open}
        onClose={() => setOpen(false)}
        title={t('qp.history.drawerTitle', qpName)}
        size="md"
        data-testid="qp-history-drawer"
      >
        <QPVersionHistory
          qpId={qpId}
          {...(refreshTrigger === undefined ? {} : { refreshTrigger })}
          onCountChange={setVersionCount}
        />
      </Drawer>
    </>
  );
}
