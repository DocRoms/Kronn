import { useApi } from '../../hooks/useApi';
import { skills as skillsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import type { SkillSecurityStatus } from '../../types/generated';
import { ScanUnavailablePanel, SecurityScanPanel } from './SecurityScanPanel';

interface Props {
  skillId: string;
  /** Set for a skill only a repository holds: it is found by its file, not its id. */
  repository?: { projectId?: string; relativePath?: string };
  /** Changes when the skill text does, so the scan is read again. */
  refreshKey?: string;
}

async function readStatus(skillId: string, repository: Props['repository']): Promise<SkillSecurityStatus | null> {
  if (repository?.projectId && repository.relativePath) {
    const all = await skillsApi.securityAll();
    return all.find(status => status.project_id === repository.projectId
      && status.relative_path === repository.relativePath) ?? null;
  }
  return skillsApi.security(skillId);
}

/** KT-2257 — the scan of the skill a sheet shows, read when the sheet opens. */
export function SkillSecuritySection({ skillId, repository, refreshKey }: Props) {
  const { t } = useT();
  const key = JSON.stringify([skillId, repository?.projectId ?? null, repository?.relativePath ?? null, refreshKey ?? null]);
  // useApi keeps the last data on a failed or pending refetch: tag it with its key so a
  // previous report never stands in for the skill shown now.
  const { data, error } = useApi(
    async () => ({ key, status: await readStatus(skillId, repository) }),
    [key],
  );
  if (error) return <ScanUnavailablePanel />;
  if (data?.key !== key) return <ScanUnavailablePanel loading />;
  if (!data.status) return <ScanUnavailablePanel />;
  return <SecurityScanPanel report={data.status.report} hash={data.status.hash} scope={t('scan.scope.skill')} />;
}
