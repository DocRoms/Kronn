import { AssetLibrary } from '../components/assets/AssetLibrary';
import { useDashboardContext } from '../lib/dashboardContext';
import { useT } from '../lib/I18nContext';

export function LibraryRoute() {
  const { projects, toast } = useDashboardContext();
  const { t } = useT();
  return (
    <div className="asset-page" data-testid="library-page">
      <h1>{t('assets.title')}</h1>
      <AssetLibrary projects={projects} toast={toast} />
    </div>
  );
}
