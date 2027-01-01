import { useState } from 'react';
import { Loader2 } from 'lucide-react';
import './ui/visuallyHidden.css';
import { useT } from '../lib/I18nContext';
import { formatResourceDate } from '../lib/formatResourceDate';
import { splitPath } from '../lib/repositoryResourceRows';
import type { BundleCopyUpdate, RepositoryBundle } from '../types/generated';

interface Props {
  bundles: RepositoryBundle[];
  busyPath: string | null;
  onImport: (bundle: RepositoryBundle) => void;
  onOpenCopy: (bundle: RepositoryBundle) => void;
  /** Rewrites the copy of a workflow bundle that moved since its import. */
  onUpdate?: (bundle: RepositoryBundle, mode: BundleCopyUpdate) => void;
  /** Writes the version of this Kronn over the bundle, where it sits. Absent when Kronn may not write there. */
  onPublish?: (bundle: RepositoryBundle, overwrite: boolean) => void;
}

/** A workflow copy whose bundle moved can be rewritten from it; an Artifact's
 *  copy cannot yet, its children are not tracked (#953). */
function updatable(bundle: RepositoryBundle): boolean {
  return bundle.kind === 'workflow' && !!bundle.target_id
    && (bundle.status === 'repository_newer' || bundle.status === 'conflict');
}

function publishable(bundle: RepositoryBundle): boolean {
  return !!bundle.target_id && (bundle.status === 'kronn_newer' || bundle.status === 'conflict');
}

type Side = 'update' | 'publish';

/** A confirmation belongs to one copy's conflict with one repository revision:
 *  a row of another project at the same path, a newer commit, or a row no
 *  longer in conflict does not inherit it. */
const confirmKey = (bundle: RepositoryBundle, side: Side) =>
  JSON.stringify([side, bundle.target_id ?? null, bundle.repository_fingerprint, bundle.path]);

/** KT-2202 — export files committed anywhere in the repository: imported
 *  once, then each side's changes since that import show in the sync column. */
export function RepositoryBundleTable({ bundles, busyPath, onImport, onOpenCopy, onUpdate, onPublish }: Props) {
  const { t, locale } = useT();
  const title = t('projects.repositoryResources.bundles.title');
  // The row whose action would replace changes of the other side, until confirmed.
  const [confirming, setConfirming] = useState<string | null>(null);
  return (
    <div className="rr-table rr-bundles" role="table" aria-label={title} data-testid="repository-bundles">
      {/* The repository table above already shows these columns. */}
      <div className="rr-head ui-visually-hidden" role="row">
        <span role="columnheader" aria-hidden="true" />
        <span role="columnheader">{t('projects.repositoryResources.columns.repository')}</span>
        <span role="columnheader">{t('projects.repositoryResources.columns.sync')}</span>
        <span role="columnheader">{t('projects.repositoryResources.columns.kronn')}</span>
        <span role="columnheader">{t('projects.repositoryResources.columns.action')}</span>
      </div>
      <div role="rowgroup" aria-label={title}>
        <h3 role="presentation">{title} <span>{bundles.length}</span></h3>
        <div className="rr-section-hint" role="presentation">
          <span>{t('projects.repositoryResources.bundles.hint')}</span>
        </div>
        {bundles.map(bundle => {
          const { head, tail } = splitPath(bundle.path);
          const imported = bundle.status !== 'repository_only' && bundle.target_id;
          const sides: Side[] = [
            ...(onUpdate && updatable(bundle) ? ['update' as const] : []),
            ...(onPublish && publishable(bundle) ? ['publish' as const] : []),
          ];
          const asking = bundle.status === 'conflict' ? sides.find(side => confirming === confirmKey(bundle, side)) : undefined;
          const act = (side: Side, overwrite: boolean) => {
            if (side === 'update') onUpdate?.(bundle, overwrite ? 'overwrite' : 'if_unchanged');
            else onPublish?.(bundle, overwrite);
          };
          const question = asking === 'publish'
            ? t('projects.repositoryResources.bundles.publishQuestion')
            : t('projects.repositoryResources.bundles.overwriteQuestion');
          return (
            <div key={bundle.path} className="rr-row" role="row" data-state={bundle.status} data-kind={bundle.kind}>
              <div className="rr-cell rr-cell-select" role="cell" />
              <div className="rr-cell rr-cell-repository" role="cell">
                <span className="rr-name"><strong>{bundle.name}</strong></span>
                <span className="rr-path">
                  <code title={bundle.path}>
                    <span className="rr-path-head">{head}</span>
                    <span className="rr-path-tail">{tail}</span>
                  </code>
                </span>
              </div>
              <div className="rr-cell rr-cell-sync" role="cell">
                <span className="rr-pill" data-state={bundle.status}>
                  {t(`projects.repositoryResources.status.${bundle.status}`)}
                </span>
                {bundle.uncommitted && <small>{t('projects.repositoryResources.bundles.uncommitted')}</small>}
              </div>
              <div className="rr-cell rr-cell-kronn" role="cell">
                <span>
                  {imported
                    ? t('projects.repositoryResources.bundles.imported')
                    : t('projects.repositoryResources.bundles.notImported')}
                </span>
                {imported && bundle.imported_at && <small>{formatResourceDate(bundle.imported_at, locale)}</small>}
              </div>
              <div className="rr-cell rr-cell-action" role="cell">
                {imported ? (
                  <>
                    {!asking && sides.map(side => (
                      <button
                        key={side}
                        type="button"
                        className="rr-action"
                        data-action={side}
                        disabled={busyPath !== null}
                        aria-label={side === 'update'
                          ? t('projects.repositoryResources.bundles.updateNamed', bundle.name)
                          : t('projects.repositoryResources.bundles.publishNamed', bundle.name)}
                        onClick={() => {
                          if (bundle.status === 'conflict') setConfirming(confirmKey(bundle, side));
                          else act(side, false);
                        }}
                      >
                        {busyPath === bundle.path && <Loader2 size={13} className="animate-spin" aria-hidden="true" />}
                        {side === 'update'
                          ? t('projects.repositoryResources.action.update_kronn')
                          : t('projects.repositoryResources.action.publish')}
                      </button>
                    ))}
                    {asking && (
                      <span className="rr-confirm" role="group" aria-label={question}>
                        <span>{question}</span>
                        <button
                          type="button"
                          className="rr-action"
                          data-action="overwrite"
                          onClick={() => { setConfirming(null); act(asking, true); }}
                        >
                          {t('projects.repositoryResources.bundles.overwrite')}
                        </button>
                        <button type="button" className="rr-view" onClick={() => setConfirming(null)}>
                          {t('imp.cancel')}
                        </button>
                      </span>
                    )}
                    <button type="button" className="rr-view" onClick={() => onOpenCopy(bundle)}>
                      {t('projects.repositoryResources.bundles.open')}
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    className="rr-action"
                    data-action="import"
                    disabled={busyPath !== null}
                    aria-label={t('projects.repositoryResources.bundles.importNamed', bundle.name)}
                    onClick={() => onImport(bundle)}
                  >
                    {busyPath === bundle.path && <Loader2 size={13} className="animate-spin" aria-hidden="true" />}
                    {t('projects.repositoryResources.action.import')}
                  </button>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
