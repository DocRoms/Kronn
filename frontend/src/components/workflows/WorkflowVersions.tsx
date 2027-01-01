import { useEffect, useState } from 'react';
import { ChevronDown, ChevronRight, Trash2 } from 'lucide-react';
import { workflows as workflowsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { localizeAutoDisableAuthor } from '../../lib/autoDisableReason';
import { localizedRefusal } from '../../lib/userError';
import { revisionFiles } from '../../lib/workflowChanges';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import type { Workflow, WorkflowRevision, WorkflowRevisionSummary } from '../../types/generated';
import { SidePanelHeaderSlot } from '../SidePanelHeaderSlot';
import { Button } from '../ui/Button';
import { DiffViewer } from '../ui/DiffViewer';
import { IconButton } from '../ui/IconButton';
import { LoadingState } from '../ui/LoadingState';
import { Pagination } from '../ui/Pagination';
import { Tabs } from '../ui/Tabs';
import { useConfirm } from '../ui/useConfirm';
import '../VersionHistory.css';
import './WorkflowVersions.css';

const PAGE_SIZE = 20;

interface Props {
  workflowId: string;
  /** When the workflow was last saved: the list is read again after a save. */
  savedAt: string;
  onRestored: (workflow: Workflow) => void;
}

/** What a version changed, or how it differs from the workflow as it is now. */
function Comparison({ workflowId, version, previous, current }: {
  workflowId: string; version: number; previous: number | null; current: number;
}) {
  const { t, tp, locale } = useT();
  const [side, setSide] = useState(previous === null ? 'current' : 'previous');
  const other = side === 'previous' ? previous ?? current : current;
  const key = `${version}:${other}`;
  const [read, setRead] = useState<{ key: string; pair?: [WorkflowRevision, WorkflowRevision]; error?: string } | null>(null);

  useEffect(() => {
    let live = true;
    Promise.all([workflowsApi.revision(workflowId, Math.min(version, other)), workflowsApi.revision(workflowId, Math.max(version, other))]).then(
      pair => { if (live) setRead({ key, pair }); },
      (cause: unknown) => { if (live) setRead({ key, error: localizedRefusal(cause, t, tp, locale) }); },
    );
    return () => { live = false; };
  }, [workflowId, version, other, key, t, tp, locale]);

  const shown = read?.key === key ? read : null;
  const files = shown?.pair ? revisionFiles(...shown.pair) : [];
  return (
    <div className="wf-versions-compare">
      {previous !== null && version !== current && (
        <Tabs
          size="sm"
          label={t('wf.versions.compare')}
          value={side}
          onChange={setSide}
          tabs={[
            { id: 'previous', label: t('wf.versions.withPrevious') },
            { id: 'current', label: t('wf.versions.withCurrent') },
          ]}
        />
      )}
      {!shown && <LoadingState size="sm" message={t('common.loading')} />}
      {shown?.error && <p className="qph-error" role="alert">{shown.error}</p>}
      {shown?.pair && (files.length > 0
        ? <DiffViewer files={files} label={t('wf.versions.name', version)} maxHeight="md" />
        : <p className="qph-empty">{t('wf.versions.same')}</p>)}
    </div>
  );
}

/** KT-2522 — every saved version of a workflow: who made it, what it changed, and a way back. */
export function WorkflowVersions({ workflowId, savedAt, onRestored }: Props) {
  const { t, tp, locale } = useT();
  const { confirm, dialog } = useConfirm();
  const [versions, setVersions] = useState<WorkflowRevisionSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const [page, setPage] = useState(1);
  const [open, setOpen] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    workflowsApi.revisions(workflowId).then(
      list => { if (live) setVersions(list); },
      (cause: unknown) => { if (live) setError(localizedRefusal(cause, t, tp, locale)); },
    );
    return () => { live = false; };
  }, [workflowId, savedAt, round, t, tp, locale]);

  const change = useAsyncGuard(async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
      setOpen(null);
      setRound(previous => previous + 1);
    } catch (cause) {
      setError(localizedRefusal(cause, t, tp, locale));
    } finally {
      setBusy(false);
    }
  });

  const restore = async (version: number) => {
    if (await confirm({
      title: t('wf.versions.restoreTitle', version),
      message: t('wf.versions.restoreMessage'),
      confirmLabel: t('wf.versions.restore'),
      tone: 'primary',
    })) void change(async () => { onRestored(await workflowsApi.restoreRevision(workflowId, version)); setPage(1); });
  };
  const remove = async (version: number) => {
    if (await confirm({
      title: t('wf.versions.deleteTitle', version),
      message: t('wf.versions.deleteMessage'),
      confirmLabel: t('common.delete'),
    })) void change(() => workflowsApi.deleteRevision(workflowId, version));
  };

  const current = versions?.[0]?.revision ?? 0;
  const last = Math.max(1, Math.ceil((versions?.length ?? 0) / PAGE_SIZE));
  const from = (Math.min(page, last) - 1) * PAGE_SIZE;
  const madeBy = (version: WorkflowRevisionSummary) =>
    t(`wf.versions.by.${version.author_kind}`, localizeAutoDisableAuthor(version.author ?? 'an agent', t));

  return (
    <div className="qph-panel" data-testid="workflow-versions">
      {dialog}
      <SidePanelHeaderSlot meta={versions ? <span>{versions.length}</span> : undefined} standalone={null} />
      {error && <p className="qph-error" role="alert">{error}</p>}
      {!versions && !error && <LoadingState size="sm" message={t('common.loading')} />}
      <div className="qph-versions">
        {versions?.slice(from, from + PAGE_SIZE).map((version, index) => {
          const isOpen = open === version.revision;
          const previous = versions[from + index + 1]?.revision ?? null;
          const isCurrent = version.revision === current;
          const comparable = previous !== null || !isCurrent;
          return (
            <div key={version.id} className="qph-version-card" data-active={isOpen} data-current={isCurrent} data-testid={`workflow-version-${version.revision}`}>
              <div className="qph-version-card-header-row">
                <button
                  type="button"
                  className="qph-version-card-header"
                  aria-expanded={isOpen}
                  aria-label={t('wf.versions.name', version.revision)}
                  disabled={!comparable}
                  onClick={() => setOpen(isOpen ? null : version.revision)}
                >
                  {comparable && (isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />)}
                  <span className="qph-version-tag">v{version.revision}</span>
                  {isCurrent && <span className="qph-version-current-pill">{t('wf.versions.current')}</span>}
                  <span className="qph-version-date">{new Date(version.created_at).toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'short' })}</span>
                </button>
                {!isCurrent && (
                  <IconButton
                    size="sm"
                    label={t('wf.versions.delete', version.revision)}
                    icon={<Trash2 size={12} />}
                    disabled={busy}
                    onClick={() => void remove(version.revision)}
                  />
                )}
              </div>
              <p className="wf-versions-facts">
                {[
                  madeBy(version),
                  version.restored_from == null ? null : t('wf.versions.restoredFrom', version.restored_from),
                  previous === null ? t('wf.versions.first') : tp('wf.versions.files', version.changed.length),
                  version.runs > 0 ? tp('wf.versions.runs', version.runs) : null,
                ].filter(Boolean).join(' · ')}
              </p>
              {isOpen && (
                <>
                  <Comparison workflowId={workflowId} version={version.revision} previous={previous} current={current} />
                  {!isCurrent && (
                    <Button size="sm" disabled={busy} onClick={() => void restore(version.revision)}>{t('wf.versions.restore')}</Button>
                  )}
                </>
              )}
            </div>
          );
        })}
      </div>
      {versions && versions.length > PAGE_SIZE && (
        <Pagination label={t('wf.versions.title')} page={Math.min(page, last)} pageSize={PAGE_SIZE} total={versions.length} onPage={setPage} />
      )}
    </div>
  );
}
