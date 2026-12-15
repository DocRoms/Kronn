import { useEffect, useState } from 'react';
import { workflows as workflowsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { localizedRefusal } from '../../lib/userError';
import { requireIsolationAndEnable } from '../../lib/workflowIsolation';
import { approveShownLines } from '../../lib/approveShownLines';
import { navigateAppTab } from '../../lib/live-page-navigation';
import { automationPath, isStandalonePath, workflowPath } from '../../lib/routes';
import type { AutoDisabledWorkflow } from '../../types/generated';
import { AutoDisabledReview } from './AutoDisabledReview';

interface Props {
  /** The workflows this place runs; those Kronn disabled on its own are reviewed here. */
  workflowIds: readonly string[];
  /** The banner's words for `count` disabled workflows. */
  banner: (count: number) => string;
  /** Called once workflows were enabled here. */
  onEnabled?: () => void;
}

/** A standalone Page keeps running: Automation opens in a new tab. */
function openInApp(path: string) {
  if (isStandalonePath(window.location.pathname)) window.open(path, '_blank', 'noopener,noreferrer');
  else navigateAppTab(path);
}

/**
 * KT-2324 — Automation's review of the workflows Kronn disabled on its own,
 * limited to those of one Artifact or one action, where their launch fails.
 * Nothing is enabled without a human's click.
 */
export function DisabledWorkflowsReview({ workflowIds, banner, onEnabled }: Props) {
  const { t, tp, locale } = useT();
  const [loaded, setLoaded] = useState<{ key: string; items: AutoDisabledWorkflow[] }>({ key: '', items: [] });
  const [round, setRound] = useState(0);
  const [status, setStatus] = useState<string | null>(null);
  const key = [...new Set(workflowIds)].sort().join('\n');

  useEffect(() => {
    if (!key) return;
    let live = true;
    const ids = new Set(key.split('\n'));
    Promise.resolve().then(() => workflowsApi.autoDisabled()).then(all => {
      if (!live) return;
      // A listed workflow's sub-workflows are reviewed with it.
      const subs = new Set(all.filter(item => ids.has(item.id)).flatMap(item => item.sub_workflow_ids));
      setLoaded({ key, items: all.filter(item => ids.has(item.id) || subs.has(item.id)) });
    }).catch(() => {
      // The launch still says why it fails; only the review is missing.
      if (live) setLoaded({ key, items: [] });
    });
    return () => { live = false; };
  }, [key, round]);
  const items = loaded.key === key ? loaded.items : [];

  const settle = (text: string) => {
    setStatus(text);
    setRound(previous => previous + 1);
    onEnabled?.();
  };

  const disabled = items.filter(item => !item.enabled).length;
  const statusLine = status && <p className="wf-auto-disabled-status" role="status">{status}</p>;
  if (disabled === 0) return statusLine || null;
  return (
    <div data-testid="disabled-workflows-review">
      <AutoDisabledReview
        items={items}
        bannerText={banner(disabled)}
        detailsLabel={t('wf.autoDisabled.reviewAndEnable')}
        onOpen={id => openInApp(workflowPath(id))}
        onEdit={id => openInApp(automationPath({ tab: 'workflows', resourceId: id, editor: 'edit' }))}
        onReenable={async ids => {
          try {
            await workflowsApi.reenable(ids);
            settle(tp('wf.autoDisabled.reenabled', ids.length));
          } catch (cause) {
            setStatus(localizedRefusal(cause, t, tp, locale));
          }
        }}
        onRequireIsolation={async id => {
          try {
            await requireIsolationAndEnable(id);
            settle(tp('wf.autoDisabled.reenabled', 1));
          } catch (cause) {
            setStatus(localizedRefusal(cause, t, tp, locale));
            setRound(previous => previous + 1);
          }
        }}
        onApprove={async (lines, ids) => {
          try {
            const outcome = await approveShownLines(lines, ids);
            settle(outcome === 'changed' ? t('wf.autoDisabled.changed') : tp('wf.autoDisabled.approvedToast', lines.length));
          } catch (cause) {
            setStatus(localizedRefusal(cause, t, tp, locale));
          }
        }}
      />
      {statusLine}
    </div>
  );
}
