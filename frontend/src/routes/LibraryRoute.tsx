import { AssetLibrary } from '../components/assets/AssetLibrary';
import { useDashboardContext } from '../lib/dashboardContext';

export function LibraryRoute() {
  const { projects, toast } = useDashboardContext();
  return (
    <div className="asset-page" data-testid="library-page">
      <AssetLibrary projects={projects} toast={toast} />
    </div>
  );
}
