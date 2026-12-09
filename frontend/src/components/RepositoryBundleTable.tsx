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
}

/** A workflow copy whose bundle moved can be rewritten from it; an Artifact's
 *  copy cannot yet, its children are not tracked (#953). */
function updatable(bundle: RepositoryBundle): boolean {
  return bundle.kind === 'workflow' && !!bundle.target_id
    && (bundle.status === 'repository_newer' || bundle.status === 'conflict');
}

/** A confirmation belongs to one copy's conflict with one repository revision:
 *  a row of another project at the same path, a newer commit, or a row no
 *  longer in conflict does not inherit it. */
const confirmKey = (bundle: RepositoryBundle) =>
  JSON.stringify([bundle.target_id ?? null, bundle.repository_fingerprint, bundle.path]);

/** KT-2202 — export files committed anywhere in the repository: imported
 *  once, then each side's changes since that import show in the sync column. */
export function RepositoryBundleTable({ bundles, busyPath, onImport, onOpenCopy, onUpdate }: Props) {
  const { t, locale } = useT();
  const title = t('projects.repositoryResources.bundles.title');
  // The row whose update would replace changes made in Kronn, until confirmed.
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
          const update = onUpdate && updatable(bundle);
          const asking = bundle.status === 'conflict' && confirming === confirmKey(bundle);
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
                    {update && !asking && (
                      <button
                        type="button"
                        className="rr-action"
                        data-action="update"
                        aria-label={t('projects.repositoryResources.bundles.updateNamed', bundle.name)}
                        onClick={() => {
                          if (bundle.status === 'conflict') setConfirming(confirmKey(bundle));
                          else onUpdate?.(bundle, 'if_unchanged');
                        }}
                      >
                        {t('projects.repositoryResources.action.update_kronn')}
                      </button>
                    )}
                    {update && asking && (
                      <span className="rr-confirm" role="group" aria-label={t('projects.repositoryResources.bundles.overwriteQuestion')}>
                        <span>{t('projects.repositoryResources.bundles.overwriteQuestion')}</span>
                        <button
                          type="button"
                          className="rr-action"
                          data-action="overwrite"
                          onClick={() => { setConfirming(null); onUpdate?.(bundle, 'overwrite'); }}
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
