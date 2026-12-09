import { Loader2 } from 'lucide-react';
import './ui/visuallyHidden.css';
import { useT } from '../lib/I18nContext';
import { formatResourceDate } from '../lib/formatResourceDate';
import { splitPath } from '../lib/repositoryResourceRows';
import type { RepositoryBundle } from '../types/generated';

interface Props {
  bundles: RepositoryBundle[];
  busyPath: string | null;
  onImport: (bundle: RepositoryBundle) => void;
  onOpenCopy: (bundle: RepositoryBundle) => void;
}

/** KT-2202 — export files committed anywhere in the repository: imported
 *  once, then each side's changes since that import show in the sync column. */
export function RepositoryBundleTable({ bundles, busyPath, onImport, onOpenCopy }: Props) {
  const { t, locale } = useT();
  const title = t('projects.repositoryResources.bundles.title');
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
                  <button type="button" className="rr-view" onClick={() => onOpenCopy(bundle)}>
                    {t('projects.repositoryResources.bundles.open')}
                  </button>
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
